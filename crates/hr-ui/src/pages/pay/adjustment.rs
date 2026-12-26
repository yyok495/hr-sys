//! 工资表页面的一次性发放与补差（WP26）：这个月登记过的清单、登记 / 修改的对话框（界面分册 5.3）。
//!
//! 这里不计算任何一个数：清单里的金额是服务层存的数（`format_cents` 摆出来），能不能登记由服务层说了算。
//! 界面只定两件事：表单里一律填正数，补扣、税款差额里的"补收少扣的税款"交服务层之前由界面取负
//! （总纲 1.5 第 11 条：负号由提交的一方取，服务层只按符号校验）；必填的几项在点"登记"之前先拦下。
//!
//! 三个对话框，叠放的次序是：清单在下，登记 / 修改的表单或者作废的确认框在上面（界面分册 0.2、6.1）：
//! - **清单** `adjust-list`：自己拼（带表格，内容区定高，表格才有高度）。标题行右边是"新增…"（主按钮），
//!   底部左边"修改…""作废…"（要选中一笔，作废过的不能再改）、右边"关闭"。这几颗按钮画在视图里而不是对话框的
//!   底栏里：它们灰不灰要看"选中了哪一笔"，底栏不跟着视图重画；
//! - **登记 / 修改** `adjust-form`：自己拼。`support::form_dialog` 的确认键放不下"正在后台登记时禁用并画转圈"
//!   （同样的道理），所以按钮画在视图的最下面一行；内容区照它的做法按窗口高度限高、滚动，编号另起
//!   （`adjust-form-body`、`adjust-form-cancel`），不和它的 `dialog-body` / `dialog-cancel` 撞号；
//! - **作废的确认框**：现成的 `support::ReasonForm` 加 `support::form_dialog`，由页面直接打开，这里只拼它列的
//!   影响范围（[`void_impact`]）。
//!
//! "原月份"在服务层是月份的编号：下拉的编码、记录里的 `origin_period_id` 都是它，页面从 `pay_period_ids` 取来
//! "月份 ↔ 编号"（[`origin_months`] 翻译）。清单里翻不出月份的编号画"—"。
//!
//! 对话框内容只管显示和收集输入；调服务层的事都在页面上（[`to_page`] 把按钮的点击交给页面）。
//!
//! 这里自己画的文字都经 [`text_line`] / [`framed_text`] / [`framed_line`] 放进去（做法同 [`super::tax_check`]）：
//! 它们把文字登记给界面测试，`tests/pay_adjustment_ui.rs` 才读得到"某个编号的元素里画的是什么"。

use std::collections::HashMap;

use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::WindowExt;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::combobox::ComboboxEvent;
use gpui_kit::component::form::{Field, Form, field};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::SelectEvent;
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, ElementId, Entity, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, SharedString, Stateful, Styled, TestSupportExt,
    WeakEntity, Window, div, px,
};

use hr_app::pay::adjustments::{
    FIELD_AMOUNT, FIELD_CATEGORY, FIELD_EMPLOYEE, FIELD_ORIGIN_PERIOD, FIELD_PEOPLE, FIELD_REASON,
    FIELD_TAX_METHOD,
};
use hr_app::pay::view::{AdjustmentRow, AdjustmentTemplate, PayLineView, PayPeriodView};
use hr_domain::DomainError;
use hr_domain::model::EmployeeId;
use hr_domain::money::{format_cents, parse_cents};
use hr_domain::pay_model::{
    AdjustmentKind, NoTaxCategory, PayAdjustment, PayAdjustmentId, PayMonth, PayPeriodId,
    PeriodStatus, TaxMethod,
};

use crate::grid::{self, TagKind};
use crate::metrics::{self, CONTROL_HEIGHT, HEADER_ROW_HEIGHT, ROW_HEIGHT, standard_button};
use crate::support::{
    Choice, PickMany, PickManyFooter, content_changed, pick_many_field, problem_id, text_input,
};
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};
use crate::widgets;

use super::payroll::PayrollPage;

/// 对话框的标题栏、底部按钮和上下边距合起来大约占这么多像素；自己拼的对话框，内容区的高度从窗口高度里扣
/// （和 `support::form_dialog`、`payroll/dialogs.rs` 里的是同一个约数，各处是各自模块私有的常量）。
const DIALOG_CHROME_HEIGHT: f32 = 180.;
/// 清单对话框的宽和内容区的高度（界面分册 5.3：宽 920、内容区高 420；窗口更矮时按窗口算）。
const LIST_WIDTH: Pixels = px(920.);
const LIST_BODY_HEIGHT: Pixels = px(420.);
/// 登记 / 修改对话框的宽（界面分册 5.3）。
const FORM_WIDTH: Pixels = px(720.);
/// 表单对话框最下面按钮那一行连边距的高度：按钮 36、下边距 16、和内容区的间隔 8。内容区的高度上限要把
/// 它也扣掉，表单再长，按钮都在窗口里。
const FORM_BUTTONS_HEIGHT: f32 = 60.;

// ---------- 元素编号 ----------

/// 种类一栏的下拉。
const KIND_FIELD: &str = "adjust-kind";
/// 人员一栏（多选框外面那层容器；触发框自己的编号是组件库定的）。它下面的出错说明用 `adjust-people-problem`
/// （整批被拒时逐条列原因的那一块也用它），由 `problem_id` 拼出来。
const PEOPLE_FIELD: &str = "adjust-people";
/// 整批被拒时最上面那句说明。
const PEOPLE_REJECTED_NOTE_LINE: &str = "adjust-people-rejected-note";
/// 金额一栏的输入框。
const AMOUNT_FIELD: &str = "adjust-amount";
/// 金额一栏下面的说明（随种类和名目变）。
const AMOUNT_HINT_LINE: &str = "adjust-amount-hint";
/// 计税方式一栏的下拉。
const TAX_METHOD_FIELD: &str = "adjust-tax-method";
/// 种类是税款差额时，计税方式那一行只读的说明。
const TAX_METHOD_FIXED_LINE: &str = "adjust-tax-method-fixed";
/// 名目一栏的下拉。
const CATEGORY_FIELD: &str = "adjust-category";
/// 原月份一栏的下拉。
const ORIGIN_FIELD: &str = "adjust-origin";
/// "计入应发工资"的勾选框。
const IN_GROSS_FIELD: &str = "adjust-in-gross";
/// "计入工会经费基数"的勾选框。
const IN_UNION_FIELD: &str = "adjust-in-union";
/// 原因一栏的多行输入框外面那层容器（组件库的 `Textarea` 没有改编号的方法）。
const REASON_FIELD: &str = "adjust-reason";
/// 表单最下面那行说明。
const NOTE_LINE: &str = "adjust-note";
/// 表单里不属于哪个字段的问题那一行（服务层的其他拒绝）。
const FORM_PROBLEM_LINE: &str = "adjust-problem";

/// 人员多选框下拉底部脚上的两个文字按钮（界面分册 5.3）：先在搜索框里输部门名之类的字筛一遍，再一点全选；全部取消选中。
const PEOPLE_FOOTER: PickManyFooter = PickManyFooter {
    select_all_id: "adjust-people-select-all",
    select_all_text: "全选筛选出来的人",
    clear_id: "adjust-people-clear",
    clear_text: "清空",
};

// ---------- 文字 ----------

const PEOPLE_REQUIRED: &str = "请选择人员，至少一人";
const AMOUNT_EMPTY: &str = "请填写金额";
const AMOUNT_NOT_NUMBER: &str = "金额要填数字，例如 1500.00";
const AMOUNT_NOT_POSITIVE: &str = "金额要大于 0";
const TAX_METHOD_REQUIRED: &str = "请选择计税方式";
const CATEGORY_REQUIRED: &str = "选了「不计税」，请选一个名目";
const ORIGIN_REQUIRED: &str = "补发、补扣要关联原来的月份";
const TAX_DIFFERENCE_ORIGIN_REQUIRED: &str =
    "税款差额要关联一个已封账的月份；这个月自己的差异在税额核对里处理";
const REASON_REQUIRED: &str = "请填写原因，原因会记进操作日志";
/// 整批登记被拒时最上面的一句（界面分册 5.3）。
const REJECTED_NOTE: &str = "这些人没有登记，其余的人也都还没有登记（一次登记要么全部写入、要么一条不写）；改好再点一次「登记」。";
const EMPTY_LIST: &str = "这个月还没有登记一次性发放或补差。";
const IN_GROSS_NOTE: &str =
    "一次性发放和补发补扣默认不计入应发工资，只进个税的累计收入；要计入才勾";

/// 界面自己查出来的表单问题：字段编号和原因（写回表单、画在字段下面）。
type FieldProblems = Vec<(&'static str, String)>;

/// 把对话框里按钮的点击交给页面去做（服务层只有页面拿着；写法同 `payroll/dialogs.rs` 的 `to_page`）。
fn to_page(
    page: &WeakEntity<PayrollPage>,
    action: fn(&mut PayrollPage, &mut Window, &mut Context<PayrollPage>),
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let page = page.clone();
    move |_, window, cx| {
        if let Some(page) = page.upgrade() {
            page.update(cx, |page, cx| action(page, window, cx));
        }
    }
}

/// 一行文字。测试构建里把这段文字登记给测试框架（组件库的文字组件都这么做，普通文字默认不登记），界面测试才读得到
/// "画出来了什么"；正式构建里就是一个装着文字的容器，不多占一层。
fn text_line(text: impl Into<SharedString>) -> impl IntoElement {
    let text: SharedString = text.into();
    div().child(text.clone()).test_text(text)
}

/// 带编号的一行文字：外面这层容器登记给测试框架（按编号找得到、量得出位置），文字登记在它名下。
fn framed_text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> AnyElement {
    let text: SharedString = text.into();
    div()
        .id(id)
        .test_support()
        .flex_shrink_0()
        .child(text.clone())
        .test_text(text)
        .into_any_element()
}

/// 一条现成的说明行（`widgets` 的红字、提醒）外面套一层带编号的容器：测试按外面的编号找它，文字登记在外面的编号下。
fn framed_line(id: impl Into<ElementId>, line: impl IntoElement, text: &str) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .flex_shrink_0()
        .child(line.into_any_element().test_text(text.to_string()))
        .into_any_element()
}

/// 当场画好的一行红字说明。`problem_line` 放进 `when_some` 的闭包里会被判成借用了闭包的参数
/// （`AGENTS.md` 第 10 节），所以先画好、交出去的是画好的元素。
fn red_line(id: &'static str, text: &str, cx: &App) -> AnyElement {
    framed_line(
        id,
        widgets::problem_line(ElementId::from(format!("{id}-line")), text, cx),
        text,
    )
}

// ===========================================================================
// 纯函数：判不计税、取符号、列选项、拼句子（都不用开窗口，有单元测试）
// ===========================================================================

/// 月份写成"2026 年 12 月"（说明、通知里的写法；清单里用服务层的 `2026-12`）。
pub fn month_text(month: PayMonth) -> String {
    format!("{} 年 {} 月", month.0.year, month.0.month)
}

/// "关联某个月"的后半句：`，关联 2026-11`；没有原月份时是空串。
pub fn origin_suffix(origin: Option<PayMonth>) -> String {
    origin.map_or_else(String::new, |month| format!("，关联 {}", month.display()))
}

/// 这一笔按不计税处理：选了"不计税"，或者种类是税款差额（它固定不计税）。不计税的不选计税、名目必填、
/// 两个勾选不画（服务层一律存 0）。
pub fn is_untaxed(kind: AdjustmentKind, tax_method: Option<TaxMethod>) -> bool {
    kind == AdjustmentKind::TaxDifference || tax_method == Some(TaxMethod::None)
}

/// 交给服务层的计税方式：税款差额固定是不计税（界面上不用选）；别的种类是选的那个，没选是 `None`。
pub fn tax_method_of(kind: AdjustmentKind, chosen: Option<TaxMethod>) -> Option<TaxMethod> {
    if kind == AdjustmentKind::TaxDifference {
        Some(TaxMethod::None)
    } else {
        chosen
    }
}

/// 交给服务层的金额（带符号，单位"分"）。表单里填的都是正数；钱要从工资里扣回来的两种由界面取负——补扣，
/// 和税款差额里的"补收少扣的税款"（总纲 1.5 第 11 条）。填的不大于 0 时原样交出去，由服务层按符号拒。
pub fn signed_cents(kind: AdjustmentKind, category: Option<NoTaxCategory>, cents: i64) -> i64 {
    let taken_back = match kind {
        AdjustmentKind::BackDeduct => true,
        AdjustmentKind::TaxDifference => category == Some(NoTaxCategory::CollectTax),
        AdjustmentKind::OneOff | AdjustmentKind::BackPay => false,
    };
    if taken_back && cents > 0 {
        -cents
    } else {
        cents
    }
}

/// 种类的四个选项（编码是存库的文字）。
pub fn kind_options() -> Vec<(String, String)> {
    AdjustmentKind::ALL
        .iter()
        .map(|kind| (kind.as_str().to_string(), kind.label().to_string()))
        .collect()
}

/// 计税方式的两个选项：并入当月、不计税。"单独计税"在默认口径下不提供（问题 2），不画成一个灰的选项。
pub fn tax_method_options() -> Vec<(String, String)> {
    [TaxMethod::Merged, TaxMethod::None]
        .into_iter()
        .map(|method| (method.as_str().to_string(), method.label().to_string()))
        .collect()
}

/// 名目的选项：第一项"请选择"，后面是不计税的四个名目；种类是税款差额时只有退还多扣、补收少扣两项
/// （服务层也只认这两项）。
pub fn category_options(kind: AdjustmentKind) -> Vec<(String, String)> {
    let mut options = vec![(String::new(), "请选择".to_string())];
    options.extend(
        NoTaxCategory::ALL
            .iter()
            .filter(|category| {
                kind != AdjustmentKind::TaxDifference
                    || matches!(
                        category,
                        NoTaxCategory::RefundTax | NoTaxCategory::CollectTax
                    )
            })
            .map(|category| (category.as_str().to_string(), category.label().to_string())),
    );
    options
}

/// 金额一栏下面的说明（随种类和名目变）：填的都是正数。
pub fn amount_hint(kind: AdjustmentKind, category: Option<NoTaxCategory>) -> &'static str {
    match kind {
        AdjustmentKind::OneOff => "填要发的数，例如 1500.00",
        AdjustmentKind::BackPay => "补发多少，填正数",
        AdjustmentKind::BackDeduct => "补扣多少，填正数",
        AdjustmentKind::TaxDifference => match category {
            Some(NoTaxCategory::RefundTax) => "退还多少，填正数；不能超过那个月系统里实际扣的税",
            Some(NoTaxCategory::CollectTax) => "补收多少，填正数",
            _ => "按名目填正数：退还多扣的税款、补收少扣的税款都填正数",
        },
    }
}

/// "原月份"下拉里的一项：月份、它的编号（记录和模板里存的）、状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginMonth {
    pub month: PayMonth,
    pub id: PayPeriodId,
    pub status: PeriodStatus,
}

/// 全部工资月份里带编号的那些（页面从 `pay_period_ids` 取来的"月份 ↔ 编号"对着它自己手里的月份清单翻），
/// 顺序同月份清单（新的在前）。编号取不到的月份不列：原月份要存的就是编号。
pub fn origin_months(
    periods: &[PayPeriodView],
    ids: &[(PayMonth, PayPeriodId)],
) -> Vec<OriginMonth> {
    periods
        .iter()
        .filter_map(|period| {
            let (_, id) = ids.iter().find(|(month, _)| *month == period.month)?;
            Some(OriginMonth {
                month: period.month,
                id: *id,
                status: period.status,
            })
        })
        .collect()
}

/// 清单的表格里把记录上的编号翻回月份用。
pub fn month_map(origins: &[OriginMonth]) -> HashMap<PayPeriodId, PayMonth> {
    origins
        .iter()
        .map(|origin| (origin.id, origin.month))
        .collect()
}

/// "原月份"下拉的选项（编码是月份编号的文字，名称是 `2026-11（已封账）`），新的在前：
/// - 一次性发放：没有原月份（界面上这一栏不画），返回空；
/// - 补发、补扣：本月之前的各个月份，编辑中的、已封账的、已作废的都列——服务层对这两种只查"存在、不是本月"，
///   这里不另加一套规矩，名称里带着状态，选的时候看得见；
/// - 税款差额：只列已封账的月份（服务层也只认已封账的）。
///
/// `keep` 是修改一笔时它现在关联的那一项：不在上面的范围里（例如税款差额关联的月份后来作废了）也列在最后，
/// 免得一打开就丢了它——能不能存仍然由服务层判。
pub fn origin_options(
    origins: &[OriginMonth],
    month: PayMonth,
    kind: AdjustmentKind,
    keep: Option<PayPeriodId>,
) -> Vec<(String, String)> {
    if kind == AdjustmentKind::OneOff {
        return Vec::new();
    }
    let mut options: Vec<(String, String)> = origins
        .iter()
        .filter(|origin| origin.month < month)
        .filter(|origin| {
            kind != AdjustmentKind::TaxDifference || origin.status == PeriodStatus::Closed
        })
        .map(|origin| (origin.id.0.to_string(), origin_title(origin)))
        .collect();
    if let Some(kept) = keep
        && !options.iter().any(|(code, _)| code == &kept.0.to_string())
        && let Some(origin) = origins.iter().find(|origin| origin.id == kept)
    {
        options.push((origin.id.0.to_string(), origin_title(origin)));
    }
    options
}

/// "原月份"下拉里一项的文字：`2026-11（已封账）`。
fn origin_title(origin: &OriginMonth) -> String {
    format!("{}（{}）", origin.month.display(), origin.status.label())
}

/// 表单最下面的说明（界面分册 5.3）：登记之后发生什么。不写金额。
pub fn note_text(
    kind: AdjustmentKind,
    editing: bool,
    people: usize,
    origin: Option<PayMonth>,
) -> String {
    let count = if people > 1 {
        format!("给 {people} 人各")
    } else {
        String::new()
    };
    match kind {
        AdjustmentKind::TaxDifference => {
            let origin = origin.map_or_else(|| "原月份".to_string(), month_text);
            format!(
                "将在本月{count}记一笔税款差额（关联 {origin}）：钱进本月的实发工资；以后各期算个税累计时按这笔差额更正原月份的已预扣税额。"
            )
        }
        _ if editing => "保存后这个人的代扣个人所得税、实发工资按新的数重算。".to_string(),
        _ if people > 1 => format!(
            "将{count}登记一笔同样的{}。登记后每个人的代扣个人所得税、实发工资按新的数重算。",
            kind.label()
        ),
        _ => "登记后这个人的代扣个人所得税、实发工资按新的数重算。".to_string(),
    }
}

/// 日志和通知里指这一笔的写法：并入当月的写计税方式，不计税的写名目（同服务层日志的规矩）。
fn describe(tax_method: TaxMethod, category: Option<NoTaxCategory>) -> &'static str {
    match (tax_method, category) {
        (TaxMethod::None, Some(category)) => category.label(),
        _ => tax_method.label(),
    }
}

/// 登记成功后的通知（界面分册 5.3）：整批登记写"已给 N 人登记……"，只登记一个人时写"已登记某某的……"。都不写金额。
pub fn registered_notice(
    count: usize,
    name: Option<&str>,
    kind: AdjustmentKind,
    tax_method: TaxMethod,
    category: Option<NoTaxCategory>,
    origin: Option<PayMonth>,
) -> String {
    let origin = origin_suffix(origin);
    match (count, name) {
        (1, Some(name)) => format!("已登记{name}的{}{origin}", kind.label()),
        _ => format!(
            "已给 {count} 人登记{}（{}）{origin}",
            kind.label(),
            describe(tax_method, category)
        ),
    }
}

/// 修改成功后的通知。不写金额。
pub fn changed_notice(
    name: &str,
    kind: AdjustmentKind,
    tax_method: TaxMethod,
    category: Option<NoTaxCategory>,
    origin: Option<PayMonth>,
) -> String {
    format!(
        "已修改{name}的{}（{}）{}",
        kind.label(),
        describe(tax_method, category),
        origin_suffix(origin)
    )
}

/// 作废一笔补差的确认框里列的影响范围（界面分册 5.3）：第一条是要紧的话，按警示画。
pub fn void_impact(name: &str, kind: AdjustmentKind, origin: Option<PayMonth>) -> Vec<String> {
    vec![
        format!(
            "作废后{name}的这一笔{}{}不再计入工资表；这个月的个税、实发按去掉这笔以后的数重算。",
            kind.label(),
            origin_suffix(origin)
        ),
        "只标作废、不删除，清单里留着这一笔（状态是「已作废」）；已封账月份里的记录不能作废。"
            .to_string(),
        "这次作废（含原因）会记进操作日志。".to_string(),
    ]
}

// ===========================================================================
// 清单（界面分册 5.3 的 `adjust-list`）
// ===========================================================================

/// 服务层拒绝时的话画在清单的哪一行。
const LIST_PROBLEM_LINE: &str = "adjust-list-problem";

/// 清单的九列（界面分册 5.3）。分册给的基准宽度合计 1102，比 920 宽的对话框的内容区还宽，各列铺满之后表底会多出
/// 一条横向滚动条（`AGENTS.md` 第 10 节"铺满表格要留 2px 余量"），所以按内容收窄到合计 840：表格里最长的几样是
/// 工号、"补收少扣的税款"和"已作废"的标签，这几列放得下它们，余下的给原因。
fn list_columns() -> Vec<grid::GridColumn> {
    vec![
        grid::GridColumn::new("employee_no", "工号", 92.),
        grid::GridColumn::new("name", "姓名", 72.),
        grid::GridColumn::new("kind", "种类", 84.),
        grid::GridColumn::right("amount", "金额（元）", 104.),
        grid::GridColumn::new("tax_method", "计税方式", 88.),
        grid::GridColumn::new("category", "名目", 120.),
        grid::GridColumn::new("reason", "原因", 120.),
        grid::GridColumn::new("origin", "原月份", 80.),
        grid::GridColumn::new("status", "状态", 80.),
    ]
}

/// 清单各列的基准宽度（界面测试拿它和画出来的表格宽度比）。
pub fn list_base_widths() -> Vec<f32> {
    list_columns().iter().map(|column| column.base).collect()
}

/// 清单的表格：行是 [`AdjustmentRow`]，九列照 [`list_columns`]；斑马纹只上数据行，各列跟着表格宽度伸缩。
struct AdjustTable {
    columns: Vec<grid::GridColumn>,
    rows: Vec<AdjustmentRow>,
    /// 记录上的原月份编号翻回月份用；翻不出来的画"—"。
    origin_months: HashMap<PayPeriodId, PayMonth>,
    widths: ColumnWidths,
}

impl AdjustTable {
    fn new() -> Self {
        let columns = list_columns();
        let widths = ColumnWidths::new(columns.iter().map(|column| px(column.base)));
        Self {
            columns,
            rows: Vec::new(),
            origin_months: HashMap::new(),
            widths,
        }
    }

    fn set_rows(
        &mut self,
        rows: Vec<AdjustmentRow>,
        origin_months: HashMap<PayPeriodId, PayMonth>,
    ) {
        self.rows = rows;
        self.origin_months = origin_months;
    }
}

impl FitsColumns for AdjustTable {
    fn column_widths(&mut self) -> &mut ColumnWidths {
        &mut self.widths
    }
}

impl TableDelegate for AdjustTable {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        grid::zebra_row(row_ix, cx)
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = &self.columns[col_ix];
        Column::new(column.key, column.title.as_ref())
            .resizable(true)
            .movable(false)
            .width(self.widths.get(col_ix))
            .min_width(px(MIN_COLUMN_WIDTH))
            .when(column.align == grid::Align::Right, |column| {
                column.text_right()
            })
    }

    // 各列铺满表格之后，末尾不再留组件库默认的空隙
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        table_fit::trailing_column()
    }

    /// 一格：金额照存下来的带符号的数摆出来（补扣、补收少扣的税款是负数），状态画成标签，没有的画"—"。
    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        // 没有内容的格子画"—"（次要色）；文字登记给界面测试
        let dash = move || {
            let text: SharedString = "—".into();
            div()
                .text_color(muted)
                .child(text.clone())
                .test_text(text)
                .into_any_element()
        };
        let Some(row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let record = &row.record;
        match self.columns.get(col_ix).map(|column| column.key) {
            Some("amount") => text_line(format_cents(record.amount_cents)).into_any_element(),
            Some("kind") => text_line(record.kind.label()).into_any_element(),
            Some("tax_method") => text_line(record.tax_method.label()).into_any_element(),
            Some("category") => match record.category {
                Some(category) => text_line(category.label()).into_any_element(),
                None => dash(),
            },
            Some("origin") => match record
                .origin_period_id
                .and_then(|id| self.origin_months.get(&id))
            {
                Some(month) => text_line(month.display()).into_any_element(),
                None => dash(),
            },
            Some("status") => {
                // 标签外面套一层横向布局才保持自身宽度：直接放进单元格会被拉伸成整格宽。
                // 组件库的标签不登记文字，这里把"有效 / 系统生成 / 已作废"登记在外层，界面测试读得到这一格的状态
                let (tag_kind, label) = if record.voided {
                    (TagKind::Danger, "已作废")
                } else if row.auto {
                    // 程序自动生成的"补扣欠款"（社保欠款的自动补扣，二期第 2 步 1.5）：标"系统生成"，
                    // 随每次重算对账，不能在这里作废（橙色 = 提醒）
                    (TagKind::Warning, "系统生成")
                } else {
                    (TagKind::Success, "有效")
                };
                div()
                    .id(ElementId::from(("adjust-status", row_ix)))
                    .test_support()
                    .h_flex()
                    .child(grid::status_tag(tag_kind, label, cx))
                    .test_text(label)
                    .into_any_element()
            }
            Some("employee_no") => text_line(row.employee_no.clone()).into_any_element(),
            Some("name") => text_line(row.name.clone()).into_any_element(),
            _ => text_line(record.reason.clone()).into_any_element(),
        }
    }
}

/// "一次性发放与补差"的清单（界面分册 5.3 的 `adjust-list`）：这个月登记过的记录，新的在前。选中一笔之后
/// "修改…""作废…"能点（作废过的不能再改，只能看着）。内容只管显示；新增、修改、作废都交给页面。
pub struct AdjustListForm {
    page: WeakEntity<PayrollPage>,
    month: PayMonth,
    table: Entity<TableState<AdjustTable>>,
    /// 清单里的行，新的在前（服务层给的是登记先后）。
    rows: Vec<AdjustmentRow>,
    /// 选中的那一笔的编号：按编号记，不按行号——重新取数之后同一笔的行号会变。
    selected: Option<PayAdjustmentId>,
    /// 服务层拒绝时的话（作废被拒），画在表格下面。
    problem: Option<String>,
    /// 清单取数失败的原因；这时表格不画。
    failure: Option<String>,
}

impl AdjustListForm {
    /// `month` 是正在看着的那个编辑中的月份。
    pub fn new(
        page: WeakEntity<PayrollPage>,
        month: PayMonth,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = cx.new(|cx| {
            TableState::new(AdjustTable::new(), window, cx)
                .row_selectable(true)
                .cell_selectable(false)
                .col_selectable(false)
                // 没有实现点表头排序：关掉之后表头不画排序图标，免得让人以为点了能排
                .sortable(false)
        });
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, _, cx| {
            this.on_table_event(event, cx)
        })
        .detach();
        Self {
            page,
            month,
            table,
            rows: Vec::new(),
            selected: None,
            problem: None,
            failure: None,
        }
    }

    /// 清单是哪个月的。
    pub fn month(&self) -> PayMonth {
        self.month
    }

    /// 换掉清单里的行（服务层按登记先后给，这里翻成新的在前）。选中的那一笔还在就接着选中它，不在了就取消选中。
    pub fn set_rows(
        &mut self,
        rows: Vec<AdjustmentRow>,
        origins: &[OriginMonth],
        cx: &mut Context<Self>,
    ) {
        let mut rows = rows;
        rows.reverse();
        if let Some(id) = self.selected
            && !rows.iter().any(|row| row.record.id == id)
        {
            self.selected = None;
        }
        self.rows = rows;
        self.failure = None;
        self.show(month_map(origins), cx);
    }

    /// 清单取不到：表格清空，原因画在表格的位置。
    pub fn set_failure(&mut self, text: String, cx: &mut Context<Self>) {
        self.rows.clear();
        self.selected = None;
        self.failure = Some(text);
        self.show(HashMap::new(), cx);
    }

    /// 把记着的行摆进表格；选中按编号找回。
    fn show(&mut self, origin_months: HashMap<PayPeriodId, PayMonth>, cx: &mut Context<Self>) {
        let selected_ix = self.selected_ix();
        let rows = self.rows.clone();
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_rows(rows, origin_months);
            match selected_ix {
                Some(ix) => table.set_selected_row(ix, cx),
                None => table.clear_selection(cx),
            }
            table.refresh(cx);
        });
        cx.notify();
    }

    fn selected_ix(&self) -> Option<usize> {
        let id = self.selected?;
        self.rows.iter().position(|row| row.record.id == id)
    }

    /// 服务层拒绝时的话（作废被拒）。
    pub fn set_problem(&mut self, text: String, cx: &mut Context<Self>) {
        self.problem = Some(text);
        cx.notify();
    }

    /// 此刻服务层拒绝的那句话（界面测试用）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 选中着的那一笔（页面打开修改、作废时用；界面测试也读它）；没选中是 `None`。
    pub fn selected(&self) -> Option<&AdjustmentRow> {
        self.selected_ix().and_then(|ix| self.rows.get(ix))
    }

    /// 清单里的行，新的在前（界面测试用）。
    pub fn rows(&self) -> &[AdjustmentRow] {
        &self.rows
    }

    /// 某个人某种类的那一笔在第几行（界面测试用）；没有是 `None`。
    pub fn ix_of(&self, employee: EmployeeId, kind: AdjustmentKind) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| row.record.employee_id == employee && row.record.kind == kind)
    }

    /// 选中第 `ix` 行（界面测试用）；没有这一行时什么都不动。
    pub fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.rows.get(ix).is_none() {
            return;
        }
        // 表格原来选的不是这一行才回写：回写会让表格再回报一次选中，回报只记下、不再回写，
        // 否则两个实体一来一回通知个不停
        if self.selected_ix() != Some(ix) {
            self.table
                .update(cx, |table, cx| table.set_selected_row(ix, cx));
        }
        self.follow_selection(ix, cx);
    }

    /// 跟着表格的选中走：记下选中的那一笔（按编号）、清掉上一次被拒的话。
    fn follow_selection(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(ix) {
            self.selected = Some(row.record.id);
            self.problem = None;
            cx.notify();
        }
    }

    fn on_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        if let TableEvent::SelectRow(row_ix) = event {
            // 只跟着记下，不回写表格：回写会再发一次这个事件，一来一回停不下来
            self.follow_selection(*row_ix, cx);
        }
    }
}

impl Render for AdjustListForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let me = cx.entity();
        let selected = self.selected();
        // 选中了一笔、而且没作废过，才能修改、作废。"新增…"不受选中影响：不管清单里选着哪一笔，打开的都是空白的登记表单
        // （作废之后那一行仍是选中的，"新增…"不能因此变成"修改"或者点不动）
        // 系统生成的"补扣欠款"（社保欠款的自动补扣，二期第 2 步 S9）既不能修改也不能作废：它随每次重算对账，
        // 改过或作废的，下一次重算会按欠款余额重新写回来；要处理欠款余额，去"社保 → 参保信息"页的欠款块
        // （作废在页面上还有第二道）
        let changeable = selected.is_some_and(|row| !row.record.voided && !row.auto);
        let voidable = changeable;
        let add = standard_button("adjust-add")
            .primary()
            .label("新增…")
            .on_click(to_page(&self.page, PayrollPage::open_new_adjust_form));
        let edit = standard_button("adjust-edit")
            .secondary()
            .label("修改…")
            .disabled(!changeable)
            .on_click(to_page(&self.page, PayrollPage::open_adjust_form));
        let void = metrics::quiet_danger_button("adjust-void", cx)
            .label("作废…")
            .disabled(!voidable)
            .on_click(to_page(&self.page, PayrollPage::ask_void_adjustment));
        let close = standard_button("dialog-close")
            .label("关闭")
            .on_click(to_page(&self.page, PayrollPage::close_adjust_list));
        let count = self.rows.len();
        // 有系统生成的"补扣欠款"时交代一句：它们标着"系统生成"、不能在这里修改或作废，欠款的构成去参保信息页看
        // （二期第 2 步 S9）
        let auto_count = self
            .rows
            .iter()
            .filter(|row| row.auto && !row.record.voided)
            .count();
        let auto_note = (auto_count > 0).then(|| {
            div()
                .id("adjust-list-auto-note")
                .test_support()
                .flex_shrink_0()
                .text_xs()
                .text_color(muted)
                .child(text_line(format!(
                    "其中 {auto_count} 笔「补扣欠款」是系统生成的，随每次重算对账，不能在这里修改或作废；\
                     欠款的构成到「社保 → 参保信息」页的欠款余额块看。"
                )))
        });
        let table: AnyElement = match (&self.failure, self.rows.is_empty()) {
            (Some(text), _) => div()
                .id("adjust-list-failure")
                .test_support()
                .flex_1()
                .min_h_0()
                .v_flex()
                .items_center()
                .justify_center()
                .child(red_line("adjust-list-failure-line", text, cx))
                .into_any_element(),
            (None, true) => div()
                .id("adjust-list-empty")
                .test_support()
                .flex_1()
                .min_h_0()
                .v_flex()
                .items_center()
                .justify_center()
                .text_color(muted)
                .child(text_line(EMPTY_LIST))
                .into_any_element(),
            (None, false) => {
                // 表格拿剩下的高度；`table_fit::host` 只是量宽度、分列宽的容器，表格本身要作为它的子元素放进去
                // （一期 grid::host 的写法）——少了这一句容器是空的，表画不出来
                div()
                    .id("adjust-list-table")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(
                        table_fit::host(&self.table, &me).child(
                            DataTable::new(&self.table)
                                .bordered(false)
                                .with_size(ROW_HEIGHT)
                                .header_row_height(HEADER_ROW_HEIGHT),
                        ),
                    )
                    .into_any_element()
            }
        };
        let problem = self
            .problem
            .as_deref()
            .map(|text| red_line(LIST_PROBLEM_LINE, text, cx));
        div()
            .id("adjust-list")
            .test_support()
            .size_full()
            .v_flex()
            .gap_2()
            .p_4()
            // 标题行：左边是登记了几笔，右边"新增…"
            .child(
                div()
                    .flex_shrink_0()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .id("adjust-list-count")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(text_line(format!("本月已登记 {count} 笔"))),
                    )
                    .child(div().h_flex().child(add)),
            )
            .children(auto_note)
            .child(table)
            .children(problem)
            // 底部：左边修改、作废，右边关闭。画在视图里而不放进对话框的底栏：底栏不跟着视图重画，
            // 按钮灰不灰要跟着选中的那一行走
            .child(
                div()
                    .id("adjust-list-buttons")
                    .test_support()
                    .flex_shrink_0()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().h_flex().child(edit))
                            .child(div().h_flex().child(void)),
                    )
                    .child(div().h_flex().child(close)),
            )
    }
}

/// 打开"一次性发放与补差"的清单：自己拼（带表格，没有底栏），内容区定高，表格才有高度。
/// 高 420，但不超过"窗口高度减去对话框的标题、上下边距"（窗口更矮时按窗口算）。
pub(super) fn open_adjust_list_dialog(
    form: &Entity<AdjustListForm>,
    page: &WeakEntity<PayrollPage>,
    window: &mut Window,
    cx: &mut App,
) {
    let body = form.clone();
    let page = page.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let available = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
        let height = if available < LIST_BODY_HEIGHT {
            available
        } else {
            LIST_BODY_HEIGHT
        };
        dialog
            .title("一次性发放与补差")
            .w(LIST_WIDTH)
            .child(
                div()
                    .id("adjust-list-body")
                    .test_support()
                    .h(height)
                    .child(body.clone()),
            )
            // 被 Esc、点遮罩或右上角的关闭按钮关掉了：对话框已经不在了，页面只把它记着的那一份清掉
            .on_close(to_page(&page, PayrollPage::adjust_list_dismissed))
    });
}

// ===========================================================================
// 登记 / 修改（界面分册 5.3 的 `adjust-form`）
// ===========================================================================

const UNION_BASE_NOTE: &str = "勾上才计入工会经费的计提基数；不计税的记录一律不计入";

/// 修改时正在改的那一笔：记录，和这个人的工号、姓名（人员一栏锁定成这个人，通知里写名字）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editing {
    pub record: PayAdjustment,
    pub employee_no: String,
    pub name: String,
}

/// 点"登记"时表单读出来的这一笔：给谁登记、共同的内容；修改时带着原来的那一笔。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdjustmentDraft {
    /// 给谁登记（新增：选中的每个人；修改：这一笔原来的那个人）。
    pub employees: Vec<EmployeeId>,
    /// 共同的内容；金额已经是带符号的数。
    pub template: AdjustmentTemplate,
    /// 修改时的那一笔；新增时是 `None`。
    pub editing: Option<Editing>,
}

impl AdjustmentDraft {
    /// 修改时把内容写回原来的记录：所属月份、人、编号、作废标记都不动，只换内容。
    pub fn apply_to(&self, record: &mut PayAdjustment) {
        let template = &self.template;
        record.kind = template.kind;
        record.amount_cents = template.amount_cents;
        record.tax_method = template.tax_method;
        record.category = template.category;
        record.in_gross = template.in_gross;
        record.in_union_base = template.in_union_base;
        record.reason.clone_from(&template.reason);
        record.origin_period_id = template.origin_period_id;
    }
}

/// 界面测试往表单里填的内容；`None` 的项不动。
#[derive(Debug, Clone, Copy, Default)]
pub struct FormFill<'a> {
    pub kind: Option<AdjustmentKind>,
    pub people: Option<&'a [EmployeeId]>,
    pub amount: Option<&'a str>,
    pub tax_method: Option<TaxMethod>,
    pub category: Option<NoTaxCategory>,
    pub origin: Option<PayPeriodId>,
    pub in_gross: Option<bool>,
    pub in_union_base: Option<bool>,
    pub reason: Option<&'a str>,
}

/// 登记 / 修改一笔一次性发放、补发、补扣、税款差额的表单（界面分册 5.3 的 `adjust-form`，两栏）：
/// 种类、计税方式、人员（可搜索的多选）、金额、名目、原月份、两个勾选、原因。名目、原月份、两个勾选随种类和计税方式
/// 出现或隐藏；字段下面的说明在绘制时现算。
///
/// 新增时人员可以选多个：一次给每个人登记同样的一笔（页面走整批的 `save_adjustments`）。修改时人员锁定成这一笔的
/// 那一个人（页面走 `save_adjustment`）。表单自己只查必填；服务层拒绝的话按字段写回下面，整批被拒的人逐条列在
/// 人员下面并从选中里去掉。
pub struct AdjustForm {
    page: WeakEntity<PayrollPage>,
    month: PayMonth,
    /// 多选框里的每个人：员工编号和工号，顺序同下拉（下拉的编码是员工编号的文字；服务层拒绝时给的是工号）。
    people: Vec<(EmployeeId, String)>,
    people_pick: PickMany,
    kind: Choice,
    tax_method: Choice,
    category: Choice,
    origin: Choice,
    amount: Entity<InputState>,
    reason: Entity<TextareaState>,
    in_gross: bool,
    in_union_base: bool,
    /// 修改时的那一笔；新增时是 `None`。
    editing: Option<Editing>,
    /// 可以关联的月份（全的；按种类筛在 [`origin_options`] 里）。
    origins: Vec<OriginMonth>,
    /// 名目、原月份两个下拉此刻的选项名称，随种类变（界面测试读它核对）。
    category_titles: Vec<String>,
    origin_titles: Vec<String>,
    /// 界面自己查出来的问题，按字段。
    errors: FieldProblems,
    /// 整批登记被服务层拒绝的人：（工号，服务层的话）。
    rejected: Vec<(String, String)>,
    /// 不属于哪个字段的问题（服务层的其他拒绝）。
    problem: Option<String>,
    /// 正在后台登记：确认键禁用并画转圈。
    saving: bool,
    /// 上一次看到的选中。程序改选中不发事件（`AGENTS.md` 第 10 节），只能盯着多选框的实体、比一比才知道是不是
    /// 人改了选中。
    seen_people: Vec<String>,
    /// 多选框最近一次报上来的"选中变了"的清单（界面测试用它核对和状态上现读的一致）。
    last_people_event: Vec<String>,
}

/// 一组下拉选项里的名称，按下拉先后。
fn names_of(options: &[(String, String)]) -> Vec<String> {
    options.iter().map(|(_, name)| name.clone()).collect()
}

/// 多选框里一项的文字："姓名（工号）· 部门"（界面分册 5.3）。组件库按名称认每一项，工号带着，同名的人也分得开。
pub fn person_title(name: &str, employee_no: &str, department: &str) -> String {
    if department.is_empty() {
        format!("{name}（{employee_no}）")
    } else {
        format!("{name}（{employee_no}）· {department}")
    }
}

/// 字段下面的出错说明：外层带"字段编号-problem"的编号（界面测试量它画在控件下面），里面是现成的红字。
fn field_problem(field: &'static str, text: &str, cx: &App) -> AnyElement {
    framed_line(
        problem_id(field),
        widgets::problem_line(ElementId::from(format!("{field}-problem-line")), text, cx),
        text,
    )
}

/// 一项必选的下拉（种类、计税方式、名目、原月份）：说明在左上角，控件在下面；有错误时原因写在下面。
///
/// 样子同 [`support::choice_field`]，只是出错说明经 [`field_problem`] 画：那一行文字登记给界面测试，测试才读得到
/// "这一栏下面写的是哪一句"（现成的红字不登记文字）。
fn choice_with_problem(
    id: &'static str,
    label: &'static str,
    choice: &Choice,
    error: Option<&str>,
) -> Field {
    let error = error.map(str::to_string);
    field()
        .label(label)
        .required(true)
        .child(choice.control(id))
        .description_fn(move |_, cx| match &error {
            Some(text) => field_problem(id, text, cx),
            None => div().into_any_element(),
        })
}

/// 人员一栏下面的说明：整批被拒时是一句说明加逐人的原因（每条带着"某（工号）："），平时是这一栏的出错说明。
fn people_description(rejected: &[(String, String)], error: Option<&str>, cx: &App) -> AnyElement {
    if rejected.is_empty() {
        return match error {
            Some(text) => field_problem(PEOPLE_FIELD, text, cx),
            None => div().into_any_element(),
        };
    }
    let mut block = div()
        .id(problem_id(PEOPLE_FIELD))
        .test_support()
        .v_flex()
        .gap_1()
        .child(framed_text(PEOPLE_REJECTED_NOTE_LINE, REJECTED_NOTE));
    for (ix, (_, message)) in rejected.iter().enumerate() {
        block = block.child(framed_line(
            ElementId::from(("adjust-people-rejected", ix)),
            widgets::problem_line(
                ElementId::from(format!("adjust-people-rejected-{ix}-line")),
                message,
                cx,
            ),
            message,
        ));
    }
    block.into_any_element()
}

impl AdjustForm {
    /// `people` 是这个月名单里的人（多选框只列计发的）；`origins` 是可以关联的月份；`editing` 给了就是修改这一笔
    /// （各项带原值，人员锁定成它的那个人）。
    pub fn new(
        page: WeakEntity<PayrollPage>,
        month: PayMonth,
        people: &[PayLineView],
        origins: &[OriginMonth],
        editing: Option<&AdjustmentRow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editing = editing.map(|row| Editing {
            record: row.record.clone(),
            employee_no: row.employee_no.clone(),
            name: row.name.clone(),
        });
        let record = editing.as_ref().map(|editing| editing.record.clone());
        let kind = record
            .as_ref()
            .map_or(AdjustmentKind::OneOff, |record| record.kind);
        // 税款差额固定不计税，计税方式里没有它的原值
        let chosen_tax = record
            .as_ref()
            .filter(|_| kind != AdjustmentKind::TaxDifference)
            .map_or(TaxMethod::Merged, |record| record.tax_method);
        let kind_choice = Choice::new(&kind_options(), Some(kind.as_str()), window, cx);
        let tax_method = Choice::new(&tax_method_options(), Some(chosen_tax.as_str()), window, cx);
        let categories = category_options(kind);
        let category = Choice::new(
            &categories,
            record
                .as_ref()
                .and_then(|record| record.category)
                .map(|category| category.as_str()),
            window,
            cx,
        );
        let origin_choices = origin_options(
            origins,
            month,
            kind,
            record.as_ref().and_then(|record| record.origin_period_id),
        );
        let origin = Choice::new(
            &origin_choices,
            record
                .as_ref()
                .and_then(|record| record.origin_period_id)
                .map(|id| id.0.to_string())
                .as_deref(),
            window,
            cx,
        );

        // 多选框的选项：本月计发的人。修改时这一笔的人不在里面（登记之后被关掉计发了）也列进去，
        // 不然锁定的人员一栏是空的
        let mut options: Vec<(EmployeeId, String, String)> = people
            .iter()
            .filter(|line| line.included)
            .map(|line| {
                (
                    line.employee_id,
                    line.employee_no.clone(),
                    person_title(&line.name, &line.employee_no, &line.department),
                )
            })
            .collect();
        if let Some(editing) = &editing
            && !options
                .iter()
                .any(|(id, _, _)| *id == editing.record.employee_id)
        {
            options.push((
                editing.record.employee_id,
                editing.employee_no.clone(),
                format!("{}（{}）", editing.name, editing.employee_no),
            ));
        }
        let pick_options: Vec<(String, String)> = options
            .iter()
            .map(|(id, _, title)| (id.0.to_string(), title.clone()))
            .collect();
        let mut people_pick = PickMany::new(&pick_options, window, cx)
            .placeholder("请选择，可输入姓名、工号或部门查找");
        if let Some(editing) = &editing {
            people_pick.set_values(&[editing.record.employee_id.0.to_string()], window, cx);
        }
        let seen_people = people_pick.values(cx);

        let amount = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("例如 1500.00");
            // 修改时输入框里是原来的数的绝对值：表单里填的都是正数
            if let Some(record) = &record {
                state = state.default_value(plain_cents(record.amount_cents.unsigned_abs()));
            }
            state
        });
        let reason = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).placeholder("例如：补发 3 月调薪的差额");
            if let Some(record) = &record {
                state = state.default_value(record.reason.clone());
            }
            state
        });

        for state in [
            kind_choice.entity().clone(),
            tax_method.entity().clone(),
            category.entity().clone(),
            origin.entity().clone(),
        ] {
            cx.subscribe_in(
                &state,
                window,
                |this, _, _: &SelectEvent<Vec<String>>, window, cx| this.choice_changed(window, cx),
            )
            .detach();
        }
        cx.subscribe_in(&amount, window, |this, _, event: &InputEvent, _, cx| {
            this.input_changed(AMOUNT_FIELD, event, cx)
        })
        .detach();
        cx.subscribe_in(&reason, window, |this, _, event: &InputEvent, _, cx| {
            this.input_changed(REASON_FIELD, event, cx)
        })
        .detach();
        let pick_state = people_pick.entity().clone();
        cx.observe_in(&pick_state, window, |this, _, _, cx| {
            this.people_changed(cx)
        })
        .detach();
        cx.subscribe_in(
            &pick_state,
            window,
            |this, _, event: &ComboboxEvent<SearchableVec<String>>, _, _| this.people_event(event),
        )
        .detach();

        Self {
            page,
            month,
            people: options
                .into_iter()
                .map(|(id, employee_no, _)| (id, employee_no))
                .collect(),
            people_pick,
            kind: kind_choice,
            tax_method,
            category,
            origin,
            amount,
            reason,
            in_gross: record.as_ref().is_some_and(|record| record.in_gross),
            in_union_base: record.as_ref().is_some_and(|record| record.in_union_base),
            editing,
            origins: origins.to_vec(),
            category_titles: names_of(&categories),
            origin_titles: names_of(&origin_choices),
            errors: Vec::new(),
            rejected: Vec::new(),
            problem: None,
            saving: false,
            last_people_event: seen_people.clone(),
            seen_people,
        }
    }

    /// 名目下拉此刻的选项名称，按下拉先后（界面测试用）。
    pub fn category_titles(&self) -> &[String] {
        &self.category_titles
    }

    /// 原月份下拉此刻的选项名称，按下拉先后（界面测试用）。
    pub fn origin_titles(&self) -> &[String] {
        &self.origin_titles
    }

    /// 正在修改哪一笔（页面按它调 `save_adjustment`）；新增时是 `None`。
    pub fn editing(&self) -> Option<&Editing> {
        self.editing.as_ref()
    }

    /// 是不是修改。
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// 正在后台登记（确认键禁用并画转圈）。
    pub fn saving(&self) -> bool {
        self.saving
    }

    /// 选中的每个人（新增：多选框里选中的，按下拉的先后；修改：这一笔原来的那个人）。
    pub fn selected_people(&self, cx: &App) -> Vec<EmployeeId> {
        if let Some(editing) = &self.editing {
            return vec![editing.record.employee_id];
        }
        self.people_pick
            .values(cx)
            .into_iter()
            .filter_map(|code| code.parse::<i64>().ok().map(EmployeeId))
            .collect()
    }

    /// 此刻某一栏的出错说明（界面测试用）。
    pub fn problem(&self, field: &'static str) -> Option<&str> {
        self.errors
            .iter()
            .find(|(found, _)| *found == field)
            .map(|(_, text)| text.as_str())
    }

    /// 整批登记被服务层拒绝的人：（工号，服务层的话）（界面测试用）。
    pub fn rejected(&self) -> &[(String, String)] {
        &self.rejected
    }

    /// 多选框最近一次报上来的"选中变了"（界面测试用）。
    pub fn last_people_event(&self) -> &[String] {
        &self.last_people_event
    }

    /// 此刻不属于哪个字段的问题（界面测试用）。
    pub fn form_problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 人员多选框触发框的元素编号（界面测试点它展开下拉、读它展开没有）。
    pub fn picker_trigger_id(&self) -> ElementId {
        self.people_pick.trigger_id()
    }

    fn chosen_kind(&self, cx: &App) -> AdjustmentKind {
        self.kind
            .code(cx)
            .and_then(|code| AdjustmentKind::from_text(&code))
            .unwrap_or(AdjustmentKind::OneOff)
    }

    fn chosen_tax_method(&self, cx: &App) -> Option<TaxMethod> {
        self.tax_method
            .code(cx)
            .and_then(|code| TaxMethod::from_text(&code))
    }

    fn chosen_category(&self, cx: &App) -> Option<NoTaxCategory> {
        self.category
            .code(cx)
            .filter(|code| !code.is_empty())
            .and_then(|code| NoTaxCategory::from_text(&code))
    }

    fn chosen_origin(&self, cx: &App) -> Option<PayPeriodId> {
        self.origin
            .code(cx)
            .and_then(|code| code.parse::<i64>().ok())
            .map(PayPeriodId)
    }

    fn amount_text(&self, cx: &App) -> String {
        self.amount.read(cx).value().trim().to_string()
    }

    fn reason_text(&self, cx: &App) -> String {
        self.reason.read(cx).value().trim().to_string()
    }

    /// 读表单：给谁登记、这一笔的内容。哪一项有问题就记下"字段编号 + 原因"，由页面写回表单就地显示。
    /// 金额按规矩换成带符号的数；不计税的两个勾选一律是不勾（服务层也这么存）。
    pub fn read(&self, cx: &App) -> Result<AdjustmentDraft, FieldProblems> {
        let mut errors = FieldProblems::new();
        let employees = self.selected_people(cx);
        if self.editing.is_none() && employees.is_empty() {
            errors.push((PEOPLE_FIELD, PEOPLE_REQUIRED.to_string()));
        }
        let cents: Option<i64> = match parse_cents(&self.amount_text(cx)) {
            Ok(None) => {
                errors.push((AMOUNT_FIELD, AMOUNT_EMPTY.to_string()));
                None
            }
            Ok(Some(cents)) if cents <= 0 => {
                errors.push((AMOUNT_FIELD, AMOUNT_NOT_POSITIVE.to_string()));
                None
            }
            Ok(Some(cents)) => Some(cents),
            Err(_) => {
                errors.push((AMOUNT_FIELD, AMOUNT_NOT_NUMBER.to_string()));
                None
            }
        };
        let kind = self.chosen_kind(cx);
        let tax_method = tax_method_of(kind, self.chosen_tax_method(cx));
        if tax_method.is_none() {
            errors.push((TAX_METHOD_FIELD, TAX_METHOD_REQUIRED.to_string()));
        }
        let untaxed = is_untaxed(kind, tax_method);
        let chosen_category = self.chosen_category(cx);
        // 外层是"查过了"，里层是查出来的值：不计税时名目必填，别的计税方式下没有名目
        let category: Option<Option<NoTaxCategory>> = if !untaxed {
            Some(None)
        } else if chosen_category.is_none() {
            errors.push((CATEGORY_FIELD, CATEGORY_REQUIRED.to_string()));
            None
        } else {
            Some(chosen_category)
        };
        let chosen_origin = self.chosen_origin(cx);
        // 同上：一次性发放没有原月份
        let origin: Option<Option<PayPeriodId>> = match kind {
            AdjustmentKind::OneOff => Some(None),
            AdjustmentKind::BackPay | AdjustmentKind::BackDeduct if chosen_origin.is_none() => {
                errors.push((ORIGIN_FIELD, ORIGIN_REQUIRED.to_string()));
                None
            }
            AdjustmentKind::TaxDifference if chosen_origin.is_none() => {
                errors.push((ORIGIN_FIELD, TAX_DIFFERENCE_ORIGIN_REQUIRED.to_string()));
                None
            }
            _ => Some(chosen_origin),
        };
        let reason = self.reason_text(cx);
        let reason = if reason.is_empty() {
            errors.push((REASON_FIELD, REASON_REQUIRED.to_string()));
            None
        } else {
            Some(reason)
        };
        match (cents, tax_method, category, origin, reason) {
            (Some(cents), Some(tax_method), Some(category), Some(origin), Some(reason))
                if !employees.is_empty() =>
            {
                Ok(AdjustmentDraft {
                    employees,
                    template: AdjustmentTemplate {
                        kind,
                        amount_cents: signed_cents(kind, category, cents),
                        tax_method,
                        category,
                        in_gross: !untaxed && self.in_gross,
                        in_union_base: !untaxed && self.in_union_base,
                        reason,
                        origin_period_id: origin,
                    },
                    editing: self.editing.clone(),
                })
            }
            _ => Err(errors),
        }
    }

    /// 种类、计税方式改了之后，名目和原月份的选项跟着换（界面分册 5.3）。原来选的那项还在就留着，不在了停在"请选择"。
    fn refresh_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.chosen_kind(cx);
        let categories = category_options(kind);
        let category = self.category.code(cx);
        let keep = category
            .as_deref()
            .filter(|code| categories.iter().any(|(value, _)| value == code));
        self.category.replace(&categories, keep, window, cx);
        self.category_titles = names_of(&categories);
        let origins = origin_options(
            &self.origins,
            self.month,
            kind,
            self.editing
                .as_ref()
                .and_then(|editing| editing.record.origin_period_id),
        );
        let origin = self.origin.code(cx);
        let keep = origin
            .as_deref()
            .filter(|code| origins.iter().any(|(value, _)| value == code));
        self.origin.replace(&origins, keep, window, cx);
        self.origin_titles = names_of(&origins);
    }

    /// 界面测试往表单里填内容。程序填值不发事件（`AGENTS.md` 第 10 节），所以界面上"一改就跟着变、就清提示"的
    /// 那几步在这里自己走一遍。
    pub fn fill(&mut self, fill: &FormFill<'_>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(kind) = fill.kind {
            self.kind.select(kind.as_str(), window, cx);
        }
        if let Some(tax_method) = fill.tax_method {
            self.tax_method.select(tax_method.as_str(), window, cx);
        }
        self.refresh_options(window, cx);
        if let Some(category) = fill.category {
            self.category.select(category.as_str(), window, cx);
        }
        if let Some(origin) = fill.origin {
            self.origin.select(&origin.0.to_string(), window, cx);
        }
        if let Some(people) = fill.people {
            self.set_people(people, window, cx);
        }
        if let Some(text) = fill.amount {
            self.amount
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        if let Some(checked) = fill.in_gross {
            self.in_gross = checked;
        }
        if let Some(checked) = fill.in_union_base {
            self.in_union_base = checked;
        }
        if let Some(text) = fill.reason {
            self.reason
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        self.errors.clear();
        self.rejected.clear();
        self.problem = None;
        cx.notify();
    }

    /// 按员工编号选中这些人（界面测试用；不在选项里的忽略）。
    pub fn set_people(
        &mut self,
        people: &[EmployeeId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let values: Vec<String> = people
            .iter()
            .map(|employee| employee.0.to_string())
            .collect();
        self.people_pick.set_values(&values, window, cx);
        // 程序改选中不发事件：盯着实体的那一份"上一次看到的选中"也更新，它到时才不会当成人改了选中
        self.seen_people = self.people_pick.values(cx);
        self.people_edited(cx);
    }

    /// 改多选框搜索框里的字（界面测试用）：和在搜索框里打字走的是同一个状态，下拉按它筛。
    pub fn filter_people(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.people_pick
            .entity()
            .update(cx, |state, cx| state.set_query(text, window, cx));
    }

    /// 按工号对出多选框里的哪一个人（服务层拒绝时给的 `field` 是工号）。
    fn employee_of(&self, employee_no: &str) -> Option<EmployeeId> {
        self.people
            .iter()
            .find(|(_, number)| number == employee_no)
            .map(|(id, _)| *id)
    }

    /// 界面查出来的问题写回表单：画在字段下面，光标送到第一个出错的字段。
    pub fn set_errors(
        &mut self,
        errors: FieldProblems,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let first = errors.first().map(|(field, _)| *field);
        self.errors = errors;
        self.focus_field(first, window, cx);
        cx.notify();
    }

    /// 服务层拒绝了。`field` 是栏目的（金额、名目、原因……）照字段写回；是工号（整批登记被拒，每条的文字带着
    /// "某（工号）："）的人逐条记下、从选中里去掉，其余的人仍选着。对话框不关。
    pub fn set_issues(
        &mut self,
        errors: Vec<DomainError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut remaining = self.people_pick.values(cx);
        let mut rejected: Vec<(String, String)> = Vec::new();
        let mut field_errors = FieldProblems::new();
        let mut other: Option<String> = None;
        for error in errors {
            match error.field {
                // 档案找不到的人没有工号，这一条指不到人：话里已经写着"员工编号 N"
                Some(FIELD_PEOPLE) => rejected.push((String::new(), error.message)),
                Some(FIELD_EMPLOYEE) => field_errors.push((PEOPLE_FIELD, error.message)),
                Some(FIELD_AMOUNT) => field_errors.push((AMOUNT_FIELD, error.message)),
                Some(FIELD_TAX_METHOD) => field_errors.push((TAX_METHOD_FIELD, error.message)),
                Some(FIELD_CATEGORY) => field_errors.push((CATEGORY_FIELD, error.message)),
                Some(FIELD_ORIGIN_PERIOD) => field_errors.push((ORIGIN_FIELD, error.message)),
                Some(FIELD_REASON) => field_errors.push((REASON_FIELD, error.message)),
                // 整批登记被拒：每一条的 field 是那个人的工号
                Some(number) => {
                    let code = self
                        .employee_of(number)
                        .map(|employee| employee.0.to_string());
                    match code {
                        Some(code) if remaining.contains(&code) => {
                            remaining.retain(|kept| *kept != code);
                            rejected.push((number.to_string(), error.message));
                        }
                        _ => rejected.push((number.to_string(), error.message)),
                    }
                }
                None => other = Some(error.message),
            }
        }
        if !rejected.is_empty() {
            // 被拒的人从选中里去掉。程序改选中不发事件：盯着实体的那一份"上一次看到的选中"也更新，
            // 观察者到时不会当成人改了选中、把刚写上的说明清掉
            self.people_pick.set_values(&remaining, window, cx);
            self.seen_people = self.people_pick.values(cx);
        }
        let first = if rejected.is_empty() {
            field_errors.first().map(|(field, _)| *field)
        } else {
            Some(PEOPLE_FIELD)
        };
        self.rejected = rejected;
        self.errors = field_errors;
        self.problem = other;
        self.focus_field(first, window, cx);
        cx.notify();
    }

    /// 服务层的其他拒绝（不属于哪个字段）：画在表单最下面。
    pub fn set_problem(&mut self, text: String, cx: &mut Context<Self>) {
        self.problem = Some(text);
        cx.notify();
    }

    /// 开始 / 结束后台登记：确认键禁用并画转圈。
    pub fn set_saving(&mut self, saving: bool, cx: &mut Context<Self>) {
        self.saving = saving;
        cx.notify();
    }

    /// 把光标送到出问题的那一栏。
    fn focus_field(
        &mut self,
        field: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match field {
            Some(PEOPLE_FIELD) => self.people_pick.focus(window, cx),
            Some(AMOUNT_FIELD) => self.amount.update(cx, |input, cx| input.focus(window, cx)),
            Some(REASON_FIELD) => self.reason.update(cx, |input, cx| input.focus(window, cx)),
            Some(TAX_METHOD_FIELD) => self
                .tax_method
                .entity()
                .update(cx, |state, cx| state.focus(window, cx)),
            Some(CATEGORY_FIELD) => self
                .category
                .entity()
                .update(cx, |state, cx| state.focus(window, cx)),
            Some(ORIGIN_FIELD) => self
                .origin
                .entity()
                .update(cx, |state, cx| state.focus(window, cx)),
            _ => {}
        }
    }

    /// 种类或计税方式改了：名目、原月份的选项跟着换，它们上面上一次的提示不再成立。
    fn choice_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_options(window, cx);
        for field in [TAX_METHOD_FIELD, CATEGORY_FIELD, ORIGIN_FIELD] {
            self.clear_error(field, cx);
        }
        cx.notify();
    }

    /// 金额、原因的内容改了：清掉这一栏上一次的提示。只认内容改动，光标移进移出不算。
    fn input_changed(&mut self, field: &'static str, event: &InputEvent, cx: &mut Context<Self>) {
        if content_changed(event) {
            self.clear_error(field, cx);
        }
    }

    /// 盯着多选框的实体：选中和上一次看到的不一样，才是人改了选中（打开、关闭下拉它也会通知）。
    fn people_changed(&mut self, cx: &mut Context<Self>) {
        let now = self.people_pick.values(cx);
        if now != self.seen_people {
            self.seen_people = now;
            self.people_edited(cx);
        }
    }

    /// 选中变了：上一次被拒的人不再成立（改好再点一次"登记"）。
    fn people_edited(&mut self, cx: &mut Context<Self>) {
        self.rejected.clear();
        self.clear_error(PEOPLE_FIELD, cx);
        cx.notify();
    }

    fn people_event(&mut self, event: &ComboboxEvent<SearchableVec<String>>) {
        if let ComboboxEvent::Change(values) = event {
            self.last_people_event.clone_from(values);
        }
    }

    fn clear_error(&mut self, field: &'static str, cx: &mut Context<Self>) {
        let before = self.errors.len();
        self.errors.retain(|(found, _)| *found != field);
        if self.errors.len() != before {
            cx.notify();
        }
    }

    fn set_in_gross(&mut self, checked: bool, cx: &mut Context<Self>) {
        self.in_gross = checked;
        cx.notify();
    }

    fn set_in_union_base(&mut self, checked: bool, cx: &mut Context<Self>) {
        self.in_union_base = checked;
        cx.notify();
    }
}

/// 存库的金额（正数，"分"）摆成编辑框里的原文：不带千分位的 `1234.56`。
fn plain_cents(cents: u64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

impl Render for AdjustForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let kind = self.chosen_kind(cx);
        let untaxed = is_untaxed(kind, self.chosen_tax_method(cx));
        let editing = self.editing.is_some();
        let people = self.selected_people(cx).len();
        let origin_month = self
            .chosen_origin(cx)
            .and_then(|id| self.origins.iter().find(|origin| origin.id == id))
            .map(|origin| origin.month);
        // 说明随种类、名目、选了几个人变：绘制时现算
        let note = note_text(kind, editing, people, origin_month);
        let hint = amount_hint(kind, self.chosen_category(cx));
        let amount_error = self.problem(AMOUNT_FIELD).map(str::to_string);
        let tax_error = self.problem(TAX_METHOD_FIELD).map(str::to_string);
        let category_error = self.problem(CATEGORY_FIELD).map(str::to_string);
        let origin_error = self.problem(ORIGIN_FIELD).map(str::to_string);
        let reason_error = self.problem(REASON_FIELD).map(str::to_string);
        let rejected = self.rejected.clone();
        // 整批被拒时逐条列原因，这一栏自己的出错说明不画
        let people_error = if rejected.is_empty() {
            self.problem(PEOPLE_FIELD).map(str::to_string)
        } else {
            None
        };
        let footer = PEOPLE_FOOTER.clone();

        let people_field = pick_many_field(
            PEOPLE_FIELD,
            "人员",
            &self.people_pick,
            true,
            editing,
            None,
            Some(&footer),
        )
        .col_span(2)
        .description_fn(move |_, cx| people_description(&rejected, people_error.as_deref(), cx));
        let amount_field = field()
            .label("金额（元）")
            .required(true)
            .child(text_input(
                &self.amount,
                AMOUNT_FIELD,
                amount_error.is_some(),
                cx,
            ))
            .description_fn(move |_, cx| match &amount_error {
                Some(text) => field_problem(AMOUNT_FIELD, text, cx),
                None => div()
                    .id(AMOUNT_HINT_LINE)
                    .test_support()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(text_line(hint))
                    .into_any_element(),
            });
        let tax_method_field = if kind == AdjustmentKind::TaxDifference {
            // 税款差额固定不计税：一行只读的说明，下拉不画
            field().label("计税方式").required(true).child(
                div()
                    .id(TAX_METHOD_FIXED_LINE)
                    .test_support()
                    .w_full()
                    .h(CONTROL_HEIGHT)
                    .v_flex()
                    .justify_center()
                    .child(text_line("税款差额不计税")),
            )
        } else {
            choice_with_problem(
                TAX_METHOD_FIELD,
                "计税方式",
                &self.tax_method,
                tax_error.as_deref(),
            )
        };

        let mut form = Form::new()
            .columns(2)
            .child(choice_with_problem(
                KIND_FIELD,
                "种类",
                &self.kind,
                self.problem(KIND_FIELD),
            ))
            .child(tax_method_field)
            .child(people_field)
            .child(amount_field);
        // 名目、原月份、两个勾选显示或隐藏靠 `Form` 的子元素按条件加
        if untaxed {
            form = form.child(choice_with_problem(
                CATEGORY_FIELD,
                "名目",
                &self.category,
                category_error.as_deref(),
            ));
        }
        if kind != AdjustmentKind::OneOff {
            form = form.child(choice_with_problem(
                ORIGIN_FIELD,
                "原月份",
                &self.origin,
                origin_error.as_deref(),
            ));
        }
        if !untaxed {
            let toggle_gross =
                cx.listener(|this, checked: &bool, _, cx| this.set_in_gross(*checked, cx));
            let toggle_union =
                cx.listener(|this, checked: &bool, _, cx| this.set_in_union_base(*checked, cx));
            form = form
                .child(
                    field()
                        .child(
                            Checkbox::new(IN_GROSS_FIELD)
                                .label("计入应发工资")
                                .checked(self.in_gross)
                                .on_click(toggle_gross),
                        )
                        .description(IN_GROSS_NOTE)
                        // 两个勾选从左边一栏起排成一行（上面一行只剩一个格子时，不然一个在上、一个在下）
                        .col_start(1),
                )
                .child(
                    field()
                        .child(
                            Checkbox::new(IN_UNION_FIELD)
                                .label("计入工会经费基数")
                                .checked(self.in_union_base)
                                .on_click(toggle_union),
                        )
                        .description(UNION_BASE_NOTE),
                );
        }
        let reason_field = field()
            .label("原因")
            .required(true)
            // 组件库的 `Textarea` 没有改编号的方法：外面套一层带编号的容器
            .child(
                div()
                    .id(REASON_FIELD)
                    .test_support()
                    .child(Textarea::new(&self.reason).h(px(76.))),
            )
            .description_fn(move |_, cx| match &reason_error {
                Some(text) => field_problem(REASON_FIELD, text, cx),
                None => div().into_any_element(),
            })
            .col_span(2);
        form = form.child(reason_field);

        let form_problem = self
            .problem
            .as_deref()
            .map(|text| red_line(FORM_PROBLEM_LINE, text, cx));
        // 内容区的高度上限：窗口高度扣掉对话框的标题栏、边距和下面按钮那一行
        let body_max = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT + FORM_BUTTONS_HEIGHT);
        let cancel = standard_button("adjust-form-cancel")
            .label("取消")
            .disabled(self.saving)
            .on_click(to_page(&self.page, PayrollPage::close_adjust_form));
        let save = standard_button("adjust-save")
            .primary()
            .label(if editing { "保存" } else { "登记" })
            .disabled(self.saving)
            .on_click(to_page(&self.page, PayrollPage::save_adjustment_form));
        // 后台登记的那一会儿：确认键禁用并画转圈
        let save = if self.saving {
            save.child(gpui_kit::component::spinner::Spinner::new().small())
        } else {
            save
        };

        div()
            .id("adjust-form")
            .test_support()
            .w_full()
            .v_flex()
            .child(
                div()
                    .id("adjust-form-body")
                    .test_support()
                    // 高度上限写在里面的滚动容器上（包装器会把它保留到最外层）；登记测试用的编号放在外面这层
                    .child(
                        div()
                            .max_h(body_max)
                            // 表单在滚动容器里禁止收缩，否则一屏装不下时被压扁、字段被裁掉
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .v_flex()
                                    .gap_2()
                                    .p_4()
                                    .child(form)
                                    .child(
                                        div()
                                            .id(NOTE_LINE)
                                            .test_support()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(text_line(note)),
                                    )
                                    .children(form_problem),
                            )
                            // 带滚动条的滚动容器（普通 overflow_y_scroll 不画滚动条）
                            .overflow_y_scrollbar(),
                    ),
            )
            // 按钮不放进对话框的底栏：底栏不跟着视图重画，"正在登记"的转圈和禁用要跟着状态走
            .child(
                div()
                    .id("adjust-form-buttons")
                    .test_support()
                    .flex_shrink_0()
                    .h_flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .px_4()
                    .pb_4()
                    .child(cancel)
                    .child(save),
            )
    }
}

/// 打开登记 / 修改的对话框：自己拼，没有底栏（按钮在视图里，见 [`AdjustForm::render`]）。叠在清单上面。
/// 被 Esc、点遮罩或右上角的关闭按钮关掉了，由页面把它记着的那一份清掉。
pub(super) fn open_adjust_form_dialog(
    form: &Entity<AdjustForm>,
    page: &WeakEntity<PayrollPage>,
    window: &mut Window,
    cx: &mut App,
) {
    let body = form.clone();
    let dismissed = page.clone();
    let title = if form.read(cx).is_editing() {
        "修改这一笔"
    } else {
        "登记一笔"
    };
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title)
            .w(FORM_WIDTH)
            .child(body.clone())
            .on_close(to_page(&dismissed, PayrollPage::adjust_form_dismissed))
    });
}

// ===========================================================================
// 单元测试
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn month(text: &str) -> PayMonth {
        PayMonth::parse(text).expect("月份有效")
    }

    fn origin(text: &str, id: i64, status: PeriodStatus) -> OriginMonth {
        OriginMonth {
            month: month(text),
            id: PayPeriodId(id),
            status,
        }
    }

    fn codes(options: &[(String, String)]) -> Vec<&str> {
        options.iter().map(|(code, _)| code.as_str()).collect()
    }

    #[test]
    fn a_tax_difference_is_untaxed_whatever_was_chosen() {
        assert!(is_untaxed(AdjustmentKind::OneOff, Some(TaxMethod::None)));
        assert!(is_untaxed(AdjustmentKind::BackPay, Some(TaxMethod::None)));
        assert!(!is_untaxed(
            AdjustmentKind::BackPay,
            Some(TaxMethod::Merged)
        ));
        assert!(!is_untaxed(AdjustmentKind::OneOff, None));
        assert!(is_untaxed(AdjustmentKind::TaxDifference, None));
        assert!(is_untaxed(
            AdjustmentKind::TaxDifference,
            Some(TaxMethod::Merged)
        ));
    }

    #[test]
    fn the_tax_method_of_a_tax_difference_is_fixed_to_none() {
        assert_eq!(
            tax_method_of(AdjustmentKind::TaxDifference, Some(TaxMethod::Merged)),
            Some(TaxMethod::None)
        );
        assert_eq!(
            tax_method_of(AdjustmentKind::BackPay, Some(TaxMethod::Merged)),
            Some(TaxMethod::Merged)
        );
        assert_eq!(tax_method_of(AdjustmentKind::BackPay, None), None);
    }

    #[test]
    fn money_taken_back_is_handed_over_as_a_negative_number() {
        // 补扣：填 300.00，交出去 -300.00
        assert_eq!(
            signed_cents(AdjustmentKind::BackDeduct, None, 30_000),
            -30_000
        );
        // 税款差额里的"补收少扣的税款"交负数，"退还多扣的税款"交正数
        assert_eq!(
            signed_cents(
                AdjustmentKind::TaxDifference,
                Some(NoTaxCategory::CollectTax),
                5_000
            ),
            -5_000
        );
        assert_eq!(
            signed_cents(
                AdjustmentKind::TaxDifference,
                Some(NoTaxCategory::RefundTax),
                5_000
            ),
            5_000
        );
        // 一次性发放、补发照填的数交
        assert_eq!(signed_cents(AdjustmentKind::OneOff, None, 150_000), 150_000);
        assert_eq!(signed_cents(AdjustmentKind::BackPay, None, 2_000), 2_000);
        // 不大于 0 的原样交出去，由服务层按符号拒
        assert_eq!(signed_cents(AdjustmentKind::BackDeduct, None, 0), 0);
        assert_eq!(signed_cents(AdjustmentKind::BackDeduct, None, -700), -700);
    }

    #[test]
    fn a_tax_difference_only_offers_the_two_tax_categories() {
        assert_eq!(
            codes(&category_options(AdjustmentKind::OneOff)),
            ["", "reissue", "refund_tax", "collect_tax", "arrears"]
        );
        assert_eq!(
            codes(&category_options(AdjustmentKind::TaxDifference)),
            ["", "refund_tax", "collect_tax"]
        );
        // 第一项是"请选择"，没有编码
        assert_eq!(category_options(AdjustmentKind::OneOff)[0].1, "请选择");
    }

    #[test]
    fn the_tax_method_has_no_separate_option() {
        assert_eq!(codes(&tax_method_options()), ["merged", "none"]);
        assert_eq!(
            codes(&kind_options()),
            ["one_off", "back_pay", "back_deduct", "tax_difference"]
        );
    }

    #[test]
    fn origin_months_follow_the_kind() {
        let now = month("2027-03");
        let origins = [
            origin("2027-03", 30, PeriodStatus::Open),
            origin("2027-02", 20, PeriodStatus::Closed),
            origin("2027-01", 10, PeriodStatus::Open),
            origin("2026-12", 9, PeriodStatus::Voided),
            origin("2027-04", 40, PeriodStatus::Open),
        ];
        // 一次性发放：没有原月份
        assert!(origin_options(&origins, now, AdjustmentKind::OneOff, None).is_empty());
        // 补发、补扣：本月之前的各个月份都列，名称里带着状态；本月和之后的月份不列
        let back_pay: Vec<String> = origin_options(&origins, now, AdjustmentKind::BackPay, None)
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        assert_eq!(
            back_pay,
            [
                "2027-02（已封账）",
                "2027-01（编辑中）",
                "2026-12（已作废）"
            ]
        );
        // 税款差额：只列已封账的
        let difference = origin_options(&origins, now, AdjustmentKind::TaxDifference, None);
        assert_eq!(codes(&difference), ["20"]);
        // 修改一笔时它现在关联的那一项不在范围里（后来作废了）也列在最后
        let kept = origin_options(
            &origins,
            now,
            AdjustmentKind::TaxDifference,
            Some(PayPeriodId(9)),
        );
        assert_eq!(codes(&kept), ["20", "9"]);
        // 在范围里的那一项不重复列
        let kept = origin_options(
            &origins,
            now,
            AdjustmentKind::TaxDifference,
            Some(PayPeriodId(20)),
        );
        assert_eq!(codes(&kept), ["20"]);
    }

    #[test]
    fn origin_months_need_a_period_id() {
        let periods = [
            PayPeriodView {
                month: month("2027-02"),
                status: PeriodStatus::Closed,
                ..sample_period(month("2027-01"))
            },
            PayPeriodView {
                month: month("2027-01"),
                status: PeriodStatus::Open,
                ..sample_period(month("2027-01"))
            },
        ];
        let origins = origin_months(&periods, &[(month("2027-01"), PayPeriodId(11))]);
        // 取不到编号的月份不列
        assert_eq!(origins.len(), 1);
        assert_eq!(origins[0].id, PayPeriodId(11));
        assert_eq!(origins[0].month, month("2027-01"));
        let map = month_map(&origins);
        assert_eq!(map.get(&PayPeriodId(11)), Some(&month("2027-01")));
    }

    fn sample_period(month: PayMonth) -> PayPeriodView {
        let pay_date = hr_domain::dates::parse_day("2027-01-10", "date").expect("日期有效");
        PayPeriodView {
            month,
            planned_pay_date: pay_date,
            actual_pay_date: None,
            tax_period: hr_domain::pay_model::TaxPeriod::of(pay_date),
            status: PeriodStatus::Open,
            calculated_at: None,
            closed_at: String::new(),
            closed_by: String::new(),
            member_count: 0,
            void_reason: String::new(),
            voided_at: String::new(),
            voided_by: String::new(),
        }
    }

    #[test]
    fn notices_name_the_kind_and_the_month_but_never_the_amount() {
        let origin = Some(month("2026-12"));
        let many = registered_notice(
            3,
            None,
            AdjustmentKind::BackPay,
            TaxMethod::Merged,
            None,
            origin,
        );
        assert_eq!(many, "已给 3 人登记补发（并入当月），关联 2026-12");
        let one = registered_notice(
            1,
            Some("张三"),
            AdjustmentKind::BackPay,
            TaxMethod::Merged,
            None,
            origin,
        );
        assert_eq!(one, "已登记张三的补发，关联 2026-12");
        // 不计税的括号里写名目
        let untaxed = registered_notice(
            2,
            None,
            AdjustmentKind::OneOff,
            TaxMethod::None,
            Some(NoTaxCategory::Reissue),
            None,
        );
        assert_eq!(untaxed, "已给 2 人登记一次性发放（退票重发）");
        let changed = changed_notice(
            "李四",
            AdjustmentKind::BackDeduct,
            TaxMethod::None,
            Some(NoTaxCategory::Arrears),
            Some(month("2026-11")),
        );
        assert_eq!(changed, "已修改李四的补扣（补扣欠扣），关联 2026-11");
    }

    #[test]
    fn the_note_follows_the_kind() {
        assert_eq!(
            note_text(AdjustmentKind::OneOff, false, 1, None),
            "登记后这个人的代扣个人所得税、实发工资按新的数重算。"
        );
        assert_eq!(
            note_text(AdjustmentKind::OneOff, false, 3, None),
            "将给 3 人各登记一笔同样的一次性发放。登记后每个人的代扣个人所得税、实发工资按新的数重算。"
        );
        assert_eq!(
            note_text(AdjustmentKind::BackPay, true, 1, Some(month("2026-12"))),
            "保存后这个人的代扣个人所得税、实发工资按新的数重算。"
        );
        assert_eq!(
            note_text(
                AdjustmentKind::TaxDifference,
                false,
                2,
                Some(month("2026-12"))
            ),
            "将在本月给 2 人各记一笔税款差额（关联 2026 年 12 月）：钱进本月的实发工资；以后各期算个税累计时按这笔差额更正原月份的已预扣税额。"
        );
        // 原月份还没选
        assert!(
            note_text(AdjustmentKind::TaxDifference, false, 1, None).contains("（关联 原月份）")
        );
    }

    #[test]
    fn voiding_lists_what_it_touches() {
        let impact = void_impact("王五", AdjustmentKind::BackPay, Some(month("2026-12")));
        assert_eq!(impact.len(), 3);
        assert!(
            impact[0].starts_with("作废后王五的这一笔补发，关联 2026-12不再计入工资表"),
            "{}",
            impact[0]
        );
        assert!(impact[1].contains("已封账月份里的记录不能作废"));
        assert!(impact[2].contains("操作日志"));
    }

    #[test]
    fn the_amount_hint_says_to_enter_a_positive_number() {
        assert_eq!(
            amount_hint(AdjustmentKind::BackDeduct, None),
            "补扣多少，填正数"
        );
        assert_eq!(
            amount_hint(
                AdjustmentKind::TaxDifference,
                Some(NoTaxCategory::CollectTax)
            ),
            "补收多少，填正数"
        );
        assert!(
            amount_hint(
                AdjustmentKind::TaxDifference,
                Some(NoTaxCategory::RefundTax)
            )
            .starts_with("退还多少，填正数")
        );
    }

    #[test]
    fn the_list_columns_fit_inside_the_dialog() {
        // 920 宽的对话框扣掉两边各 16 的内边距是 888，铺满要留 2px 余量
        let bases = list_base_widths();
        assert_eq!(bases.len(), 9);
        let total: f32 = bases.iter().sum();
        assert!(total <= 888. - 2., "基准宽度合计 {total}");
        assert_eq!(total, 840.);
    }

    #[test]
    fn people_are_shown_with_their_number_and_department() {
        assert_eq!(
            person_title("赵六", "E1001", "财务部"),
            "赵六（E1001）· 财务部"
        );
        assert_eq!(person_title("赵六", "E1001", ""), "赵六（E1001）");
    }

    #[test]
    fn the_edit_box_shows_the_stored_amount_without_thousands_separators() {
        assert_eq!(plain_cents(123_456), "1234.56");
        assert_eq!(plain_cents(5), "0.05");
        assert_eq!(plain_cents(0), "0.00");
    }

    #[test]
    fn the_problem_lines_sit_where_the_conventions_put_them() {
        // 出错说明的外层编号就是"字段编号-problem"，和别的表单一致
        assert_eq!(
            problem_id(AMOUNT_FIELD),
            ElementId::from("adjust-amount-problem")
        );
        assert_eq!(
            problem_id(PEOPLE_FIELD),
            ElementId::from("adjust-people-problem")
        );
        assert_eq!(
            problem_id(CATEGORY_FIELD),
            ElementId::from("adjust-category-problem")
        );
        assert_eq!(
            problem_id(ORIGIN_FIELD),
            ElementId::from("adjust-origin-problem")
        );
        assert_eq!(
            problem_id(REASON_FIELD),
            ElementId::from("adjust-reason-problem")
        );
    }
}
