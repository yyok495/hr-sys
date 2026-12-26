//! 工资表页面的封账类对话框（WP24）：封账确认、更正实际发放日期、复算核对的结果（界面分册 5.6～5.8）。
//!
//! 这里不计算任何一个数。人数、合计、每一项的变化和"变化大"的标记都来自服务层的 `CloseCheck`，连说明里"变化大"的
//! 阈值文字也是它给的（`CloseCheck::change_threshold`），界面不从 `pay_rules()` 里自己推一遍；更正发放日期里的
//! "更正后税款所属期"只是"哪一天归哪一期"（`TaxPeriod::of`），不是业务计算；复算的结果原样摆出来。
//!
//! 三个对话框都是自己拼的（`window.open_dialog`），不用 `support::form_dialog`：它的页脚只有一个确认键、定了就不变，
//! 而封账确认框底部有三个按钮、确认键能不能点要跟着核对的结果和使用者写的说明变；更正发放日期的确认键在归期会变时
//! 才是实心红；复算的结果里有一张表，内容区要定高。内容区另起编号（"<对话框编号>-body"），取消按钮沿用分册 5.6
//! 给的 `dialog-cancel`。同一时刻只开一个：它们都从页面上打开，上面不再叠 `form_dialog`（更正发放日期归期会变时叠的是
//! `support::confirm` 的确认框，编号是 `ok` / `cancel`）。
//!
//! 对话框内容只管显示和收集输入；调服务层的事都在页面上（[`to_page`] 把按钮的点击交给页面）。
//!
//! 这里自己画的文字都经 [`text_line`] / [`framed_line`] 放进去：它们把这段文字登记给界面测试（组件库的文字组件都这么做，
//! 正式构建里是空操作），`tests/pay_closing_ui.rs` 才读得到"某个编号的元素里画的是什么"；`widgets` 的现成说明行读不到
//! 文字，就套一层带编号的容器，测试按外面的编号找它、文字读表单的状态。

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::description_list::DescriptionList;
use gpui_kit::component::dialog::{DialogFooter, DialogId};
use gpui_kit::component::form::{Form, field};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::table::TableState;
use gpui_kit::component::{ActiveTheme, Colorize as _, Disableable, Icon, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, ElementId, Entity, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, SharedString, Styled, TestSupportExt, WeakEntity,
    Window, div, px,
};
// 把画出来的文字登记给界面测试（组件库的文字组件都这么做；正式构建里是空操作）
use gpui_kit::base::TestTextExt as _;

use hr_app::pay::view::{
    CloseCheck, CloseReport, MonthTotals, PayPeriodView, PayWarningView, ReplayReport,
    TotalChangeRow, WarningKind,
};
use hr_domain::civil::Date;
use hr_domain::money::format_cents;
use hr_domain::pay_model::{PayMonth, PeriodStatus, TaxPeriod};

use crate::grid::{self, GridCell, GridColumn, GridTable};
use crate::metrics::{standard_button, standard_input};
use crate::support::{DateFieldState, FormReader, content_changed, date_field, problem_id};
use crate::widgets;

use super::PayrollPage;
use super::view::month_title;

/// 对话框的标题栏、底部按钮和上下边距合起来大约占这么多像素；自己拼的对话框，内容区的高度上限从窗口高度里扣
/// （和 `support::form_dialog` 里的是同一个约数）。
const DIALOG_CHROME_HEIGHT: f32 = 180.;
/// 封账确认框的宽（界面分册 5.6）。
const CLOSE_WIDTH: Pixels = px(720.);
/// 更正实际发放日期对话框的宽（界面分册 5.7）。
const PAYDATE_WIDTH: Pixels = px(560.);
/// 复算结果对话框的宽和内容区的高度（界面分册 5.8）。
const REPLAY_WIDTH: Pixels = px(860.);
const REPLAY_BODY_HEIGHT: Pixels = px(400.);

/// "没有扣缴端税额"那一条原因里固定会出现的几个字：服务层对这一种只发一条，文字里带着它
/// （`pay/closing.rs` 的 `close_check_in` 第 5 条）。确认框靠它在这一条后面跟一句怎么解开。
const NO_AGENT_TAX_MARK: &str = "没有录入扣缴端税额";
/// 封账说明下面的那一句（界面分册 5.6）。
const NOTE_HINT: &str = "确实没法在封账前拿到扣缴端的数时，在这里写明原因（例如扣缴端导不出）；事后核对出来的差异，\
     在之后的月份做补发或补扣——其中税额的差异记成一笔「税款差额」。";
/// 封账确认框最上面的警示行（二期方案 5.6；默认口径问题 14、28）。
const CLOSE_WARNING: &str = "封账后这个月的工资表、名单、补差记录都不能再改，也没有「解除封账」；发现错误只能在之后的月份补发或补扣。";
/// "没有扣缴端税额"那一条后面跟的怎么解开（界面分册 5.6）。
const UNLOCK_HINT: &str = "确实拿不到扣缴端的数，就在封账说明里写明原因。";
/// "去封 ×× 月"旁边的一句（界面分册 5.6）。
const GO_NOTE: &str = "封完之后回到本月，重新点「封账…」核对。";

/// 不计发的人最多列几个名字，多的写"等 N 人"。
const NOT_INCLUDED_SHOWN: usize = 5;

/// 封账确认框里，"本月""上个月"两栏的宽度和"变化"一栏的宽度（像素）；项目一栏拿剩下的宽度。
const TOTAL_COLUMN_WIDTH: Pixels = px(128.);
const CHANGE_COLUMN_WIDTH: Pixels = px(150.);

/// 界面自己查出来的表单问题：字段编号和原因（写回表单、画在字段下面）。
type FieldProblems = Vec<(&'static str, String)>;

/// 把对话框里按钮的点击交给页面去做（服务层只有页面拿着；写法同 `dialogs::to_page`）。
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

// ===========================================================================
// 纯函数：拼句子（都不用开窗口，有单元测试）
// ===========================================================================

/// 人数那一条（界面分册 5.6）："本月：名单 34 人，其中计发 32 人"；有可对比的上个月时接"；上个月：……"。
pub(super) fn people_line(this: &MonthTotals, previous: Option<&MonthTotals>) -> String {
    let mut text = format!(
        "本月：名单 {} 人，其中计发 {} 人",
        this.member_count, this.included_count
    );
    if let Some(last) = previous {
        text.push_str(&format!(
            "；上个月：名单 {} 人，其中计发 {} 人",
            last.member_count, last.included_count
        ));
    }
    text
}

/// "上次计算"那一条：取时间文字里的"月-日 时:分"（同一期页头说明行的写法），没算过时写明。
pub(super) fn calculated_text(calculated_at: Option<&str>) -> String {
    calculated_at.map_or_else(
        || "还没有计算过".to_string(),
        |at| format!("上次计算 {}", at.get(5..16).unwrap_or(at)),
    )
}

/// "不计发 N 人：某（原因）、某（原因）"；超过 5 个只列 5 个再写"等 N 人"。没有不计发的人时是 `None`。
pub(super) fn not_included_text(people: &[(String, String)]) -> Option<String> {
    if people.is_empty() {
        return None;
    }
    let mut names: Vec<String> = people
        .iter()
        .take(NOT_INCLUDED_SHOWN)
        .map(|(name, reason)| {
            if reason.is_empty() {
                name.clone()
            } else {
                format!("{name}（{reason}）")
            }
        })
        .collect();
    if people.len() > NOT_INCLUDED_SHOWN {
        names.push(format!("等 {} 人", people.len()));
    }
    Some(format!("不计发 {} 人：{}", people.len(), names.join("、")))
}

/// 金额带上正负号：正数前面加"+"，负数和 0 就是 `format_cents` 的样子。
fn signed_cents(cents: i64) -> String {
    if cents > 0 {
        format!("+{}", format_cents(cents))
    } else {
        format_cents(cents)
    }
}

/// 并排合计里"上个月""变化"两栏的文字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChangeCells {
    pub last: String,
    pub change: String,
}

/// 一项对比的两栏（界面分册 5.6）：上个月没有这一项时两栏都是"上月无"；上个月是 0 时变化只写金额、比例写"—"；
/// 否则变化是带正负号的金额后面跟服务层给的比例文字——比例只说幅度，正负号取自金额的，金额没变就不带。
pub(super) fn change_cells(row: &TotalChangeRow) -> ChangeCells {
    let Some(last) = row.last_cents else {
        return ChangeCells {
            last: "上月无".to_string(),
            change: "上月无".to_string(),
        };
    };
    let Some(change) = row.change_cents else {
        return ChangeCells {
            last: format_cents(last),
            change: "—".to_string(),
        };
    };
    let ratio = row.change_ratio.as_ref().map_or_else(
        || "—".to_string(),
        |ratio| {
            let sign = match change.signum() {
                1 => "+",
                -1 => "-",
                _ => "",
            };
            format!("{sign}{ratio}")
        },
    );
    ChangeCells {
        last: format_cents(last),
        change: format!("{} {ratio}", signed_cents(change)),
    }
}

/// 并排合计下面的一句说明（界面分册 5.6）。阈值文字直接用服务层给的那一个，界面不自己推；整月算不出来、
/// 取不到阈值时不写那一句（`notable` 这时全是"否"，没有可解释的标黄）。
pub(super) fn totals_note(has_previous: bool, threshold: Option<&str>) -> Option<String> {
    if !has_previous {
        return Some("上个月没有可对比的工资表。".to_string());
    }
    threshold.map(|threshold| {
        format!(
            "标黄的行本月比上个月的变化不小于「工资规则 › 封账对比时\"变化大\"的阈值」（{threshold}）。"
        )
    })
}

/// 实发为负的一行里的两样：金额（负数，前面是减号）和"填没填处理说明"。
pub(super) fn negative_parts(row: &PayWarningView) -> (String, bool) {
    let amount = row.net_cents.map_or_else(String::new, |net| {
        format!("−{}", format_cents(net.saturating_abs()))
    });
    (amount, !row.negative_note.trim().is_empty())
}

/// "没有录入扣缴端税额"那一条原因排在第几行。服务层只在本月是它的税款所属期里最后一笔时才查这一条，所以人数
/// （`without_agent_tax`）是 0 就一定没有；人数大于 0 时那一条的文字里固定带着 [`NO_AGENT_TAX_MARK`]。确认框要在
/// 这一条后面跟一句怎么解开，靠它认出这一条；认不出（`None`）时那句画在整个清单的后面，不会丢。
pub(super) fn no_agent_tax_index(blockers: &[String], without_agent_tax: usize) -> Option<usize> {
    if without_agent_tax == 0 {
        return None;
    }
    blockers
        .iter()
        .position(|text| text.contains(NO_AGENT_TAX_MARK))
}

/// 复算里和封账时存的对不上的人数（快照的行数减去一致的人数）。
pub(super) fn unmatched_of(report: &ReplayReport) -> usize {
    report.rows.saturating_sub(report.matched)
}

/// 复算结果对话框最上面那句警示（界面分册 5.8）。
pub(super) fn replay_warning(report: &ReplayReport) -> String {
    format!(
        "有 {} 人的结果和封账时存的不一样。请把这份结果交给维护人员核对，不要改动已封账月份的数据。",
        unmatched_of(report)
    )
}

/// 整行的问题（解码失败、只差计不计发或备注这类）在表里没有条目。有这种说明、而且对不上的人比表里列出来的人多时，
/// 表上面加一句把他们指向表下面的说明。
pub(super) fn replay_extra(report: &ReplayReport) -> Option<String> {
    if report.notes.is_empty() {
        return None;
    }
    let listed = report
        .mismatches
        .iter()
        .map(|row| row.employee_no.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let unlisted = unmatched_of(report).saturating_sub(listed);
    Some(if unlisted > 0 {
        format!(
            "对不上的 {} 人里，有 {unlisted} 人的问题不在表里，见表下面的说明。",
            unmatched_of(report)
        )
    } else {
        "表下面另有说明。".to_string()
    })
}

/// 复算结果对话框里"几人一致、几人不一致"的那一句（总纲 WP24："复算核对"显示几人一致、几人不一致）。
/// 两个数都是服务层给的：快照的行数是一人一行，一致的是 `matched`，其余对不上（含整行解不开的）。
pub(super) fn replay_summary(report: &ReplayReport) -> String {
    format!(
        "共 {} 人：{} 人一致，{} 人不一致。",
        report.rows,
        report.matched,
        unmatched_of(report)
    )
}

/// 复算结果的表：工号、姓名、项目、封账时的数、重算的数（都是服务层给的名字和数）。
/// 各列基准宽度的合计必须不超过表格的宽度（对话框宽减去组件库给对话框的四边内边距、表单自己的内边距和边框，
/// 见单元测试 `the_replay_columns_fit_the_dialog_without_scrolling`）：超了表底就会多出一条横向滚动条。
fn replay_columns() -> Vec<GridColumn> {
    vec![
        GridColumn::new("employee_no", "工号", 92.),
        GridColumn::new("name", "姓名", 80.),
        GridColumn::new("item", "项目", 240.),
        GridColumn::right("stored", "封账时的数", 170.),
        GridColumn::right("replayed", "重算的数", 170.),
    ]
}

/// 复算结果表的行（界面分册 5.8）。
pub(super) fn replay_rows(report: &ReplayReport) -> Vec<Vec<GridCell>> {
    report
        .mismatches
        .iter()
        .map(|row| {
            vec![
                GridCell::text(row.employee_no.clone()),
                GridCell::text(row.name.clone()),
                GridCell::text(row.item_label.clone()),
                GridCell::Number(format_cents(row.stored_cents)),
                GridCell::Number(format_cents(row.replayed_cents)),
            ]
        })
        .collect()
}

/// 更正实际发放日期对话框里的说明行（界面分册 5.7）。"更正后税款所属期"是哪一天归哪一期的归属，不是业务计算；
/// 还没填、或者填的认不出时只说"填了才算"；归期变了才写后半句。
pub(super) fn paydate_note(current: TaxPeriod, after: Option<TaxPeriod>) -> String {
    match after {
        None => "填上实际发放日期后，这里写出更正后的税款所属期。金额不变、不重算。".to_string(),
        Some(after) if after == current => format!(
            "更正后税款所属期不变（{}）。金额不变、不重算。",
            current.display()
        ),
        Some(after) => format!(
            "更正后税款所属期：{}（原 {}）。金额不变、不重算；归期变了会影响个税的累计，差额在之后的月份退还或补收。",
            after.display(),
            current.display()
        ),
    }
}

/// 归期会变时，点"确认更正"先过的那道确认框里逐条列的影响范围（界面分册 5.7；服务分册 4.8 要求写明"原来填的
/// 税款所属期被覆盖"）。第一条是最要紧的话。
pub(super) fn paydate_impact(current: TaxPeriod, after: TaxPeriod) -> Vec<String> {
    vec![
        format!(
            "税款所属期会从 {} 变成 {}；归期变了会影响个税的累计，差额在之后的月份退还或补收。",
            current.display(),
            after.display()
        ),
        "新的税款所属期按新日期带出，原来填的那个（不论是带出来的还是手工改过的）被覆盖。"
            .to_string(),
        "金额不变、不重算；每一行的快照附录里记下这次更正；记进操作日志。".to_string(),
    ]
}

/// 封账成功后的通知（界面分册 5.6）：哪个月、名单几人、计发几人、计划哪天发放（封账时填的日期才是定稿）。
/// 不写金额（通知和日志一个口径，界面分册第七章第 14 条）。
///
/// 通知条的文字在无头测试里读不到（组件库的 `Notification` 没有读文字的公开方法），句子在这里盯住；
/// "确实弹出来了"靠真实窗口截图核对（界面分册 6.5）。
pub(super) fn closed_notice(report: &CloseReport) -> String {
    format!(
        "已封账 {}工资表：名单 {} 人，计发 {} 人，计划 {} 发放",
        month_title(report.month),
        report.member_count,
        report.included_count,
        report.planned_pay_date
    )
}

/// 封账时填的发放日期不在税款所属期那一个月时的提醒（界面分册 5.6；`CloseReport.tax_period_matches_pay_date` 为假）。
pub(super) const PAY_DATE_OUTSIDE_TAX_PERIOD: &str = "税款所属期和发放日期不在同一个月，请核对";

/// 复算全部一致时的成功通知（界面分册 5.8）：几人全部一致（快照一人一行，含不计发的人）。
pub(super) fn replay_matched_notice(report: &ReplayReport) -> String {
    format!(
        "复算 {}工资表：{} 人全部一致",
        month_title(report.month),
        report.rows
    )
}

/// 更正实际发放日期写成、服务层没有带回要说明的话（归期没变）时的成功通知（界面分册 5.7）；归期变了时以服务层
/// 给的那句为准，用提醒通知弹出来。
pub(super) fn paydate_corrected_notice(month: PayMonth, actual: Date) -> String {
    format!(
        "已更正 {}工资表的实际发放日期：{actual}",
        month_title(month)
    )
}

// ===========================================================================
// 封账确认（界面分册 5.6）
// ===========================================================================

/// 上个月还在编辑中时人数旁边的那句（`MonthTotals.status`，界面分册 5.6）。
const PREVIOUS_OPEN_HINT: &str = "上个月还没封账，数字还会变。";
/// 并排合计的表头。
const TOTALS_HEAD: [&str; 4] = ["项目", "本月", "上个月", "变化"];

/// 该写封账说明而没写时的提示（界面分册 5.6 的 `close-note`）。
fn note_required_problem(without_agent_tax: usize) -> String {
    format!("有 {without_agent_tax} 人没有扣缴端的数，请写明原因才能封账")
}

/// 封账确认框里"事实"一块要用的东西：打开对话框时从页面数据和服务层取好，核对在后台做的时候先摆着。
#[derive(Debug, Clone)]
pub struct CloseFacts {
    /// 哪个月。
    pub month: PayMonth,
    /// 这个月现在的税款所属期。
    pub tax_period: TaxPeriod,
    /// 月份上记的计划发放日期（封账时填的才是定稿；它也是日期栏的初值）。
    pub planned_pay_date: Date,
    /// 最近一次计算的时间（`YYYY-MM-DD HH:MM:SS`）；没算过是 `None`。
    pub calculated_at: Option<String>,
    /// 当前操作人（封账之后记在月份上的那一个）。
    pub operator: String,
    /// 本月不计发的人：（姓名，原因名称）。原因名称是服务层翻好的。
    pub not_included: Vec<(String, String)>,
}

/// 封账前的核对做到了哪一步。
#[derive(Debug, Clone)]
enum CheckState {
    /// 正在后台核对（把整月干跑一遍计算，要一会儿）。
    Checking,
    /// 核对完成。
    Ready(Box<CloseCheck>),
    /// 核对没做成（月份已经不是编辑中的了……），带着原因。
    Failed(String),
}

/// 封账确认框的内容（界面分册 5.6）。从上到下：警示行；核对做完之后是事实、不计发的人、本月和上个月并排的合计、
/// 实发为负的行、拦住的原因（和"去封 ×× 月"）、计划发放日期和封账说明两个字段。核对在后台做，做完之前只有一行
/// "正在核对…"。
///
/// 确认键能不能点（[`Self::can_confirm`]）：没有拦住的原因，或者只拦着"没有扣缴端税额"这一条、并且封账说明已经写了；
/// 其余任何一条在，确认键都是灰的。按钮、标题在对话框上（[`open_close_dialog`]），点按钮的事交给页面。
pub struct CloseForm {
    page: WeakEntity<PayrollPage>,
    facts: CloseFacts,
    state: CheckState,
    /// 点"确认封账"时服务层又查出来的拦住的原因（封账前的检查和封账本身用同一段代码，中间数据可能变了），
    /// 和核对的结果合并显示；重新核对之后以新的结果为准。
    later_blockers: Vec<String>,
    pay_date: Entity<DateFieldState>,
    /// 上一次看到的计划发放日期栏里的文字：从日历里选中是程序填值、不发输入框的事件，只能盯着栏的实体比文字
    /// （同一期新建月份对话框的做法）。
    seen_pay_date: String,
    note: Entity<TextareaState>,
    /// 界面自己查出来的问题：字段编号和原因。
    errors: FieldProblems,
    /// 不属于哪个字段的问题（服务层拒绝时的话），写在表单最下面。
    problem: Option<String>,
    /// 正在后台封账（点了"确认封账"之后）：按钮都先禁用，免得封两遍。
    closing: bool,
}

/// 一行文字。测试构建里把这段文字登记给测试框架（组件库的文字组件都这么做，普通文字默认不登记），界面测试才读得到
/// "画出来了什么"；正式构建里就是一个装着文字的容器，不多占一层。
fn text_line(text: impl Into<SharedString>) -> impl IntoElement {
    let text: SharedString = text.into();
    div().child(text.clone()).test_text(text)
}

/// 带样式的文字：`style` 是没带编号的容器，样式写在它上面。
fn styled_text(style: Div, text: String) -> impl IntoElement {
    style.child(text.clone()).test_text(text)
}

/// 一条现成的说明行（`widgets` 的红字、提示、警示）外面套一层带编号的容器：说明行自己的编号在里面（"`id`-line"），
/// 测试按外面的编号找它、读它的文字（文字在说明行画之前登记，记在外面的编号下）。
fn framed_line(id: impl Into<ElementId>, line: impl IntoElement, text: &str) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .flex_shrink_0()
        .child(line.into_any_element().test_text(text.to_string()))
        .into_any_element()
}

/// 当场画好的一行红字说明（`problem_line` 放进 `when_some` 的闭包里会被判成借用了闭包的参数，
/// AGENTS.md 第 10 节；所以先画好、交出去的是画好的元素）。
fn red_line(id: &'static str, text: &str, cx: &App) -> AnyElement {
    framed_line(
        id,
        widgets::problem_line(ElementId::from(format!("{id}-line")), text, cx),
        text,
    )
}

impl CloseForm {
    /// `facts` 是打开对话框时取好的事实；核对由页面放在后台做（`PayrollPage::open_close`）。
    pub fn new(
        page: WeakEntity<PayrollPage>,
        facts: CloseFacts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pay_date_text = facts.planned_pay_date.to_string();
        let pay_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(pay_date_text.clone())
                .placeholder("YYYY-MM-DD")
        });
        let pay_date = cx.new(|_| DateFieldState::wrap(pay_input.clone()));
        // 在栏里打字：输入框的事件。只认内容改动，光标移进、移出不清提示（见 support::content_changed）
        cx.subscribe_in(&pay_input, window, |this, _, event: &InputEvent, _, cx| {
            if content_changed(event) {
                this.pay_date_edited(cx);
            }
        })
        .detach();
        // 从日历里选中：程序填值，不发输入框的事件，但栏的实体会通知——打开、关闭日历也会，所以要靠比文字
        cx.observe_in(&pay_date, window, |this, _, _, cx| this.pay_date_edited(cx))
            .detach();
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("可以留空；确实拿不到扣缴端的数时，在这里写明原因")
        });
        // 说明一改，确认键能不能点可能跟着变（只拦着"没有扣缴端税额"时）：每次改动都让对话框重画
        cx.subscribe_in(&note, window, |this, _, event: &InputEvent, _, cx| {
            if content_changed(event) {
                this.edited(cx);
            }
        })
        .detach();
        Self {
            page,
            facts,
            state: CheckState::Checking,
            later_blockers: Vec::new(),
            pay_date,
            seen_pay_date: pay_date_text,
            note,
            errors: Vec::new(),
            problem: None,
            closing: false,
        }
    }

    /// 哪个月。
    pub fn month(&self) -> PayMonth {
        self.facts.month
    }

    /// 核对的结果（做完之后才有）。
    pub fn check(&self) -> Option<&CloseCheck> {
        match &self.state {
            CheckState::Ready(check) => Some(check),
            _ => None,
        }
    }

    /// 核对没做成的原因。
    pub fn failure(&self) -> Option<&str> {
        match &self.state {
            CheckState::Failed(text) => Some(text),
            _ => None,
        }
    }

    /// 正在后台核对。
    pub fn is_checking(&self) -> bool {
        matches!(self.state, CheckState::Checking)
    }

    /// 正在后台封账。
    pub fn is_closing(&self) -> bool {
        self.closing
    }

    /// 后台有事在做（核对或封账）："重新核对"先禁用，免得同一个确认框同时跑两遍核对。
    ///
    /// "取消"不看它：封账前的核对只是把整月干跑一遍、什么都不写，核对的那一会儿照样可以不走——页面记着
    /// "哪个确认框还开着"，关掉之后晚到的结果直接丢掉（`PayrollPage::close_checked`）。只在封账本身进行时
    /// （[`Self::is_closing`]）"取消"才禁用：那时库正在写，等它做完再关。
    pub fn is_busy(&self) -> bool {
        self.is_checking() || self.closing
    }

    /// 退回"正在核对"（打开对话框、点"重新核对"）。已经填的日期和说明留着。
    pub fn checking(&mut self, cx: &mut Context<Self>) {
        self.state = CheckState::Checking;
        self.errors.clear();
        self.problem = None;
        cx.notify();
    }

    /// 核对做完了：摆上结果。点"确认封账"时另查出来的原因作废，以这次的结果为准。
    pub fn set_check(&mut self, check: CloseCheck, cx: &mut Context<Self>) {
        self.state = CheckState::Ready(Box::new(check));
        self.later_blockers.clear();
        self.closing = false;
        self.problem = None;
        cx.notify();
    }

    /// 核对没做成（月份已经不是编辑中的了……）。
    pub fn set_failed(&mut self, text: String, cx: &mut Context<Self>) {
        self.state = CheckState::Failed(text);
        self.closing = false;
        cx.notify();
    }

    /// 计发的人里没录扣缴端税额的人数（只在本月是它的税款所属期里最后一笔时才查，别的时候是 0）。
    pub fn without_agent_tax(&self) -> usize {
        self.check().map_or(0, |check| check.without_agent_tax)
    }

    /// 要先封账的月份（工资月份从小到大、去重），"去封 ×× 月"的按钮照它画。
    pub fn must_close_first(&self) -> &[PayMonth] {
        self.check().map_or(&[], |check| &check.must_close_first)
    }

    /// 拦住封账的原因，一条一句、能直接显示：核对给的那几条，加上点"确认封账"时服务层又查出来的（重复的不列）。
    pub fn blocker_texts(&self) -> Vec<String> {
        let mut texts: Vec<String> = self
            .check()
            .map(|check| {
                check
                    .blockers
                    .iter()
                    .map(|error| error.message.clone())
                    .collect()
            })
            .unwrap_or_default();
        for text in &self.later_blockers {
            if !texts.contains(text) {
                texts.push(text.clone());
            }
        }
        texts
    }

    /// 是不是只拦着"没有扣缴端税额"这一条（写了说明就能封）。服务层对这一种只发一条，所以"原因只有一条、而且没录
    /// 扣缴端税额的人数大于 0"就认得出它，不用去匹配文字（界面分册 5.6）。
    pub fn only_agent_tax_blocks(&self) -> bool {
        self.without_agent_tax() > 0 && self.blocker_texts().len() == 1
    }

    /// 确认键此刻能不能点：核对做完了、没在封账，并且没有拦住的原因，或者只拦着"没有扣缴端税额"而说明已经写了。
    pub fn can_confirm(&self, cx: &App) -> bool {
        if !matches!(self.state, CheckState::Ready(_)) || self.closing {
            return false;
        }
        self.blocker_texts().is_empty()
            || (self.only_agent_tax_blocks() && !self.note_text(cx).is_empty())
    }

    /// 封账说明是不是必填：有人没录扣缴端税额时才必填。
    pub fn note_required(&self) -> bool {
        self.without_agent_tax() > 0
    }

    /// 读表单（点了"确认封账"才查）：计划发放日期必填；有人没录扣缴端税额时封账说明也必填。有问题时逐项列出
    /// （字段编号、原因），由页面写回表单就地显示；没有问题时给出日期和说明（去掉首尾空白）。
    pub fn validate(&self, cx: &App) -> Result<(Date, String), FieldProblems> {
        let note = self.note_text(cx);
        let without_agent_tax = self.without_agent_tax();
        let note_missing = without_agent_tax > 0 && note.is_empty();
        match (self.read_day(cx), note_missing) {
            (Ok(pay_date), false) => Ok((pay_date, note)),
            (date, note_missing) => {
                let mut errors = date.err().unwrap_or_default();
                if note_missing {
                    errors.push(("close-note", note_required_problem(without_agent_tax)));
                }
                Err(errors)
            }
        }
    }

    /// 计划发放日期（必填）；留空或认不出来都记一条问题。
    fn read_day(&self, cx: &App) -> Result<Date, FieldProblems> {
        let mut reader = FormReader::new(cx);
        let pay_date = reader.required_day(
            self.pay_date.read(cx).input(),
            "close-pay-date",
            "计划发放日期",
        );
        if reader.errors.is_empty() {
            Ok(pay_date)
        } else {
            Err(reader.errors)
        }
    }

    /// 封账说明，去掉首尾空白。
    pub fn note_text(&self, cx: &App) -> String {
        self.note.read(cx).value().trim().to_string()
    }

    /// 把读出来的问题写回表单，光标送到第一个出错的字段上。
    pub fn set_errors(
        &mut self,
        errors: FieldProblems,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.errors = errors;
        self.problem = None;
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 点"确认封账"时服务层又查出来的拦住的原因：添进清单，对话框不关。
    pub fn add_blockers(&mut self, texts: Vec<String>, cx: &mut Context<Self>) {
        for text in texts {
            if !self.later_blockers.contains(&text) {
                self.later_blockers.push(text);
            }
        }
        self.problem = None;
        cx.notify();
    }

    /// 服务层拒绝时的话（不属于哪个字段），写在表单最下面。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.errors.clear();
        self.problem = Some(problem);
        cx.notify();
    }

    /// 开始封账（后台）：按钮都先禁用。
    pub fn start_closing(&mut self, cx: &mut Context<Self>) {
        self.closing = true;
        self.problem = None;
        cx.notify();
    }

    /// 封账没有做成（服务层拒绝）：恢复成能改的样子。
    pub fn stop_closing(&mut self, cx: &mut Context<Self>) {
        self.closing = false;
        cx.notify();
    }

    /// 光标送到第一个出错的字段上（保存失败后光标正好停在那里，输入框要保持红框）。
    fn focus_first_problem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.errors.first().map(|(field, _)| *field) {
            Some("close-pay-date") => {
                let state = self.pay_date.read(cx).input().clone();
                state.update(cx, |input, cx| input.focus(window, cx));
            }
            Some("close-note") => self.note.update(cx, |note, cx| note.focus(window, cx)),
            _ => {}
        }
    }

    /// 某几个字段的出错说明（画在字段下面用）。
    fn error(&self, fields: &[&'static str]) -> Option<String> {
        self.errors
            .iter()
            .find(|(field, _)| fields.contains(field))
            .map(|(_, problem)| problem.clone())
    }

    /// 计划发放日期栏里的文字变了（在栏里打字，或者从日历里选中）。打开、关闭日历也会走到这里，文字没变就什么都不做。
    fn pay_date_edited(&mut self, cx: &mut Context<Self>) {
        let text = self.pay_date_text(cx);
        if text == self.seen_pay_date {
            return;
        }
        self.seen_pay_date = text;
        self.edited(cx);
    }

    /// 使用者改了内容：清掉上一次的出错提示，让对话框重画（页脚的确认键跟着重算）。
    fn edited(&mut self, cx: &mut Context<Self>) {
        if !self.errors.is_empty() || self.problem.is_some() {
            self.errors.clear();
            self.problem = None;
        }
        cx.notify();
    }

    // --- 界面测试读、填 ---

    /// 计划发放日期栏里的文字。
    pub fn pay_date_text(&self, cx: &App) -> String {
        self.pay_date
            .read(cx)
            .input()
            .read(cx)
            .value()
            .trim()
            .to_string()
    }

    /// 计划发放日期此刻的出错说明（界面测试用；说明本身画在日期栏下面）。
    pub fn pay_date_problem(&self) -> Option<String> {
        self.error(&["close-pay-date"])
    }

    /// 封账说明此刻的出错说明（界面测试用）。
    pub fn note_problem(&self) -> Option<String> {
        self.error(&["close-note"])
    }

    /// 此刻写在表单最下面的问题（界面测试用）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 改计划发放日期栏里的文字（界面测试用）。程序填值既不发输入框的事件、栏的实体也不通知，
    /// 所以这里替界面把"日期改了之后"的事走一遍（和从日历里选中的结果一样）。
    pub fn set_pay_date(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.pay_date.read(cx).input().clone();
        state.update(cx, |input, cx| input.set_value(text, window, cx));
        self.pay_date_edited(cx);
    }

    /// 改封账说明（界面测试用）。程序填值不发事件，所以上一次的提示由这里清。
    pub fn set_note(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.note
            .update(cx, |note, cx| note.set_value(text, window, cx));
        self.edited(cx);
    }
}

/// "变化大"的行用的警示色文字：浅色主题下把橙色加深两成（原色在浅底上对比度不够），深色主题下本来就是浅色、直接用
/// （同一期 `grid::tinted_tag` 的做法）。
fn warning_text_color(cx: &App) -> gpui_kit::Hsla {
    let theme = cx.theme();
    if theme.is_dark() {
        theme.warning
    } else {
        theme.warning.darken(0.2)
    }
}

/// 并排合计的一行（界面分册 5.6：不用组件库的表格，每一项是一行文字）。
struct TotalRow {
    /// 这一行的元素编号；表头那一行没有。
    id: Option<ElementId>,
    label: String,
    this: String,
    /// 上个月、变化两栏：没有可对比的上个月时是 `None`，这两栏不画。
    last: Option<String>,
    change: Option<String>,
    /// "变化大"：整行警示色的浅底加警示色文字，行首一个小三角。
    notable: bool,
    /// "变化大"的行行首那个小三角的编号（`close-total-{编码}-notable`）；颜色无头测试看不到，界面测试靠它认出标黄的行。
    mark: Option<ElementId>,
    /// 是表头。
    header: bool,
}

/// 画并排合计的一行：项目拿剩下的宽度，其余各栏定宽、右对齐。
fn total_row(row: TotalRow, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let muted = theme.muted_foreground;
    let warning = warning_text_color(cx);
    let text_color = if row.header {
        muted
    } else if row.notable {
        warning
    } else {
        theme.foreground
    };
    let number = |text: String, width: Pixels| {
        styled_text(
            div()
                .w(width)
                .flex_shrink_0()
                .text_right()
                .text_color(text_color),
            text,
        )
    };
    // 行首的小三角只在"变化大"的行上有；带不带编号的两枝先各自画好（`test_support` 在测试构建里会包一层，类型不同）
    let mark: AnyElement = match row.mark {
        Some(id) => div()
            .id(id)
            .test_support()
            .w(px(16.))
            .flex_shrink_0()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .xsmall()
                    .text_color(warning),
            )
            .into_any_element(),
        None => div().w(px(16.)).flex_shrink_0().into_any_element(),
    };
    let body = div()
        .h_flex()
        .items_center()
        .gap_2()
        .px_2()
        .py(px(4.))
        .rounded(px(6.))
        .text_xs()
        .when(row.notable, |line| line.bg(theme.warning.opacity(0.12)))
        .child(mark)
        .child(styled_text(
            div().flex_1().min_w_0().text_color(text_color),
            row.label,
        ))
        .child(number(row.this, TOTAL_COLUMN_WIDTH))
        .when_some(row.last, |line, text| {
            line.child(number(text, TOTAL_COLUMN_WIDTH))
        })
        .when_some(row.change, |line, text| {
            line.child(number(text, CHANGE_COLUMN_WIDTH))
        });
    match row.id {
        Some(id) => body.id(id).test_support().into_any_element(),
        None => body.into_any_element(),
    }
}

/// 本月和上个月并排的合计（`close-totals`）：数据是 `CloseCheck.changes`，顺序照服务层给的；没有可对比的上个月时
/// 不画"上个月""变化"两栏。这里不做任何计算，只把服务层给的数摆成文字。
fn totals_block(check: &CloseCheck, cx: &App) -> AnyElement {
    let has_previous = check.previous.is_some();
    let mut block = div().id("close-totals").test_support().v_flex().gap_1();
    block = block.child(total_row(
        TotalRow {
            id: None,
            label: TOTALS_HEAD[0].to_string(),
            this: TOTALS_HEAD[1].to_string(),
            last: has_previous.then(|| TOTALS_HEAD[2].to_string()),
            change: has_previous.then(|| TOTALS_HEAD[3].to_string()),
            notable: false,
            mark: None,
            header: true,
        },
        cx,
    ));
    for row in &check.changes {
        let cells = change_cells(row);
        block = block.child(total_row(
            TotalRow {
                id: Some(ElementId::from(format!("close-total-{}", row.item_code))),
                label: row.item_label.clone(),
                this: format_cents(row.this_cents),
                last: has_previous.then(|| cells.last.clone()),
                change: has_previous.then(|| cells.change.clone()),
                notable: row.notable,
                mark: row
                    .notable
                    .then(|| ElementId::from(format!("close-total-{}-notable", row.item_code))),
                header: false,
            },
            cx,
        ));
    }
    block.into_any_element()
}

/// 实发为负的行（`close-negative`，填没填说明的都在）：一行一条。没有这样的行时是 `None`、这一块不画。
/// 已自动记欠款的行（社保个人部分工资不够扣）注明"已记欠款，单位垫付中"——那些行不用填处理说明、
/// 也不拦封账（二期第 2 步 1.4.4）；其余的行照旧写"填没填处理说明"。
fn negative_block(rows: &[PayWarningView], cx: &App) -> Option<AnyElement> {
    if rows.is_empty() {
        return None;
    }
    let warning = warning_text_color(cx);
    let danger = cx.theme().danger;
    let mut block = div()
        .id("close-negative")
        .test_support()
        .v_flex()
        .gap_1()
        .text_sm();
    for (ix, row) in rows.iter().enumerate() {
        let (amount, noted) = negative_parts(row);
        let arrears = row.kind == WarningKind::ArrearsCharged;
        let tail = if arrears {
            "已记欠款，单位垫付中"
        } else if noted {
            "已写处理说明"
        } else {
            "还没写处理说明"
        };
        block = block.child(
            div()
                .id(ElementId::from(format!("close-negative-{ix}")))
                .test_support()
                .h_flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(text_line(format!("{}（{}）：", row.name, row.employee_no)))
                .child(styled_text(div().text_color(danger), amount))
                .child(text_line("，"))
                .child(styled_text(
                    // 只有"还没写处理说明"用警示色；已记欠款、已写说明的都是交代了去向的
                    div().when(!arrears && !noted, |tail| tail.text_color(warning)),
                    tail.to_string(),
                )),
        );
    }
    Some(block.into_any_element())
}

/// "没有扣缴端税额"那一条后面跟的那句怎么解开。
fn unlock_hint_line(cx: &App) -> AnyElement {
    div()
        .id("close-unlock")
        .test_support()
        .flex_shrink_0()
        .pl(px(22.))
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text_line(UNLOCK_HINT))
        .into_any_element()
}

/// 拦住的原因（`close-blockers`）：每条一行、样子同出错说明；"没有扣缴端税额"那一条后面跟一句怎么解开；
/// 有要先封账的月份时，下面多一排"去封 ×× 月"的按钮（最早的那个是主按钮）和一句说明。没有原因时是 `None`。
///
/// `blockers` 是合并之后的全部原因（核对给的、加点"确认封账"时另查出来的）。`without_agent_tax` 大于 0 时
/// 一定要有那句怎么解开：认得出是哪一条就跟在那一条后面，认不出就跟在整个清单后面。
fn blocker_block(
    page: &WeakEntity<PayrollPage>,
    blockers: &[String],
    without_agent_tax: usize,
    must_close_first: &[PayMonth],
    closing: bool,
    cx: &App,
) -> Option<AnyElement> {
    if blockers.is_empty() {
        return None;
    }
    let muted = cx.theme().muted_foreground;
    let unlock_at = no_agent_tax_index(blockers, without_agent_tax);
    let mut lines = div().v_flex().gap_1();
    for (ix, text) in blockers.iter().enumerate() {
        let row = format!("close-blocker-{ix}");
        lines = lines.child(framed_line(
            ElementId::from(row.clone()),
            widgets::problem_line(ElementId::from(format!("{row}-line")), text, cx),
            text,
        ));
        if unlock_at == Some(ix) {
            lines = lines.child(unlock_hint_line(cx));
        }
    }
    if without_agent_tax > 0 && unlock_at.is_none() {
        lines = lines.child(unlock_hint_line(cx));
    }
    let mut block = div()
        .id("close-blockers")
        .test_support()
        .v_flex()
        .gap_2()
        .child(lines);
    if !must_close_first.is_empty() {
        let mut buttons = div().h_flex().items_center().gap_2().flex_wrap();
        for (ix, month) in must_close_first.iter().enumerate() {
            let month = *month;
            let on_click = {
                let page = page.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    if let Some(page) = page.upgrade() {
                        page.update(cx, |page, cx| page.go_close_first(month, window, cx));
                    }
                }
            };
            let button = standard_button(ElementId::from(format!("close-go-{}", month.display())))
                .label(format!("去封 {}", month.display()));
            // 同期的几笔要按工资月份的先后封：最早的那个是主按钮
            let button = if ix == 0 {
                button.primary()
            } else {
                button.secondary()
            };
            buttons = buttons.child(
                div()
                    .h_flex()
                    .child(button.disabled(closing).on_click(on_click)),
            );
        }
        block = block.child(buttons).child(
            div()
                .id("close-go-note")
                .test_support()
                .text_xs()
                .text_color(muted)
                .child(text_line(GO_NOTE)),
        );
    }
    Some(block.into_any_element())
}

/// "事实"里的一项的值（登记成测试读得到的文字，见 [`text_line`]）。
fn fact(text: String) -> gpui_kit::component::description_list::DescriptionText {
    text_line(text).into_any_element().into()
}

/// 核对做完之后的那几块（事实、不计发的人、并排的合计、实发为负的行、拦住的原因）。
fn checked_blocks(
    page: &WeakEntity<PayrollPage>,
    facts: &CloseFacts,
    check: &CloseCheck,
    blockers: &[String],
    closing: bool,
    cx: &App,
) -> Vec<AnyElement> {
    let muted = cx.theme().muted_foreground;
    let mut blocks: Vec<AnyElement> = Vec::new();
    // 2. 事实（两栏；"人数"一句话可能很长，独占一行）
    blocks.push(
        div()
            .id("close-facts")
            .test_support()
            .flex_shrink_0()
            .child(
                DescriptionList::horizontal()
                    .columns(2)
                    .label_width(px(96.))
                    .bordered(false)
                    .item("工资月份", fact(month_title(facts.month)), 1)
                    .item("税款所属期", fact(facts.tax_period.display()), 1)
                    .item(
                        "人数",
                        fact(people_line(&check.this_month, check.previous.as_ref())),
                        2,
                    )
                    .item("计划发放日期", fact(facts.planned_pay_date.to_string()), 1)
                    .item(
                        "上次计算",
                        fact(calculated_text(facts.calculated_at.as_deref())),
                        1,
                    )
                    .item("封账人", fact(facts.operator.clone()), 1),
            )
            .into_any_element(),
    );
    // 上个月还在编辑中：并排的两栏照常显示，旁边提醒一句它的数还会变
    let previous_open = check
        .previous
        .as_ref()
        .is_some_and(|last| last.status == PeriodStatus::Open);
    if previous_open {
        blocks.push(framed_line(
            "close-previous-open",
            widgets::hint_line("close-previous-open-line", PREVIOUS_OPEN_HINT, cx),
            PREVIOUS_OPEN_HINT,
        ));
    }
    // 不计发的人：使用者不用回到表格里逐个停上去就能看到全部原因
    if let Some(text) = not_included_text(&facts.not_included) {
        blocks.push(
            div()
                .id("close-not-included")
                .test_support()
                .flex_shrink_0()
                .text_sm()
                .child(text_line(text))
                .into_any_element(),
        );
    }
    // 3. 本月和上个月并排的合计
    blocks.push(totals_block(check, cx));
    if let Some(text) = totals_note(check.previous.is_some(), check.change_threshold.as_deref()) {
        blocks.push(
            div()
                .id("close-totals-note")
                .test_support()
                .flex_shrink_0()
                .text_xs()
                .text_color(muted)
                .child(text_line(text))
                .into_any_element(),
        );
    }
    // 4. 实发为负的行
    blocks.extend(negative_block(&check.negative_rows, cx));
    // 5. 拦住的原因
    blocks.extend(blocker_block(
        page,
        blockers,
        check.without_agent_tax,
        &check.must_close_first,
        closing,
        cx,
    ));
    blocks
}

impl Render for CloseForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let progress: Option<AnyElement> = self.is_checking().then(|| {
            div()
                .id("close-progress")
                .test_support()
                .flex_shrink_0()
                .h_flex()
                .items_center()
                .gap_2()
                .text_sm()
                .text_color(muted)
                .child(gpui_kit::component::spinner::Spinner::new().small())
                .child(text_line("正在核对封账前该做完的事…"))
                .into_any_element()
        });
        let failed: Option<AnyElement> = self
            .failure()
            .map(|text| red_line("close-failed", text, cx));
        // 核对做完之后才有下面那几块和两个字段（界面分册 5.6：做完之前只有一行"正在核对…"）
        let blockers = self.blocker_texts();
        let closing = self.closing;
        let checked: Option<Vec<AnyElement>> = self
            .check()
            .map(|check| checked_blocks(&self.page, &self.facts, check, &blockers, closing, cx));
        let note_error = self.error(&["close-note"]);
        let note_required = self.note_required();
        let note_field = field()
            .label("封账说明")
            .required(note_required)
            // 说明栏外面套一层带编号的容器（组件库的 `Textarea` 没有改编号的方法；同一期"实发为负"的做法）：
            // 界面测试点它、量"出错说明画在它下面"都靠这个编号
            .child(
                div()
                    .id("close-note")
                    .test_support()
                    .child(Textarea::new(&self.note).h(px(76.))),
            )
            .description_fn({
                let note_error = note_error.clone();
                move |_, cx| match &note_error {
                    Some(text) => {
                        widgets::problem_line(problem_id("close-note"), text, cx).into_any_element()
                    }
                    None => framed_line(
                        "close-note-hint",
                        widgets::hint_line("close-note-hint-line", NOTE_HINT, cx),
                        NOTE_HINT,
                    ),
                }
            });
        let pay_date_error = self.error(&["close-pay-date"]);
        let fields = checked.as_ref().map(|_| {
            div()
                .flex_shrink_0()
                .child(
                    Form::new()
                        .columns(2)
                        .child(date_field(
                            "close-pay-date",
                            "计划发放日期",
                            &self.pay_date,
                            true,
                            pay_date_error.as_deref(),
                            cx,
                        ))
                        .child(note_field),
                )
                .into_any_element()
        });
        let problem = self
            .problem
            .clone()
            .map(|text| red_line("close-problem", &text, cx));
        div()
            .id("close-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            .flex_shrink_0()
            .child(framed_line(
                "close-warning",
                widgets::warning_line("close-warning-line", CLOSE_WARNING, cx),
                CLOSE_WARNING,
            ))
            .children(progress)
            .children(failed)
            .children(checked.unwrap_or_default())
            .children(fields)
            .children(problem)
    }
}

/// 打开封账确认的对话框：自己拼。内容区限高滚动（封账确认框里没有表格），底部"取消""重新核对""确认封账"
/// （实心红；能不能点、禁不禁用，每次画的时候从表单上现读）。核对在后台做的那一会儿"取消"照常能点（关掉之后
/// 晚到的核对结果就不要了），"重新核对"和确认键灰着；封账本身在后台做的时候三个按钮都灰。Esc、点遮罩、右上角的
/// 关闭按钮也会关掉它：组件库这时会调 `on_close`，页面据此记下"确认框已经不在了"。返回对话框的编号。
pub(super) fn open_close_dialog(
    form: &Entity<CloseForm>,
    page: &WeakEntity<PayrollPage>,
    title: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let body = form.clone();
    let page = page.clone();
    let dismissed = page.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        // 每次绘制都从表单上现读：核对做没做完、封没封完、确认键此刻能不能点
        let (busy, closing, confirm_disabled) = {
            let form = body.read(cx);
            (form.is_busy(), form.is_closing(), !form.can_confirm(cx))
        };
        // 给对话框的标题、底部按钮和上下的边距留出的高度
        let body_max_height = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
        dialog
            .title(title.clone())
            .w(CLOSE_WIDTH)
            .child(
                div().id("close-form-body").test_support().child(
                    div()
                        .max_h(body_max_height)
                        // 表单在滚动容器里禁止收缩，否则一屏装不下时被压扁、字段被裁掉
                        .child(div().flex_shrink_0().child(body.clone()))
                        // 带滚动条的滚动容器（普通 overflow_y_scroll 不画滚动条）
                        .overflow_y_scrollbar(),
                ),
            )
            .footer(
                DialogFooter::new()
                    // 核对只是干跑一遍、什么都不写：那一会儿"取消"照样能点；封账本身在后台做的时候才灰
                    .child(
                        standard_button("dialog-cancel")
                            .label("取消")
                            .disabled(closing)
                            .on_click(to_page(&page, PayrollPage::close_close_dialog)),
                    )
                    .child(
                        standard_button("close-recheck")
                            .secondary()
                            .label("重新核对")
                            .disabled(busy)
                            .on_click(to_page(&page, PayrollPage::recheck_close)),
                    )
                    // 不可逆操作：确认键是实心红（AGENTS.md 第 11 节）；有拦住的原因时是灰的
                    .child(
                        standard_button("close-confirm")
                            .danger()
                            .label("确认封账")
                            .disabled(confirm_disabled)
                            .on_click(to_page(&page, PayrollPage::confirm_close)),
                    ),
            )
            .on_close({
                // 外层闭包每次绘制都会跑，这里每次克隆一份
                let dismissed = dismissed.clone();
                move |_, window, cx| {
                    if let Some(page) = dismissed.upgrade() {
                        page.update(cx, |page, cx| page.close_dialog_dismissed(window, cx));
                    }
                }
            })
    })
}

// ===========================================================================
// 更正实际发放日期（界面分册 5.7）
// ===========================================================================

/// "更正实际发放日期"对话框的内容：计划发放日期（只读）和实际发放日期。说明行在填的当时就算出更正后的税款所属期
/// （哪一天归哪一期，不是业务计算）；归期会不会变决定确认键是不是实心红、点下去要不要先过一道确认。
///
/// 按钮在对话框上（[`open_paydate_dialog`]）；确认、调服务层的事交给页面（`PayrollPage::confirm_pay_date`）。
pub struct PayDateForm {
    month: PayMonth,
    /// 月份现在的税款所属期（说明行里的"原"）。
    tax_period: TaxPeriod,
    planned: Entity<InputState>,
    actual: Entity<DateFieldState>,
    /// 上一次看到的实际发放日期栏里的文字（从日历里选中是程序填值、不发输入框的事件，只能比文字）。
    seen_actual: String,
    /// 界面自己查出来的问题：字段编号和原因。
    errors: FieldProblems,
    /// 服务层拒绝时的话，写在表单最下面。
    problem: Option<String>,
}

impl PayDateForm {
    /// `period` 是这个月份现在的样子（已封账的月份才有这个对话框）。
    pub fn new(period: &PayPeriodView, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let planned = cx.new(|cx| {
            InputState::new(window, cx).default_value(period.planned_pay_date.to_string())
        });
        // 更正过的话初值是现在的实际发放日期；没更正过留空，等人填
        let actual_text = period
            .actual_pay_date
            .map(|date| date.to_string())
            .unwrap_or_default();
        let actual_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(actual_text.clone())
                .placeholder("YYYY-MM-DD")
        });
        let actual = cx.new(|_| DateFieldState::wrap(actual_input.clone()));
        // 在栏里打字、从日历里选中都算改动：清掉上一次的提示，说明行和确认键的样子跟着重算
        cx.subscribe_in(
            &actual_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if content_changed(event) {
                    this.actual_edited(cx);
                }
            },
        )
        .detach();
        cx.observe_in(&actual, window, |this, _, _, cx| this.actual_edited(cx))
            .detach();
        Self {
            month: period.month,
            tax_period: period.tax_period,
            planned,
            actual,
            seen_actual: actual_text,
            errors: Vec::new(),
            problem: None,
        }
    }

    /// 哪个月。
    pub fn month(&self) -> PayMonth {
        self.month
    }

    /// 月份现在的税款所属期（更正前的"原"）。
    pub fn tax_period(&self) -> TaxPeriod {
        self.tax_period
    }

    /// 实际发放日期栏里的文字。
    pub fn actual_text(&self, cx: &App) -> String {
        self.actual
            .read(cx)
            .input()
            .read(cx)
            .value()
            .trim()
            .to_string()
    }

    /// 填的日期归哪一期；没填、认不出时是 `None`。只是归属，不是业务计算。
    pub fn tax_period_after(&self, cx: &App) -> Option<TaxPeriod> {
        self.actual_day(cx).map(TaxPeriod::of)
    }

    /// 实际发放日期栏里填的日期；没填、认不出时是 `None`。
    pub fn actual_day(&self, cx: &App) -> Option<Date> {
        self.actual.read(cx).selected_day(cx)
    }

    /// 归期会不会变：填的日期认得出、而且和现在的税款所属期不同。
    pub fn period_changes(&self, cx: &App) -> bool {
        self.tax_period_after(cx)
            .is_some_and(|after| after != self.tax_period)
    }

    /// 说明行（`paydate-note`）：填的当时就算出来，归期变了才写后半句。
    pub fn note(&self, cx: &App) -> String {
        paydate_note(self.tax_period, self.tax_period_after(cx))
    }

    /// 读表单：实际发放日期（必填）。有问题时逐项列出（字段编号、原因）。
    pub fn read(&self, cx: &App) -> Result<Date, FieldProblems> {
        let mut reader = FormReader::new(cx);
        let actual = reader.required_day(
            self.actual.read(cx).input(),
            "paydate-actual",
            "实际发放日期",
        );
        if reader.errors.is_empty() {
            Ok(actual)
        } else {
            Err(reader.errors)
        }
    }

    /// 把读出来的问题写回表单，光标送到出错的字段上。
    pub fn set_errors(
        &mut self,
        errors: FieldProblems,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.errors = errors;
        self.problem = None;
        if !self.errors.is_empty() {
            let state = self.actual.read(cx).input().clone();
            state.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    /// 服务层拒绝时的话，写在表单最下面。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.errors.clear();
        self.problem = Some(problem);
        cx.notify();
    }

    /// 实际发放日期栏里的文字变了（在栏里打字，或者从日历里选中）。打开、关闭日历也会走到这里，文字没变就什么都不做。
    fn actual_edited(&mut self, cx: &mut Context<Self>) {
        let text = self.actual_text(cx);
        if text == self.seen_actual {
            return;
        }
        self.seen_actual = text;
        if !self.errors.is_empty() || self.problem.is_some() {
            self.errors.clear();
            self.problem = None;
        }
        cx.notify();
    }

    /// 某几个字段的出错说明（画在字段下面用）。
    fn error(&self, fields: &[&'static str]) -> Option<String> {
        self.errors
            .iter()
            .find(|(field, _)| fields.contains(field))
            .map(|(_, problem)| problem.clone())
    }

    // --- 界面测试读、填 ---

    /// 此刻写在表单最下面的问题（界面测试用）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 实际发放日期此刻的出错说明（界面测试用）。
    pub fn actual_problem(&self) -> Option<String> {
        self.error(&["paydate-actual"])
    }

    /// 计划发放日期栏（只读）里的文字（界面测试用）。
    pub fn planned_text(&self, cx: &App) -> String {
        self.planned.read(cx).value().to_string()
    }

    /// 改实际发放日期栏里的文字（界面测试用）。程序填值既不发输入框的事件、栏的实体也不通知，
    /// 所以这里替界面把"日期改了之后"的事走一遍（和从日历里选中的结果一样）。
    pub fn set_actual(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.actual.read(cx).input().clone();
        state.update(cx, |input, cx| input.set_value(text, window, cx));
        self.actual_edited(cx);
    }
}

impl Render for PayDateForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = self
            .problem
            .clone()
            .map(|text| red_line("paydate-problem", &text, cx));
        let note = self.note(cx);
        div()
            .id("paydate-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            .child(
                Form::new()
                    .columns(2)
                    // 计划发放日期封账后不再改（改的是实际发放日期），所以是只读的：样子不变、能选中复制
                    .child(
                        field().label("计划发放日期").child(
                            standard_input(&self.planned)
                                .readonly(true)
                                .id("paydate-planned"),
                        ),
                    )
                    .child(date_field(
                        "paydate-actual",
                        "实际发放日期",
                        &self.actual,
                        true,
                        self.error(&["paydate-actual"]).as_deref(),
                        cx,
                    )),
            )
            .child(
                div()
                    .id("paydate-note")
                    .test_support()
                    .text_sm()
                    .child(text_line(note)),
            )
            .children(problem)
    }
}

/// 打开"更正实际发放日期"的对话框：自己拼。底部"取消"和"确认更正"——归期会变时是实心红（那会影响个税），
/// 不变时是普通主按钮，每次画的时候从表单上现读。Esc、点遮罩、右上角的关闭按钮也会关掉它。返回对话框的编号：
/// 归期会变时上面叠着 `support::confirm` 的确认框，确认之后要按编号关它。
pub(super) fn open_paydate_dialog(
    form: &Entity<PayDateForm>,
    page: &WeakEntity<PayrollPage>,
    title: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let body = form.clone();
    let page = page.clone();
    let dismissed = page.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let danger = body.read(cx).period_changes(cx);
        let confirm_button = standard_button("paydate-confirm").label("确认更正");
        let confirm_button = if danger {
            confirm_button.danger()
        } else {
            confirm_button.primary()
        };
        let body_max_height = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
        dialog
            .title(title.clone())
            .w(PAYDATE_WIDTH)
            .child(
                div().id("paydate-form-body").test_support().child(
                    div()
                        .max_h(body_max_height)
                        .child(div().flex_shrink_0().child(body.clone()))
                        .overflow_y_scrollbar(),
                ),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        standard_button("dialog-cancel")
                            .label("取消")
                            .on_click(to_page(&page, PayrollPage::cancel_pay_date)),
                    )
                    .child(confirm_button.on_click(to_page(&page, PayrollPage::confirm_pay_date))),
            )
            .on_close({
                let dismissed = dismissed.clone();
                move |_, window, cx| {
                    if let Some(page) = dismissed.upgrade() {
                        page.update(cx, |page, cx| page.paydate_dialog_dismissed(window, cx));
                    }
                }
            })
    })
}

// ===========================================================================
// 复算核对的结果（界面分册 5.8）
// ===========================================================================

/// 表下面"整行的说明"最多占的高度：再多在里面滚，表格始终留得下表头和几行。
const REPLAY_NOTES_HEIGHT: Pixels = px(120.);

/// 复算核对结果对话框的内容（界面分册 5.8）：最上面一句警示，接着一句"共几人、几人一致、几人不一致"
/// （总纲 WP24），下面是表（工号、姓名、项目、封账时的数、重算的数），整行的问题（解码失败、只差计不计发或备注
/// 这类）在表下面逐条列。都是服务层给的名字和数，这里原样摆出来。
///
/// 只在有不一致的时候才弹（全部一致时页面弹一条成功通知）。按钮在对话框上（[`open_replay_dialog`]）。
pub struct ReplayForm {
    report: ReplayReport,
    table: Entity<TableState<GridTable>>,
}

impl ReplayForm {
    /// `report` 是服务层的复算结果。
    pub fn new(report: ReplayReport, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let table = grid::new_table(replay_columns(), false, window, cx);
        grid::show_rows(&table, replay_rows(&report), cx);
        Self { report, table }
    }

    /// 复算的结果（界面测试读）。
    pub fn report(&self) -> &ReplayReport {
        &self.report
    }

    /// 最上面那句警示。
    pub fn warning(&self) -> String {
        replay_warning(&self.report)
    }

    /// 警示下面那句"共几人、几人一致、几人不一致"。
    pub fn summary(&self) -> String {
        replay_summary(&self.report)
    }

    /// 结果的那张表（界面测试量列宽用：各列基准宽度的合计不该超过表格的宽度）。
    pub fn table(&self) -> &Entity<TableState<GridTable>> {
        &self.table
    }
}

impl Render for ReplayForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let muted = cx.theme().muted_foreground;
        let warning = self.warning();
        let summary = self.summary();
        let extra = replay_extra(&self.report);
        let notes: Vec<AnyElement> = self
            .report
            .notes
            .iter()
            .enumerate()
            .map(|(ix, note)| {
                div()
                    .id(ElementId::from(format!("replay-note-{ix}")))
                    .test_support()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child(text_line(note.clone()))
                    .into_any_element()
            })
            .collect();
        let notes_block: Option<AnyElement> = (!notes.is_empty()).then(|| {
            // 说明可能有很多条（解码失败一人一条）：限高、在里面滚，每一条禁止收缩
            div()
                .flex_shrink_0()
                .child(
                    div()
                        .max_h(REPLAY_NOTES_HEIGHT)
                        .child(div().flex_shrink_0().v_flex().gap_1().children(notes))
                        .overflow_y_scrollbar(),
                )
                .into_any_element()
        });
        let warning_line = framed_line(
            "replay-warning",
            widgets::warning_line("replay-warning-line", &warning, cx),
            &warning,
        );
        div()
            .id("replay-form")
            .test_support()
            .size_full()
            .v_flex()
            .gap_2()
            .p_4()
            .child(warning_line)
            // "共几人、几人一致、几人不一致"：警示只说对不上的有几人，一致的有几人在这句里
            .child(
                div()
                    .id("replay-summary")
                    .test_support()
                    .flex_shrink_0()
                    .text_sm()
                    .child(text_line(summary)),
            )
            .when_some(extra, |body, text| {
                body.child(
                    div()
                        .id("replay-extra")
                        .test_support()
                        .flex_shrink_0()
                        .text_sm()
                        .child(text_line(text)),
                )
            })
            // 表格拿剩下的高度；外面不再套别的容器，它才有高度。`grid::host` 已经把表格接在容器里
            .child(
                div()
                    .id("replay-table")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(grid::host(&self.table, &me)),
            )
            .children(notes_block)
    }
}

/// 打开复算结果的对话框：自己拼（带表格，内容区定高，表格才有高度），底部只有"关闭"。内容区高 400，
/// 但不超过"窗口高度减去对话框的标题、底部按钮和边距"。
pub(super) fn open_replay_dialog(
    form: &Entity<ReplayForm>,
    page: &WeakEntity<PayrollPage>,
    title: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let body = form.clone();
    let page = page.clone();
    let dismissed = page.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let available = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
        let height = if available < REPLAY_BODY_HEIGHT {
            available
        } else {
            REPLAY_BODY_HEIGHT
        };
        dialog
            .title(title.clone())
            .w(REPLAY_WIDTH)
            .child(
                div()
                    .id("replay-form-body")
                    .test_support()
                    .h(height)
                    .child(body.clone()),
            )
            .footer(
                DialogFooter::new().child(
                    standard_button("dialog-close")
                        .label("关闭")
                        .on_click(to_page(&page, PayrollPage::close_replay)),
                ),
            )
            .on_close({
                let dismissed = dismissed.clone();
                move |_, window, cx| {
                    if let Some(page) = dismissed.upgrade() {
                        page.update(cx, |page, cx| page.replay_dialog_dismissed(window, cx));
                    }
                }
            })
    })
}

// ---------------------------------------------------------------------------
// 单元测试：拼句子（都不用开窗口；数据全是编造的）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use hr_app::EmployeeId;
    use hr_app::pay::view::{ReplayMismatch, WarningKind};

    fn totals(month: &str, status: PeriodStatus, members: usize, included: usize) -> MonthTotals {
        MonthTotals {
            month: PayMonth::parse(month).expect("测试月份"),
            status,
            member_count: members,
            included_count: included,
            totals: BTreeMap::new(),
        }
    }

    fn change(
        code: &str,
        last: Option<i64>,
        this: i64,
        ratio: Option<&str>,
        notable: bool,
    ) -> TotalChangeRow {
        TotalChangeRow {
            item_code: code.to_string(),
            item_label: format!("项目{code}"),
            last_cents: last,
            this_cents: this,
            change_cents: last.map(|last| this - last),
            change_ratio: ratio.map(str::to_string),
            notable,
        }
    }

    #[test]
    fn the_people_line_adds_last_month_only_when_there_is_one() {
        let this = totals("2027-01", PeriodStatus::Open, 34, 32);
        assert_eq!(people_line(&this, None), "本月：名单 34 人，其中计发 32 人");
        let last = totals("2026-12", PeriodStatus::Closed, 34, 31);
        assert_eq!(
            people_line(&this, Some(&last)),
            "本月：名单 34 人，其中计发 32 人；上个月：名单 34 人，其中计发 31 人"
        );
    }

    #[test]
    fn the_calculated_line_takes_month_day_and_time() {
        assert_eq!(calculated_text(None), "还没有计算过");
        assert_eq!(
            calculated_text(Some("2027-01-28 16:20:33")),
            "上次计算 01-28 16:20"
        );
    }

    #[test]
    fn not_included_people_are_listed_with_reasons_and_capped_at_five() {
        assert_eq!(not_included_text(&[]), None);
        let two = vec![
            ("测试甲".to_string(), "借调".to_string()),
            ("测试乙".to_string(), "入职当月缓发".to_string()),
        ];
        assert_eq!(
            not_included_text(&two).as_deref(),
            Some("不计发 2 人：测试甲（借调）、测试乙（入职当月缓发）")
        );
        let seven: Vec<(String, String)> = (1..=7)
            .map(|ix| (format!("测试{ix}"), "借调".to_string()))
            .collect();
        let text = not_included_text(&seven).expect("有不计发的人");
        assert!(text.starts_with("不计发 7 人："), "{text}");
        assert!(text.ends_with("等 7 人"), "{text}");
        assert_eq!(text.matches("测试").count(), 5, "只列 5 个：{text}");
        // 原因空着就只写名字
        assert_eq!(
            not_included_text(&[("测试丙".to_string(), String::new())]).as_deref(),
            Some("不计发 1 人：测试丙")
        );
    }

    #[test]
    fn change_cells_follow_what_the_service_gives() {
        // 上个月没有这一项
        assert_eq!(
            change_cells(&change("a", None, 1_000, None, false)),
            ChangeCells {
                last: "上月无".to_string(),
                change: "上月无".to_string(),
            }
        );
        // 上个月是 0：变化只写金额，比例写"—"
        assert_eq!(
            change_cells(&change("a", Some(0), 1_000, None, true)),
            ChangeCells {
                last: "0.00".to_string(),
                change: "+10.00 —".to_string(),
            }
        );
        // 比例文字原样用服务层给的，正负号跟着金额（1,000.00 → 1,123.00 是服务层测试里 12.3% 的那一组数）
        assert_eq!(
            change_cells(&change("a", Some(100_000), 112_300, Some("12.3%"), true)).change,
            "+123.00 +12.3%"
        );
        assert_eq!(
            change_cells(&change("a", Some(100_000), 87_700, Some("12.3%"), true)).change,
            "-123.00 -12.3%"
        );
        // 没变：金额和比例都不带正负号，不算"变化大"
        let same = change_cells(&change("a", Some(100_000), 100_000, Some("0.0%"), false));
        assert_eq!(same.change, "0.00 0.0%");
    }

    #[test]
    fn the_totals_note_uses_the_threshold_text_from_the_service() {
        assert_eq!(
            totals_note(false, Some("10.0%")).as_deref(),
            Some("上个月没有可对比的工资表。")
        );
        let note = totals_note(true, Some("12.5%")).expect("有上个月、有阈值");
        assert!(
            note.ends_with("的阈值」（12.5%）。"),
            "阈值文字就是服务层给的那一个：{note}"
        );
        // 整月算不出来、取不到阈值：不写那一句
        assert_eq!(totals_note(true, None), None);
    }

    #[test]
    fn negative_rows_say_whether_a_note_was_written() {
        let row = |net: i64, note: &str| PayWarningView {
            employee: EmployeeId(1),
            employee_no: "T0001".to_string(),
            name: "测试甲".to_string(),
            kind: WarningKind::NegativeNet,
            message: String::new(),
            net_cents: Some(net),
            negative_note: note.to_string(),
        };
        assert_eq!(
            negative_parts(&row(-129_300, "")),
            ("−1,293.00".to_string(), false)
        );
        assert_eq!(
            negative_parts(&row(-129_300, " 记成欠扣 ")),
            ("−1,293.00".to_string(), true)
        );
    }

    #[test]
    fn the_agent_tax_blocker_is_found_only_when_it_can_exist() {
        let blockers = vec![
            "还没有计算过，请先点「计算」".to_string(),
            "有 3 人没有录入扣缴端税额；确实拿不到的，封账时在说明里写明原因".to_string(),
        ];
        assert_eq!(no_agent_tax_index(&blockers, 3), Some(1));
        // 本月后面还有同期的月份时不查这一条：人数是 0 就一定没有，哪怕文字里碰巧有这几个字
        assert_eq!(no_agent_tax_index(&blockers, 0), None);
        // 认不出时是 None：那句怎么解开会画在整个清单的后面
        assert_eq!(no_agent_tax_index(&["别的错误".to_string()], 2), None);
    }

    /// 一份编造的复算结果。
    fn a_report(
        rows: usize,
        matched: usize,
        mismatches: Vec<ReplayMismatch>,
        notes: Vec<String>,
    ) -> ReplayReport {
        ReplayReport {
            month: PayMonth::parse("2027-01").expect("测试月份"),
            rows,
            matched,
            mismatches,
            notes,
        }
    }

    fn mismatch(who: &str, item: &str, stored: i64, replayed: i64) -> ReplayMismatch {
        ReplayMismatch {
            employee_no: format!("T00{who}"),
            name: format!("测试{who}"),
            item_label: item.to_string(),
            stored_cents: stored,
            replayed_cents: replayed,
        }
    }

    #[test]
    fn the_replay_warning_counts_people_not_rows() {
        // 两个人对不上，其中一个人有两项不一样：表里 3 行，警示里写 2 人
        let mismatches = vec![
            mismatch("1", "应发工资", 870_000, 860_000),
            mismatch("1", "实发工资", 700_000, 690_000),
            mismatch("2", "应发工资", 870_000, 860_000),
        ];
        let report = a_report(34, 32, mismatches, Vec::new());
        assert_eq!(unmatched_of(&report), 2);
        assert!(replay_warning(&report).starts_with("有 2 人的结果和封账时存的不一样。"));
        assert_eq!(replay_extra(&report), None, "没有整行的说明就不加那一句");
        let rows = replay_rows(&report);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][3], GridCell::Number("8,700.00".to_string()));
        assert_eq!(rows[0][4], GridCell::Number("8,600.00".to_string()));
    }

    #[test]
    fn the_replay_extra_line_points_to_people_missing_from_the_table() {
        // 一个人只差备注（表里没有条目，只在说明里）、一个人有一项对不上（表里一行）
        let report = a_report(
            3,
            1,
            vec![mismatch("2", "应发工资", 870_000, 860_000)],
            vec!["测试1：计不计发、备注的文字和封账时存的不一样（金额都相同）".to_string()],
        );
        assert_eq!(
            replay_extra(&report).as_deref(),
            Some("对不上的 2 人里，有 1 人的问题不在表里，见表下面的说明。")
        );
        // 表里列全了：只说另有说明
        let full = a_report(
            2,
            0,
            vec![
                mismatch("1", "应发工资", 870_000, 860_000),
                mismatch("2", "应发工资", 870_000, 860_000),
            ],
            vec!["整行说明".to_string()],
        );
        assert_eq!(replay_extra(&full).as_deref(), Some("表下面另有说明。"));
    }

    #[test]
    fn the_replay_summary_counts_matched_and_unmatched_people() {
        let report = a_report(34, 29, Vec::new(), Vec::new());
        assert_eq!(replay_summary(&report), "共 34 人：29 人一致，5 人不一致。");
        // 整行解不开的人算在对不上的里面（他们不在表里有条目）
        let undecodable = a_report(
            3,
            1,
            vec![mismatch("2", "应发工资", 870_000, 860_000)],
            vec!["测试3：快照解不开".to_string()],
        );
        assert_eq!(
            replay_summary(&undecodable),
            "共 3 人：1 人一致，2 人不一致。"
        );
    }

    /// 组件库给对话框四周留的内边距（`gpui-component-1.0.0/src/dialog/dialog.rs:748`，`Edges::all(px(16.))`），
    /// 正文区左右各这么多（同文件 `:884-885`）。对话框自己的样式是空的（`:408`），不会被别的值覆盖。
    const DIALOG_PADDING: f32 = 16.;
    /// 复算结果表单自己的内边距（`p_4()`）。
    const FORM_PADDING: f32 = 16.;
    /// 对话框左右各 1px 的边框（`border_1()`）。
    const DIALOG_BORDER: f32 = 1.;
    /// 各列铺满表格时留的余量（`crate::table_fit` 里的 `FILL_SLACK`，那边是模块私有的，这里照着写一份）。
    const FILL_SLACK: f32 = 2.;

    #[test]
    fn the_replay_columns_fit_the_dialog_without_scrolling() {
        // 各列基准宽度的合计不超过表格的宽度：超了表底会多出一条横向滚动条。表格的宽度 = 对话框的宽
        // 减去对话框的内边距、表单的内边距和边框；再留出铺满时的余量
        let table_width =
            f32::from(REPLAY_WIDTH) - 2. * (DIALOG_PADDING + FORM_PADDING + DIALOG_BORDER);
        let columns = replay_columns();
        let base_sum: f32 = columns.iter().map(|column| column.base).sum();
        assert!(
            base_sum <= table_width - FILL_SLACK,
            "各列基准宽度合计 {base_sum} 超过表格的宽度 {table_width}"
        );
        // 五列：工号、姓名、项目、封账时的数、重算的数
        let titles: Vec<&str> = columns.iter().map(|column| column.title.as_ref()).collect();
        assert_eq!(titles, ["工号", "姓名", "项目", "封账时的数", "重算的数"]);
    }

    #[test]
    fn the_paydate_note_only_warns_when_the_tax_period_moves() {
        let current = TaxPeriod::parse("2027-02").expect("测试税款所属期");
        assert_eq!(
            paydate_note(current, None),
            "填上实际发放日期后，这里写出更正后的税款所属期。金额不变、不重算。"
        );
        assert_eq!(
            paydate_note(current, Some(TaxPeriod::parse("2027-02").expect("同期"))),
            "更正后税款所属期不变（2027-02）。金额不变、不重算。"
        );
        assert_eq!(
            paydate_note(current, Some(TaxPeriod::parse("2027-03").expect("下一期"))),
            "更正后税款所属期：2027-03（原 2027-02）。金额不变、不重算；归期变了会影响个税的累计，差额在之后的月份退还或补收。"
        );
    }

    #[test]
    fn the_paydate_impact_starts_with_the_warning() {
        let impact = paydate_impact(
            TaxPeriod::parse("2027-02").expect("原税款所属期"),
            TaxPeriod::parse("2027-03").expect("新税款所属期"),
        );
        assert_eq!(impact.len(), 3);
        assert!(
            impact[0].starts_with("税款所属期会从 2027-02 变成 2027-03；归期变了会影响个税的累计")
        );
        assert!(
            impact[1].contains("被覆盖"),
            "服务分册 4.8 要求写明这一句：{}",
            impact[1]
        );
    }

    #[test]
    fn the_notices_name_the_month_the_people_and_the_date() {
        // 通知条的文字在无头测试里读不到，措辞在这里盯住（数据全是编造的）
        let report = CloseReport {
            month: PayMonth::parse("2027-01").expect("测试月份"),
            member_count: 34,
            included_count: 32,
            totals: BTreeMap::new(),
            planned_pay_date: hr_domain::dates::parse_day("2027-02-05", "date").expect("测试日期"),
            tax_period: TaxPeriod::parse("2027-02").expect("测试税款所属期"),
            tax_period_matches_pay_date: true,
            closed_at: String::new(),
        };
        assert_eq!(
            closed_notice(&report),
            "已封账 2027 年 1 月工资表：名单 34 人，计发 32 人，计划 2027-02-05 发放"
        );
        assert_eq!(
            PAY_DATE_OUTSIDE_TAX_PERIOD,
            "税款所属期和发放日期不在同一个月，请核对"
        );
        let replayed = a_report(34, 34, Vec::new(), Vec::new());
        assert_eq!(
            replay_matched_notice(&replayed),
            "复算 2027 年 1 月工资表：34 人全部一致"
        );
        let actual = hr_domain::dates::parse_day("2027-03-01", "date").expect("测试日期");
        assert_eq!(
            paydate_corrected_notice(report.month, actual),
            "已更正 2027 年 1 月工资表的实际发放日期：2027-03-01"
        );
    }
}
