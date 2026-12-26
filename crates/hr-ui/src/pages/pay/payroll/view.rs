//! 工资表页面的展示装配：列的声明、每一行的格子、合计行、横幅，以及从页头到表格各区块的绘制。
//!
//! 这里不计算任何一个数：金额用 `hr_domain::money::format_cents` 摆出来，合计、名单、提醒都来自服务层的
//! `PayrollView`（二期开发方案 3.7）。表格是 [`crate::editable_grid::EditableGrid`]（可编辑表格组件），
//! 左四列固定、其余横向滚动，合计行由组件画在表格正下方。
//!
//! WP21 交进去的格都是只读的；WP23 把手工列的格换成带原文的可编辑格（[`grid_rows`]）：编辑中的月份、
//! 本月计发的人、来源是手工的项目这三样都成立才可编辑，其余一律只读。校验、写入在 [`super::editing`]。

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, Theme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, TestSupportExt, WeakEntity, Window, div, px,
};

use hr_app::pay::view::{PayLineView, PayrollView};
use hr_domain::model::ItemStatus;
use hr_domain::money::format_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    PayFormula, PayItem, PayItemKind, PayMethod, PayMonth, PaySource, PeriodStatus,
};

use crate::editable_grid::{
    CellLook, CellPaint, GridAlign, GridCell, GridColumn, GridKind, GridRow, PaintCell, TotalCell,
};
use crate::grid::{self, TagKind};
use crate::metrics::{self, CONTROL_HEIGHT, standard_button};
use crate::support::month_control;
use crate::widgets;

use super::PayrollPage;

/// "本月计发"那一列的键。它不是工资项目，是界面自己插的一列；键不和任何项目编码重名。
pub(super) const INCLUDED_COLUMN: &str = "included";
/// 固定在左边、不能取消显示的四列的键（工号、姓名、部门名称、"本月计发"）。
pub(super) const FIXED_KEYS: [&str; 4] = [
    pay_item::EMPLOYEE_NO,
    pay_item::NAME,
    pay_item::DEPARTMENT,
    INCLUDED_COLUMN,
];
/// 表格里带编号的元素的前缀（编辑框、合计格），同一屏只有这一张表用 "pay"。
pub(super) const GRID_PREFIX: &str = "pay";

/// 月份栏输入框的宽度。
const MONTH_WIDTH: gpui_kit::Pixels = px(150.);
/// 部门下拉的宽度（同一期员工列表的筛选条）。
const DEPARTMENT_WIDTH: gpui_kit::Pixels = px(148.);
/// 实发为负时停上去写的处理办法（二期方案 5.6；默认口径问题 13）。
const NEGATIVE_TIP: &str = "实发为负：扣款超过了应发。处理办法二选一——把负数记成一笔欠扣，在下个月做不计税的补扣；或者点上面的「去处理」写明怎么处理的。";
/// 已封账月份的底部说明（表格只读，没有编辑提示可写）。
const CLOSED_HINT: &str =
    "已封账的月份只读：更正请在之后的月份做补发或补扣 · 拖动表头之间的边界可以调列宽";
/// 已作废月份的底部说明。
const VOIDED_HINT: &str = "已作废的月份只读，只作标记、不删除 · 拖动表头之间的边界可以调列宽";
/// 横幅里按钮层离提示条右边缘的距离（同一期外壳的到期提醒横幅）。
const BANNER_INSET: gpui_kit::Pixels = px(16.);
/// 横幅的提示条要给右边的按钮留出的宽度："去工资规则"五个字加内边距，再留一点余量。
const BANNER_RESERVED: gpui_kit::Pixels = px(132.);

/// 月份写成"2027 年 1 月"。
pub(super) fn month_title(month: PayMonth) -> String {
    format!("{} 年 {} 月", month.0.year, month.0.month)
}

/// 时间文字（`YYYY-MM-DD HH:MM:SS`）里的日期部分。
fn date_part(stamp: &str) -> &str {
    stamp.get(..10).unwrap_or(stamp)
}

/// 金额摆成文字；没有数时是空串。
pub(super) fn amount_text(cents: Option<i64>) -> String {
    cents.map_or_else(String::new, format_cents)
}

/// 存库的金额摆成编辑框里的原文：不带千分位的 `1234.56`（界面分册 2.1.4：进入编辑时输入框里是原来的值）。
/// 服务层也认得带千分位的写法（`parse_cents`），但原文用最朴素的写法，免得使用者把逗号当成自己敲进去的。
/// 按绝对值拼再套符号：整数除法向零截断，直接拿负数去除、取余会把 `-105` 拼成 "--1.95"（小验证里出过）。
pub(super) fn plain_cents(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let absolute = cents.unsigned_abs();
    format!("{sign}{}.{:02}", absolute / 100, absolute % 100)
}

// ---------------------------------------------------------------------------
// 列
// ---------------------------------------------------------------------------

/// 表格的列：前四列固定在左边，后面是启用的工资项目（名称取项目现在的名称，使用者改了名列名跟着变）。
///
/// `shown` 是存下来的"显示哪些列、先后如何"（界面设置 `ui.payroll.columns`）：没有存过时全部显示；
/// 存过时只显示清单里的，先后照清单——后来新加的项目要到「选择列…」里勾上才出现。
pub(super) fn grid_columns(items: &[PayItem], shown: Option<&[String]>) -> Vec<GridColumn> {
    let title = |code: &str, fallback: &str| {
        items
            .iter()
            .find(|item| item.code == code)
            .map_or_else(|| fallback.to_string(), |item| item.name.clone())
    };
    let mut columns = vec![
        GridColumn::new(
            pay_item::EMPLOYEE_NO,
            title(pay_item::EMPLOYEE_NO, "工号"),
            92.,
        )
        .fixed_left()
        .mono(),
        GridColumn::new(pay_item::NAME, title(pay_item::NAME, "姓名"), 80.).fixed_left(),
        GridColumn::new(
            pay_item::DEPARTMENT,
            title(pay_item::DEPARTMENT, "部门名称"),
            110.,
        )
        .fixed_left(),
        // 这一格里只放开关：它是固定列，宽度有限，原因的长短由字典里的取值决定（界面分册 2.1.2）
        GridColumn::new(INCLUDED_COLUMN, "本月计发", 100.).fixed_left(),
    ];
    columns.extend(item_columns(items, shown).into_iter().map(item_grid_column));
    columns
}

/// 选列对话框里的每一项：键、列名、是不是固定列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ColumnChoice {
    pub key: String,
    pub title: String,
    pub fixed: bool,
}

/// 选列对话框的清单：固定四列加启用的工资项目，顺序同表格的全部列。
pub(super) fn column_choices(items: &[PayItem]) -> Vec<ColumnChoice> {
    grid_columns(items, None)
        .iter()
        .map(|column| ColumnChoice {
            fixed: FIXED_KEYS.contains(&column.key.as_str()),
            key: column.key.clone(),
            title: column.title.clone(),
        })
        .collect()
}

/// 启用的工资项目（去掉占着固定列的工号、姓名、部门），按显示顺序；存过清单时按清单的先后、只留清单里的。
fn item_columns<'a>(items: &'a [PayItem], shown: Option<&[String]>) -> Vec<&'a PayItem> {
    let mut active: Vec<&PayItem> = items
        .iter()
        .filter(|item| {
            item.status == ItemStatus::Active && !FIXED_KEYS.contains(&item.code.as_str())
        })
        .collect();
    // 按显示顺序；服务层已经按顺序给的时候稳定排序什么都不动
    active.sort_by_key(|item| item.sort_order);
    let Some(shown) = shown else {
        return active;
    };
    shown
        .iter()
        .filter_map(|key| active.iter().find(|item| &item.code == key).copied())
        .collect()
}

/// 一个工资项目的列：文字列左对齐，其余右对齐；手工列白底、可以编辑，别的只读、铺浅灰底。
/// 社保的五格计算列（养老、失业、医疗、大病、公积金按基数和比例算）虽然只读、也能点选——
/// 个别要改数的走"选中那一格 → 工具条「改为手工数…」"，没启用自动计算时它们还是手工列，走 `.editable()`。
fn item_grid_column(item: &PayItem) -> GridColumn {
    let text = item.kind == PayItemKind::Text;
    let mut column = if text {
        GridColumn::new(item.code.clone(), item.name.clone(), base_width(item))
    } else {
        GridColumn::right(item.code.clone(), item.name.clone(), base_width(item))
            .kind(GridKind::Amount)
    };
    if item.source == PaySource::Manual {
        column = column.editable();
    } else if item.source == PaySource::Formula
        && item
            .formula
            .is_some_and(|formula| PayFormula::SOCIAL_SLOTS.contains(&formula))
    {
        column = column.selectable();
    }
    column
}

/// 一列的基准宽度（也是最窄宽度，像素）。预置的列按界面分册 2.1.2 的表（估算值，以真实窗口截图为准）；
/// 后来加的项目按"列名字数 × 14 + 32"和"数字列至少 110"里大的那个取；预置的列名改长了也要放得下。
fn base_width(item: &PayItem) -> f32 {
    let by_title = item.name.chars().count() as f32 * 14. + 32.;
    let preset: Option<f32> = match item.code.as_str() {
        pay_item::ID_NUMBER => Some(190.),
        pay_item::SOCIAL_PENSION_OTHER
        | pay_item::SOCIAL_UNEMPLOYMENT_OTHER
        | pay_item::SOCIAL_MEDICAL => Some(140.),
        pay_item::SOCIAL_CRITICAL_ILLNESS => Some(168.),
        pay_item::SOCIAL_TOTAL => Some(180.),
        pay_item::INCOME_TAX | pay_item::UNION_FEE | pay_item::NET_PAY => Some(130.),
        pay_item::REMARK => Some(200.),
        code if pay_item::PRESET.contains(&code) => Some(120.),
        _ => None,
    };
    preset.map_or_else(
        || {
            let floor = if item.kind == PayItemKind::Text {
                0.
            } else {
                110.
            };
            by_title.max(floor)
        },
        |width| width.max(by_title),
    )
}

// ---------------------------------------------------------------------------
// 行
// ---------------------------------------------------------------------------

/// 表格自己画的格要用的、每一行的补充信息。绘制回调里读不得页面（页面正在渲染），所以页面每次交行时
/// 把这份清单按值交给回调（[`cell_painter`]），回调按下标取。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct RowDecoration {
    /// "本月计发"开关的悬停提示，也是读屏软件读到的名称。
    pub switch_tip: String,
    /// 姓名后面红色叉号停上去显示的原因（这个人算不出来）。
    pub problem: Option<String>,
    /// 姓名后面橙色小三角停上去显示的说明（实发为负、同一月两段在职）。
    pub warning: Option<String>,
    /// 代扣个人所得税被按扣缴端的数改过时，铅笔记号停上去显示的说明。
    pub tax_tip: Option<String>,
    /// 被改为手工数的社保计算格（K / M / O / 大病 / P）：项目编码 → 铅笔记号停上去显示的说明
    /// （二期第 2 步 S9；记号照改过的个税画）。
    pub social_overrides: BTreeMap<String, String>,
    /// 实发那一格停上去显示的说明（实发为负的处理办法，或者本月另有一次性发放 / 补差）。
    pub net_tip: Option<String>,
    /// 本月有一次性发放或补差：实发那一格画一个"钱"的小记号，而不是实发为负的三角。
    pub adjustment: bool,
}

/// 把名单的行摆成表格的行，同时给出每一行的补充信息。
///
/// 编辑中的月份里、本月计发的人的手工项是可编辑的格（带原文，双击能改）；其余一律只读：公式列、档案列、
/// 薪酬标准列，已封账、已作废的月份整行，本月不计发的人整行（界面分册 2.1.4、总纲 3.7）。
pub(super) fn grid_rows(
    view: &PayrollView,
    lines: &[PayLineView],
    columns: &[GridColumn],
) -> (Vec<GridRow>, Vec<RowDecoration>) {
    let month_open = view.period.status == PeriodStatus::Open;
    lines
        .iter()
        .map(|line| {
            let net = line.amounts.get(pay_item::NET_PAY).copied().flatten();
            let adjustment_net = view
                .adjustment_net
                .get(&line.employee_id)
                .copied()
                .filter(|net| *net != 0);
            let mut net_tips = Vec::new();
            if net.is_some_and(|cents| cents < 0) {
                net_tips.push(NEGATIVE_TIP.to_string());
            }
            if let Some(net) = adjustment_net {
                net_tips.push(format!(
                    "本月另有一次性发放 / 补差，净额 {}，已计入实发",
                    format_cents(net)
                ));
            }
            let tax_overridden = line
                .overrides
                .iter()
                .any(|code| code == pay_item::INCOME_TAX);
            // 被改为手工数的社保计算格：改过哪些项，铅笔记号就画在哪几格上（个税的照旧走 `tax_tip`）
            let mut social_overrides = BTreeMap::new();
            for code in &line.overrides {
                if code == pay_item::INCOME_TAX {
                    continue;
                }
                let is_social_formula = view.items.iter().any(|item| {
                    item.code == *code
                        && item.source == PaySource::Formula
                        && item.formula.is_some_and(|slot| {
                            hr_domain::pay_model::PayFormula::SOCIAL_SLOTS.contains(&slot)
                        })
                });
                if !is_social_formula {
                    continue;
                }
                social_overrides.insert(
                    code.clone(),
                    format!(
                        "已改为手工数 {}（系统数 {}）；选中这一格后可以「恢复系统数」",
                        amount_text(line.amounts.get(code).copied().flatten()),
                        amount_text(line.system.get(code).copied().flatten()),
                    ),
                );
            }
            let cells = columns
                .iter()
                .map(|column| cell_of(view, line, column, month_open))
                .collect();
            let decoration = RowDecoration {
                switch_tip: switch_tip(line),
                problem: view
                    .problems
                    .iter()
                    .find(|problem| problem.employee == line.employee_id)
                    .map(|problem| problem.message.clone()),
                warning: view
                    .warnings
                    .iter()
                    .find(|warning| warning.employee == line.employee_id)
                    .map(|warning| warning.message.clone()),
                tax_tip: tax_overridden.then(|| {
                    format!(
                        "已按扣缴端的数改成 {}（系统数 {}）；到「税额核对」里可以恢复系统数",
                        amount_text(line.amounts.get(pay_item::INCOME_TAX).copied().flatten()),
                        amount_text(line.system.get(pay_item::INCOME_TAX).copied().flatten()),
                    )
                }),
                social_overrides,
                net_tip: (!net_tips.is_empty()).then(|| net_tips.join(" ")),
                adjustment: adjustment_net.is_some(),
            };
            (
                GridRow {
                    cells,
                    dimmed: !line.included,
                },
                decoration,
            )
        })
        .unzip()
}

/// 名单一行某一列的格。金额用 `format_cents`，负数红字；没填的格是空串（表格画成次要色的"—"）。
///
/// 可编辑的格（`month_open`、本月计发、手工列三样都成立）多带一份原文：金额是存库的写法（`1234.56`），
/// 文字项就是文字本身；进入编辑时输入框里就是它。
fn cell_of(
    view: &PayrollView,
    line: &PayLineView,
    column: &GridColumn,
    month_open: bool,
) -> GridCell {
    let key = column.key.as_str();
    let writable = month_open && line.included && column.editable;
    let (text, edit, look): (String, Option<String>, CellLook) = match key {
        pay_item::EMPLOYEE_NO => (line.employee_no.clone(), None, CellLook::Normal),
        pay_item::NAME => (line.name.clone(), None, CellLook::Normal),
        pay_item::DEPARTMENT => (line.department.clone(), None, CellLook::Normal),
        // 这一格的文字只给读屏软件读（看得见的是开关）：写明计不计发和原因
        key if key == INCLUDED_COLUMN => {
            let text = if line.included {
                "本月计发".to_string()
            } else if line.off_reason.is_empty() {
                "本月不计发".to_string()
            } else {
                format!("本月不计发（{}）", line.off_reason)
            };
            (text, None, CellLook::Normal)
        }
        pay_item::ID_NUMBER => (line.id_number_masked.clone(), None, CellLook::Normal),
        code => {
            let item = view.items.iter().find(|item| item.code == code);
            if item.is_some_and(|item| item.kind == PayItemKind::Text) {
                let text = line.texts.get(code).cloned().unwrap_or_default();
                // 文字项的原文就是文字本身
                (text.clone(), writable.then_some(text), CellLook::Normal)
            } else {
                return match line.amounts.get(code).copied().flatten() {
                    Some(cents) => GridCell {
                        display: format_cents(cents),
                        edit: writable.then(|| plain_cents(cents)),
                        look: if cents < 0 {
                            CellLook::Danger
                        } else {
                            CellLook::Normal
                        },
                    },
                    // 没填的可编辑格：显示"—"，编辑框里是空的（白底，看得出能改）
                    None if writable => GridCell::empty(),
                    None => GridCell::text(String::new()),
                };
            }
        }
    };
    GridCell {
        display: text,
        edit,
        look,
    }
}

/// "本月计发"开关的悬停提示：开着时提醒关掉要选原因，关着时写明原因（原因名称和补充说明由服务层给）。
fn switch_tip(line: &PayLineView) -> String {
    if line.included {
        return "本月计发。点一下关掉，要选原因".to_string();
    }
    let mut tip = if line.off_reason.is_empty() {
        "本月不计发".to_string()
    } else {
        format!("本月不计发：{}", line.off_reason)
    };
    if !line.off_note.is_empty() {
        tip.push_str("。补充说明：");
        tip.push_str(&line.off_note);
    }
    tip.push_str("。点一下恢复计发");
    tip
}

/// 合计行（画在表格下面）：只加计发的人，数来自服务层；没算过时不画。
pub(super) fn totals(view: &PayrollView, columns: &[GridColumn]) -> Option<Vec<TotalCell>> {
    view.period.calculated_at.as_ref()?;
    let included = view.lines.iter().filter(|line| line.included).count();
    Some(
        columns
            .iter()
            .enumerate()
            .filter_map(|(col, column)| {
                let (text, danger) = match column.key.as_str() {
                    pay_item::EMPLOYEE_NO => ("合计".to_string(), false),
                    pay_item::DEPARTMENT => (format!("计发 {included} 人"), false),
                    // 姓名、"本月计发"两格空着，"合计"和"计发 N 人"中间留一格，读起来是一句
                    pay_item::NAME => return None,
                    key if key == INCLUDED_COLUMN => return None,
                    key => {
                        let cents = view.totals.get(key)?;
                        (format_cents(*cents), *cents < 0)
                    }
                };
                Some(TotalCell { col, text, danger })
            })
            .collect(),
    )
}

/// 格子里跟在文字后面的一个小记号：图标、颜色属于哪一类语义、停上去显示的说明。
struct Mark {
    icon: IconName,
    tone: MarkTone,
    tip: String,
}

/// 记号的颜色：红 = 错误与不可逆，橙 = 提醒，其余次要色（规范里的语义色）。
#[derive(Clone, Copy)]
enum MarkTone {
    Danger,
    Warning,
    Muted,
}

/// 页面替表格自己画的格（[`crate::editable_grid::EditableGrid::set_painter`]）："本月计发"的开关，
/// 姓名后面的红色叉号和橙色小三角，改过的个税上的铅笔记号，实发上的记号；别的格交回组件按默认画法画。
///
/// 开关是受控的：画成开还是关跟着数据走，点了只是请页面处理（关掉要选原因，所以先弹小框）。
///
/// 回调按值拿着每一行的补充信息和"整表是否锁定"：行一换（切月份、重取名单、封账）页面就重新交一份回调，
/// 回调不和页面共用任何状态。
pub(super) fn cell_painter(
    page: &WeakEntity<PayrollPage>,
    rows: Vec<RowDecoration>,
    locked: bool,
    columns: &[GridColumn],
) -> PaintCell {
    let page = page.clone();
    let keys: Vec<(String, GridAlign)> = columns
        .iter()
        .map(|column| (column.key.clone(), column.align))
        .collect();
    Arc::new(move |paint: &CellPaint<'_>| {
        let (key, align) = keys.get(paint.col)?;
        let decoration = rows.get(paint.row).cloned();
        if key == INCLUDED_COLUMN {
            return Some(switch_cell(
                paint.row,
                !paint.dimmed,
                locked,
                decoration.as_ref(),
                &page,
            ));
        }
        let mut marks: Vec<Mark> = Vec::new();
        let (problem, warning) = decoration.as_ref().map_or((None, None), |row| {
            (row.problem.clone(), row.warning.clone())
        });
        if key == pay_item::NAME {
            if let Some(problem) = problem {
                marks.push(Mark {
                    icon: IconName::CircleX,
                    tone: MarkTone::Danger,
                    tip: problem,
                });
            }
            if let Some(warning) = warning {
                marks.push(Mark {
                    icon: IconName::TriangleAlert,
                    tone: MarkTone::Warning,
                    tip: warning,
                });
            }
        } else if key == pay_item::INCOME_TAX {
            if let Some(tip) = decoration.as_ref().and_then(|row| row.tax_tip.clone()) {
                marks.push(Mark {
                    icon: IconName::Pencil,
                    tone: MarkTone::Muted,
                    tip,
                });
            }
        } else if let Some(tip) = decoration
            .as_ref()
            .and_then(|row| row.social_overrides.get(key))
        {
            // 被改为手工数的社保格：铅笔记号照改过的个税画（停上去写明改成了多少、系统数是多少）
            marks.push(Mark {
                icon: IconName::Pencil,
                tone: MarkTone::Muted,
                tip: tip.clone(),
            });
        } else if key == pay_item::NET_PAY {
            // 实发为负（三角）、本月有一次性发放或补差（钱袋）；两样都有时只画钱袋，说明里两句都写
            let tip = decoration.as_ref().and_then(|row| row.net_tip.clone())?;
            let adjustment = decoration.is_some_and(|row| row.adjustment);
            marks.push(if adjustment {
                Mark {
                    icon: IconName::HandCoins,
                    tone: MarkTone::Muted,
                    tip,
                }
            } else {
                Mark {
                    icon: IconName::TriangleAlert,
                    tone: MarkTone::Warning,
                    tip,
                }
            });
        }
        if marks.is_empty() {
            return None;
        }
        Some(marked_cell(paint, *align == GridAlign::Right, &marks))
    })
}

/// "本月计发"那一格：只有一个开关，不放任何文字（原因在悬停提示里）。
fn switch_cell(
    row: usize,
    checked: bool,
    locked: bool,
    decoration: Option<&RowDecoration>,
    page: &WeakEntity<PayrollPage>,
) -> AnyElement {
    let tip = decoration.map_or_else(
        || {
            if checked {
                "本月计发".to_string()
            } else {
                "本月不计发".to_string()
            }
        },
        |row| row.switch_tip.clone(),
    );
    div()
        .h_flex()
        .child(
            Switch::new(ElementId::from(("pay-included", row)))
                .checked(checked)
                .disabled(locked)
                .accessibility_label(tip.clone())
                .tooltip(tip)
                .on_click({
                    let page = page.clone();
                    move |checked, window, cx| {
                        if let Some(page) = page.upgrade() {
                            page.update(cx, |page, cx| {
                                page.toggle_included(row, *checked, window, cx)
                            });
                        }
                    }
                }),
        )
        .into_any_element()
}

/// 带记号的格：文字照组件默认画法的样子（次要色、红字），后面跟一个停上去有说明的小图标。
/// 文字顶对齐，和组件默认画的格在同一高度（格子里的内容不是纵向居中的）。
fn marked_cell(paint: &CellPaint<'_>, right: bool, marks: &[Mark]) -> AnyElement {
    let theme = paint.theme;
    let text = paint.cell.display.clone();
    let empty = text.is_empty();
    let muted = paint.dimmed || paint.cell.look == CellLook::Muted;
    div()
        .size_full()
        .h_flex()
        .items_start()
        .gap_1()
        .when(right, |cell| cell.justify_end())
        .when(empty, |cell| {
            cell.child("—").text_color(theme.muted_foreground)
        })
        .when(!empty, |cell| cell.child(text))
        .when(!empty && muted, |cell| {
            cell.text_color(theme.muted_foreground)
        })
        .when(!empty && paint.cell.look == CellLook::Danger, |cell| {
            cell.text_color(theme.danger)
        })
        .children(marks.iter().enumerate().map(|(ix, mark)| {
            let color = match mark.tone {
                MarkTone::Danger => theme.danger,
                MarkTone::Warning => theme.warning,
                MarkTone::Muted => theme.muted_foreground,
            };
            div()
                .id(ElementId::from((
                    "payroll-mark",
                    paint.row * 128 + paint.col * 4 + ix,
                )))
                // 登记给测试框架（正式构建里是空操作）：界面测试才查得出"按扣缴端的数改过的格有铅笔记号、
                // 恢复之后没了"（`tests/pay_tax_check_ui.rs`）；不登记只能查"没有"，查不出"有"
                .test_support()
                .flex_shrink_0()
                .mt(px(3.))
                // 停上去的说明（引擎的 tooltip 要一个现画的视图，同一期外壳状态栏的写法）
                .tooltip({
                    let tip = mark.tip.clone();
                    move |window, cx| Tooltip::new(tip.clone()).build(window, cx)
                })
                .child(Icon::new(mark.icon).xsmall().text_color(color))
        }))
        .into_any_element()
}

// ---------------------------------------------------------------------------
// 横幅
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BannerKind {
    Info,
    Success,
    Warning,
    Error,
}

impl BannerKind {
    /// 要紧的程度（越大越要紧）。几条横幅收成一行时，那一行跟最要紧的一条同色。
    pub(super) fn severity(self) -> u8 {
        match self {
            Self::Info => 0,
            Self::Success => 1,
            Self::Warning => 2,
            Self::Error => 3,
        }
    }
}

/// 横幅上的按钮去做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BannerAction {
    /// 实发为负的横幅上的"去处理"：打开处理说明的对话框。
    OpenNegative,
    /// 税额核对横幅上的"去核对"：打开核对表。
    OpenTaxCheck,
    /// "去工资规则"。
    GoRules,
    /// 没启用社保自动计算的指引条上的"去启用"：切到"社保 → 缴费参数"页（二期第 2 步 S9）。
    GoSocialParams,
    /// 提醒收成一行时的"展开 / 收起"。
    ToggleNotices,
}

/// 工具行下面的一条横幅。文字在页面里拼好（[`PayrollPage::banners`]），界面测试读得到。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Banner {
    pub id: &'static str,
    pub kind: BannerKind,
    pub text: String,
    /// 按钮：编号、文字，和点了去做什么。
    pub action: Option<((&'static str, &'static str), BannerAction)>,
    /// 提示条右端带不带"收起"的关闭按钮（欠款提醒、没启用的指引这类可以收起的横幅；
    /// 收起之后本会话不再画，`PayrollPage::dismiss_banner`）。
    pub dismissible: bool,
}

// ---------------------------------------------------------------------------
// 导出对话框的内容
// ---------------------------------------------------------------------------

/// 导出对话框里的一行：普通说明，或者要留意的橙色提醒。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ExportLine {
    Plain(String),
    Warning(String),
}

/// 导出对话框里列出的这次导出什么（界面分册 5.11）。人数只是数数，别的都来自服务层。
pub(super) fn export_lines(view: &PayrollView) -> Vec<ExportLine> {
    let included: Vec<&PayLineView> = view.lines.iter().filter(|line| line.included).collect();
    let monthly = included
        .iter()
        .filter(|line| line.pay_method == PayMethod::Monthly)
        .count();
    let mut lines = vec![ExportLine::Plain(format!(
        "{}工资表，计发 {} 人，其中内退（待岗）{monthly} 人。",
        month_title(view.period.month),
        included.len()
    ))];
    if view.needs_recalc {
        lines.push(ExportLine::Warning(
            "结果不是最新的：导出的是上一次计算的数，要先点「计算」。".to_string(),
        ));
    }
    if !view.problems.is_empty() {
        lines.push(ExportLine::Warning(format!(
            "有 {} 人算不出来，他们的金额是空的。",
            view.problems.len()
        )));
    }
    let adjustments = view
        .adjustment_net
        .values()
        .filter(|net| **net != 0)
        .count();
    if adjustments > 0 {
        lines.push(ExportLine::Warning(format!(
            "本月有 {adjustments} 笔一次性发放或补差，已计入实发。"
        )));
    }
    lines.push(ExportLine::Plain("身份证号默认按掩码导出。".to_string()));
    lines
}

// ---------------------------------------------------------------------------
// 绘制
// ---------------------------------------------------------------------------

impl Render for PayrollPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(self.render_header(cx))
            .child(self.render_card(cx))
    }
}

impl PayrollPage {
    /// 页头的大标题："2027 年 1 月工资表"；一个月都没建时只有"工资表"三个字（界面分册 2.1.7）。
    pub fn title(&self) -> String {
        self.view.as_ref().map_or_else(
            || "工资表".to_string(),
            |view| month_title(view.period.month) + "工资表",
        )
    }

    /// 页头：大标题（哪个月的工资表）加状态标签，下面一行小字。
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let status = self.view.as_ref().map(|view| view.period.status);
        let title = self.title();
        div()
            .flex_shrink_0()
            .v_flex()
            .gap_1()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("payroll-title")
                            .test_support()
                            .text_size(metrics::TITLE_SIZE)
                            .line_height(px(28.))
                            .font_semibold()
                            .child(title),
                    )
                    .when_some(status, |row, status| {
                        row.child(
                            div()
                                .id("payroll-status")
                                .test_support()
                                .child(status_tag(status, cx)),
                        )
                    }),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .flex_wrap()
                    .gap_x_3()
                    .child(
                        div()
                            .id("payroll-subtitle")
                            .test_support()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(self.subtitle()),
                    )
                    // 三项合计原在卡片的标题行里；标题行的按钮并成一行之后那里放不下，挪到这里（放不下时整句折到下一行）
                    .when_some(self.totals_summary(), |row, summary| {
                        row.child(
                            div()
                                .id("payroll-summary")
                                .test_support()
                                .text_sm()
                                .text_color(theme.foreground)
                                .child(summary),
                        )
                    }),
            )
            .into_any_element()
    }

    /// 三项合计的一句话（应发、代扣、实发，数来自 `PayrollView.totals`）；没有月份、还没算过时是 `None`
    /// （说明行里已经写了"还没有计算过"）。
    fn totals_summary(&self) -> Option<String> {
        let view = self.view.as_ref()?;
        view.period.calculated_at.as_ref()?;
        Some(format!(
            "应发合计 {} · 代扣合计 {} · 实发合计 {}",
            amount_text(view.totals.get(pay_item::GROSS_PAY).copied()),
            amount_text(view.totals.get(pay_item::DEDUCTION_TOTAL).copied()),
            amount_text(view.totals.get(pay_item::NET_PAY).copied())
        ))
    }

    /// 卡片：取数失败的说明条；有月份时是标题行、工具行、横幅、表格和底部说明，没有时是空状态。
    fn render_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut card = widgets::card(cx).flex_1().min_h_0();
        if let Some(error) = self.load_error() {
            card = card.child(widgets::error_banner(error, cx));
        }
        let Some(view) = self.view.as_ref() else {
            return card.child(self.render_empty(cx)).into_any_element();
        };
        card = card.child(self.render_title_row(view, cx));
        card = card.child(self.render_toolbar(view, cx));
        // 提醒两条以上时先收成一行，点了"展开"才逐条画（1366 × 768 下表格多露三四行）；只有一条就直接画它
        let banners = self.banners();
        let folded = banners.len() >= 2;
        if folded {
            card = card.child(self.render_banner(&self.notice_summary(&banners), cx));
        }
        if self.notices_expanded || !folded {
            for banner in &banners {
                card = card.child(self.render_banner(banner, cx));
            }
        }
        // 表格自己就是一期的 table_fit::host：直接放在卡片里，外面不再套容器，表格才有高度
        card.child(self.grid.clone())
            .child(self.render_footer(cx))
            .into_any_element()
    }

    /// 页头下面那行说明：计划发放日期、税款所属期、人数、上次计算的时间；已封账和已作废的月份写明各自的那句话
    /// （界面分册 2.1.1）。已封账的月份更正过实际发放日期、而且和计划的不一样时，再接一句"实际 ×× 发放"。
    /// 界面测试读它核对页头。
    pub fn subtitle(&self) -> String {
        let Some(view) = &self.view else {
            return "每月工资在这里计算、核对、封账和导出。".to_string();
        };
        let period = &view.period;
        let pay_date = format!("计划 {} 发放", period.planned_pay_date);
        match period.status {
            PeriodStatus::Open => {
                let calculated = period
                    .calculated_at
                    .as_deref()
                    .and_then(|at| at.get(5..16))
                    .map_or_else(|| "还没有计算过".to_string(), |at| format!("上次计算 {at}"));
                format!(
                    "{pay_date} · 税款所属期 {} · 共 {} 人 · {calculated}",
                    period.tax_period.display(),
                    period.member_count
                )
            }
            PeriodStatus::Closed => {
                // 这句话是总纲 WP21 定的
                let mut text = format!(
                    "已于 {} 由 {} 封账，更正请在之后的月份做补发或补扣 · {pay_date}",
                    date_part(&period.closed_at),
                    period.closed_by
                );
                if let Some(actual) = period.actual_pay_date
                    && actual != period.planned_pay_date
                {
                    text.push_str(&format!(" · 实际 {actual} 发放"));
                }
                text
            }
            PeriodStatus::Voided => {
                if period.void_reason.is_empty()
                    && period.voided_at.is_empty()
                    && period.voided_by.is_empty()
                {
                    "这个月份已作废（误建），只作标记、不删除。".to_string()
                } else {
                    format!(
                        "这个月份已作废，只作标记、不删除 · 原因：{} · {}于 {} 作废。",
                        period.void_reason,
                        period.voided_by,
                        period.voided_at.get(5..10).unwrap_or(&period.voided_at)
                    )
                }
            }
        }
    }

    /// 标题行：左边"工资表"，右边是这个月份能做的操作，按每月的先后排成一行（三项合并在页头的说明行里）。
    ///
    /// 2026-12-25 之前编辑中的月份分两行放；两条常态横幅加上两行按钮，1366 × 768 下表格只露出三行数据，
    /// 所以并成一行，三项合计挪到页头的说明行。按钮连同"工资表"三个字在 1366 × 768 下约占 710px，卡片宽约 1080px；
    /// 最小窗口（1024 × 640，卡片约 740px）也放得下。接力的包在这里加按钮时按每月的先后插。封账…（WP24）
    /// 平时中性、停上去变红：打开不可逆操作的按钮不用实心红，实心红留给对话框里的确认键（`AGENTS.md` 第 11 节）。
    fn render_title_row(&self, view: &PayrollView, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let export = || {
            div().h_flex().child(
                standard_button("payroll-export")
                    .secondary()
                    .label("导出 Excel…")
                    .disabled(self.exporting)
                    .on_click(cx.listener(|this, _, window, cx| this.open_export(window, cx))),
            )
        };
        // 社保明细…（二期第 2 步 S9）：按参保、基数和参数出的缴费明细长表，编辑中、已封账的月份都能导
        let social_export = || {
            div().h_flex().child(
                standard_button("payroll-social-export")
                    .secondary()
                    .label("社保明细…")
                    .disabled(self.exporting)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_social_export(window, cx)),
                    ),
            )
        };
        // 工资条…（WP38）：发给每个人自己的工资条，不放证件号，没有要选的地方，点了直接弹"另存为"
        let payslip = || {
            div().h_flex().child(
                standard_button("payroll-payslip")
                    .secondary()
                    .label("工资条…")
                    .disabled(self.exporting)
                    .on_click(cx.listener(|this, _, window, cx| this.open_payslips(window, cx))),
            )
        };
        let actions: AnyElement = match view.period.status {
            PeriodStatus::Open => {
                // 结果不是最新的时"计算"是主按钮，平时次要；后台计算中禁用
                let calculate = if view.needs_recalc {
                    standard_button("payroll-calculate").primary()
                } else {
                    standard_button("payroll-calculate").secondary()
                };
                let first = div().h_flex().items_center().gap_2().child(
                    calculate
                        .label("计算")
                        .disabled(self.calculating)
                        .on_click(cx.listener(|this, _, window, cx| this.calculate(window, cx))),
                );
                let first = if self.calculating {
                    first.child(
                        div()
                            .id("payroll-calculating")
                            .test_support()
                            .h_flex()
                            .items_center()
                            .gap_1()
                            .text_sm()
                            .text_color(muted)
                            .child(gpui_kit::component::spinner::Spinner::new().small())
                            .child("计算中…"),
                    )
                } else {
                    first
                };
                // 封账正在后台做的那一会儿按钮禁用，免得再开一个确认框
                let first = first.child(
                    div().h_flex().child(
                        tax_check_button(
                            "税额核对…",
                            self.tax.as_ref().map_or(0, |tax| tax.unresolved),
                            cx,
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_tax_check(window, cx)),
                        ),
                    ),
                );
                let first = first.child(
                    div().h_flex().child(
                        metrics::quiet_danger_button("payroll-close", cx)
                            .label("封账…")
                            .disabled(self.closing)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_close(window, cx)),
                            ),
                    ),
                );
                let mut row = first;
                // 看的是最后一个月时才有多建一个月的入口
                if self.is_last_month() {
                    row = row.child(
                        standard_button("payroll-new-month")
                            .secondary()
                            .label("新建下个月…")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_new_period(window, cx)),
                            ),
                    );
                }
                row.child(export())
                    .child(payslip())
                    .child(social_export())
                    // 平时中性、停上去变红；放在按钮组的最右边，和前面的隔开
                    .child(div().w(px(8.)).flex_shrink_0())
                    .child(
                        metrics::quiet_danger_button("payroll-void", cx)
                            .label("作废这个月份…")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_void(window, cx)),
                            ),
                    )
                    .into_any_element()
            }
            // 已封账的月份：更正实际发放日期、复算核对、只读的税额核对（WP25）、导出、工资条（WP38）。
            // 都是不可改的月份上的查看类操作，一行放得下
            PeriodStatus::Closed => {
                let correct = div().h_flex().child(
                    standard_button("payroll-correct-date")
                        .secondary()
                        .label("更正实际发放日期…")
                        .on_click(cx.listener(|this, _, window, cx| this.open_paydate(window, cx))),
                );
                // 复算在后台跑：按钮禁用并画 Spinner（同一期"计算"的样子）
                let replay = standard_button("payroll-replay")
                    .secondary()
                    .label("复算核对…")
                    .disabled(self.replaying)
                    .on_click(cx.listener(|this, _, window, cx| this.replay_period(window, cx)));
                let replay = if self.replaying {
                    div().h_flex().items_center().gap_2().child(replay).child(
                        div()
                            .id("payroll-replaying")
                            .test_support()
                            .h_flex()
                            .items_center()
                            .gap_1()
                            .text_sm()
                            .text_color(muted)
                            .child(gpui_kit::component::spinner::Spinner::new().small())
                            .child("复算中…"),
                    )
                } else {
                    div().h_flex().child(replay)
                };
                // 只读查看：已封账的月份不能再录入、改 R，核对表只是事后查
                let tax_check = tax_check_button("查看税额核对", 0, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.open_tax_check(window, cx)));
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(correct)
                    .child(replay)
                    .child(div().h_flex().child(tax_check))
                    .child(export())
                    .child(payslip())
                    .child(social_export())
                    .into_any_element()
            }
            // 已作废的月份一个按钮都不放（界面分册 2.1.7）
            PeriodStatus::Voided => div().into_any_element(),
        };
        widgets::card_header_actions("工资表", None, actions, cx).into_any_element()
    }

    /// 工具行：月份栏和上一个月 / 下一个月，部门、"只看有提醒的行"、选择列；编辑中的月份右边还有"名单…"、
    /// "一次性发放…"（WP26，界面分册 5.3）、"粘贴"、"从文件导入…"。已作废的月份只剩月份和两个箭头（能离开这一页就行）。
    ///
    /// 接力的包在右边加按钮（WP38 工资条…）。表格上方不再加新的一整行（1366 × 768 下表格只露出三行数据），
    /// 编辑说明、核对提示这类放进底部说明行或对话框里。
    fn render_toolbar(&self, view: &PayrollView, cx: &mut Context<Self>) -> AnyElement {
        let voided = view.period.status == PeriodStatus::Voided;
        let left = div()
            .h_flex()
            .items_end()
            .gap_3()
            .flex_wrap()
            .child(self.render_month_bar(cx))
            .when(!voided, |row| {
                let only_flagged = cx.listener(|this, checked: &bool, window, cx| {
                    this.set_only_flagged(*checked, window, cx)
                });
                let open_columns = cx.listener(|this, _, window, cx| this.open_columns(window, cx));
                row.child(widgets::field(
                    "部门",
                    div()
                        .w(DEPARTMENT_WIDTH)
                        .child(self.department_pick.control("payroll-department")),
                    cx,
                ))
                .child(
                    Checkbox::new("payroll-only-flagged")
                        .label("只看有提醒的行")
                        .checked(self.only_flagged)
                        .on_click(only_flagged),
                )
                .child(
                    standard_button("payroll-columns")
                        .label("选择列…")
                        .on_click(open_columns),
                )
            });
        let editing = view.period.status == PeriodStatus::Open;
        // 选中的格是社保计算格时，右边多出"改为手工数…"（改过的格再有"恢复系统数…"）：
        // 选中变了页面跟着重画（`GridEvent::Move` 让页面 notify）
        let social = if editing {
            self.selected_social_cell(cx)
        } else {
            None
        };
        let open_members = cx.listener(|this, _, window, cx| this.open_members(window, cx));
        let open_adjustments = cx.listener(|this, _, window, cx| this.open_adjust_list(window, cx));
        let paste = cx.listener(|this, _, _, cx| this.paste(cx));
        let open_import = cx.listener(|this, _, window, cx| this.pick_import_file(window, cx));
        div()
            .id("payroll-toolbar")
            .test_support()
            .px_4()
            .pb_3()
            .flex_shrink_0()
            .h_flex()
            .items_end()
            .justify_between()
            .gap_3()
            .flex_wrap()
            .child(left)
            // 编辑中的月份右边是名单和录入类的操作："名单…"后面接一次性发放与补差（WP26，界面分册 5.3）
            .when(editing, |row| {
                // 选中了社保计算格（K / M / O / 大病 / P 的公式项）：计算格双击改不了，个别要改的数
                // 走这里的覆盖（二期第 2 步 S9）；改过的格再出现"恢复系统数…"
                let social_buttons =
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .when_some(social, |group, cell| {
                            group
                                .child(
                                    div().h_flex().child(
                                        standard_button("payroll-social-override")
                                            .label("改为手工数…")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_social_override(window, cx)
                                            })),
                                    ),
                                )
                                .when(cell.overridden, |group| {
                                    group.child(
                                        div().h_flex().child(
                                            standard_button("payroll-social-restore")
                                                .label("恢复系统数…")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.open_social_restore(window, cx)
                                                })),
                                        ),
                                    )
                                })
                        });
                row.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(social_buttons)
                        .child(
                            div().h_flex().child(
                                standard_button("payroll-members")
                                    .label("名单…")
                                    .on_click(open_members),
                            ),
                        )
                        .child(
                            div().h_flex().child(
                                standard_button("payroll-adjust")
                                    .label("一次性发放…")
                                    .on_click(open_adjustments),
                            ),
                        )
                        .child(
                            div().h_flex().child(
                                standard_button("payroll-paste")
                                    .label("粘贴")
                                    .on_click(paste),
                            ),
                        )
                        .child(
                            div().h_flex().child(
                                standard_button("payroll-import")
                                    .label("从文件导入…")
                                    .disabled(self.importing)
                                    .on_click(open_import),
                            ),
                        ),
                )
            })
            .into_any_element()
    }

    /// 月份栏和两个箭头：在"上个月 / 下个月"之间跳的是已经建了的月份，不按日历。
    fn render_month_bar(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let previous = self.month_step_button(
            "payroll-prev-month",
            IconName::ChevronLeft,
            "上个月",
            false,
            cx,
        );
        let next = self.month_step_button(
            "payroll-next-month",
            IconName::ChevronRight,
            "下个月",
            true,
            cx,
        );
        div()
            .h_flex()
            .items_end()
            .gap_1()
            .child(widgets::field(
                "月份",
                div()
                    .w(MONTH_WIDTH)
                    .child(month_control("payroll-month", &self.month, false, cx)),
                cx,
            ))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .child(previous)
                    .child(next),
            )
    }

    fn month_step_button(
        &self,
        id: &'static str,
        icon: IconName,
        tip: &'static str,
        forward: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let step = cx.listener(move |this, _, window, cx| this.step_month(forward, window, cx));
        div()
            .h_flex()
            .child(
                metrics::inline_button(id)
                    .icon(Icon::new(icon).xsmall())
                    .accessibility_label(tip)
                    .tooltip(tip)
                    .h(CONTROL_HEIGHT)
                    .w(CONTROL_HEIGHT)
                    .p_0()
                    .disabled(!self.can_step(forward))
                    .on_click(step),
            )
            .into_any_element()
    }

    /// 一条横幅：提示条外面包一层登记过的容器；带按钮时按钮叠放在提示条右端（同一期外壳的到期提醒横幅）。
    /// 可收起的横幅（`dismissible`）右端再有一个关闭小按钮，点了告诉页面收起这一条。
    fn render_banner(&self, banner: &Banner, cx: &mut Context<Self>) -> AnyElement {
        let text = banner.text.clone();
        let inner_id = format!("{}-alert", banner.id);
        let mut alert = match banner.kind {
            BannerKind::Info => Alert::info(inner_id, text),
            BannerKind::Warning => Alert::warning(inner_id, text),
            BannerKind::Error => Alert::error(inner_id, text),
            BannerKind::Success => Alert::success(inner_id, text),
        };
        alert = alert.banner().rounded(cx.theme().radius);
        if banner.dismissible {
            let page = cx.weak_entity();
            let id = banner.id;
            // 手里只有 &App（回调的参数）：要动页面就先拿页面的弱引用，回调里 update（AGENTS.md 第 10 节）
            alert = alert.on_close(move |_, _, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.dismiss_banner(id, cx));
                }
            });
        }
        // 横幅要给右边留出的宽度：动作按钮，可收起的再加一个关闭小按钮
        let reserve = if banner.action.is_some() {
            BANNER_RESERVED + if banner.dismissible { px(44.) } else { px(0.) }
        } else {
            px(0.)
        };
        if reserve > px(0.) {
            alert = alert.pr(reserve);
        }
        let mut row = div().relative().w_full().child(alert);
        if let Some(((id, label), action)) = banner.action {
            // 各分支各写一个 listener 的话类型对不上（闭包各是一个类型），所以并在一个闭包里分支
            let on_click = cx.listener(move |this, _, window, cx| match action {
                BannerAction::OpenNegative => this.open_negative(window, cx),
                BannerAction::OpenTaxCheck => this.open_tax_check(window, cx),
                BannerAction::GoRules => this.go_rules(window, cx),
                BannerAction::GoSocialParams => this.go_social_params(window, cx),
                BannerAction::ToggleNotices => this.toggle_notices(cx),
            });
            row = row.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(BANNER_INSET)
                    .h_flex()
                    .items_center()
                    .child(
                        Button::new(id)
                            .label(label)
                            .h(metrics::INLINE_CONTROL_HEIGHT)
                            .px_3()
                            .on_click(on_click),
                    ),
            );
        }
        div()
            .id(banner.id)
            .test_support()
            .flex_shrink_0()
            .px_4()
            .pb_2()
            .child(row)
            .into_any_element()
    }

    /// 底部说明行（界面分册 2.1.2）：左边是操作提示（键名画成键帽）；正在编辑的格有问题时换成出错说明
    /// （`payroll-cell-problem`）。右边是显示了几人、其中不计发几人，和撤销 / 重做（编辑中的月份才有）。
    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let off = self.lines.iter().filter(|line| !line.included).count();
        let editing = self
            .view
            .as_ref()
            .is_some_and(|view| view.period.status == PeriodStatus::Open);
        let undo = self.history_button(
            "payroll-undo",
            "撤销",
            IconName::Undo2,
            self.undo_depth() > 0,
            PayrollPage::undo,
            cx,
        );
        let redo = self.history_button(
            "payroll-redo",
            "重做",
            IconName::Redo2,
            self.redo_depth() > 0,
            PayrollPage::redo,
            cx,
        );
        div()
            .id("payroll-footer")
            .test_support()
            .px_4()
            .py_2()
            .flex_shrink_0()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_3()
            .border_t_1()
            .border_color(theme.border)
            .child(self.render_footer_note(&theme, cx))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap_1()
                    .child(
                        div()
                            .id("payroll-counts")
                            .test_support()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("显示 {} 人 · 不计发 {off} 人", self.lines.len())),
                    )
                    .when(editing, |right| right.child(undo).child(redo)),
            )
            .into_any_element()
    }

    /// 底部说明行左边的那一块：正在编辑的格有问题时是出错说明（红字，占剩下的宽度、能折行）；平时是操作提示
    /// （编辑中的月份键名画成键帽，`AGENTS.md` 说的"编辑说明放进底部说明行"）；已封账、已作废的月份只读，
    /// 写明只读。
    ///
    /// 编辑中的月份只写界面分册 2.1.2 的那四句，不再多加：按真实字宽估，右边"显示 N 人 · 不计发 M 人"加撤销、
    /// 重做两个按钮约占 250px，四句连同键帽约 580px，1366 宽的卡片里放得下；再长就折成两行，表格跟着矮掉
    /// 半行（1366 × 768 下表格只露出三行数据）。这里是无头测试看不出来的（中文字形窄），以真实窗口截图为准。
    fn render_footer_note(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if let Some(problem) = &self.shown_problem {
            return div()
                .flex_1()
                .min_w_0()
                .child(widgets::problem_line("payroll-cell-problem", problem, cx))
                .into_any_element();
        }
        let status = self.view.as_ref().map(|view| view.period.status);
        let note = div()
            .id("payroll-hint")
            .test_support()
            .flex_1()
            .min_w_0()
            .h_flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .text_xs()
            .text_color(theme.muted_foreground);
        let dot = || {
            div()
                .text_color(theme.muted_foreground.opacity(0.6))
                .child("·")
        };
        let key = |name: &'static str| div().child(Kbd::label(name).appearance(true));
        match status {
            Some(PeriodStatus::Closed) => note.child(CLOSED_HINT).into_any_element(),
            Some(PeriodStatus::Voided) => note.child(VOIDED_HINT).into_any_element(),
            _ => note
                .child("双击白底的格修改")
                .child(dot())
                .child(key("Tab"))
                .child("/")
                .child(key("Enter"))
                .child("跳到下一格")
                .child(dot())
                .child(key("Ctrl V"))
                .child("从 Excel 粘贴（先预览）")
                .child(dot())
                .child(key("Ctrl Z"))
                .child("撤销")
                .into_any_element(),
        }
    }

    /// 底部说明行右边的小按钮（撤销 / 重做）：比标准按钮矮一截，这一行才不会被撑高；栈空的时候禁用。
    fn history_button(
        &self,
        id: &'static str,
        label: &'static str,
        icon: IconName,
        enabled: bool,
        action: fn(&mut Self, &mut Window, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let click = cx.listener(move |this, _, window, cx| action(this, window, cx));
        div()
            .h_flex()
            .child(
                metrics::inline_button(id)
                    .label(label)
                    .icon(Icon::new(icon).xsmall())
                    .disabled(!enabled)
                    .on_click(click),
            )
            .into_any_element()
    }

    /// 还没有建月份时的卡片内容：月份栏（能离开这一页）、横幅、空状态和"新建"按钮。
    fn render_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let exists = self
            .displayed
            .is_some_and(|month| self.period_exists(month));
        // 切到一个还没建的月份：按钮文字照服务层预填的月份写；早于最后一个已有月份的不能补建
        let (description, action): (String, Option<AnyElement>) = if exists {
            ("这个月份的工资表取不到数据，请稍后再试。".to_string(), None)
        } else if !self.can_create_displayed() {
            let last = self.periods.first().map(|period| period.month);
            (
                last.map_or_else(
                    || "这个月份还不能建。".to_string(),
                    |month| format!("不能补建过去的月份（最后一个是 {}）。", month.display()),
                ),
                None,
            )
        } else if self.create_offer().is_none() {
            // 预填值取不到（发薪日的两个参数只设了一个）：对话框不开，原因和"去工资规则"在横幅上
            (
                "新建月份要用的发薪日还没有设置完整：照上面那条提示去工资规则里补上，补完回来新建。"
                    .to_string(),
                None,
            )
        } else {
            let text = self.create_offer().unwrap_or_default();
            let button = div().h_flex().child(
                standard_button("payroll-create")
                    .primary()
                    .label(text)
                    .on_click(cx.listener(|this, _, window, cx| this.open_new_period(window, cx))),
            );
            (
                "点下面的按钮新建：系统会按员工档案取名单，之后填手工项、计算。".to_string(),
                Some(button.into_any_element()),
            )
        };
        let body =
            widgets::empty_state(IconName::Wallet, "本月还没有工资表。", &description, action);
        div()
            .flex_1()
            .min_h_0()
            .v_flex()
            .child(
                div()
                    .px_4()
                    .pt_4()
                    .flex_shrink_0()
                    .child(self.render_month_bar(cx)),
            )
            .children(
                self.banners()
                    .iter()
                    .map(|banner| self.render_banner(banner, cx)),
            )
            .child(
                div()
                    .id("payroll-empty")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(body),
            )
            .into_any_element()
    }
}

/// 状态标签：编辑中、已封账是中性柔和标签（已封账带一把锁），已作废是危险标签。
fn status_tag(status: PeriodStatus, cx: &App) -> Tag {
    match status {
        PeriodStatus::Closed => Tag::secondary()
            .child(Icon::new(IconName::Lock).xsmall())
            .child(status.label()),
        PeriodStatus::Voided => grid::status_tag(TagKind::Danger, status.label(), cx),
        PeriodStatus::Open => grid::status_tag(TagKind::Neutral, status.label(), cx),
    }
}

/// 标题行的"税额核对…"：次要按钮；有没处理的差异时文字换成警示色（橙 = 提醒，界面分册 2.1.1）。组件库的次要按钮
/// 换不了文字颜色，所以这时用自定义配色照它的样子拼：边框同次要按钮（`border`），文字换成警示色，停上去淡淡一层。
/// `unresolved` 是税额核对里没处理的差异处数（编辑中的月份才有；已封账月份的"查看税额核对"是 0）。
fn tax_check_button(label: &'static str, unresolved: usize, cx: &App) -> Button {
    let button = standard_button("payroll-tax-check").label(label);
    if unresolved > 0 {
        let theme = cx.theme();
        button.custom(
            ButtonCustomVariant::new(cx)
                .color(theme.border)
                .foreground(theme.warning)
                .hover(theme.warning.opacity(0.12))
                .active(theme.warning.opacity(0.2)),
        )
    } else {
        button.secondary()
    }
}

#[cfg(test)]
mod tests {
    //! 不依赖窗口：存库的金额拼成编辑框里的原文。

    use super::plain_cents;

    #[test]
    fn cents_are_written_plain_without_thousands_separators() {
        assert_eq!(plain_cents(0), "0.00");
        assert_eq!(plain_cents(5), "0.05");
        assert_eq!(plain_cents(150_050), "1500.50");
        assert_eq!(plain_cents(123_456_789), "1234567.89");
    }

    #[test]
    fn negative_cents_keep_one_minus_sign() {
        // 按绝对值拼再套符号：`-105` 曾被拼成 "--1.95"（小验证第九节）
        assert_eq!(plain_cents(-1), "-0.01");
        assert_eq!(plain_cents(-105), "-1.05");
        assert_eq!(plain_cents(-123_456), "-1234.56");
    }

    #[test]
    fn the_plain_text_parses_back_to_the_same_cents() {
        for cents in [0, 5, 150_050, -105, -123_456] {
            let parsed = hr_domain::money::parse_cents(&plain_cents(cents))
                .expect("拼出来的原文是合法的金额");
            assert_eq!(parsed, Some(cents));
        }
    }
}
