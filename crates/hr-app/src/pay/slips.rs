//! 导出工资条的用例（WP38）：`export_pay_slips`（二期开发方案 3.6、WP38；交付分册 1.4～1.8）。
//!
//! 一张工作表"工资条"，一人一段，段和段之间空一行当裁剪线；数据取 [`payroll_view_in`]，和工资表页面同一套，
//! **导出不触发计算**；只写计发的人（不计发的人没有段），返回的人数就是计发的人数。版式（交付分册 1.4 的建议）：
//! 段头一行左边是"{公司简称} {×年×月}工资条"、右边是工号、姓名、部门；明细左右两栏并排，每栏"项目｜金额"，
//! 左栏是发放项、应发小计、各项代扣和社保合计，右栏是个税、扣款合计、税后、工会经费、本月的调整款项（一行一笔，
//! 插在工会经费和实发之间）、实发和备注；段尾右侧留一行"签字："。
//!
//! 几条规矩（交付分册 1.4、1.5、1.7）：
//! - **项目的名称和顺序取当时的工资项目**（`name`、`sort_order`），改了名工资条跟着变；**金额为空的项目不列**
//!   （没填的手工项），填了 0.00 的照列；小计一定列；大病医疗并进"代扣医疗基本险"那一行（同工资表的 O 列）；
//! - **自己加的项目按属性归栏**（版式只定了预置项目的位置，自定义的项目按金额流向排进最近的那个锚点，
//!   详见 [`Anchor`]）；数值来源是"从档案带"或"薪酬标准"的输入类（年度薪酬那种）不列；
//! - **停用的项目编辑中的月份不列，已封账的照列**（同工资表导出的先例，`pay/export.rs` 的 `is_exported`）；
//! - **不放身份证号、不放银行卡号**：工资条发给每个人自己，用不着证件号，也没有"显示完整值"的参数；
//! - **金额是数值格**（`#,##0.00`），"分"换算成元只在写进 Excel 的那一步做，全流程唯一出现 `f64` 的地方就是这里；
//! - **写完文件才记日志**（`export` / `pay_period`，摘要"导出 ×× 工资条：N 人"），写失败不记；摘要里不写金额、不写路径。

use std::collections::BTreeMap;
use std::path::Path;

use hr_domain::model::EmployeeId;
use hr_domain::model::ItemStatus;
use hr_domain::model::codes;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    PayAdjustment, PayItem, PayItemKind, PayMonth, PayPeriod, PayPeriodId, PaySource, PeriodStatus,
};
use hr_storage::repo;
use rusqlite::Connection;
use rust_xlsxwriter::{Format, FormatAlign, FormatBorder, Workbook, Worksheet, XlsxError};

use crate::error::AppError;
use crate::pay::entries::payroll_view_in;
use crate::pay::view::PayLineView;
use crate::pay::{add_cents, period_by_month};
use crate::rosters::{with_extension, yuan};
use crate::service::{Context, HrService};

/// 工作表的名字。
const SHEET_NAME: &str = "工资条";
/// 段尾右侧的签字行：标签加一段空白线。
const SIGN_LABEL: &str = "签字：________________";
/// 左栏的项目编码（交付分册 1.4 建议的左栏：发放项、应发小计、各项代扣、社保合计）。
/// 大病医疗并进"代扣医疗基本险"那一行（同工资表的 O 列）。先后不按这里的排列，按当时工资项目的显示顺序。
/// 不在这两张表里的**自己加的项目**按 [`Anchor`] 归栏（按金额流向排进最近的锚点），预置的档案栏
/// （工号、姓名）和年度薪酬那种输入项不进工资条。
const LEFT_CODES: &[&str] = &[
    pay_item::FIXED_AMOUNT,
    pay_item::FIXED_WAGE,
    pay_item::ADVANCE_PERFORMANCE,
    pay_item::ATTENDANCE_DEDUCTION,
    pay_item::VILLAGE_ALLOWANCE,
    pay_item::GROSS_PAY,
    pay_item::SOCIAL_PENSION,
    pay_item::SOCIAL_PENSION_OTHER,
    pay_item::SOCIAL_UNEMPLOYMENT,
    pay_item::SOCIAL_UNEMPLOYMENT_OTHER,
    pay_item::SOCIAL_MEDICAL,
    pay_item::SOCIAL_CRITICAL_ILLNESS,
    pay_item::SOCIAL_HPF,
    pay_item::SOCIAL_TOTAL,
];
/// 右栏的项目编码（个税、扣款合计、税后、工会经费、实发、备注）；本月的调整款项插在工会经费和实发之间。
const RIGHT_CODES: &[&str] = &[
    pay_item::INCOME_TAX,
    pay_item::DEDUCTION_TOTAL,
    pay_item::AFTER_TAX,
    pay_item::UNION_FEE,
    pay_item::NET_PAY,
    pay_item::REMARK,
];
/// 金额一栏的宽度：`12,345.00` 放得下（同一期导出对金额列的保底）。
const AMOUNT_COLUMN_WIDTH: f64 = 13.0;
/// 项目名一栏的宽度下限。
const MIN_LABEL_WIDTH: f64 = 12.0;
/// 项目名一栏的宽度上限：名目带原因（补差的行）可能很长，太宽了 A4 纵向放不下，超出的折行。
const MAX_LABEL_WIDTH: f64 = 30.0;

// ---------- 一段的模样 ----------

/// 导出工资条的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaySlipExport {
    /// 写了几个人（计发的人数；不计发的人没有段）。
    pub people: usize,
}

/// 明细的一栏：左栏（发放、应发和各项代扣）或右栏（个税、合计和实发）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

/// 明细一格里的值。
#[derive(Debug, Clone, PartialEq, Eq)]
enum SlipValue {
    /// 金额，单位"分"。
    Cents(i64),
    /// 文字（备注）。
    Text(String),
    /// 空格子：小计一定列，但它还没有数（整月没算出来的人）。
    Empty,
}

/// 工资条明细里的一行：项目名和它的值。
#[derive(Debug, Clone, PartialEq, Eq)]
struct SlipRow {
    label: String,
    value: SlipValue,
    /// 小计一行加粗，好让人一眼看到应发、合计和实发。
    subtotal: bool,
}

/// 自己加的工资项目（编码不在两张预置编码表里的）在工资条上的去处：版式（交付分册 1.4）只定了预置项目
/// 各排在哪一栏，自定义的项目按**金额流向**排进离它最近的那个锚点行之前——发放的排进应发区、扣的排进
/// 各自的合计区、直接进出实发的排进实发区、文字排在备注前。同一种里按当时工资项目的显示顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Anchor {
    /// 左栏、"应发工资"之前：勾了"计入应发"的发放项和扣减项、自定义的小计。
    Gross,
    /// 左栏、"社保合计"之前：计入社保合计的扣减项（没勾"计入应发"）。
    SocialTotal,
    /// 右栏、"扣款合计"之前（个税之后）：其它扣款——不进应发、不进社保合计的扣减项。
    DeductionTotal,
    /// 右栏、"实发工资"之前、本月的调整款项之前：直接进出实发的发放项和扣减项。
    Net,
    /// 右栏、"备注"之前：手工填的文字（备注不列时排在右栏最后）。
    Remark,
}

/// 锚点的个数（[`Anchor`] 的取值数）。
const ANCHOR_COUNT: usize = 5;

impl Anchor {
    /// 左栏锚点的行插进左栏，其余插进右栏。
    fn side(self) -> Side {
        match self {
            Anchor::Gross | Anchor::SocialTotal => Side::Left,
            Anchor::DeductionTotal | Anchor::Net | Anchor::Remark => Side::Right,
        }
    }
}

/// 要写进工资条的一笔调整款项（一次性发放、补发补扣、税款差额）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct SlipAdjustment {
    /// 一行的名目：种类（补发、补扣带原月份的"×年×月工资"），后面跟原因。
    label: String,
    /// 带符号，单位"分"。
    cents: i64,
}

/// 一个人的工资条段落。
#[derive(Debug, Clone, PartialEq, Eq)]
struct SlipSection {
    /// 段头一行右边认人的文字（工号、姓名、部门）。
    people: String,
    /// 左栏的明细，从上到下。
    left: Vec<SlipRow>,
    /// 右栏的明细，从上到下。
    right: Vec<SlipRow>,
}

/// 月份给人看的写法：`2026 年 11 月`（段头一行和调整款项的名目用）。
fn month_text(month: PayMonth) -> String {
    format!("{} 年 {} 月", month.0.year, month.0.month)
}

/// 一笔调整款项在工资条上的名目：种类（补发、补扣带原月份的"×年×月工资"），后面跟原因。
/// 名目来自数据（种类、原月份、原因都是登记时存的），代码里不写死。
fn adjustment_label(record: &PayAdjustment, origin_month: Option<PayMonth>) -> String {
    let mut label = match origin_month {
        Some(month) => format!("{}（{}工资）", record.kind.label(), month_text(month)),
        None => record.kind.label().to_string(),
    };
    if !record.reason.is_empty() {
        label.push_str(&format!("：{}", record.reason));
    }
    label
}

/// 本月没作废的一次性发放、补发补扣、税款差额，按人分组（登记先后，[`repo::pay::pay_adjustments`] 按编号排）。
/// 作废的不列——实发工资里也已经没有它们（作废时重算过）。
fn slip_adjustments(
    conn: &Connection,
    period_id: PayPeriodId,
) -> Result<BTreeMap<EmployeeId, Vec<SlipAdjustment>>, AppError> {
    let mut by_employee: BTreeMap<EmployeeId, Vec<SlipAdjustment>> = BTreeMap::new();
    for record in repo::pay::pay_adjustments(conn, Some(period_id), None, false)? {
        let origin_month = record
            .origin_period_id
            .map(|id| repo::pay::pay_period(conn, id))
            .transpose()?
            .flatten()
            .map(|period| period.month);
        let label = adjustment_label(&record, origin_month);
        by_employee
            .entry(record.employee_id)
            .or_default()
            .push(SlipAdjustment {
                label,
                cents: record.amount_cents,
            });
    }
    Ok(by_employee)
}

/// 明细的两栏（交付分册 1.4）。项目的名称和先后取当时的工资项目（`name`、显示顺序）；金额为空的项目不列
/// （没填的手工项），填了 0.00 的照列；小计一定列；备注是文字，没填的也不列。大病医疗并成一行，名目取排在前的
/// 那一项的名称（同工资表的 O 列）；调整款项一行一笔，插在实发工资之前——实发 ＝ 税后 − 工会经费 ＋ 这些款项。
/// 停用的项目编辑中的月份不列、已封账的照列（`status`，同工资表导出的先例）。
///
/// 装配是分段的：单趟按显示顺序走一遍项目，预置项目直接进各自的栏；自己加的项目先按 [`Anchor`] 收进
/// 桶里，走到锚点行（应发工资、社保合计、扣款合计、实发工资）时再整段插到它前面——不用反复 `Vec::insert`。
fn detail_rows(
    line: &PayLineView,
    items: &[PayItem],
    adjustments: &[SlipAdjustment],
    status: PeriodStatus,
) -> Result<(Vec<SlipRow>, Vec<SlipRow>), AppError> {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut anchored: [Vec<SlipRow>; ANCHOR_COUNT] = Default::default();
    let mut medical_merged = false;
    for item in items {
        let code = item.code.as_str();
        // 停用的项目编辑中的月份不列，已封账的照列（预置的项目锁着不能停用，这里是同一条规矩）
        if item.status != ItemStatus::Active && status != PeriodStatus::Closed {
            continue;
        }
        if !LEFT_CODES.contains(&code) && !RIGHT_CODES.contains(&code) {
            if item.builtin {
                // 工号、姓名这类档案栏、年度薪酬那种输入项不进工资条
                continue;
            }
            // 自己加的项目：按属性收进对应的锚点，走到锚点行时再插
            collect_anchored_row(item, line, &mut anchored);
            continue;
        }
        let side = if LEFT_CODES.contains(&code) {
            Side::Left
        } else {
            Side::Right
        };
        // 走到锚点行：先把收着的自定义项目整段插到它前面
        match code {
            pay_item::GROSS_PAY => {
                flush_anchor(Anchor::Gross, &mut anchored, &mut left, &mut right)
            }
            pay_item::SOCIAL_TOTAL => {
                flush_anchor(Anchor::SocialTotal, &mut anchored, &mut left, &mut right)
            }
            pay_item::DEDUCTION_TOTAL => {
                flush_anchor(Anchor::DeductionTotal, &mut anchored, &mut left, &mut right)
            }
            pay_item::REMARK => {
                // 备注没填时这一行不列，收尾还会再冲一次（桶已空，无害）；文字项都排在备注之前
                flush_anchor(Anchor::Remark, &mut anchored, &mut left, &mut right)
            }
            _ => {}
        }
        // 大病医疗并成一行，排在后的一项不再单独成行
        let is_medical =
            code == pay_item::SOCIAL_MEDICAL || code == pay_item::SOCIAL_CRITICAL_ILLNESS;
        if is_medical {
            if medical_merged {
                continue;
            }
            medical_merged = true;
        }
        let subtotal = item.kind == PayItemKind::Subtotal;
        let value = if item.kind == PayItemKind::Text {
            // 备注：没填就不列
            match line.texts.get(code) {
                Some(text) if !text.is_empty() => SlipValue::Text(text.clone()),
                _ => continue,
            }
        } else if is_medical {
            match merged_medical(line)? {
                Some(cents) => SlipValue::Cents(cents),
                None if subtotal => SlipValue::Empty,
                None => continue,
            }
        } else {
            match line.amounts.get(code).copied().flatten() {
                Some(cents) => SlipValue::Cents(cents),
                None if subtotal => SlipValue::Empty,
                None => continue,
            }
        };
        // 本月的调整款项一行一笔，插在实发工资之前；直接进出实发的自定义项目还要排在它们之前
        if code == pay_item::NET_PAY {
            flush_anchor(Anchor::Net, &mut anchored, &mut left, &mut right);
            for adjustment in adjustments {
                push_row(
                    side,
                    &mut left,
                    &mut right,
                    SlipRow {
                        label: adjustment.label.clone(),
                        value: SlipValue::Cents(adjustment.cents),
                        subtotal: false,
                    },
                );
            }
        }
        push_row(
            side,
            &mut left,
            &mut right,
            SlipRow {
                label: item.name.clone(),
                value,
                subtotal,
            },
        );
    }
    // 备注没填（或排在项目清单最后没触发）时把文字项插到右栏末尾
    flush_anchor(Anchor::Remark, &mut anchored, &mut left, &mut right);
    Ok((left, right))
}

/// 自己加的项目按属性归到 [`Anchor`]（同一种里按当时的显示顺序——调用方就是按显示顺序走项目的）。
/// 金额为空的不收（和预置项目同一条规矩）；小计照收，没数时空格子占位；文字有内容才收。
fn collect_anchored_row(item: &PayItem, line: &PayLineView, anchored: &mut [Vec<SlipRow>]) {
    let anchor = match item.kind {
        // 从档案、薪酬标准带过来的输入项不是本月发的钱（年度薪酬那种），不列；
        // 手工录的输入项按"其余有金额的"处理，排进实发之前的那个区
        PayItemKind::Input => match item.source {
            PaySource::Employee | PaySource::Standard => return,
            _ => Anchor::Net,
        },
        PayItemKind::Text => Anchor::Remark,
        PayItemKind::Subtotal => Anchor::Gross,
        PayItemKind::Earning | PayItemKind::Deduction => {
            if item.in_gross {
                // 发放项、扣减项都一样：进了应发就排进应发区
                Anchor::Gross
            } else if item.kind == PayItemKind::Deduction {
                // 扣减项：勾了"计入社保合计"的排进社保区，其余是其它扣款
                if item.in_social_total {
                    Anchor::SocialTotal
                } else {
                    Anchor::DeductionTotal
                }
            } else {
                // 不进应发的发放项：直接进出实发
                Anchor::Net
            }
        }
    };
    let value = if item.kind == PayItemKind::Text {
        match line.texts.get(item.code.as_str()) {
            Some(text) if !text.is_empty() => SlipValue::Text(text.clone()),
            _ => return,
        }
    } else {
        match line.amounts.get(item.code.as_str()).copied().flatten() {
            Some(cents) => SlipValue::Cents(cents),
            None if item.kind == PayItemKind::Subtotal => SlipValue::Empty,
            None => return,
        }
    };
    anchored[anchor as usize].push(SlipRow {
        label: item.name.clone(),
        value,
        subtotal: item.kind == PayItemKind::Subtotal,
    });
}

/// 把收着的自定义项目整段插到锚点行前面：左栏锚点进左栏，其余进右栏。桶是空的就什么都不动。
fn flush_anchor(
    anchor: Anchor,
    anchored: &mut [Vec<SlipRow>; ANCHOR_COUNT],
    left: &mut Vec<SlipRow>,
    right: &mut Vec<SlipRow>,
) {
    let rows = std::mem::take(&mut anchored[anchor as usize]);
    if rows.is_empty() {
        return;
    }
    match anchor.side() {
        Side::Left => left.extend(rows),
        Side::Right => right.extend(rows),
    }
}

/// 把一行放进它那一栏。
fn push_row(side: Side, left: &mut Vec<SlipRow>, right: &mut Vec<SlipRow>, row: SlipRow) {
    match side {
        Side::Left => left.push(row),
        Side::Right => right.push(row),
    }
}

/// 医疗两项目的和：两项都没填是没有（`None`），填了任意一项就相加（同工资表的 O 列）。
fn merged_medical(line: &PayLineView) -> Result<Option<i64>, AppError> {
    let cents = |code: &str| line.amounts.get(code).copied().flatten();
    match (
        cents(pay_item::SOCIAL_MEDICAL),
        cents(pay_item::SOCIAL_CRITICAL_ILLNESS),
    ) {
        (None, None) => Ok(None),
        (medical, critical) => Ok(Some(add_cents(
            medical.unwrap_or(0),
            critical.unwrap_or(0),
        )?)),
    }
}

// ---------- 写工作表 ----------

/// 工资条的格式：明细带细边框（同一期名册），段头和签字行不带。
struct SlipStyles {
    /// 段头一行的标题（公司简称和月份），加粗。
    title: Format,
    /// 段头一行右边的工号、姓名、部门。
    people: Format,
    /// 签字行。
    sign: Format,
    /// 明细的项目名。
    label: Format,
    /// 明细的金额。
    money: Format,
    /// 小计的项目名（加粗）。
    total_label: Format,
    /// 小计的金额（加粗）。
    total_money: Format,
}

impl SlipStyles {
    fn new() -> Self {
        let boxed = Format::new().set_border(FormatBorder::Thin);
        let bold = boxed.clone().set_bold();
        Self {
            title: Format::new().set_bold().set_font_size(12),
            people: Format::new(),
            sign: Format::new(),
            label: boxed.clone().set_align(FormatAlign::Center).set_text_wrap(),
            money: boxed.clone().set_num_format("#,##0.00"),
            total_label: bold.clone().set_align(FormatAlign::Center).set_text_wrap(),
            total_money: bold.set_num_format("#,##0.00"),
        }
    }
}

/// 项目名一栏的宽度：按名目的长短估（同一期名册按表头估算的办法），限在下限和上限之间。
fn label_width(text: &str) -> f64 {
    let base: f64 = text
        .chars()
        .map(|ch| if ch.is_ascii() { 1.1 } else { 2.1 })
        .sum::<f64>()
        + 2.0;
    base.clamp(MIN_LABEL_WIDTH, MAX_LABEL_WIDTH)
}

/// 写明细的一行：项目名一格、金额一格。
fn write_row(
    sheet: &mut Worksheet,
    row: u32,
    label_column: u16,
    amount_column: u16,
    item: &SlipRow,
    styles: &SlipStyles,
) -> Result<(), AppError> {
    let (label_format, money_format) = if item.subtotal {
        (&styles.total_label, &styles.total_money)
    } else {
        (&styles.label, &styles.money)
    };
    sheet
        .write_string_with_format(row, label_column, &item.label, label_format)
        .map_err(xlsx_error)?;
    match &item.value {
        SlipValue::Cents(cents) => {
            sheet
                .write_number_with_format(row, amount_column, yuan(*cents), money_format)
                .map_err(xlsx_error)?;
        }
        SlipValue::Text(text) => {
            sheet
                .write_string_with_format(row, amount_column, text, label_format)
                .map_err(xlsx_error)?;
        }
        // 小计还没算出来：空格子，边框还在
        SlipValue::Empty => {
            sheet
                .write_blank(row, amount_column, label_format)
                .map_err(xlsx_error)?;
        }
    }
    Ok(())
}

/// 写整张工作表：一人一段，段和段之间空一行；段头一行左标题、右认人，明细左右两栏并排，段尾右侧留签字行。
/// 行高一律不写死：名目折行时 Excel 自己把行撑开（同一期导出行高写死，折出来的第二行看不见）。
fn write_sheet(
    sheet: &mut Worksheet,
    title: &str,
    sections: &[SlipSection],
) -> Result<(), AppError> {
    sheet.set_name(SHEET_NAME).map_err(xlsx_error)?;
    // A4 纵向、宽度压到一页、长度不限（同一期入职表的做法）；一段大约十来行，一页放得下两三人
    sheet.set_paper_size(9);
    sheet.set_print_fit_to_pages(1, 0);
    sheet.set_margins(0.6, 0.6, 0.7, 0.7, 0.3, 0.3);

    let styles = SlipStyles::new();
    // 项目名两栏同宽，取全部名目里最宽的那一档
    let widest = sections
        .iter()
        .flat_map(|section| section.left.iter().chain(section.right.iter()))
        .map(|row| label_width(&row.label))
        .fold(MIN_LABEL_WIDTH, f64::max);
    for (index, width) in [widest, AMOUNT_COLUMN_WIDTH, widest, AMOUNT_COLUMN_WIDTH]
        .iter()
        .enumerate()
    {
        sheet
            .set_column_width(index as u16, *width)
            .map_err(xlsx_error)?;
    }

    let mut row: u32 = 0;
    for (index, section) in sections.iter().enumerate() {
        if index > 0 {
            // 段和段之间空一行，当裁剪线
            row += 1;
        }
        // 段头一行：左边标题、右边认人。相邻格空着，长一点的文字自然延过去
        sheet
            .write_string_with_format(row, 0, title, &styles.title)
            .map_err(xlsx_error)?;
        sheet
            .write_string_with_format(row, 2, &section.people, &styles.people)
            .map_err(xlsx_error)?;
        row += 1;
        let height = section.left.len().max(section.right.len());
        for index in 0..height {
            if let Some(item) = section.left.get(index) {
                write_row(sheet, row, 0, 1, item, &styles)?;
            }
            if let Some(item) = section.right.get(index) {
                write_row(sheet, row, 2, 3, item, &styles)?;
            }
            row += 1;
        }
        sheet
            .write_string_with_format(row, 2, SIGN_LABEL, &styles.sign)
            .map_err(xlsx_error)?;
        row += 1;
    }
    Ok(())
}

/// 写 Excel 出错时给使用者看的话（同一期名册导出）。`rosters.rs` 里的同名函数是私有项，这里照着写一份。
fn xlsx_error(err: XlsxError) -> AppError {
    AppError::message(format!("写出 Excel 文件失败：{err}"))
}

// ---------- 取数 ----------

/// 这个月份能不能导出工资条（同一期工资表导出）：编辑中、已封账的月份都能导出；已作废的不导出；
/// 没算过的没有可导出的数。
fn ensure_slips_exportable(period: &PayPeriod) -> Result<(), AppError> {
    if period.status == PeriodStatus::Voided {
        return Err(AppError::message(format!(
            "{} 的工资表已作废，不能导出工资条",
            period.month.display()
        )));
    }
    if period.calculated_at.is_none() {
        return Err(AppError::message(format!(
            "{} 还没计算过，没有可导出的数；请先在工资表页点\"计算\"",
            period.month.display()
        )));
    }
    Ok(())
}

// ---------- 用例 ----------

impl HrService {
    /// 把一个月的工资写成一人一段的 Excel 工资条（存储与服务分册 4.10、交付分册 1.4），返回写了几个人的段
    /// （计发的人数；不计发的人没有段）。
    ///
    /// 数据取法同页面（[`HrService::payroll`]），导出不触发计算；编辑中、已封账的月份都能导出，已作废的、
    /// 没算过的月份报错。版式：段头一行左边"{公司简称} ×年×月工资条"、右边工号、姓名、部门；明细左右两栏并排，
    /// 每栏"项目｜金额"；本月的调整款项（一次性发放、补发补扣、税款差额）一行一笔插在工会经费和实发之间，
    /// 段尾右侧留"签字："。项目的名称和顺序取当时的工资项目，改了名工资条跟着变；金额为空的项目不列，
    /// 填了 0.00 的照列，小计一定列；自己加的项目按属性归栏（[`Anchor`]），停用的项目编辑中不列、已封账照列。
    /// 不放身份证号、不放银行卡号。
    ///
    /// `path` 没带扩展名时补 `.xlsx`。写完文件记一条操作日志（`export` / `pay_period`），摘要"导出 ×× 工资条：N 人"
    /// 不含金额、不含路径；写失败不记。
    ///
    /// 一个人都没计发的月份不导出（写出一张空表没有意义），报错说明原因。
    pub fn export_pay_slips(
        &self,
        month: PayMonth,
        path: impl AsRef<Path>,
    ) -> Result<PaySlipExport, AppError> {
        let path = with_extension(path.as_ref());
        // 取数和页面同一套；调整款项另取一次（视图里只有按人的净额，工资条要一行一笔的名目）
        let (view, adjustments, company_short) = self.read(|conn| {
            let ctx = Context::load(conn)?;
            let period = period_by_month(conn, month)?;
            ensure_slips_exportable(&period)?;
            let view = payroll_view_in(conn, &ctx, month)?;
            let adjustments = slip_adjustments(conn, period.id)?;
            Ok((view, adjustments, ctx.company_short))
        })?;

        // 只写计发的人；行序沿用视图的（部门的顺序，再按工号）
        let sections: Vec<SlipSection> = view
            .lines
            .iter()
            .filter(|line| line.included)
            .map(|line| {
                let (left, right) = detail_rows(
                    line,
                    &view.items,
                    adjustments
                        .get(&line.employee_id)
                        .map_or(&[][..], Vec::as_slice),
                    view.period.status,
                )?;
                Ok(SlipSection {
                    people: format!(
                        "工号：{}　姓名：{}　部门：{}",
                        line.employee_no, line.name, line.department
                    ),
                    left,
                    right,
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        if sections.is_empty() {
            return Err(AppError::message(format!(
                "{} 没有计发的人，没有可导出的工资条",
                view.period.month.display()
            )));
        }
        let count = sections.len();

        let month_text = month_text(view.period.month);
        let title = if company_short.is_empty() {
            format!("{month_text}工资条")
        } else {
            format!("{company_short} {month_text}工资条")
        };
        let mut book = Workbook::new();
        write_sheet(book.add_worksheet(), &title, &sections)?;
        book.save(&path).map_err(|err| {
            AppError::message(format!("保存导出文件失败（{}）：{err}", path.display()))
        })?;

        // 文件写成功之后才记日志（同一期的顺序）；摘要里不写金额、不写路径
        self.transaction(|tx| {
            self.audit(
                tx,
                codes::audit::EXPORT,
                codes::entity::PAY_PERIOD,
                &view.period.month.display(),
                format!("导出 {} 工资条：{} 人", view.period.month.display(), count),
                "",
            )
        })?;
        Ok(PaySlipExport { people: count })
    }
}
