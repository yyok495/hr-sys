//! 导出工资表（两张表）的用例（WP37）：`export_payroll`、`export_file_names`（二期开发方案 3.6、WP37；
//! 存储与服务分册 4.10；交付分册第一章）。
//!
//! 导出的是**已经算好的结果**，不触发计算：数据取 [`payroll_view_in`]，和工资表页面同一套，所以工作簿用 Excel
//! 打开后每一格都和页面一致。谁进哪张表按名单口径分：计发的、年薪制的人进工作表"工资表"，计发的、固定月金额的人
//! （内退、待岗）进"内退（待岗）人员发放表"；不计发的人整行不导出，没有固定月金额的计发人员时不出第二张表。
//!
//! 几条规矩（交付分册 1.2、1.5、1.7）：
//! - **表头在第 1 行、没有标题行**（现行表就是这样，和一期名册不同，所以不用一期的 `write_workbook`）；
//! - **表头文字是数据不是代码**：取工资项目的 `export_header`、空着用项目的名称；列的先后按 `export_column` 的字母，
//!   两个项目对应同一列时（大病医疗并入代扣医疗基本险）相加写一格、表头由排在前的项目提供；
//! - **金额是数值格**（千分位、两位小数），没填的手工项写空格子、不写 0；身份证号是文本格（18 位数字放进数值格会丢精度）；
//! - **身份证号默认掩码**；`reveal_sensitive` 为真才写完整值——界面上要单独勾选、二次确认，这里只管写文件和记日志；
//! - **写完文件才记日志**，写失败不记；摘要里不写金额、不写路径；
//! - 全流程只在写进 Excel 的那一步出现 `f64`（"分"换算成元的数值），它不参与任何计算。

use std::collections::HashMap;
use std::path::Path;

use hr_domain::model::codes;
use hr_domain::model::{Employee, EmployeeId, ItemStatus};
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    ArrearsSource, EnrollStatus, PayFormula, PayItem, PayItemKind, PayMethod, PayMonth, PayPeriod,
    PaySource, PeriodStatus, Rounding, SocialBase, SocialEnrollment, SocialKind,
};
use hr_domain::roster::RosterColumn;
use hr_domain::social::{self, SocialParams};
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rusqlite::Connection;
use rust_decimal::Decimal;
use rust_xlsxwriter::{Workbook, Worksheet, XlsxError};

use crate::error::AppError;
use crate::pay::entries::payroll_view_in;
use crate::pay::social::arrears_balance_in;
use crate::pay::view::{
    ExportFileNames, PayLineView, PayrollExport, PayrollView, SocialDetailExport,
};
use crate::pay::{add_cents, period_by_month};
use crate::rosters::{Styles, column_width, with_extension, yuan};
use crate::service::{Context, HrService};

/// 工作表 1 的名字。
const SHEET_PAYROLL: &str = "工资表";
/// 工作表 2 的名字。
const SHEET_MONTHLY: &str = "内退（待岗）人员发放表";
/// A 列"序号"的表头。序号不是工资项目、没有项目可挂表头，只能是常量（交付分册 1.2.1 第 3 条留给施工时定的）。
const HEADER_SEQUENCE: &str = "序号";
/// 工作表 2 里"生活费"一栏的表头：来源是项目"固定发放额"，发放表上叫生活费；那个项目填了导出表头就用它的。
const HEADER_LIVING_FEE: &str = "生活费";
/// 日志里对工作表 2 那些人的叫法。
const MONTHLY_LABEL: &str = "内退（待岗）";
/// 导出完整值时接在日志摘要后面的一句（同一期名册导出）。
const REVEALED_NOTE: &str = "，含敏感信息的完整值";
/// 工作表 1 冻结的列数（序号、姓名）：横向滚到右边的列时还看得出这一行是谁。
const FROZEN_PAYROLL_COLUMNS: u16 = 2;
/// 工作表 2 冻结的列数（序号、工号、姓名）。
const FROZEN_MONTHLY_COLUMNS: u16 = 3;
/// 表头行的高度：长表头（如"代扣代缴社保公积金合计"）在 20 宽的列里要折成两行。
const HEADER_ROW_HEIGHT: f64 = 30.0;
/// 数据行的高度，同一期名册。
const DATA_ROW_HEIGHT: f64 = 22.0;
// 列宽先按表头估算（同一期名册的办法），再按这一列装的是什么保底：只看表头的话，"身份证号""年度薪酬""备注"这些
// 表头短、内容长的列会被折行或挤成 ####（单元格设了自动折行、行高固定，折出来的第二行看不见）。
/// 身份证号列的最小宽度：18 位的号码要放得下。
const ID_COLUMN_MIN_WIDTH: f64 = 22.0;
/// 姓名、工号这类认人的列的最小宽度：三四个汉字的姓名不被折成两行。
const PEOPLE_COLUMN_MIN_WIDTH: f64 = 10.0;
/// 部门名称列的最小宽度：六七个汉字的部门名不被折成两行。
const DEPARTMENT_COLUMN_MIN_WIDTH: f64 = 14.0;
/// 金额列的最小宽度：`12,345,678.00` 这样的数（年度薪酬是整年的数）放得下。
const AMOUNT_COLUMN_MIN_WIDTH: f64 = 13.0;
/// 备注列的最小宽度：一期名册只是把备注的上限放宽，表头"备注"只有两个字时估出来的宽度还是最窄的那一档。
const REMARK_COLUMN_MIN_WIDTH: f64 = 20.0;

// ---------- 版式：一列从哪取数 ----------

/// 一列从哪取数。
enum Source {
    /// 序号：导出时按行生成 1、2、3……
    Sequence,
    /// 文字：项目编码，取值见 [`text_of`]。
    Text(String),
    /// 金额：同一列里几个项目的和（两个项目并成一列时），单位"分"。
    Amounts(Vec<String>),
}

/// 导出的一列。
struct Column {
    header: String,
    source: Source,
    /// 备注这类长文字的列放宽上限（同一期名册对 `remark` 的办法）。
    wide: bool,
    /// 不论表头多短都不少于这个宽度：按这一列装的是什么定（见上面那组常量）。
    min_width: f64,
}

impl Column {
    fn new(header: impl Into<String>, source: Source) -> Self {
        Self {
            header: header.into(),
            source,
            wide: false,
            min_width: 0.0,
        }
    }

    /// 换一个表头（列还是这一列）。
    fn with_header(mut self, header: impl Into<String>) -> Self {
        self.header = header.into();
        self
    }

    /// 宽度（Excel 的字符宽度）：沿用一期名册按表头估算的办法，再保证不小于 `min_width`。
    fn width(&self) -> f64 {
        let estimated = column_width(&RosterColumn {
            // 一期名册按列的键定上限：`remark` 是放宽的那一档，其余是普通的一档
            key: if self.wide { "remark" } else { "" },
            header: self.header.clone(),
            group: None,
            sensitive: false,
        });
        estimated.max(self.min_width)
    }
}

/// 一个项目导出时的表头：`export_header`，空着用项目的名称。
fn header_of(item: &PayItem) -> &str {
    if item.export_header.is_empty() {
        &item.name
    } else {
        &item.export_header
    }
}

/// 项目对应的列字母：去掉首尾空白、不分大小写。保存项目时只去了空白，大小写没有规范（`k` 和 `K` 是同一列）。
fn column_letter(item: &PayItem) -> String {
    item.export_column.trim().to_ascii_uppercase()
}

/// 这个项目的列进不进工作表 1：填了导出列，并且启用着——或者是已封账月份里后来才停用的项目
/// （页面也是这样画的：编辑中的月份只画启用的项目，已封账月份里后来停用的项目照库里存的格显示）。
fn is_exported(item: &PayItem, status: PeriodStatus) -> bool {
    !column_letter(item).is_empty()
        && (item.status == ItemStatus::Active || status == PeriodStatus::Closed)
}

/// 从档案带过来的文字栏（姓名、部门、身份证号、工号）按内容的长短保底宽度；不是这四项时是 0。
fn archive_text_min_width(code: &str) -> f64 {
    match code {
        pay_item::ID_NUMBER => ID_COLUMN_MIN_WIDTH,
        pay_item::DEPARTMENT => DEPARTMENT_COLUMN_MIN_WIDTH,
        pay_item::NAME | pay_item::EMPLOYEE_NO => PEOPLE_COLUMN_MIN_WIDTH,
        _ => 0.0,
    }
}

/// 几个并成一列的项目（按显示顺序）变成一列：表头由排在前的提供；文字项目取文字，金额项目相加。
fn column_of(items: &[&PayItem]) -> Column {
    let first = items[0];
    let is_text = first.kind == PayItemKind::Text;
    // 使用者录入的文字（备注）才需要放宽上限；从档案带过来的文字栏长短有数，只保底
    let typed_text = is_text && first.source != PaySource::Employee;
    let source = if is_text {
        Source::Text(first.code.clone())
    } else {
        Source::Amounts(items.iter().map(|item| item.code.clone()).collect())
    };
    let mut column = Column::new(header_of(first), source);
    column.wide = typed_text;
    column.min_width = if typed_text {
        REMARK_COLUMN_MIN_WIDTH
    } else if is_text {
        archive_text_min_width(&first.code)
    } else {
        AMOUNT_COLUMN_MIN_WIDTH
    };
    column
}

/// 工作表 1 的列：A 列是序号，B 列起按 `export_column` 的字母排；同一个字母的几个项目并成一列。
fn payroll_columns(view: &PayrollView) -> Vec<Column> {
    let status = view.period.status;
    let mut exported: Vec<(String, &PayItem)> = view
        .items
        .iter()
        .filter(|item| is_exported(item, status))
        .map(|item| (column_letter(item), item))
        .collect();
    // 稳定排序：同一个字母的几个项目保持显示顺序，排在前的提供表头
    exported.sort_by(|left, right| left.0.cmp(&right.0));

    let mut columns = vec![Column::new(HEADER_SEQUENCE, Source::Sequence)];
    let mut start = 0;
    while start < exported.len() {
        let mut end = start;
        while end + 1 < exported.len() && exported[end + 1].0 == exported[start].0 {
            end += 1;
        }
        let merged: Vec<&PayItem> = exported[start..=end]
            .iter()
            .map(|(_, item)| *item)
            .collect();
        columns.push(column_of(&merged));
        start = end + 1;
    }
    columns
}

/// 按编码找一个项目的导出表头；找不到这个项目时用编码本身（预置项目不会缺，这只是不让程序在这里崩掉）。
fn header_of_code(items: &[PayItem], code: &str) -> String {
    items
        .iter()
        .find(|item| item.code == code)
        .map_or_else(|| code.to_string(), |item| header_of(item).to_string())
}

/// 工作表 2"内退（待岗）人员发放表"的列（交付分册 1.3 的 18 列去掉三个待使用者看样子再定的建议列）：序号、工号、
/// 姓名、部门、生活费（固定发放额）、七项代扣（大病并入医疗那一列，同工作表 1）、代扣个人所得税、代扣工会经费、
/// 实发工资、备注。表头同工作表 1 的办法取自项目。
///
/// 工会经费一定要有：实发工资 = 税后工资 − 工会经费，公式对固定月金额的人同样算，少了这一列，表上
/// "生活费 − 各项代扣 − 个税"就对不上实发。交付分册建议再加"类别""代扣代缴社保公积金合计""扣款合计"三列
/// （第六章说由 WP37 看使用者的意思），使用者看过样子要加时在下面的清单里各插一行。
fn monthly_columns(items: &[PayItem]) -> Vec<Column> {
    let text = |code: &str| {
        let mut column = Column::new(header_of_code(items, code), Source::Text(code.to_string()));
        column.min_width = archive_text_min_width(code);
        column
    };
    let amounts = |codes: &[&str]| {
        let mut column = Column::new(
            header_of_code(items, codes[0]),
            Source::Amounts(codes.iter().map(|code| code.to_string()).collect()),
        );
        column.min_width = AMOUNT_COLUMN_MIN_WIDTH;
        column
    };
    // "固定发放额"预置时不导出、没有导出表头；填了就用它，没填叫"生活费"
    let living_header = items
        .iter()
        .find(|item| item.code == pay_item::FIXED_AMOUNT)
        .map(|item| item.export_header.as_str())
        .filter(|header| !header.is_empty())
        .unwrap_or(HEADER_LIVING_FEE);
    // 备注是使用者录入的文字：放宽上限、保底宽度，同工作表 1
    let mut remark = text(pay_item::REMARK);
    remark.wide = true;
    remark.min_width = REMARK_COLUMN_MIN_WIDTH;

    vec![
        Column::new(HEADER_SEQUENCE, Source::Sequence),
        text(pay_item::EMPLOYEE_NO),
        text(pay_item::NAME),
        text(pay_item::DEPARTMENT),
        amounts(&[pay_item::FIXED_AMOUNT]).with_header(living_header),
        amounts(&[pay_item::SOCIAL_PENSION]),
        amounts(&[pay_item::SOCIAL_PENSION_OTHER]),
        amounts(&[pay_item::SOCIAL_UNEMPLOYMENT]),
        amounts(&[pay_item::SOCIAL_UNEMPLOYMENT_OTHER]),
        amounts(&[pay_item::SOCIAL_MEDICAL, pay_item::SOCIAL_CRITICAL_ILLNESS]),
        amounts(&[pay_item::SOCIAL_HPF]),
        amounts(&[pay_item::INCOME_TAX]),
        amounts(&[pay_item::UNION_FEE]),
        amounts(&[pay_item::NET_PAY]),
        remark,
    ]
}

// ---------- 版式：一格里写什么 ----------

/// 要写的一行：工资表视图里的一行，加上导出时才取的身份证号（掩码，或者勾了完整值时的完整值）。
struct ExportRow<'a> {
    line: &'a PayLineView,
    id_number: String,
}

/// 一格的内容。
enum Cell {
    Text(String),
    /// 金额，单位"分"。
    Cents(i64),
    /// 空格子（没填的手工项、空的文字栏），照样带边框。
    Empty,
}

/// 文字列的取值：从档案带过来的四项（工号、姓名、部门、身份证号）库里不存格，从这一行现取；其余文字项（备注）取存的格。
fn text_of(line: &PayLineView, id_number: &str, code: &str) -> String {
    match code {
        pay_item::EMPLOYEE_NO => line.employee_no.clone(),
        pay_item::NAME => line.name.clone(),
        pay_item::DEPARTMENT => line.department.clone(),
        pay_item::ID_NUMBER => id_number.to_string(),
        _ => line.texts.get(code).cloned().unwrap_or_default(),
    }
}

/// 一个人在某一列的格。
fn cell_of(line: &PayLineView, id_number: &str, source: &Source) -> Result<Cell, AppError> {
    Ok(match source {
        // 序号由写工作表的地方按行号生成
        Source::Sequence => Cell::Empty,
        Source::Text(code) => {
            let text = text_of(line, id_number, code);
            if text.is_empty() {
                Cell::Empty
            } else {
                Cell::Text(text)
            }
        }
        Source::Amounts(codes) => {
            // 没填的格不算进去；这一列的项目全都空着才是空格子，不写 0
            let mut total: Option<i64> = None;
            for code in codes {
                if let Some(cents) = line.amounts.get(code).copied().flatten() {
                    total = Some(add_cents(total.unwrap_or(0), cents)?);
                }
            }
            match total {
                Some(cents) => Cell::Cents(cents),
                None => Cell::Empty,
            }
        }
    })
}

/// 写一张工作表：表头在第 1 行（没有标题行）、数据行从第 2 行起；冻结表头和开头几列认人的列。
fn write_sheet(
    sheet: &mut Worksheet,
    name: &str,
    columns: &[Column],
    rows: &[ExportRow<'_>],
    frozen_columns: u16,
) -> Result<(), AppError> {
    sheet.set_name(name).map_err(xlsx_error)?;
    let styles = Styles::new();
    for (index, column) in columns.iter().enumerate() {
        let index = index as u16;
        sheet
            .set_column_width(index, column.width())
            .map_err(xlsx_error)?;
        sheet
            .write_string_with_format(0, index, &column.header, &styles.head)
            .map_err(xlsx_error)?;
    }
    sheet
        .set_row_height(0, HEADER_ROW_HEIGHT)
        .map_err(xlsx_error)?;

    for (row_index, row) in rows.iter().enumerate() {
        let excel_row = (row_index + 1) as u32;
        sheet
            .set_row_height(excel_row, DATA_ROW_HEIGHT)
            .map_err(xlsx_error)?;
        for (column_index, column) in columns.iter().enumerate() {
            let excel_column = column_index as u16;
            let written = match &column.source {
                // 序号是整数，不是金额；换成数值只是为了写进格子
                Source::Sequence => sheet.write_number_with_format(
                    excel_row,
                    excel_column,
                    (row_index + 1) as f64,
                    &styles.number,
                ),
                Source::Text(_) | Source::Amounts(_) => {
                    match cell_of(row.line, &row.id_number, &column.source)? {
                        Cell::Text(text) => sheet.write_string_with_format(
                            excel_row,
                            excel_column,
                            &text,
                            &styles.text,
                        ),
                        // 全流程唯一出现浮点的地方：整数"分"换成元的数值写进格子，不参与任何计算
                        Cell::Cents(cents) => sheet.write_number_with_format(
                            excel_row,
                            excel_column,
                            yuan(cents),
                            &styles.money,
                        ),
                        Cell::Empty => sheet.write_blank(excel_row, excel_column, &styles.text),
                    }
                }
            };
            written.map_err(xlsx_error)?;
        }
    }
    sheet
        .set_freeze_panes(1, frozen_columns)
        .map_err(xlsx_error)?;
    Ok(())
}

/// 写 Excel 出错时给使用者看的话（同一期名册导出）。`rosters.rs` 里的同名函数是私有项、不在本包可以改可见性的
/// 五个里，这里照着写一份。
fn xlsx_error(err: XlsxError) -> AppError {
    AppError::message(format!("写出 Excel 文件失败：{err}"))
}

/// 文件名里不能出现的字符换成下划线（Windows 的规定；同一期名册的 `safe_file_name`，它同样是那里的私有项）。
/// 和名册不同的是：空的就是空的，不补默认名——公司简称没设置时文件名就是"工资表YYYYMM"。
fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| match ch {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            other if other.is_control() => '_',
            other => other,
        })
        .collect();
    cleaned.trim().trim_matches('.').to_string()
}

// ---------- 取数 ----------

/// 这个月份能不能导出（存储与服务分册 4.10）：编辑中、已封账的月份都能导出；已作废的不导出；没算过的没有可导出的数。
fn ensure_exportable(period: &PayPeriod) -> Result<(), AppError> {
    if period.status == PeriodStatus::Voided {
        return Err(AppError::message(format!(
            "{} 的工资表已作废，不能导出",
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

/// 档案上的身份证号完整值（导出完整值时用）。整月取一次档案，含已作废的：计发过后档案被作废的人，行还要认得出是谁。
fn full_id_numbers(conn: &Connection) -> Result<HashMap<EmployeeId, String>, AppError> {
    Ok(repo::employee::employees(
        conn,
        &EmployeeQuery {
            include_voided: true,
            ..EmployeeQuery::default()
        },
    )?
    .into_iter()
    .map(|employee| (employee.id, employee.input.id_number))
    .collect())
}

// ---------- 用例 ----------

impl HrService {
    /// 把一个月的工资表写成 Excel 工作簿（存储与服务分册 4.10）。
    ///
    /// 工作表"工资表"是计发的、年薪制的人，列和现行表一致；有计发的、固定月金额的人（内退、待岗）时再加一张
    /// "内退（待岗）人员发放表"，没有这样的人时不出。数据取法同页面（[`HrService::payroll`]），导出不触发计算；
    /// 编辑中、已封账的月份都能导出，已作废的、没算过的月份报错。
    ///
    /// `path` 没带扩展名时补 `.xlsx`。身份证号默认写掩码；`reveal_sensitive` 为真写完整值——界面上要单独勾选、
    /// 二次确认之后才这样调。写完文件记一条操作日志（`export` / `pay_period`），摘要里不写金额、不写路径，
    /// 导出完整值时注明；写失败不记。返回文件的路径和两张表各几人。
    pub fn export_payroll(
        &self,
        month: PayMonth,
        path: impl AsRef<Path>,
        reveal_sensitive: bool,
    ) -> Result<PayrollExport, AppError> {
        let path = with_extension(path.as_ref());
        // 取数和页面同一套；身份证号的完整值不进视图（页面上只有掩码），勾了完整值才另从档案取
        let (view, full_ids) = self.read(|conn| {
            let ctx = Context::load(conn)?;
            let period = period_by_month(conn, month)?;
            ensure_exportable(&period)?;
            let view = payroll_view_in(conn, &ctx, month)?;
            let full_ids = if reveal_sensitive {
                full_id_numbers(conn)?
            } else {
                HashMap::new()
            };
            Ok((view, full_ids))
        })?;

        // 按名单口径分表，不按在岗状态分；行序沿用视图的（部门的顺序，再按工号）
        let (on_duty, monthly): (Vec<ExportRow<'_>>, Vec<ExportRow<'_>>) = view
            .lines
            .iter()
            .filter(|line| line.included)
            .map(|line| ExportRow {
                line,
                id_number: if reveal_sensitive {
                    full_ids.get(&line.employee_id).cloned().unwrap_or_default()
                } else {
                    line.id_number_masked.clone()
                },
            })
            .partition(|row| row.line.pay_method == PayMethod::Annual);

        let mut book = Workbook::new();
        write_sheet(
            book.add_worksheet(),
            SHEET_PAYROLL,
            &payroll_columns(&view),
            &on_duty,
            FROZEN_PAYROLL_COLUMNS,
        )?;
        if !monthly.is_empty() {
            write_sheet(
                book.add_worksheet(),
                SHEET_MONTHLY,
                &monthly_columns(&view.items),
                &monthly,
                FROZEN_MONTHLY_COLUMNS,
            )?;
        }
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
                format!(
                    "导出 {} 工资表：在岗 {} 人、{MONTHLY_LABEL}{} 人{}",
                    month.display(),
                    on_duty.len(),
                    monthly.len(),
                    if reveal_sensitive { REVEALED_NOTE } else { "" }
                ),
                "",
            )
        })?;
        Ok(PayrollExport {
            path,
            on_duty: on_duty.len(),
            monthly: monthly.len(),
            reveal_sensitive,
        })
    }

    /// "另存为"对话框要的建议文件名，不含扩展名（存储与服务分册 4.10、交付分册 1.6）：
    /// `{公司简称}工资表{工资月份 YYYYMM}`、`{公司简称}工资条{工资月份 YYYYMM}`、
    /// `{公司简称}社保缴费明细{工资月份 YYYYMM}`（二期第 2 步开发方案 1.4.6），例：`示例工资表202611`。
    ///
    /// 公司简称取系统参数（标签"公司简称"，一期名册文件名开头的也是它），没设置时留空；公司简称里文件名不许的字符
    /// 换成下划线。用工资月份而不是导出日期：同一个月导出几次文件名一样，按名字排序就是按月份排序。只读：
    /// 不写库、不记日志；取不到月份报"还没有建立 YYYY-MM 的工资表"。
    pub fn export_file_names(&self, month: PayMonth) -> Result<ExportFileNames, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            period_by_month(conn, month)?;
            let stamp = format!("{}{:02}", month.0.year, month.0.month);
            let short = safe_file_name(&ctx.company_short);
            Ok(ExportFileNames {
                payroll: format!("{short}工资表{stamp}"),
                pay_slips: format!("{short}工资条{stamp}"),
                social_detail: format!("{short}社保缴费明细{stamp}"),
            })
        })
    }

    /// 把一个月的社保缴费明细写成 Excel 工作簿（二期第 2 步开发方案 1.4.6，工作包 S5）：
    /// 一张工作表"社保缴费明细"，长表，每人每险种一行，末尾一行合计。
    ///
    /// 数据取参保、基数、参数（和参保信息、缴费基数页面同一套取值），个人部分、单位部分用领域层的纯函数
    /// 现算——**导出不触发计算**，编辑中、已封账的月份都能导出，已作废的报错；没算过的月份同样能导
    /// （明细不读工资表存的格）。社保参数没设置齐（`rules.social` 是 `None`）、或者这个月没有任何参保记录：
    /// 照样能导，表头加合计为 0 的合计行，日志写 0 人 0 行。
    ///
    /// `path` 没带扩展名时补 `.xlsx`。身份证号默认写掩码；`reveal_sensitive` 为真写完整值——界面上要单独勾选、
    /// 二次确认之后才这样调（和工资表导出的同一套）。写完文件记一条操作日志（`export` / `pay_period`），
    /// 摘要里不写金额、不写路径，导出完整值时注明；写失败不记。返回文件的路径和人数、行数。
    pub fn export_social_detail(
        &self,
        month: PayMonth,
        path: impl AsRef<Path>,
        reveal_sensitive: bool,
    ) -> Result<SocialDetailExport, AppError> {
        let path = with_extension(path.as_ref());
        let data = self.read(|conn| {
            let ctx = Context::load(conn)?;
            let period = period_by_month(conn, month)?;
            ensure_social_exportable(&period)?;
            social_detail_data(conn, &ctx, &period, reveal_sensitive)
        })?;

        let mut book = Workbook::new();
        write_social_sheet(
            book.add_worksheet(),
            &social_columns(),
            &data.rows,
            &data.totals,
        )?;
        book.save(&path).map_err(|err| {
            AppError::message(format!("保存导出文件失败（{}）：{err}", path.display()))
        })?;

        // 文件写成功之后才记日志（同一期的顺序）；摘要里不写金额、不写路径
        self.transaction(|tx| {
            self.audit(
                tx,
                codes::audit::EXPORT,
                codes::entity::PAY_PERIOD,
                &month.display(),
                format!(
                    "导出 {} 社保缴费明细：{} 人、{} 行{}",
                    month.display(),
                    data.employees,
                    data.rows.len(),
                    if reveal_sensitive { REVEALED_NOTE } else { "" }
                ),
                "",
            )
        })?;
        Ok(SocialDetailExport {
            path,
            employees: data.employees,
            rows: data.rows.len(),
            reveal_sensitive,
        })
    }
}

// ---------- 社保缴费明细（二期第 2 步开发方案 1.4.6） ----------

/// 工作表的名字。
const SHEET_SOCIAL_DETAIL: &str = "社保缴费明细";
/// 表尾合计行第一格的文字。
const TOTALS_LABEL: &str = "合计";
/// 参保状态是"其他单位缴"时"单位部分"一格的文字（本单位不缴这一份，不是 0；方案 1.4.6）。
const OTHER_UNIT_LABEL: &str = "其他单位缴";
/// 冻结的列数（工资月份、工号、姓名）：横向滚到右边的列时还看得出这一行是谁。
const FROZEN_SOCIAL_COLUMNS: u16 = 3;

/// 社保缴费明细的一列：表头、保底宽度，和表尾合计行要不要合计这一列。
struct SocialColumn {
    header: &'static str,
    /// 不论表头多短都不少于这个宽度（和工资表导出的 [`Column`] 用同一组常量）。
    min_width: f64,
    /// 备注这类长文字的列放宽上限。
    wide: bool,
    /// 表尾合计行要合计的金额列。只有"每人每险种"的三个金额列要（单位部分、个人部分、大病固定加项）；
    /// 人的层面的两列（本月垫付、累计未还余额）在每个人的每一行都写了同一笔，加起来会把一个人的钱算好几遍。
    totalled: bool,
}

impl SocialColumn {
    fn new(header: &'static str, min_width: f64) -> Self {
        Self {
            header,
            min_width,
            wide: false,
            totalled: false,
        }
    }

    /// 备注列：放宽宽度上限（同一期名册对 `remark` 的办法）。
    fn wide(mut self) -> Self {
        self.wide = true;
        self
    }

    /// 合计行要合计的金额列。
    fn totalled(mut self) -> Self {
        self.totalled = true;
        self
    }

    /// 宽度（Excel 的字符宽度）：按表头估算（同一期名册的办法），再保证不小于 `min_width`。
    fn width(&self) -> f64 {
        let estimated = column_width(&RosterColumn {
            key: if self.wide { "remark" } else { "" },
            header: self.header.to_string(),
            group: None,
            sensitive: false,
        });
        estimated.max(self.min_width)
    }
}

/// 工作表的 17 列（方案 1.4.6 的清单；列的取舍等使用者看过样表再调——方案 0.2 第 14 条）。
fn social_columns() -> Vec<SocialColumn> {
    vec![
        SocialColumn::new("工资月份", PEOPLE_COLUMN_MIN_WIDTH),
        SocialColumn::new("工号", PEOPLE_COLUMN_MIN_WIDTH),
        SocialColumn::new("姓名", PEOPLE_COLUMN_MIN_WIDTH),
        SocialColumn::new("部门", DEPARTMENT_COLUMN_MIN_WIDTH),
        SocialColumn::new("身份证号", ID_COLUMN_MIN_WIDTH),
        SocialColumn::new("险种名称", 0.0),
        SocialColumn::new("参保状态", 0.0),
        SocialColumn::new("缴费基数", AMOUNT_COLUMN_MIN_WIDTH),
        SocialColumn::new("截断后基数", AMOUNT_COLUMN_MIN_WIDTH),
        SocialColumn::new("单位比例", 0.0),
        SocialColumn::new("单位部分", AMOUNT_COLUMN_MIN_WIDTH).totalled(),
        SocialColumn::new("个人比例", 0.0),
        SocialColumn::new("个人部分", AMOUNT_COLUMN_MIN_WIDTH).totalled(),
        SocialColumn::new("大病固定加项", AMOUNT_COLUMN_MIN_WIDTH).totalled(),
        // 本月垫付、累计未还余额是人的层面的数，每个人的每一行都写同一笔，不合计
        SocialColumn::new("本月垫付", AMOUNT_COLUMN_MIN_WIDTH),
        SocialColumn::new("累计未还余额", AMOUNT_COLUMN_MIN_WIDTH),
        SocialColumn::new("备注", REMARK_COLUMN_MIN_WIDTH).wide(),
    ]
}

/// 这个月份能不能导出缴费明细：编辑中、已封账的都能导（明细不依赖计算，没算过的月份同样有参保和基数）；
/// 已作废的不导出——口径同 [`ensure_exportable`] 对已作废月份的那一条（方案 1.4.6："同 ensure_exportable"）。
fn ensure_social_exportable(period: &PayPeriod) -> Result<(), AppError> {
    if period.status == PeriodStatus::Voided {
        return Err(AppError::message(format!(
            "{} 的工资表已作废，不能导出",
            period.month.display()
        )));
    }
    Ok(())
}

/// 导出取好的数据（写工作簿之前的中间结果）：每行一格一格的内容、表尾合计行、出行的人数。
struct SocialDetailData {
    rows: Vec<Vec<Cell>>,
    totals: Vec<Cell>,
    employees: usize,
}

/// 取"社保缴费明细"的数据（在调用方的连接上做；导出只读）。人是"本月有参保记录、且至少一个险种是
/// 本单位缴 / 其他单位缴"的人——"不缴"的险种不出行（方案 1.4.6），只有"不缴"记录的人没有行。
/// 行按人（工号的顺序）再按险种（参保信息页的显示顺序）排列。
fn social_detail_data(
    conn: &Connection,
    ctx: &Context,
    period: &PayPeriod,
    reveal_sensitive: bool,
) -> Result<SocialDetailData, AppError> {
    let month = period.month;
    // 参数没设置齐：比例、上下限、固定加项全都没有，明细算不出一格，按"0 人 0 行"导（方案 1.4.6）——
    // 表头在外面写，这里给一行合计为 0 的合计行
    let Some(params) = social_params_in(conn, month)? else {
        return Ok(SocialDetailData {
            rows: Vec::new(),
            totals: totals_row(&[]),
            employees: 0,
        });
    };
    // 整月取一次：档案（含已作废的——参保记录不随档案作废消失，行还要认得出是谁）、项目（个人部分的取整）、
    // 参保、基数、本月自动记的欠款
    let employees: HashMap<EmployeeId, Employee> = repo::employee::employees(
        conn,
        &EmployeeQuery {
            include_voided: true,
            ..EmployeeQuery::default()
        },
    )?
    .into_iter()
    .map(|employee| (employee.id, employee))
    .collect();
    let full_ids = if reveal_sensitive {
        full_id_numbers(conn)?
    } else {
        HashMap::new()
    };
    let items = repo::pay::pay_items(conn)?;
    let mut enrollments: HashMap<EmployeeId, Vec<SocialEnrollment>> = HashMap::new();
    for row in repo::social::social_enrollments(conn, None, false)? {
        enrollments.entry(row.employee_id).or_default().push(row);
    }
    let mut bases: HashMap<EmployeeId, Vec<SocialBase>> = HashMap::new();
    for row in repo::social::social_bases(conn, None, false)? {
        bases.entry(row.employee_id).or_default().push(row);
    }
    // 本月垫付：这个月程序自动记的欠款合计（source = auto、金额为正；手工登记、手工收回的不算）
    let mut charged: HashMap<EmployeeId, i64> = HashMap::new();
    for record in repo::social::social_arrears_list(conn, Some(period.id), None, false)? {
        if record.source == ArrearsSource::Auto && record.amount_cents > 0 {
            let total = charged.entry(record.employee_id).or_default();
            *total = add_cents(*total, record.amount_cents)?;
        }
    }

    // 出行的人按工号排（档案不在的认不出工号，排在最后），一个人接着排他各险种的行
    let mut people: Vec<EmployeeId> = enrollments.keys().copied().collect();
    people.sort_by_cached_key(|id| {
        employees.get(id).map(|employee| {
            (
                employee.input.employee_no.clone(),
                employee.input.name.clone(),
            )
        })
    });

    let mut rows = Vec::new();
    let mut emitted = 0usize;
    for employee_id in people {
        // 先看这个人有哪些险种出行，一行都没有就不查他的余额
        let mut covered = Vec::new();
        for kind in SocialKind::ALL {
            let Some(enrollment) = current_enrollment(enrollments.get(&employee_id), kind, month)
            else {
                continue;
            };
            if enrollment.status == EnrollStatus::None {
                continue;
            }
            let base_cents =
                current_base(bases.get(&employee_id), kind, month).map(|base| base.base_cents);
            covered.push((kind, enrollment.status, base_cents, enrollment.note.clone()));
        }
        if covered.is_empty() {
            continue;
        }
        emitted += 1;
        let (employee_no, name, department) = person_of(&employees, ctx, employee_id);
        let id_number = match full_ids.get(&employee_id) {
            Some(full) => full.clone(),
            // 页面上只有掩码（导出完整值时上面已经取过档案）
            None => employees
                .get(&employee_id)
                .map_or(String::new(), |employee| {
                    ctx.mask.mask_id(&employee.input.id_number)
                }),
        };
        // 累计未还余额只在这一处取数：算法只在 `arrears_balance_in` 里定义（方案 1.4.4）
        let balance_cents = arrears_balance_in(conn, employee_id, None)?;
        let charged_cents = charged.get(&employee_id).copied().unwrap_or_default();
        for (kind, status, base_cents, note) in covered {
            rows.push(detail_row(
                &PersonLabel {
                    month,
                    employee_no: &employee_no,
                    name: &name,
                    department: &department,
                    id_number: &id_number,
                    charged_cents,
                    balance_cents,
                },
                kind,
                status,
                base_cents,
                &note,
                &params,
                &items,
            )?);
        }
    }
    let totals = totals_row(&rows);
    Ok(SocialDetailData {
        rows,
        totals,
        employees: emitted,
    })
}

/// 一行里"人"的那部分栏目（这个人的各行共用）。
struct PersonLabel<'a> {
    month: PayMonth,
    employee_no: &'a str,
    name: &'a str,
    department: &'a str,
    /// 掩码过的、或者勾了完整值时的完整身份证号。
    id_number: &'a str,
    /// 本月垫付（这个月程序自动记的欠款合计），这个人每一行都写同一笔。
    charged_cents: i64,
    /// 累计未还余额，同上。
    balance_cents: i64,
}

/// 一个人一个险种在某个缴费月份的金额（缴费明细表与"工资及社保报表"共用的**唯一**算法，
/// 2026-12-26 从 [`detail_row`] 抽出来：两处数对不上账比少一行代码严重）。
pub(crate) struct KindMoney {
    /// 单位部分（截断后的基数 × 单位比例，到分四舍五入；医疗带大病的单位固定金额）。
    /// "其他单位缴"、"不缴"、比例或基数没设置齐时是 `None`。
    pub unit_cents: Option<i64>,
    /// 个人部分（截断 → 精确乘 → 按项目取整）。"其他单位缴"、"不缴"、没设置齐时是 `None`。
    pub person_cents: Option<i64>,
    /// 大病医疗的个人固定加项；只有医疗、本单位缴时才有数。
    pub illness_cents: Option<i64>,
}

/// 按缴费明细表的算法算一个险种的金额。参保状态不是"本单位缴"时三项都是 `None`
/// （"其他单位缴"由另外那个单位缴；"不缴"两边都不缴）。
pub(crate) fn kind_money(
    kind: SocialKind,
    status: EnrollStatus,
    base_cents: Option<i64>,
    params: &SocialParams,
    items: &[PayItem],
) -> Result<KindMoney, AppError> {
    let own = status == EnrollStatus::Own;
    let rates = params.rates.get(kind.as_str());
    let unit_rate = rates.and_then(|rates| rates.unit);
    let person_rate = rates.and_then(|rates| rates.person);
    let bounds = social::bounds_of(params, kind);
    // 单位部分：截断后的基数 × 单位比例，到分四舍五入（方案 0.2 第 12 条）。医疗那一行带大病的
    // 单位固定金额（方案 1.4.6："单位固定金额参数里有就带"——大病只有医疗那一行带）
    let unit_cents = if own {
        match (unit_rate, base_cents) {
            (Some(rate), Some(base)) => {
                let mut cents = social::unit_contribution(base, &bounds, rate)?;
                if kind == SocialKind::Medical {
                    cents = add_cents(cents, params.critical_illness.unit_cents)?;
                }
                Some(cents)
            }
            _ => None,
        }
    } else {
        None
    };
    // 个人部分：截断 → 精确乘 → 按项目取整（和算薪、页面同一套）；其他单位缴的个人部分由
    // 另外那个单位缴，这里不出数
    let person_cents = if own {
        match (person_rate, base_cents) {
            (Some(rate), Some(base)) => {
                let product = social::contribution(base, &bounds, rate)?;
                Some(social::round_product(
                    product,
                    personal_rounding(items, kind),
                )?)
            }
            _ => None,
        }
    } else {
        None
    };
    // 大病固定加项（个人）只在医疗那一行带，大病统筹跟着医保走（和算薪第 4.5 步同一条口径）
    let illness_cents =
        (kind == SocialKind::Medical && own).then(|| social::critical_illness_person(params));
    Ok(KindMoney {
        unit_cents,
        person_cents,
        illness_cents,
    })
}

/// 一个人一个险种的一行（17 格，[`social_columns`] 的次序）。参保状态是"其他单位缴"的险种本单位不缴：
/// 单位部分写"其他单位缴"、个人部分留空；比例或基数没有的格留空、不写 0（算不出来就空着，不能当 0）。
fn detail_row(
    person: &PersonLabel<'_>,
    kind: SocialKind,
    status: EnrollStatus,
    base_cents: Option<i64>,
    note: &str,
    params: &SocialParams,
    items: &[PayItem],
) -> Result<Vec<Cell>, AppError> {
    let bounds = social::bounds_of(params, kind);
    let rates = params.rates.get(kind.as_str());
    let unit_rate = rates.and_then(|rates| rates.unit);
    let person_rate = rates.and_then(|rates| rates.person);
    let own = status == EnrollStatus::Own;
    // 金额从共用的 [`kind_money`] 取：缴费明细表和报表永远同一套数
    let money = kind_money(kind, status, base_cents, params, items)?;

    // 单位部分："其他单位缴"写文字（本单位不缴），算不出来留空、不写 0
    let unit_amount = if own {
        money.unit_cents.map_or(Cell::Empty, Cell::Cents)
    } else {
        Cell::Text(OTHER_UNIT_LABEL.to_string())
    };
    let person_amount = money.person_cents.map_or(Cell::Empty, Cell::Cents);
    let illness_amount = money.illness_cents.map_or(Cell::Empty, Cell::Cents);
    // 缴费基数写截断**前**的登记值；截断后的单放一列，对得上账
    let registered = base_cents.map_or(Cell::Empty, Cell::Cents);
    let clamped = base_cents
        .map(|base| Cell::Cents(social::clamp_base(base, &bounds)))
        .unwrap_or(Cell::Empty);

    Ok(vec![
        Cell::Text(person.month.display()),
        text_or_empty(person.employee_no),
        text_or_empty(person.name),
        text_or_empty(person.department),
        text_or_empty(person.id_number),
        Cell::Text(kind.label().to_string()),
        Cell::Text(status.label().to_string()),
        registered,
        clamped,
        percent_cell(unit_rate),
        unit_amount,
        percent_cell(person_rate),
        person_amount,
        illness_amount,
        Cell::Cents(person.charged_cents),
        Cell::Cents(person.balance_cents),
        text_or_empty(note),
    ])
}

/// 表尾合计行：第一格写"合计"，三个"每人每险种"的金额列合计（[`SocialColumn::totalled`]），
/// 其余格空着。没有数据行时三个合计都是 0（方案 1.4.6："合计为 0 的合计行"）。
fn totals_row(rows: &[Vec<Cell>]) -> Vec<Cell> {
    let columns = social_columns();
    columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            if !column.totalled {
                return if index == 0 {
                    Cell::Text(TOTALS_LABEL.to_string())
                } else {
                    Cell::Empty
                };
            }
            let mut sum = 0i64;
            for row in rows {
                if let Cell::Cents(cents) = row[index] {
                    // "分"相加溢出在这里同样算不出来；合计出错比少合计更糟，原样报出去
                    sum = match add_cents(sum, cents) {
                        Ok(total) => total,
                        Err(_) => return Cell::Empty,
                    };
                }
            }
            Cell::Cents(sum)
        })
        .collect()
}

/// 比例写成百分数文字（16%、0.3%、0%）；还没设置的栏是空格子、不写 0（方案 1.4.6：留空）。
fn percent_cell(rate: Option<Decimal>) -> Cell {
    match rate {
        Some(rate) => Cell::Text(format!("{}%", (rate * Decimal::from(100)).normalize())),
        None => Cell::Empty,
    }
}

/// 空文字写成空格子（没有部门的、没有身份证号的、没填备注的）。
fn text_or_empty(text: &str) -> Cell {
    if text.is_empty() {
        Cell::Empty
    } else {
        Cell::Text(text.to_string())
    }
}

/// 险种个人部分的取整方式：对应公式槽上启用的项目（和算薪用的是同一格、同一种取整）；
/// 没启用自动计算时回退到预置项目（启用只改来源和公式两栏，取整是同一栏）；生育、工伤
/// 没有个人槽，按到分四舍五入。
fn personal_rounding(items: &[PayItem], kind: SocialKind) -> Rounding {
    let formula = match kind {
        SocialKind::Pension => Some(PayFormula::SocialPension),
        SocialKind::Unemployment => Some(PayFormula::SocialUnemployment),
        SocialKind::Medical => Some(PayFormula::SocialMedical),
        SocialKind::Hpf => Some(PayFormula::SocialHpf),
        SocialKind::Maternity | SocialKind::Injury => return Rounding::Cent,
    };
    let code = match kind {
        SocialKind::Pension => pay_item::SOCIAL_PENSION,
        SocialKind::Unemployment => pay_item::SOCIAL_UNEMPLOYMENT,
        SocialKind::Medical => pay_item::SOCIAL_MEDICAL,
        SocialKind::Hpf => pay_item::SOCIAL_HPF,
        SocialKind::Maternity | SocialKind::Injury => return Rounding::Cent,
    };
    items
        .iter()
        .find(|item| {
            formula.is_some_and(|formula| {
                item.status == ItemStatus::Active && item.formula == Some(formula)
            })
        })
        .or_else(|| items.iter().find(|item| item.code == code))
        .map_or(Rounding::Cent, |item| item.rounding)
}

/// 一组参保段里某个缴费月份现行的一段：起始月 ≤ 月份 ≤ 截止（或没有截止）；段不该重叠（服务层拦），
/// 真碰上了取起始月最新的那段、同月取编号大的——判定和装配缴费输入的 `current_segment`
/// （`pay/input.rs`）是同一条，导出的数才和页面一致。
pub(crate) fn current_enrollment(
    segments: Option<&Vec<SocialEnrollment>>,
    kind: SocialKind,
    month: PayMonth,
) -> Option<&SocialEnrollment> {
    segments?
        .iter()
        .filter(|row| {
            row.kind == kind
                && row.start_month <= month.0
                && row.end_month.is_none_or(|end| month.0 <= end)
        })
        .max_by_key(|row| (row.start_month, row.id.0))
}

/// 一组基数段里某个缴费月份现行的一段（判定同 [`current_enrollment`]）。
pub(crate) fn current_base(
    segments: Option<&Vec<SocialBase>>,
    kind: SocialKind,
    month: PayMonth,
) -> Option<&SocialBase> {
    segments?
        .iter()
        .filter(|row| {
            row.kind == kind
                && row.start_month <= month.0
                && row.end_month.is_none_or(|end| month.0 <= end)
        })
        .max_by_key(|row| (row.start_month, row.id.0))
}

/// 行上这个人的工号、姓名、部门：部门取档案上**现在**的（和参保信息清单同一口径——参保是主数据，
/// 不挂在哪一个月的名单上）；档案不在的也认得出是哪一行。
fn person_of(
    employees: &HashMap<EmployeeId, Employee>,
    ctx: &Context,
    employee_id: EmployeeId,
) -> (String, String, String) {
    match employees.get(&employee_id) {
        Some(employee) => (
            employee.input.employee_no.clone(),
            employee.input.name.clone(),
            ctx.names.department_name(employee.input.department_id),
        ),
        None => (
            String::new(),
            format!("（员工编号 {} 的档案不存在）", employee_id.0),
            String::new(),
        ),
    }
}

/// 按缴费月份（= 工资月份）取社保参数，直接用领域层的 [`hr_domain::social::assemble`]——"有版本但值不对就报错、
/// 缺键或一版都没有就给 `None`"的两分支在那里定义，这里不另拼一份（缺参数时明细按"参数没设置齐"处理，
/// 不拿半套参数猜着算）。
///
/// 不走 [`hr_domain::pay_rule::resolve`]：那个要求工资、个税参数也齐全，缴费明细不该被它们挡住。
pub(crate) fn social_params_in(
    conn: &Connection,
    month: PayMonth,
) -> Result<Option<SocialParams>, AppError> {
    let rules = repo::pay::pay_rules(conn)?;
    Ok(hr_domain::social::assemble(&rules, month.0)?)
}

/// 写"社保缴费明细"工作表：表头在第 1 行（没有标题行）、数据行从第 2 行起、末尾一行合计；
/// 冻结表头和开头认人的三列。
fn write_social_sheet(
    sheet: &mut Worksheet,
    columns: &[SocialColumn],
    rows: &[Vec<Cell>],
    totals: &[Cell],
) -> Result<(), AppError> {
    sheet.set_name(SHEET_SOCIAL_DETAIL).map_err(xlsx_error)?;
    let styles = Styles::new();
    for (index, column) in columns.iter().enumerate() {
        let index = index as u16;
        sheet
            .set_column_width(index, column.width())
            .map_err(xlsx_error)?;
        sheet
            .write_string_with_format(0, index, column.header, &styles.head)
            .map_err(xlsx_error)?;
    }
    sheet
        .set_row_height(0, HEADER_ROW_HEIGHT)
        .map_err(xlsx_error)?;
    let mut excel_row = 1u32;
    for row in rows {
        write_cells(sheet, excel_row, row, &styles)?;
        excel_row += 1;
    }
    write_cells(sheet, excel_row, totals, &styles)?;
    sheet
        .set_freeze_panes(1, FROZEN_SOCIAL_COLUMNS)
        .map_err(xlsx_error)?;
    Ok(())
}

/// 写一行：一格一格的内容在取数时已经算好。
fn write_cells(
    sheet: &mut Worksheet,
    excel_row: u32,
    cells: &[Cell],
    styles: &Styles,
) -> Result<(), AppError> {
    sheet
        .set_row_height(excel_row, DATA_ROW_HEIGHT)
        .map_err(xlsx_error)?;
    for (index, cell) in cells.iter().enumerate() {
        let written = match cell {
            Cell::Text(text) => {
                sheet.write_string_with_format(excel_row, index as u16, text, &styles.text)
            }
            // 全流程唯一出现浮点的地方：整数"分"换成元的数值写进格子，不参与任何计算
            Cell::Cents(cents) => {
                sheet.write_number_with_format(excel_row, index as u16, yuan(*cents), &styles.money)
            }
            Cell::Empty => sheet.write_blank(excel_row, index as u16, &styles.text),
        };
        written.map_err(xlsx_error)?;
    }
    Ok(())
}
