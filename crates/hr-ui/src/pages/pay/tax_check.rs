//! 工资表页面的税额核对（WP25）：和扣缴端逐人核对的对话框、手工录入扣缴端税额、从文件导入的预览
//! （界面分册 5.5）。
//!
//! 这里不计算任何一个数：系统数、生效的 R、扣缴端数、差额都来自服务层的 `TaxCheckView`，导入预览里的分类
//! （可写入、工号重复、姓名不一致、不在名单里、税额不是数）来自 `AgentTaxImportPreview`。这里做的是把它们摆出来、
//! 按状态挑标签、拼确认框里的句子、数数（几个人、几处差异）。金额一律 `format_cents`（千分位、两位小数、右对齐）。
//!
//! 三个对话框，叠放的次序是：核对表在下，手工录入或导入预览在上面（界面分册 0.2、6.1）：
//! - **核对表** `taxcheck`：自己拼（带表格，内容区定高，表格才有高度），底部只有"关闭"。编辑中的月份工具行上有
//!   录入、导入、按扣缴端的数改 R、恢复系统数；已封账的月份只读查看，这四个按钮和"选中"一列都不画；
//! - **手工录入** `agenttax-form`：底部有三个按钮（保存并录下一人、保存、取消），`support::form_dialog` 放不下，
//!   所以也是自己拼，编号各起各的（`agenttax-body`、`agenttax-cancel`），不和 `form_dialog` 的 `dialog-body` /
//!   `dialog-cancel` 撞号；
//! - **导入的预览** `agenttax-import`：自己拼，带表格。
//!
//! "选中的行"是核对表最左边那一列的勾选框。界面分册 5.5 写的是"选中的行里有'有差异'的才能点"、确认框里
//! "将把以下 N 人的……改成扣缴端的数"——一次可以处理几个人；组件库的表格一次只能选中一行，所以要靠勾选框
//! （做法同工资表"本月计发"一列的开关）。手工录入的人员默认停在头一个勾上的人上。
//!
//! 对话框内容只管显示和收集输入；调服务层的事都在页面上（[`super::payroll::PayrollPage`]，[`to_page`] 把按钮的点击
//! 交给页面）。
//!
//! 这里自己画的文字都经 [`text_line`] / [`framed_text`] / [`framed_line`] 放进去：它们把这段文字登记给界面测试
//! （组件库的文字组件都这么做，正式构建里是空操作），`tests/pay_tax_check_ui.rs` 才读得到"某个编号的元素里画的是
//! 什么"——表格的行带着组件库定的编号 `("row", 行号)`，按它取某一行的格子里的文字。

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
// 把画出来的文字登记给界面测试（组件库的文字组件都这么做；正式构建里是空操作）
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::WindowExt;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::form::{Form, field};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IndexPath, Sizable, StyledExt, Theme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, ElementId, Entity, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, SharedString, Stateful, Styled, TestSupportExt,
    WeakEntity, Window, div, px,
};

use hr_app::pay::tax_check::{FIELD_AMOUNT, FIELD_PERSON};
use hr_app::pay::view::{AgentTaxImportPreview, PayrollView, TaxCheckRow, TaxCheckView};
use hr_domain::DomainError;
use hr_domain::model::EmployeeId;
use hr_domain::money::format_cents;
use hr_domain::pay_model::PayMonth;

use crate::grid::{self, TagKind};
use crate::metrics::{self, CONTROL_HEIGHT, HEADER_ROW_HEIGHT, ROW_HEIGHT, standard_button};
use crate::support::{SearchableNames, problem_id, searchable_select, text_field};
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};
use crate::widgets;

use super::payroll::PayrollPage;

/// 对话框的标题栏、底部按钮和上下边距合起来大约占这么多像素；自己拼的对话框，内容区的高度从窗口高度里扣
/// （和 `support::form_dialog`、`payroll/dialogs.rs` 里的是同一个约数，各处是各自模块私有的常量）。
const DIALOG_CHROME_HEIGHT: f32 = 180.;
/// 核对表对话框的宽和内容区的高度（界面分册 5.5：宽 1100；高度分册没有定，取够放下表头加十来行、
/// 1366 × 768 的窗口又放得下的数，窗口更矮时按窗口算）。
const CHECK_WIDTH: Pixels = px(1100.);
const CHECK_BODY_HEIGHT: Pixels = px(520.);
/// 手工录入对话框的宽（界面分册 5.5）。
const ENTRY_WIDTH: Pixels = px(560.);
/// 导入预览对话框的宽和内容区的高度（版面同粘贴预览，界面分册 5.9）。
const IMPORT_WIDTH: Pixels = px(920.);
const IMPORT_BODY_HEIGHT: Pixels = px(440.);

/// 确认框最上面的警示（界面分册 5.5）：按扣缴端的数改 R 之后这一格不再是系统算的。
const APPLY_WARNING: &str = "改过之后这一格不再是系统算的数：扣款合计、税后工资、工会经费、实发都按改过的数重算；\
     封账以后发现不对，只能在之后的月份补发或补扣。";
/// 核对表下面那句说明（界面分册 5.5）。
const CHECK_NOTE: &str = "有差异的：先到「个税资料」补录扣除等输入，回来点「计算」重算；仍有差异的用「按扣缴端的数改 R」\
     （要确认、记日志）。";
/// 手工录入里的说明行（界面分册 5.5）。
const ENTRY_NOTE: &str = "同一税款所属期有几份工资表时，数录在后一笔上。";
/// 已封账月份的底部说明：只读查看，改不了，也不该叫人去补录、重算（界面分册 5.5 的说明行只对编辑中的月份）。
const CLOSED_NOTE: &str =
    "已封账的月份只读查看；封账以后发现数不对，更正请在之后的月份做补发或补扣。";
/// 确认框里最多列几个名字，多的写"等 N 人"。
const NAMED_IN_FULL: usize = 5;

/// 核对表最左边"选中"一列的键。
const SELECT_COLUMN: &str = "selected";
/// 手工录入里人员一栏的元素编号。
const PERSON_FIELD: &str = "agenttax-person";
/// 手工录入里金额一栏的元素编号。
const AMOUNT_FIELD: &str = "agenttax-amount";
/// 手工录入里不属于哪个字段的问题那一行的编号（表单最下面）。
const ENTRY_PROBLEM_LINE: &str = "agenttax-problem";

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

/// 一条现成的说明行（`widgets` 的红字、提醒，或者组件库的提示条）外面套一层带编号的容器：测试按外面的编号找它，
/// 文字登记在外面的编号下。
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

/// 当场画好的一行橙色提醒（理由同 [`red_line`]）。
fn orange_line(id: &'static str, text: &str, cx: &App) -> AnyElement {
    framed_line(
        id,
        widgets::hint_line(ElementId::from(format!("{id}-line")), text, cx),
        text,
    )
}

// ===========================================================================
// 纯函数：判状态、拼句子（都不用开窗口，有单元测试）
// ===========================================================================

/// 核对表里一行的状态（界面分册 5.5：由界面按 `diff_cents`、`overridden`、`agent_cents` 判类别）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowStatus {
    /// 还没录扣缴端数。
    Unentered,
    /// 录了，却没有生效的 R 可比（月份没点过"计算"，或这个人算不出来）：既不是一致，也不是有差异。
    Uncompared,
    /// 录了，和生效的 R 对不上。
    Difference,
    /// 按扣缴端的数改过，现在和扣缴端数对得上。
    Overridden,
    /// 录了，和生效的 R 一致，没有改过。
    Matched,
}

impl RowStatus {
    /// 状态标签上的字。没有系统数可比的那种这里写"未计算"；这个人算不出来时写"算不出来"，见 [`status_label`]。
    pub fn label(self) -> &'static str {
        match self {
            RowStatus::Unentered => "未录入",
            RowStatus::Uncompared => "未计算",
            RowStatus::Difference => "有差异",
            RowStatus::Overridden => "已按扣缴端改",
            RowStatus::Matched => "一致",
        }
    }

    /// 状态标签的颜色：有差异是要立刻留意的，用组件库实心的警示标签；其余是柔和样式
    /// （绿 = 一致，中性 = 还没录、没有系统数可比、改过）。
    fn tag_kind(self) -> TagKind {
        match self {
            RowStatus::Unentered | RowStatus::Uncompared | RowStatus::Overridden => {
                TagKind::Neutral
            }
            RowStatus::Difference => TagKind::Warning,
            RowStatus::Matched => TagKind::Success,
        }
    }
}

/// 这一行是不是"未处理的差异"：有扣缴端数而差额不为 0（和服务层数 `unresolved` 的口径一样）。
pub fn is_difference(row: &TaxCheckRow) -> bool {
    row.diff_cents.is_some_and(|diff| diff != 0)
}

/// 这一行录了扣缴端数，却没有生效的 R 可比。没有 R 格时（月份没算过、这个人算不出来）服务层把系统数、生效的 R、
/// 差额都给成空，也不计入未处理的差异（`hr-app` 的 `pay/tax_check.rs` 里 `tax_check_in`）——
/// 这种行既没有差异也没有一致，不能画成"一致"。
pub fn is_uncompared(row: &TaxCheckRow) -> bool {
    row.agent_cents.is_some() && row.diff_cents.is_none()
}

/// 一行的状态。先看录没录；录了而没有可比的 R 是"未计算"（不是一致）；对不上是"有差异"（哪怕之前按扣缴端的数
/// 改过、后来扣缴端又给了别的数）；对得上时看改没改过。
pub fn status_of(row: &TaxCheckRow) -> RowStatus {
    match row.agent_cents {
        None => RowStatus::Unentered,
        Some(_) if row.diff_cents.is_none() => RowStatus::Uncompared,
        Some(_) if is_difference(row) => RowStatus::Difference,
        Some(_) if row.overridden => RowStatus::Overridden,
        Some(_) => RowStatus::Matched,
    }
}

/// 状态标签上的字。没有系统数可比的人分两种：这个月算过、他仍然算不出来（在 `uncomputable` 里，来自服务层的
/// `problems`）写"算不出来"——要点"计算"也没用，得去补薪酬标准；其余是还没计算，写"未计算"。
pub fn status_label(row: &TaxCheckRow, uncomputable: &BTreeSet<EmployeeId>) -> &'static str {
    match status_of(row) {
        RowStatus::Uncompared if uncomputable.contains(&row.employee_id) => "算不出来",
        status => status.label(),
    }
}

/// 这个月计发的人里，录了扣缴端数却没有系统数可比的人数（见 [`is_uncompared`]）。
pub fn uncompared_count(view: &TaxCheckView) -> usize {
    view.rows.iter().filter(|row| is_uncompared(row)).count()
}

/// 每一行都对得上：都录了、都有系统数、差额都是 0。一行都没有时不算（没有人，谈不上一致）。
pub fn all_matched(view: &TaxCheckView) -> bool {
    !view.rows.is_empty() && view.rows.iter().all(|row| row.diff_cents == Some(0))
}

/// 几个月份连成一句话里的清单（由早到晚，顿号隔开）。
fn months_text(months: &[PayMonth]) -> String {
    months
        .iter()
        .map(|month| month.display())
        .collect::<Vec<_>>()
        .join("、")
}

/// 录了扣缴端税额却没有系统数可比的那些行，怎么说（汇总行和横幅共用）：都是算不出来的人（在 `uncomputable` 里）就
/// 说"算不出来，没有系统数可比"——点"计算"也没用，得先补薪酬标准；否则是这个月还没计算，说"没有系统数，先点「计算」"。
/// 没有这种行时是 `None`。
pub fn uncompared_sentence(
    view: &TaxCheckView,
    uncomputable: &BTreeSet<EmployeeId>,
) -> Option<String> {
    let rows: Vec<&TaxCheckRow> = view.rows.iter().filter(|row| is_uncompared(row)).collect();
    if rows.is_empty() {
        return None;
    }
    let count = rows.len();
    if rows
        .iter()
        .all(|row| uncomputable.contains(&row.employee_id))
    {
        Some(format!("{count} 人算不出来，没有系统数可比"))
    } else {
        Some(format!("{count} 人没有系统数，先点「计算」"))
    }
}

/// 核对表最上面那句汇总（界面分册 5.5）："税款所属期 2027-02 · 共 34 人 · 已录入扣缴端税额 30 人 ·
/// 还有 4 处差异没处理"。有人录了却没有系统数可比时再写一句"其中……"（见 [`uncompared_sentence`]）；
/// 只在每一行都对得上时（[`all_matched`]）末尾才写"全部一致"。
pub fn summary_text(view: &TaxCheckView, uncomputable: &BTreeSet<EmployeeId>) -> String {
    let entered = entered_count(view);
    let mut text = format!(
        "税款所属期 {} · 共 {} 人 · 已录入扣缴端税额 {entered} 人",
        view.tax_period.display(),
        view.rows.len()
    );
    if view.unresolved > 0 {
        text.push_str(&format!(" · 还有 {} 处差异没处理", view.unresolved));
    }
    if let Some(sentence) = uncompared_sentence(view, uncomputable) {
        text.push_str(&format!(" · 其中 {sentence}"));
    }
    if all_matched(view) {
        text.push_str(" · 全部一致");
    }
    text
}

/// 录了扣缴端税额的人数（汇总行、横幅、封账前的检查都数这个）。
fn entered_count(view: &TaxCheckView) -> usize {
    view.rows
        .iter()
        .filter(|row| row.agent_cents.is_some())
        .count()
}

/// 页面横幅上税额核对那一句的颜色（界面分册 2.1.3）：提示（蓝）、警示（橙 = 要处理）、成功（绿）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaxNotice {
    /// 还在录入中，或还没有系统数可比：提示。
    Info,
    /// 有没处理的差异：要处理。
    Warning,
    /// 每一行都对得上。
    Success,
}

/// 页面横幅上税额核对那一句（界面分册 2.1.3）。这个月没有计发的人时没有这一条（`None`）。数都从服务层的行里数出来，
/// 按要紧的程度排：
/// - 一个人都没录："还没有录入扣缴端算出的税额。"（提示）
/// - 有没处理的差异："税额核对：还有 N 处差异没处理。"（警示）
/// - 有人录了却没有系统数可比："税额核对：已录入 X 人的扣缴端税额，其中 N 人没有系统数，先点「计算」。"（提示；
///   算不出来的人见 [`uncompared_sentence`]）
/// - 还有人没录："税额核对：已录入 X 人，还有 Y 人没有录入扣缴端税额。"（提示；封账前的检查把"没有录入"当拦住的原因，
///   两处口径要一样）
/// - 每一行都对得上（[`all_matched`]）才写"税额核对一致（N 人）。"（成功）：这时 N 就是计发的人数，每个人都录了、都对上了。
///   都录了、服务层说没有差异，按行看却仍有差额不为 0 的（按理不会）：不报成功，"税额核对：还有 N 行没有对上。"（警示）
///
/// `uncomputable` 是这个月算不出来的人（服务层的 `problems`），只用来挑第三条里的话。
pub fn notice_text(
    view: &TaxCheckView,
    uncomputable: &BTreeSet<EmployeeId>,
) -> Option<(TaxNotice, String)> {
    if view.rows.is_empty() {
        return None;
    }
    let entered = entered_count(view);
    if entered == 0 {
        return Some((TaxNotice::Info, "还没有录入扣缴端算出的税额。".to_string()));
    }
    if view.unresolved > 0 {
        return Some((
            TaxNotice::Warning,
            format!("税额核对：还有 {} 处差异没处理。", view.unresolved),
        ));
    }
    if let Some(sentence) = uncompared_sentence(view, uncomputable) {
        return Some((
            TaxNotice::Info,
            format!("税额核对：已录入 {entered} 人的扣缴端税额，其中 {sentence}。"),
        ));
    }
    if entered < view.rows.len() {
        return Some((
            TaxNotice::Info,
            format!(
                "税额核对：已录入 {entered} 人，还有 {} 人没有录入扣缴端税额。",
                view.rows.len() - entered
            ),
        ));
    }
    // 都录了：每一行的差额都是 0（[`all_matched`]）才是成功。上面看的 `unresolved` 是服务层数的，它和行对不上时
    // （按理不会）也不报成功，照"没有对上"提醒
    let unmatched = view
        .rows
        .iter()
        .filter(|row| row.diff_cents != Some(0))
        .count();
    if unmatched > 0 {
        return Some((
            TaxNotice::Warning,
            format!("税额核对：还有 {unmatched} 行没有对上。"),
        ));
    }
    Some((
        TaxNotice::Success,
        format!("税额核对一致（{} 人）。", view.rows.len()),
    ))
}

/// 同一税款所属期有几份工资表时的说明（界面分册 5.5 的 `taxcheck-siblings`）；只有这一份时是 `None`。
///
/// `later` 是同一期里工资月份在本月之后、还在编辑中的月份（扣缴端的数录在后一笔上）；`view.siblings` 是已经封账、
/// 合进本月三列里的前几笔（服务层给的）。
pub fn siblings_text(view: &TaxCheckView, later: &[PayMonth]) -> Option<String> {
    let mut sentences: Vec<String> = Vec::new();
    if !view.siblings.is_empty() {
        sentences.push(format!(
            "这个税款所属期里还有 {} 工资表：几份合并计税，本月的三列是这几份合起来的数。",
            months_text(&view.siblings)
        ));
    }
    if !later.is_empty() {
        sentences.push(format!(
            "扣缴端的数录在后一笔（{}）上，本月只看自己的数，不能录入、也不能按扣缴端的数改 R。",
            months_text(later)
        ));
    }
    (!sentences.is_empty()).then(|| sentences.join(" "))
}

/// 本月后面还有同一期的月份时，录入、导入和按扣缴端的数改 R 都不做：按钮停上去的那句。
pub fn later_month_tip(later: &[PayMonth]) -> Option<String> {
    (!later.is_empty()).then(|| {
        format!(
            "扣缴端的数录在后一笔 {} 上，本月不用录；到后一笔的税额核对里录入、改 R",
            months_text(later)
        )
    })
}

/// 同一期排在前面的月份还没封账时，"按扣缴端的数改 R"不能做的那句。和服务层拒绝时的话是同一句
/// （`hr-app` 的 `pay/tax_check.rs` 里 `earlier_months_still_open`；那边是模块私有的，这里照着写一份，
/// 单元测试盯着文字不走样）。
pub fn still_open_tip(open: &[PayMonth]) -> Option<String> {
    match open {
        [] => None,
        [only] => Some(format!(
            "同一税款所属期的 {} 还没有封账，先封账它，再按扣缴端的数改 R",
            only.display()
        )),
        months => Some(format!(
            "同一税款所属期的 {} 还没有封账，先按月份先后封账，再按扣缴端的数改 R",
            months_text(months)
        )),
    }
}

/// 几个名字写进确认框：最多列 [`NAMED_IN_FULL`] 个，多的写"……等 N 人"。
fn named(names: &[String]) -> String {
    let mut text = names
        .iter()
        .take(NAMED_IN_FULL)
        .cloned()
        .collect::<Vec<_>>()
        .join("、");
    if names.len() > NAMED_IN_FULL {
        text.push_str(&format!("……等 {} 人", names.len()));
    }
    text
}

/// "按扣缴端的数改 R"确认框里的影响范围（界面分册 5.5）：第一条是警示，其余是改哪些人和"系统数留着"。
pub fn apply_impact(names: &[String]) -> Vec<String> {
    vec![
        APPLY_WARNING.to_string(),
        format!(
            "将把以下 {} 人的「代扣个人所得税」改成扣缴端的数：{}。",
            names.len(),
            named(names)
        ),
        "系统数留着，随时可以在这里恢复；这次修改记进操作日志。".to_string(),
    ]
}

/// "恢复系统数"确认框里的影响范围（界面分册 5.5）。
pub fn restore_impact(names: &[String]) -> Vec<String> {
    vec![
        format!(
            "将把 {} 人的「代扣个人所得税」恢复成系统计算的数，实发按它重算。",
            names.len()
        ),
        "这次修改记进操作日志。".to_string(),
    ]
}

/// 导入预览里"结果"一栏的说明是哪一种（决定颜色：橙 = 提醒，红 = 错误）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportTone {
    /// 可写入，不用留意。
    Plain,
    /// 提醒：工号重复、姓名和档案不一致、不在名单里或本月不计发。不拦导入。
    Reminder,
    /// 错误：税额不是数字或为负。有这种行整批不写。
    Error,
}

/// 导入预览表里的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRow {
    /// Excel 里的行号。
    pub row_no: u32,
    /// 工号；提醒和错误的行只带行号和工号（税额不是数的行连工号也不带，原文写在结果里）。
    pub employee_no: String,
    /// 姓名；不写入的行是空串（表里画成"—"）。
    pub name: String,
    /// 本期税额，千分位、两位小数；不写入的行是空串。
    pub amount: String,
    /// 结果那一栏的话。
    pub note: String,
    /// 结果是哪一种（决定整行的颜色）。
    pub tone: ImportTone,
}

/// 导入预览的汇总行（界面分册 5.5）："可写入 N 人 · 跳过 N 行（提醒）· 税额不是数字或为负 N 行（错误）"。
/// 跳过的行是工号重复和不在名单里或本月不计发的（都不写入）；姓名和工号不一致的行照样写，只在表里提醒。
pub fn import_summary(preview: &AgentTaxImportPreview) -> String {
    let skipped = preview.unmatched.len() + preview.duplicate_numbers.len();
    format!(
        "可写入 {} 人 · 跳过 {skipped} 行（提醒）· 税额不是数字或为负 {} 行（错误）",
        preview.rows.len(),
        preview.bad_amounts.len()
    )
}

/// 导入预览里没有能写入的人时的那一句（橙色提醒）；有可写入的人、或者有错误的行（另有一句红字）时是 `None`。
pub fn import_nothing_text(preview: &AgentTaxImportPreview) -> Option<String> {
    (preview.rows.is_empty() && !preview.has_errors).then(|| {
        if preview.unmatched.is_empty() && preview.duplicate_numbers.is_empty() {
            "文件里一行数据都没有，没有可以写入的人。".to_string()
        } else {
            "文件里没有可以写入的人：对得上的工号一个都没有。请核对文件里的工号，改好再导入一次。"
                .to_string()
        }
    })
}

/// 服务层的预览摆成导入预览表的行（界面分册 5.5）：先列可写入的行（中性；姓名和工号不一致的以工号为准、照样写，
/// 橙色提醒），再列不写入的行（提醒和错误的只带行号和工号或原文，姓名、税额两格空着），按文件里的行号排。
pub fn import_rows(preview: &AgentTaxImportPreview) -> Vec<ImportRow> {
    let mismatches: HashMap<u32, &str> = preview
        .name_mismatches
        .iter()
        .map(|(row_no, in_file, _)| (*row_no, in_file.as_str()))
        .collect();
    let mut rows: Vec<ImportRow> = preview
        .rows
        .iter()
        .map(|row| {
            let (note, tone) = match mismatches.get(&row.row_no) {
                Some(in_file) => (
                    format!("可写入；文件里的姓名是「{in_file}」，和档案不一致，以工号为准"),
                    ImportTone::Reminder,
                ),
                None => ("可写入".to_string(), ImportTone::Plain),
            };
            ImportRow {
                row_no: row.row_no,
                employee_no: row.employee_no.clone(),
                name: row.name.clone(),
                amount: format_cents(row.agent_cents),
                note,
                tone,
            }
        })
        .collect();
    let skipped_row = |row_no: u32, employee_no: &str, note: String, tone| ImportRow {
        row_no,
        employee_no: employee_no.to_string(),
        name: String::new(),
        amount: String::new(),
        note,
        tone,
    };
    let mut skipped: Vec<ImportRow> = Vec::new();
    for (row_no, employee_no) in &preview.duplicate_numbers {
        skipped.push(skipped_row(
            *row_no,
            employee_no,
            "工号重复，取第一次出现的那一行；这一行不写入".to_string(),
            ImportTone::Reminder,
        ));
    }
    for (row_no, employee_no) in &preview.unmatched {
        skipped.push(skipped_row(
            *row_no,
            employee_no,
            "工号不在名单里，或这个人本月不计发：跳过，不算错误".to_string(),
            ImportTone::Reminder,
        ));
    }
    for (row_no, text) in &preview.bad_amounts {
        let text = if text.is_empty() {
            "（空着）".to_string()
        } else {
            format!("「{text}」")
        };
        skipped.push(skipped_row(
            *row_no,
            "",
            format!("税额{text}不是数字或为负：这一批不会写入，先在文件里改好"),
            ImportTone::Error,
        ));
    }
    skipped.sort_by_key(|row| row.row_no);
    rows.extend(skipped);
    rows
}

// ===========================================================================
// 核对表（界面分册 5.5）
// ===========================================================================

/// 核对表的七列（界面分册 5.5）：工号、姓名、系统数、生效的 R、扣缴端数、差额、状态。基准宽度加起来 842，
/// 比 1100 宽的对话框的内容区窄：各列按比例铺满，不出横向滚动条。
const CHECK_COLUMNS: [grid::GridColumn; 7] = [
    grid::GridColumn::new("employee_no", "工号", 92.),
    grid::GridColumn::new("name", "姓名", 80.),
    grid::GridColumn::right("system_cents", "系统数", 130.),
    grid::GridColumn::right("stored_cents", "生效的 R", 130.),
    grid::GridColumn::right("agent_cents", "扣缴端数", 130.),
    grid::GridColumn::right("diff_cents", "差额", 130.),
    grid::GridColumn::new("status", "状态", 150.),
];
/// "选中"一列的基准宽度：放得下一个勾选框。
const SELECT_WIDTH: f32 = 48.;

/// 核对表的列：编辑中的月份最左边多一列"选中"，其余照界面分册 5.5。
fn table_columns(editable: bool) -> Vec<grid::GridColumn> {
    let mut columns = Vec::with_capacity(CHECK_COLUMNS.len() + 1);
    if editable {
        columns.push(grid::GridColumn::new(SELECT_COLUMN, "选中", SELECT_WIDTH));
    }
    columns.extend(CHECK_COLUMNS.iter().cloned());
    columns
}

/// 核对表：自己的委托（一期的通用表格不能在格子里放勾选框和标签、不能给差额上色），列宽跟着表格的实际宽度伸缩。
struct TaxTable {
    columns: Vec<grid::GridColumn>,
    /// 表里此刻画着的行（勾了"只看有差异的行"时只有有差异的）。
    rows: Vec<TaxCheckRow>,
    /// 勾上的人。
    ticked: BTreeSet<EmployeeId>,
    /// 这个月算不出来的人：他们录了扣缴端数也没有系统数可比，状态写"算不出来"而不是"未计算"（见 [`status_label`]）。
    uncomputable: BTreeSet<EmployeeId>,
    widths: ColumnWidths,
    /// 核对表的视图：点勾选框时请它改状态。点击是之后的事（视图画完这张表之后才发生），不会重入。
    form: WeakEntity<TaxCheckForm>,
}

impl TaxTable {
    fn new(editable: bool, form: WeakEntity<TaxCheckForm>) -> Self {
        let columns = table_columns(editable);
        let widths = ColumnWidths::new(columns.iter().map(|column| px(column.base)));
        Self {
            columns,
            rows: Vec::new(),
            ticked: BTreeSet::new(),
            uncomputable: BTreeSet::new(),
            widths,
            form,
        }
    }

    /// "选中"一列的勾选框：画成勾上还是没勾跟着数据走，点了请视图改状态。
    fn tick_control(&self, row_ix: usize, row: &TaxCheckRow) -> Checkbox {
        let form = self.form.clone();
        let employee = row.employee_id;
        let label: SharedString = format!("选中{}（{}）", row.name, row.employee_no).into();
        Checkbox::new(ElementId::from(("taxcheck-tick", row_ix)))
            .checked(self.ticked.contains(&employee))
            .accessibility_label(label)
            .on_click(move |_, _, cx| {
                if let Some(form) = form.upgrade() {
                    form.update(cx, |form, cx| form.toggle(employee, cx));
                }
            })
    }
}

impl FitsColumns for TaxTable {
    fn column_widths(&mut self) -> &mut ColumnWidths {
        &mut self.widths
    }
}

impl TableDelegate for TaxTable {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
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

    // 斑马纹只画在数据行上（组件库的 stripe 会在最后一行下面接着画空的斑马行）
    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        grid::zebra_row(row_ix, cx)
    }

    // 各列铺满表格之后，末尾不再留组件库默认的空隙
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        table_fit::trailing_column()
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let Some(column) = self.columns.get(col_ix) else {
            return div().into_any_element();
        };
        let cell = match column.key {
            key if key == SELECT_COLUMN => {
                return div()
                    .h_flex()
                    .child(self.tick_control(row_ix, row))
                    .into_any_element();
            }
            "employee_no" => div()
                .font_family(theme.mono_font_family.clone())
                .child(text_line(row.employee_no.clone())),
            "name" => div().child(text_line(row.name.clone())),
            "system_cents" => number_cell(row.system_cents, &theme),
            "stored_cents" => number_cell(row.stored_cents, &theme),
            "agent_cents" => number_cell(row.agent_cents, &theme),
            // 差额不为 0 用警示色（橙 = 提醒）：这是还没处理的差异
            "diff_cents" => {
                let cell = number_cell(row.diff_cents, &theme);
                if is_difference(row) {
                    cell.text_color(theme.warning)
                } else {
                    cell
                }
            }
            "status" => div()
                .h_flex()
                .child(status_tag(row, &self.uncomputable, cx)),
            _ => div(),
        };
        cell.into_any_element()
    }
}

/// 金额格：千分位、两位小数（列是右对齐的）；没有数是次要色的"—"。
fn number_cell(cents: Option<i64>, theme: &Theme) -> Div {
    match cents {
        Some(cents) => div().child(text_line(format_cents(cents))),
        None => div().child("—").text_color(theme.muted_foreground),
    }
}

/// 状态格里的标签：颜色按状态（有差异是实心的警示标签，其余柔和样式），按扣缴端的数改过的后面跟一个铅笔小图标。
/// 标签上的字见 [`status_label`]。
fn status_tag(
    row: &TaxCheckRow,
    uncomputable: &BTreeSet<EmployeeId>,
    cx: &App,
) -> impl IntoElement {
    let status = status_of(row);
    let label = status_label(row, uncomputable);
    let mut tag = grid::status_tag(status.tag_kind(), label, cx);
    if row.overridden {
        tag = tag.child(Icon::new(IconName::Pencil).xsmall());
    }
    // 标签上的字登记给测试框架：界面测试按行读到"这一行的状态写的是什么"
    tag.test_text(label)
}

/// 页面打开核对表时交给它的数据（都从服务层来，见 [`TaxCheckData::new`]）。打成一份，构造核对表时参数不至于太多。
pub struct TaxCheckData {
    /// 服务层的核对数据。
    pub view: TaxCheckView,
    /// 这个月算不出来的人（服务层的 `problems`）：没有系统数可比的行里，他们的状态写"算不出来"。
    pub uncomputable: BTreeSet<EmployeeId>,
    /// 同一税款所属期里工资月份在本月之后、还在编辑中的月份（由早到晚）：扣缴端的数录在后一笔上，本月不录。
    pub later: Vec<PayMonth>,
    /// 同一税款所属期里工资月份在本月之前、还在编辑中的月份（由早到晚）：没封账之前不能按扣缴端的数改 R。
    pub earlier_open: Vec<PayMonth>,
}

impl TaxCheckData {
    /// 从页面手上的工资表视图和服务层的核对数据来：算不出来的人取工资表视图的 `problems`，同期的几个月份从
    /// `shared_tax_periods` 里按在本月之前、之后分开。
    pub fn new(payroll: &PayrollView, view: TaxCheckView) -> Self {
        let month = payroll.period.month;
        Self {
            view,
            uncomputable: payroll
                .problems
                .iter()
                .map(|problem| problem.employee)
                .collect(),
            later: payroll
                .shared_tax_periods
                .iter()
                .copied()
                .filter(|other| *other > month)
                .collect(),
            earlier_open: payroll
                .shared_tax_periods
                .iter()
                .copied()
                .filter(|other| *other < month)
                .collect(),
        }
    }
}

/// 核对表对话框的内容（界面分册 5.5）：汇总、同期几份工资表的说明、工具行、表、底部说明和"去个税资料"。
/// 按钮在对话框上（[`open_tax_check_dialog`]）；点按钮的事交给页面。
pub struct TaxCheckForm {
    page: WeakEntity<PayrollPage>,
    /// 编辑中的月份才能录入、导入、按扣缴端的数改 R、恢复系统数；已封账的月份只读查看。
    editable: bool,
    /// 最近一次取到的核对数据。
    view: TaxCheckView,
    /// 这个月算不出来的人（服务层的 `problems`，页面给）：没有系统数可比的行里，他们的状态写"算不出来"。
    uncomputable: BTreeSet<EmployeeId>,
    /// 同一税款所属期里工资月份在本月之后、还在编辑中的月份（由早到晚）：扣缴端的数录在后一笔上，本月不录。
    later: Vec<PayMonth>,
    /// 同一税款所属期里工资月份在本月之前、还在编辑中的月份（由早到晚）：没封账之前不能按扣缴端的数改 R。
    earlier_open: Vec<PayMonth>,
    table: Entity<TableState<TaxTable>>,
    /// 只看有差异的行。
    only_diff: bool,
    /// 勾上的人（按钮对他们生效）。
    ticked: BTreeSet<EmployeeId>,
    /// 正在读导入的文件（"从文件导入…"禁用）。
    importing: bool,
    /// 服务层拒绝时的话，画在表下面。
    problem: Option<String>,
    /// 取数失败的原因（打开时取不到就不开对话框；开着的时候重取失败才画得出来）。
    failure: Option<String>,
}

impl TaxCheckForm {
    /// `data` 是页面交来的数据（[`TaxCheckData`]）；`editable` 为假是已封账月份的只读查看。
    pub fn new(
        page: WeakEntity<PayrollPage>,
        data: TaxCheckData,
        editable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 委托点勾选框时要找的是这个视图，不是表格：先取好弱引用再建表格
        let form = cx.weak_entity();
        let table = cx.new(|cx| {
            let delegate = TaxTable::new(editable, form);
            TableState::new(delegate, window, cx)
                .row_selectable(false)
                .cell_selectable(false)
                .col_selectable(false)
                .sortable(false)
        });
        let TaxCheckData {
            view,
            uncomputable,
            later,
            earlier_open,
        } = data;
        let mut form = Self {
            page,
            editable,
            view,
            uncomputable,
            later,
            earlier_open,
            table,
            only_diff: false,
            ticked: BTreeSet::new(),
            importing: false,
            problem: None,
            failure: None,
        };
        form.push_rows(cx);
        form
    }

    /// 最近一次取到的核对数据（界面测试读）。
    pub fn view(&self) -> &TaxCheckView {
        &self.view
    }

    /// 这个月算不出来的人（界面测试读）：核对表里他们的状态写"算不出来"。
    pub fn uncomputable(&self) -> &BTreeSet<EmployeeId> {
        &self.uncomputable
    }

    /// 核对表里某一行的状态标签上的字（界面测试读）。
    pub fn label_of(&self, row: &TaxCheckRow) -> &'static str {
        status_label(row, &self.uncomputable)
    }

    /// 是不是编辑中的月份（能录入、改 R、恢复）；已封账的月份是只读查看。
    pub fn editable(&self) -> bool {
        self.editable
    }

    /// 汇总行的那句话（界面测试读）。
    pub fn summary(&self) -> String {
        summary_text(&self.view, &self.uncomputable)
    }

    /// 把核对表的某一行滚到最上面。表格只画看得见的行，界面测试核对长表时一段一段滚着核对。
    pub fn scroll_to_row(&self, row_ix: usize, cx: &mut Context<Self>) {
        self.table
            .update(cx, |table, cx| table.scroll_to_row(row_ix, cx));
    }

    /// 此刻画着的行号范围（左闭右开，界面测试读）。滚动之后要再画一帧才更新。
    pub fn visible_rows(&self, cx: &App) -> Range<usize> {
        self.table.read(cx).visible_range().rows().clone()
    }

    /// 同期几份工资表的说明；只有这一份时是 `None`（界面测试读）。
    pub fn siblings_text(&self) -> Option<String> {
        siblings_text(&self.view, &self.later)
    }

    /// 本月是不是它的税款所属期里的最后一笔（后面没有同一期的月份）。
    pub fn is_last(&self) -> bool {
        self.later.is_empty()
    }

    /// 换一份核对数据（写完之后重取）：表跟着换，勾上的人里已经不在表里的去掉。`uncomputable` 同 [`Self::new`]。
    pub fn set_view(
        &mut self,
        view: TaxCheckView,
        uncomputable: BTreeSet<EmployeeId>,
        cx: &mut Context<Self>,
    ) {
        self.view = view;
        self.uncomputable = uncomputable;
        self.failure = None;
        // 勾上的人里已经不在表里的去掉：先算出留得下的再整份换掉（`retain` 的闭包里借不到 `self`）
        let kept: BTreeSet<EmployeeId> = self
            .ticked
            .iter()
            .copied()
            .filter(|employee| self.is_listed(*employee))
            .collect();
        self.ticked = kept;
        self.push_rows(cx);
    }

    /// 取数失败的原因画在表上面；上一次的行留着。
    pub fn set_failure(&mut self, text: String, cx: &mut Context<Self>) {
        self.failure = Some(text);
        cx.notify();
    }

    /// 勾上或去掉"只看有差异的行"（界面测试也用它）。
    pub fn set_only_diff(&mut self, only_diff: bool, cx: &mut Context<Self>) {
        self.only_diff = only_diff;
        self.push_rows(cx);
    }

    /// 是不是只画有差异的行。
    pub fn only_diff(&self) -> bool {
        self.only_diff
    }

    /// 某个人在不在核对表里（这个月计发的人才有行）。
    fn is_listed(&self, employee: EmployeeId) -> bool {
        self.view.rows.iter().any(|row| row.employee_id == employee)
    }

    /// 把该画的行交给表格。
    fn push_rows(&mut self, cx: &mut Context<Self>) {
        let rows: Vec<TaxCheckRow> = self
            .view
            .rows
            .iter()
            .filter(|row| !self.only_diff || is_difference(row))
            .cloned()
            .collect();
        let ticked = self.ticked.clone();
        let uncomputable = self.uncomputable.clone();
        self.table.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            delegate.rows = rows;
            delegate.ticked = ticked;
            delegate.uncomputable = uncomputable;
            table.refresh(cx);
        });
    }

    /// 某个人勾上没有。
    pub fn is_ticked(&self, employee: EmployeeId) -> bool {
        self.ticked.contains(&employee)
    }

    /// 勾上的人，按表里的先后。
    pub fn ticked(&self) -> Vec<EmployeeId> {
        self.view
            .rows
            .iter()
            .filter(|row| self.ticked.contains(&row.employee_id))
            .map(|row| row.employee_id)
            .collect()
    }

    /// 头一个勾上的人（手工录入的人员一栏默认停在他上）；没人勾是 `None`。
    pub fn first_ticked(&self) -> Option<EmployeeId> {
        self.ticked().first().copied()
    }

    /// 这个月计发的人（核对表的行，按表里的先后）——手工录入的人员下拉、算"下一个还没录的人"用的。
    pub fn people(&self) -> &[TaxCheckRow] {
        &self.view.rows
    }

    /// 勾上或去掉某个人（勾选框被点了；界面测试也用它）。
    pub fn toggle(&mut self, employee: EmployeeId, cx: &mut Context<Self>) {
        if !self.ticked.remove(&employee) {
            self.ticked.insert(employee);
        }
        self.push_rows(cx);
        cx.notify();
    }

    /// 清掉勾选：一次操作（按扣缴端的数改 R、恢复系统数、导入）做成之后，勾选不再留着。
    pub fn clear_ticks(&mut self, cx: &mut Context<Self>) {
        self.ticked.clear();
        self.push_rows(cx);
        cx.notify();
    }

    /// 勾上的人里有差异、可以按扣缴端的数改 R 的那些（按表里的先后）。
    pub fn applicable(&self) -> Vec<&TaxCheckRow> {
        self.view
            .rows
            .iter()
            .filter(|row| self.ticked.contains(&row.employee_id) && is_difference(row))
            .collect()
    }

    /// 勾上的人里按扣缴端的数改过的那些（可以恢复系统数；按表里的先后）。
    pub fn restorable(&self) -> Vec<&TaxCheckRow> {
        self.view
            .rows
            .iter()
            .filter(|row| self.ticked.contains(&row.employee_id) && row.overridden)
            .collect()
    }

    /// "按扣缴端的数改 R…"能不能点：勾上的人里有差异的，本月是这一期的最后一笔，同一期排在前面的月份都已封账。
    pub fn can_apply(&self) -> bool {
        self.editable
            && self.is_last()
            && self.earlier_open.is_empty()
            && !self.applicable().is_empty()
    }

    /// "按扣缴端的数改 R…"灰着的原因（按钮停上去的那句，也是按钮下面那句提醒）；能点时是 `None`。
    pub fn apply_tip(&self) -> Option<String> {
        if !self.is_last() {
            later_month_tip(&self.later)
        } else {
            still_open_tip(&self.earlier_open)
        }
    }

    /// 按钮下面那句橙色提醒：同一期排在前面的月份还没封账，或者本月不是这一期的最后一笔（这时说明条里已经写了）。
    /// 禁用的按钮停上去的提示不一定看得到，所以再写一句。
    pub fn blocked_text(&self) -> Option<String> {
        self.is_last()
            .then(|| still_open_tip(&self.earlier_open))
            .flatten()
    }

    /// "恢复系统数"能不能点：勾上的人里有按扣缴端的数改过的。
    pub fn can_restore(&self) -> bool {
        self.editable && !self.restorable().is_empty()
    }

    /// "恢复系统数"灰着的原因。
    pub fn restore_tip(&self) -> Option<String> {
        (!self.can_restore()).then(|| "先在表里勾上\"已按扣缴端改\"的人".to_string())
    }

    /// 手工录入、从文件导入能不能做：编辑中的月份、本月是这一期的最后一笔、没有正在读文件。
    pub fn can_enter(&self) -> bool {
        self.editable && self.is_last() && !self.importing
    }

    /// "手工录入…""从文件导入…"灰着的原因。
    pub fn enter_tip(&self) -> Option<String> {
        later_month_tip(&self.later)
    }

    /// 正在读导入的文件（按钮禁用）。
    pub fn set_importing(&mut self, importing: bool, cx: &mut Context<Self>) {
        self.importing = importing;
        cx.notify();
    }

    /// 服务层拒绝时的话，画在表下面。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// 此刻服务层拒绝的那句话（界面测试用）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 各列的基准宽度，顺序同表里的列（界面测试用）。
    pub fn base_widths(&self, cx: &App) -> Vec<f32> {
        self.table.read(cx).delegate().widths.base_widths().to_vec()
    }
}

impl Render for TaxCheckForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let muted = cx.theme().muted_foreground;
        let summary = self.summary();
        let siblings = self.siblings_text().map(|text| {
            framed_line(
                "taxcheck-siblings",
                Alert::info("taxcheck-siblings-alert", text.clone()),
                &text,
            )
        });
        let failure = self
            .failure
            .clone()
            .map(|text| red_line("taxcheck-failed", &text, cx));
        let blocked = self
            .blocked_text()
            .map(|text| orange_line("taxcheck-apply-blocked", &text, cx));
        let problem = self
            .problem
            .clone()
            .map(|text| red_line("taxcheck-problem", &text, cx));

        let only_diff = cx.listener(|this, checked: &bool, _, cx| this.set_only_diff(*checked, cx));
        let mut tools = div()
            .id("taxcheck-tools")
            .test_support()
            .flex_shrink_0()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                Checkbox::new("taxcheck-only-diff")
                    .label("只看有差异的行")
                    .checked(self.only_diff)
                    .on_click(only_diff),
            );
        if self.editable {
            let enter_tip = self
                .enter_tip()
                .unwrap_or_else(|| "一个人一个人地录入扣缴端算出的税额".to_string());
            let import_tip = self
                .enter_tip()
                .unwrap_or_else(|| "从扣缴端导出的文件（工号、姓名、本期税额）导入".to_string());
            let apply_tip = self.apply_tip().unwrap_or_else(|| {
                "把勾上的人的「代扣个人所得税」改成扣缴端的数（要确认、记日志）".to_string()
            });
            let restore_tip = self
                .restore_tip()
                .unwrap_or_else(|| "把勾上的人的「代扣个人所得税」恢复成系统计算的数".to_string());
            tools = tools
                .child(div().flex_1())
                .child(
                    standard_button("taxcheck-enter")
                        .secondary()
                        .label("手工录入…")
                        .disabled(!self.can_enter())
                        .tooltip(enter_tip)
                        .on_click(to_page(&self.page, PayrollPage::open_agent_tax_entry)),
                )
                .child(
                    standard_button("taxcheck-import")
                        .secondary()
                        .label("从文件导入…")
                        .disabled(!self.can_enter())
                        .tooltip(import_tip)
                        .on_click(to_page(&self.page, PayrollPage::pick_agent_tax_file)),
                )
                .child(
                    metrics::quiet_danger_button("taxcheck-apply", cx)
                        .label("按扣缴端的数改 R…")
                        .disabled(!self.can_apply())
                        .tooltip(apply_tip)
                        .on_click(to_page(&self.page, PayrollPage::ask_apply_agent_tax)),
                )
                .child(
                    standard_button("taxcheck-restore")
                        .secondary()
                        .label("恢复系统数")
                        .disabled(!self.can_restore())
                        .tooltip(restore_tip)
                        .on_click(to_page(&self.page, PayrollPage::ask_restore_system_tax)),
                );
        }
        let go = standard_button("taxcheck-go-taxdata")
            .ghost()
            .label("去个税资料")
            .on_click(to_page(&self.page, PayrollPage::go_tax_data));

        // 表里此刻有行才画表格；一行都没有（这个月没有计发的人，或者勾了"只看有差异的行"而没有差异）写一句话
        let shown = self
            .view
            .rows
            .iter()
            .filter(|row| !self.only_diff || is_difference(row))
            .count();
        let empty_text = if self.only_diff {
            "没有带差异的行。"
        } else {
            "这个月没有计发的人，没有税额可以核对。"
        };
        div()
            .id("taxcheck-form")
            .test_support()
            .size_full()
            .v_flex()
            .gap_2()
            .p_4()
            .child(framed_text("taxcheck-summary", summary))
            .children(siblings)
            .children(failure)
            .child(tools)
            .children(blocked)
            .when(shown == 0, |body| {
                body.child(
                    div()
                        .id("taxcheck-empty")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .v_flex()
                        .items_center()
                        .justify_center()
                        .text_color(muted)
                        .child(text_line(empty_text)),
                )
            })
            // 表格拿剩下的高度；外面不再套别的容器，它才有高度。`table_fit::host` 只是量宽度、分列宽的容器，
            // 表格本身要作为它的子元素放进去（一期 `grid::host` 的写法）——少了这一句对话框里就没有表
            .when(shown > 0, |body| {
                body.child(
                    div()
                        .id("taxcheck-table")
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
                        ),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .h_flex()
                    .items_start()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .id("taxcheck-note")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(muted)
                            .child(text_line(if self.editable {
                                CHECK_NOTE
                            } else {
                                CLOSED_NOTE
                            })),
                    )
                    .when(self.editable, |row| {
                        row.child(div().flex_shrink_0().child(go))
                    }),
            )
            .children(problem)
    }
}

/// 打开核对表的对话框：自己拼（带表格，内容区定高，表格才有高度），底部只有"关闭"。
/// 内容区高 520，但不超过"窗口高度减去对话框的标题、底部按钮和边距"。Esc、点遮罩、右上角的关闭按钮也会关掉它：
/// 组件库这时会调 `on_close`，页面据此记下"核对表已经不在了"。
pub(super) fn open_tax_check_dialog(
    form: &Entity<TaxCheckForm>,
    page: &WeakEntity<PayrollPage>,
    title: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    let body = form.clone();
    let page = page.clone();
    let dismissed = page.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let available = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
        let height = if available < CHECK_BODY_HEIGHT {
            available
        } else {
            CHECK_BODY_HEIGHT
        };
        dialog
            .title(title.clone())
            .w(CHECK_WIDTH)
            .child(
                div()
                    .id("taxcheck-body")
                    .test_support()
                    .h(height)
                    .child(body.clone()),
            )
            .footer(
                DialogFooter::new().child(
                    standard_button("dialog-close")
                        .label("关闭")
                        .on_click(to_page(&page, PayrollPage::close_tax_check)),
                ),
            )
            .on_close({
                // 外层闭包每次绘制都会跑，这里每次克隆一份
                let dismissed = dismissed.clone();
                move |_, window, cx| {
                    if let Some(page) = dismissed.upgrade() {
                        page.update(cx, |page, cx| page.tax_check_dismissed(window, cx));
                    }
                }
            })
    });
}

// ===========================================================================
// 手工录入（界面分册 5.5 的 `agenttax-form`）
// ===========================================================================

/// 手工录入扣缴端税额的对话框内容：选人、填金额；"保存并录下一人"保存后跳到下一个还没录的人。
/// 按钮在对话框上（[`open_agent_tax_dialog`]）；调服务层的事在页面上。
pub struct AgentTaxForm {
    /// 这个月计发的人（核对表的行，按表里的先后）。
    people: Vec<TaxCheckRow>,
    /// 选人的下拉（可搜索：按姓名或工号找）。
    person: Entity<SelectState<SearchableNames>>,
    /// 下拉各项对应的员工编号，顺序与下拉一致。
    ids: Vec<EmployeeId>,
    amount: Entity<InputState>,
    /// 人员一栏的问题（没选人、这个人不在名单里或本月不计发）。
    person_problem: Option<String>,
    /// 金额一栏的问题（没填、认不出、是负数）。
    amount_problem: Option<String>,
    /// 不属于哪个字段的问题，写在表单最下面。
    problem: Option<String>,
}

impl AgentTaxForm {
    /// `people` 是这个月计发的人（核对表的行）；`start` 是一开始停在那个人上（核对表里头一个勾上的），
    /// 没有就停在"请选择"。
    pub fn new(
        people: &[TaxCheckRow],
        start: Option<EmployeeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let names: Vec<String> = people
            .iter()
            .map(|row| format!("{}（{}）", row.name, row.employee_no))
            .collect();
        let start_ix =
            start.and_then(|employee| people.iter().position(|row| row.employee_id == employee));
        let person = cx.new(|cx| searchable_select(names, start_ix, window, cx));
        // 人从下拉里选了：清掉人员一栏上一次的提示（程序改选中项不发事件，`select` 自己清）
        cx.subscribe_in(
            &person,
            window,
            |this, _, _: &SelectEvent<SearchableNames>, _, cx| this.clear_person_problem(cx),
        )
        .detach();
        let amount = cx.new(|cx| InputState::new(window, cx).placeholder("例如 325.00"));
        // 在金额框里打字：只认内容改动才清提示（`AGENTS.md` 第 10 节"表单清出错提示只认内容改动"）。回车不在这里处理：
        // 单行输入框里的回车组件库会往上交（`InputState` 的回车处理里 `cx.propagate()`，原意就是"在对话框里确认"），
        // 落到对话框的确认上——对话框的 `on_ok` 把它当成"保存并录下一人"（见 [`open_agent_tax_dialog`]）。
        // 两处都处理会存两遍（第二遍拿清空了的金额框去存下一个人）。
        cx.subscribe_in(&amount, window, |this, _, event: &InputEvent, _, cx| {
            if crate::support::content_changed(event) {
                this.clear_amount_problem(cx);
            }
        })
        .detach();
        Self {
            people: people.to_vec(),
            person,
            ids: people.iter().map(|row| row.employee_id).collect(),
            amount,
            person_problem: None,
            amount_problem: None,
            problem: None,
        }
    }

    /// 下拉里选中的人；没选是 `None`。
    pub fn selected(&self, cx: &App) -> Option<EmployeeId> {
        let ix = self.person.read(cx).selected_index(cx)?.row;
        self.ids.get(ix).copied()
    }

    /// 某个人的姓名；他不在下拉里是 `None`（通知里写"已录入某某的扣缴端税额"）。
    pub fn name_of(&self, employee: EmployeeId) -> Option<&str> {
        self.people
            .iter()
            .find(|row| row.employee_id == employee)
            .map(|row| row.name.as_str())
    }

    /// 选中某个人（界面测试用）；不在选项里时什么都不动。
    pub fn select(&mut self, employee: EmployeeId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.ids.iter().position(|found| *found == employee) {
            self.person.update(cx, |person, cx| {
                person.set_selected_index(Some(IndexPath::new(ix)), window, cx)
            });
            self.clear_person_problem(cx);
        }
    }

    /// 换一份人（写完之后重取）：下拉的选项还是这些人，只是谁录过了变了（"下一个还没录的人"跟着变）。
    pub fn set_people(&mut self, people: &[TaxCheckRow]) {
        self.people = people.to_vec();
    }

    /// 金额框里的文字，去掉首尾空白。
    pub fn amount_text(&self, cx: &App) -> String {
        self.amount.read(cx).value().trim().to_string()
    }

    /// 改金额框里的文字（界面测试用）。程序填值不发事件，所以上一次的提示由这里清。
    pub fn set_amount(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.amount
            .update(cx, |amount, cx| amount.set_value(text, window, cx));
        self.amount_problem = None;
        cx.notify();
    }

    /// 读表单：选了谁、金额是多少"分"。哪一项有问题就记下"字段编号 + 原因"，由页面写回表单就地显示。
    pub fn read(&self, cx: &App) -> Result<(EmployeeId, i64), FieldProblems> {
        let mut errors = FieldProblems::new();
        let person = self.selected(cx);
        if person.is_none() {
            errors.push((PERSON_FIELD, "请选择人员".to_string()));
        }
        let cents = match hr_domain::money::parse_cents(&self.amount_text(cx)) {
            Ok(None) => {
                errors.push((AMOUNT_FIELD, "请填写扣缴端算出的本期税额".to_string()));
                None
            }
            Ok(Some(cents)) if cents < 0 => {
                errors.push((AMOUNT_FIELD, "税额不能是负数".to_string()));
                None
            }
            Ok(Some(cents)) => Some(cents),
            Err(_) => {
                errors.push((AMOUNT_FIELD, "金额要填数字，例如 325.00".to_string()));
                None
            }
        };
        match (person, cents) {
            (Some(person), Some(cents)) => Ok((person, cents)),
            _ => Err(errors),
        }
    }

    /// 把问题写回表单（画在字段下面），光标送到第一个出错的字段上。
    pub fn set_errors(
        &mut self,
        errors: FieldProblems,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.person_problem = None;
        self.amount_problem = None;
        self.problem = None;
        for (field, text) in errors {
            if field == PERSON_FIELD {
                self.person_problem = Some(text);
            } else if field == AMOUNT_FIELD {
                self.amount_problem = Some(text);
            } else {
                self.problem = Some(text);
            }
        }
        if self.person_problem.is_some() {
            self.person
                .update(cx, |person, cx| person.focus(window, cx));
        } else if self.amount_problem.is_some() {
            self.amount
                .update(cx, |amount, cx| amount.focus(window, cx));
        }
        cx.notify();
    }

    /// 服务层拒绝时的问题（`AppError::Issues` 的每一条，`field` 是服务层的"人员"或"金额"）：按字段写回，
    /// 画在字段下面（服务层的每句话自带"某（工号）"，原样显示）。
    pub fn set_issues(
        &mut self,
        errors: Vec<DomainError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mapped: FieldProblems = errors
            .into_iter()
            .map(|error| {
                let field = match error.field {
                    Some(FIELD_PERSON) => PERSON_FIELD,
                    Some(FIELD_AMOUNT) => AMOUNT_FIELD,
                    _ => ENTRY_PROBLEM_LINE,
                };
                (field, error.message)
            })
            .collect();
        self.set_errors(mapped, window, cx);
    }

    /// 服务层一句话的拒绝（本月不是这一期的最后一笔……）：写在表单最下面。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// 此刻人员一栏的问题（界面测试用）。
    pub fn person_problem(&self) -> Option<&str> {
        self.person_problem.as_deref()
    }

    /// 此刻金额一栏的问题（界面测试用）。
    pub fn amount_problem(&self) -> Option<&str> {
        self.amount_problem.as_deref()
    }

    /// 此刻表单最下面的问题（界面测试用）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    fn clear_person_problem(&mut self, cx: &mut Context<Self>) {
        if self.person_problem.take().is_some() {
            cx.notify();
        }
    }

    fn clear_amount_problem(&mut self, cx: &mut Context<Self>) {
        if self.amount_problem.take().is_some() {
            cx.notify();
        }
    }

    /// 当前选中的是下拉里的第几个；没选是 `None`。
    fn current_index(&self, cx: &App) -> Option<usize> {
        let selected = self.selected(cx)?;
        self.ids.iter().position(|employee| *employee == selected)
    }

    /// 下一次"保存并录下一人"之后停到谁身上：当前这个人之后头一个计发、还没录扣缴端税额的人（到末尾再从头找，
    /// 每个人只看一次）；没选人时从头一个找起。都录过了是 `None`。
    pub fn next_unentered(&self, cx: &App) -> Option<EmployeeId> {
        let total = self.people.len();
        if total == 0 {
            return None;
        }
        let current = self.current_index(cx);
        (0..total).find_map(|step| {
            let ix = match current {
                Some(current) => (current + step) % total,
                None => step,
            };
            let row = self.people.get(ix)?;
            (row.agent_cents.is_none()).then_some(row.employee_id)
        })
    }

    /// 保存之后跳到下一个还没录的人，金额框清空、光标回到金额框。返回假表示都录过了（没有下一个）。
    pub fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(next) = self.next_unentered(cx) else {
            return false;
        };
        self.select(next, window, cx);
        self.amount
            .update(cx, |amount, cx| amount.set_value("", window, cx));
        self.amount_problem = None;
        self.problem = None;
        self.amount
            .update(cx, |amount, cx| amount.focus(window, cx));
        cx.notify();
        true
    }
}

impl Render for AgentTaxForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let person_problem = self.person_problem.clone();
        let form = Form::new()
            .columns(1)
            .child(
                field()
                    .label("人员")
                    .required(true)
                    .child(
                        Select::new(&self.person)
                            .id(PERSON_FIELD)
                            .placeholder("请选择，或输入姓名、工号查找")
                            .w_full()
                            .h(CONTROL_HEIGHT),
                    )
                    .when_some(person_problem, |this, problem| {
                        // 画的时候才取主题色（字段构造函数手里没有 cx）
                        this.description_fn(move |_, cx| {
                            widgets::problem_line(problem_id(PERSON_FIELD), &problem, cx)
                        })
                    }),
            )
            .child(text_field(
                AMOUNT_FIELD,
                "扣缴端算出的本期税额（元）",
                &self.amount,
                true,
                self.amount_problem.as_deref(),
                cx,
            ));
        let problem = self
            .problem
            .clone()
            .map(|text| red_line(ENTRY_PROBLEM_LINE, &text, cx));
        div()
            .id("agenttax-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            .child(form)
            .child(
                div()
                    .id("agenttax-note")
                    .test_support()
                    .text_xs()
                    .text_color(muted)
                    .child(text_line(ENTRY_NOTE)),
            )
            .children(problem)
    }
}

/// 打开手工录入的对话框：自己拼（底部有三个按钮：取消、保存、保存并录下一人），叠在核对表上面。
/// 内容区和 `support::form_dialog` 一样按窗口高度限高、在对话框里滚动；编号另起（`agenttax-body`、
/// `agenttax-cancel`），不和 `form_dialog` 的固定编号撞号。对话框里按回车等于"保存并录下一人"（见下面的 `on_ok`）。
pub(super) fn open_agent_tax_dialog(
    form: &Entity<AgentTaxForm>,
    page: &WeakEntity<PayrollPage>,
    window: &mut Window,
    cx: &mut App,
) {
    let body = form.clone();
    let page = page.clone();
    let dismissed = page.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let body_max_height = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
        dialog
            .title("手工录入扣缴端税额")
            .w(ENTRY_WIDTH)
            .child(
                div()
                    .id("agenttax-body")
                    .test_support()
                    // 高度上限写在里面的滚动容器上（包装器会把它保留到最外层）；登记测试用的编号放在外面这层
                    .child(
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
                    .child(
                        standard_button("agenttax-cancel")
                            .label("取消")
                            .on_click(to_page(&page, PayrollPage::close_agent_tax_entry)),
                    )
                    .child(
                        standard_button("agenttax-save-close")
                            .label("保存")
                            .on_click(to_page(&page, PayrollPage::save_agent_tax_and_close)),
                    )
                    .child(
                        standard_button("agenttax-save")
                            .label("保存并录下一人")
                            .primary()
                            .on_click(to_page(&page, PayrollPage::save_agent_tax_and_next)),
                    ),
            )
            // 在对话框里按回车（单行输入框会把回车交上来）等于点主按钮"保存并录下一人"。组件库对话框默认的确认是直接
            // 关掉对话框：不设这一条，在金额框里按一下回车对话框就没了、什么都没存。返回假：对话框不在这里关，
            // 关不关由页面定（有问题留着就地提示，都录完了才关）。
            .on_ok({
                let page = page.clone();
                move |_, window, cx| {
                    if let Some(page) = page.upgrade() {
                        page.update(cx, |page, cx| page.save_agent_tax_and_next(window, cx));
                    }
                    false
                }
            })
            .on_close({
                let dismissed = dismissed.clone();
                move |_, window, cx| {
                    if let Some(page) = dismissed.upgrade() {
                        page.update(cx, |page, cx| page.agent_tax_entry_dismissed(window, cx));
                    }
                }
            })
    });
}

// ===========================================================================
// 从文件导入的预览（界面分册 5.5 的 `agenttax-import`）
// ===========================================================================

/// 导入预览表的列：行号、工号、姓名、本期税额、结果（界面分册 5.5）。基准宽度加起来 752，比 920 宽的对话框的
/// 内容区窄：各列按比例铺满，不出横向滚动条。
static IMPORT_COLUMNS: [grid::GridColumn; 5] = [
    grid::GridColumn::right("row_no", "行号", 60.),
    grid::GridColumn::new("employee_no", "工号", 92.),
    grid::GridColumn::new("name", "姓名", 80.),
    grid::GridColumn::right("amount", "本期税额", 130.),
    grid::GridColumn::new("note", "结果", 390.),
];

/// 导入预览表：自己的委托（整行按"可写入 / 提醒 / 错误"上色），列宽跟着表格的实际宽度伸缩。
struct ImportTable {
    rows: Vec<ImportRow>,
    widths: ColumnWidths,
}

impl ImportTable {
    fn new() -> Self {
        Self {
            rows: Vec::new(),
            widths: ColumnWidths::new(IMPORT_COLUMNS.iter().map(|column| px(column.base))),
        }
    }
}

impl FitsColumns for ImportTable {
    fn column_widths(&mut self) -> &mut ColumnWidths {
        &mut self.widths
    }
}

impl TableDelegate for ImportTable {
    fn columns_count(&self, _: &App) -> usize {
        IMPORT_COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = &IMPORT_COLUMNS[col_ix];
        Column::new(column.key, column.title.as_ref())
            .resizable(true)
            .movable(false)
            .width(self.widths.get(col_ix))
            .min_width(px(MIN_COLUMN_WIDTH))
            .when(column.align == grid::Align::Right, |column| {
                column.text_right()
            })
    }

    /// 斑马纹只画在数据行上；提醒的行整行橙色（橙 = 提醒），错误的行整行红色（红 = 错误），可写入的不着色。
    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let line = grid::zebra_row(row_ix, cx);
        match self.rows.get(row_ix).map(|row| row.tone) {
            Some(ImportTone::Reminder) => line.text_color(theme.warning),
            Some(ImportTone::Error) => line.text_color(theme.danger),
            Some(ImportTone::Plain) | None => line,
        }
    }

    // 各列铺满表格之后，末尾不再留组件库默认的空隙
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        table_fit::trailing_column()
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let Some(column) = IMPORT_COLUMNS.get(col_ix) else {
            return div().into_any_element();
        };
        let text = match column.key {
            "row_no" => row.row_no.to_string(),
            "employee_no" => row.employee_no.clone(),
            "name" => row.name.clone(),
            "amount" => row.amount.clone(),
            _ => row.note.clone(),
        };
        // 不写入的行姓名、税额两格写"—"；结果一栏空着就是空着
        if text.is_empty() && column.key != "note" {
            return div()
                .child("—")
                .text_color(theme.muted_foreground)
                .into_any_element();
        }
        div().child(text.clone()).test_text(text).into_any_element()
    }
}

/// 导入预览对话框的内容（界面分册 5.5）：汇总行、文件名、（有错误时）一句红字、（没有可写入的人时）一句提醒、
/// 预览表、（服务层拒绝时）原因。按钮在对话框上（[`open_agent_tax_import_dialog`]）。
pub struct AgentTaxImportForm {
    month: PayMonth,
    /// 导入的是哪个文件（确认时服务层再读一遍）。
    path: PathBuf,
    file_name: String,
    /// 汇总行、没有可写入的人时的那一句：打开时拼好（界面测试读）。
    summary: String,
    nothing: Option<String>,
    /// 有错误的行（税额不是数字或为负）的行数：有则确认键灰着。
    bad_amounts: usize,
    /// 不在名单里或本月不计发、被跳过的人数（通知里写"跳过几人"，和服务层日志里的数是同一个）。
    skipped_people: usize,
    /// 可写入的人数：一个都没有时确认键灰着。
    writable: usize,
    table: Entity<TableState<ImportTable>>,
    rows: Vec<ImportRow>,
    /// 正在后台写入（点了"确认导入"）：确认键灰着，免得写两遍。
    applying: bool,
    /// 服务层拒绝时的话，画在表下面。
    problem: Option<String>,
}

impl AgentTaxImportForm {
    /// `preview` 是服务层对这份文件的预览（`preview_agent_tax_import`）。
    pub fn new(
        month: PayMonth,
        path: PathBuf,
        preview: &AgentTaxImportPreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rows = import_rows(preview);
        let table = cx.new(|cx| {
            let mut delegate = ImportTable::new();
            delegate.rows = rows.clone();
            TableState::new(delegate, window, cx)
                .row_selectable(false)
                .cell_selectable(false)
                .col_selectable(false)
                .sortable(false)
        });
        Self {
            month,
            path,
            file_name: preview.file_name.clone(),
            summary: import_summary(preview),
            nothing: import_nothing_text(preview),
            bad_amounts: preview.bad_amounts.len(),
            skipped_people: preview.unmatched.len(),
            writable: preview.rows.len(),
            table,
            rows,
            applying: false,
            problem: None,
        }
    }

    /// 等着确认的那一份：哪个月、哪个文件；正在写入时是 `None`（不能再点）。
    pub fn pending(&self) -> Option<(PayMonth, PathBuf)> {
        (!self.applying).then(|| (self.month, self.path.clone()))
    }

    /// 预览表里的行（界面测试读）：先列可写入的，再列不写入的。
    pub fn rows(&self) -> &[ImportRow] {
        &self.rows
    }

    /// 汇总行（界面测试读）。
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// 没有可写入的人时的那一句；有是 `None`（界面测试读）。
    pub fn nothing_text(&self) -> Option<&str> {
        self.nothing.as_deref()
    }

    /// 有错误的行几行（界面测试读）。
    pub fn bad_amounts(&self) -> usize {
        self.bad_amounts
    }

    /// 被跳过（不在名单里或本月不计发）的人数（界面测试读）。
    pub fn skipped_people(&self) -> usize {
        self.skipped_people
    }

    /// 确认键能不能点：没有错误的行、有可写入的人、没有正在写入。
    pub fn can_confirm(&self) -> bool {
        !self.applying && self.bad_amounts == 0 && self.writable > 0
    }

    /// 开始后台写入（点了"确认导入"）。
    pub fn start_applying(&mut self, cx: &mut Context<Self>) {
        self.applying = true;
        self.problem = None;
        cx.notify();
    }

    /// 后台写入结束（成了或者被拒）。
    pub fn stop_applying(&mut self, cx: &mut Context<Self>) {
        self.applying = false;
        cx.notify();
    }

    /// 服务层拒绝时的话，画在表下面。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// 此刻服务层拒绝的那句话（界面测试用）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 各列的基准宽度，顺序同表里的列（界面测试用）。
    pub fn base_widths(&self, cx: &App) -> Vec<f32> {
        self.table.read(cx).delegate().widths.base_widths().to_vec()
    }
}

impl Render for AgentTaxImportForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let muted = cx.theme().muted_foreground;
        let summary = self.summary.clone();
        let file_line = format!(
            "文件：{}。确认后只写入\"可写入\"的行，跳过的行不写；写入之前程序会先自动备份。",
            self.file_name
        );
        let errors = (self.bad_amounts > 0).then(|| {
            red_line(
                "agenttax-import-errors",
                &format!(
                    "有 {} 行的税额不是数字或为负，这一批不会写入。先在文件里改好，再导入一次。",
                    self.bad_amounts
                ),
                cx,
            )
        });
        let nothing = self
            .nothing
            .clone()
            .map(|text| orange_line("agenttax-import-nothing", &text, cx));
        let problem = self
            .problem
            .clone()
            .map(|text| red_line("agenttax-import-problem", &text, cx));
        div()
            .id("agenttax-import")
            .test_support()
            .size_full()
            .v_flex()
            .gap_2()
            .p_4()
            .child(framed_text("agenttax-import-summary", summary))
            .child(
                div()
                    .id("agenttax-import-file")
                    .test_support()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child(text_line(file_line)),
            )
            .children(errors)
            .children(nothing)
            // 表格拿剩下的高度；外面不再套别的容器，它才有高度。`table_fit::host` 只是量宽度、分列宽的容器，
            // 表格本身要作为它的子元素放进去（一期 `grid::host` 的写法）
            .child(
                div()
                    .id("agenttax-import-rows")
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
                    ),
            )
            .children(problem)
    }
}

/// 打开导入预览的对话框：自己拼（内容区定高，表格才有高度），叠在核对表上面；右下角"取消"和"确认导入"
/// （有错误的行、没有可写入的人、正在写入时禁用——有错整批不写）。编号另起（`agenttax-import-body`、
/// `agenttax-import-cancel`），不和核对表的 `dialog-close` 撞号。
pub(super) fn open_agent_tax_import_dialog(
    form: &Entity<AgentTaxImportForm>,
    page: &WeakEntity<PayrollPage>,
    window: &mut Window,
    cx: &mut App,
) {
    let body = form.clone();
    let page = page.clone();
    let dismissed = page.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        // 内容区高 440，但不超过"窗口高度减去对话框的标题、底部按钮和边距"
        let available = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
        let height = if available < IMPORT_BODY_HEIGHT {
            available
        } else {
            IMPORT_BODY_HEIGHT
        };
        // 每次绘制都重画：正在后台写入的那一会儿确认键是灰的
        let confirm_disabled = !body.read(cx).can_confirm();
        dialog
            .title("从文件导入扣缴端税额：预览")
            .w(IMPORT_WIDTH)
            .child(
                div()
                    .id("agenttax-import-body")
                    .test_support()
                    .h(height)
                    .child(body.clone()),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        standard_button("agenttax-import-cancel")
                            .label("取消")
                            .on_click(to_page(&page, PayrollPage::close_agent_tax_import)),
                    )
                    .child(
                        standard_button("agenttax-import-confirm")
                            .label("确认导入")
                            .primary()
                            .disabled(confirm_disabled)
                            .on_click(to_page(&page, PayrollPage::confirm_agent_tax_import)),
                    ),
            )
            .on_close({
                let dismissed = dismissed.clone();
                move |_, window, cx| {
                    if let Some(page) = dismissed.upgrade() {
                        page.update(cx, |page, cx| page.agent_tax_import_dismissed(window, cx));
                    }
                }
            })
    });
}

// ---------------------------------------------------------------------------
// 单元测试：判状态、拼句子、列宽（都不用开窗口；数据全是编造的）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use hr_app::pay::view::AgentTaxRow;
    use hr_domain::pay_model::TaxPeriod;

    /// 一行的核对数据（金额以元给）。
    #[allow(clippy::too_many_arguments)]
    fn row(
        id: i64,
        no: &str,
        name: &str,
        system: Option<&str>,
        stored: Option<&str>,
        agent: Option<&str>,
        diff: Option<&str>,
        overridden: bool,
    ) -> TaxCheckRow {
        let cents = |text: Option<&str>| {
            text.map(|text| {
                hr_domain::money::parse_cents(text)
                    .expect("金额写法有效")
                    .expect("不是空金额")
            })
        };
        TaxCheckRow {
            employee_id: EmployeeId(id),
            employee_no: no.to_string(),
            name: name.to_string(),
            system_cents: cents(system),
            stored_cents: cents(stored),
            agent_cents: cents(agent),
            diff_cents: cents(diff),
            overridden,
        }
    }

    fn month(text: &str) -> PayMonth {
        PayMonth::parse(text).expect("测试月份有效")
    }

    fn view(rows: Vec<TaxCheckRow>, unresolved: usize, siblings: &[&str]) -> TaxCheckView {
        TaxCheckView {
            month: month("2027-01"),
            tax_period: TaxPeriod::parse("2027-02").expect("测试税款所属期有效"),
            siblings: siblings.iter().map(|text| month(text)).collect(),
            rows,
            unresolved,
        }
    }

    fn names(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_string()).collect()
    }

    /// 没有算不出来的人（没点过计算的月份）。
    fn nobody() -> BTreeSet<EmployeeId> {
        BTreeSet::new()
    }

    #[test]
    fn the_status_follows_the_agent_figure_the_difference_and_the_override() {
        let same = row(
            1,
            "T0001",
            "测试甲",
            Some("111.00"),
            Some("111.00"),
            Some("111.00"),
            Some("0.00"),
            false,
        );
        assert_eq!(status_of(&same), RowStatus::Matched);
        assert_eq!(RowStatus::Matched.label(), "一致");

        let missing = row(
            2,
            "T0002",
            "测试乙",
            Some("111.00"),
            Some("111.00"),
            None,
            None,
            false,
        );
        assert_eq!(status_of(&missing), RowStatus::Unentered);
        assert_eq!(RowStatus::Unentered.label(), "未录入");

        // 录了、却没有系统数可比（月份没点过"计算"，或这个人算不出来）：服务层把系统数、生效的 R、差额都给成空，
        // 也不计入未处理的差异——这一行既不是一致，也不是有差异，不能画成"一致"
        let uncompared = row(6, "T0006", "测试己", None, None, Some("88.00"), None, false);
        assert_eq!(status_of(&uncompared), RowStatus::Uncompared);
        assert_eq!(RowStatus::Uncompared.label(), "未计算");
        assert_ne!(status_of(&uncompared), RowStatus::Matched);
        assert!(is_uncompared(&uncompared));
        assert!(!is_difference(&uncompared), "没有差额，不算未处理的差异");

        let different = row(
            3,
            "T0003",
            "测试丙",
            Some("111.00"),
            Some("111.00"),
            Some("100.00"),
            Some("-11.00"),
            false,
        );
        assert_eq!(status_of(&different), RowStatus::Difference);
        assert_eq!(RowStatus::Difference.label(), "有差异");
        assert!(is_difference(&different));
        assert!(!is_difference(&same) && !is_difference(&missing));

        let overridden = row(
            4,
            "T0004",
            "测试丁",
            Some("111.00"),
            Some("120.00"),
            Some("120.00"),
            Some("0.00"),
            true,
        );
        assert_eq!(status_of(&overridden), RowStatus::Overridden);
        assert_eq!(RowStatus::Overridden.label(), "已按扣缴端改");

        // 改过之后扣缴端又给了别的数：对不上，仍是"有差异"（记号还在，由 `overridden` 决定）
        let changed_again = row(
            5,
            "T0005",
            "测试戊",
            Some("111.00"),
            Some("120.00"),
            Some("125.00"),
            Some("5.00"),
            true,
        );
        assert_eq!(status_of(&changed_again), RowStatus::Difference);
        assert!(changed_again.overridden);
    }

    /// 没有系统数可比的行，标签按原因分两种：还没计算（"未计算"）和算过、这个人仍然算不出来（"算不出来"）。
    #[test]
    fn the_label_tells_apart_what_was_never_calculated_from_what_cannot_be_computed() {
        let nobody = BTreeSet::new();
        let mut broken = BTreeSet::new();
        broken.insert(EmployeeId(6));
        let uncompared = row(6, "T0006", "测试己", None, None, Some("88.00"), None, false);
        assert_eq!(
            status_label(&uncompared, &nobody),
            "未计算",
            "这个月还没点过计算"
        );
        assert_eq!(
            status_label(&uncompared, &broken),
            "算不出来",
            "算过，这个人仍然算不出来"
        );
        // 别的状态不看这个名单：对得上的人不会因为被列进去改了说法
        let same = row(
            1,
            "T0001",
            "测试甲",
            Some("1.00"),
            Some("1.00"),
            Some("1.00"),
            Some("0.00"),
            false,
        );
        broken.insert(EmployeeId(1));
        assert_eq!(status_label(&same, &broken), "一致");
    }

    #[test]
    fn the_summary_counts_people_figures_and_differences() {
        let rows = vec![
            row(
                1,
                "T0001",
                "测试甲",
                Some("1.00"),
                Some("1.00"),
                Some("1.00"),
                Some("0.00"),
                false,
            ),
            row(
                2,
                "T0002",
                "测试乙",
                Some("1.00"),
                Some("1.00"),
                Some("2.00"),
                Some("1.00"),
                false,
            ),
            row(
                3,
                "T0003",
                "测试丙",
                Some("1.00"),
                Some("1.00"),
                None,
                None,
                false,
            ),
        ];
        assert_eq!(
            summary_text(&view(rows.clone(), 1, &[]), &nobody()),
            "税款所属期 2027-02 · 共 3 人 · 已录入扣缴端税额 2 人 · 还有 1 处差异没处理"
        );
        // 没有差异、但还有人没录：不写"全部一致"
        let all_entered = vec![
            row(
                1,
                "T0001",
                "测试甲",
                Some("1.00"),
                Some("1.00"),
                Some("1.00"),
                Some("0.00"),
                false,
            ),
            row(
                2,
                "T0002",
                "测试乙",
                Some("1.00"),
                Some("1.00"),
                None,
                None,
                false,
            ),
        ];
        assert_eq!(
            summary_text(&view(all_entered.clone(), 0, &[]), &nobody()),
            "税款所属期 2027-02 · 共 2 人 · 已录入扣缴端税额 1 人"
        );
        let matching = vec![row(
            1,
            "T0001",
            "测试甲",
            Some("1.00"),
            Some("1.00"),
            Some("1.00"),
            Some("0.00"),
            false,
        )];
        assert_eq!(
            summary_text(&view(matching.clone(), 0, &[]), &nobody()),
            "税款所属期 2027-02 · 共 1 人 · 已录入扣缴端税额 1 人 · 全部一致"
        );
        assert!(!rows.is_empty(), "场景本身：上面第一句用的三行");

        // 录了、但没有系统数可比（没点过计算）：不写"全部一致"，提醒先计算
        let never_calculated = vec![
            row(6, "T0006", "测试己", None, None, Some("88.00"), None, false),
            row(2, "T0002", "测试乙", None, None, None, None, false),
        ];
        let never = view(never_calculated, 0, &[]);
        assert_eq!(
            summary_text(&never, &nobody()),
            "税款所属期 2027-02 · 共 2 人 · 已录入扣缴端税额 1 人 · 其中 1 人没有系统数，先点「计算」"
        );
        assert!(!all_matched(&never), "没有人可比，不算全部一致");

        // 算过、这个人仍然算不出来：同一句换成"算不出来"，不叫人去点"计算"
        let mut broken = BTreeSet::new();
        broken.insert(EmployeeId(6));
        assert_eq!(
            summary_text(&never, &broken),
            "税款所属期 2027-02 · 共 2 人 · 已录入扣缴端税额 1 人 · 其中 1 人算不出来，没有系统数可比"
        );
        assert_eq!(
            uncompared_sentence(&never, &broken).as_deref(),
            Some("1 人算不出来，没有系统数可比")
        );
        assert_eq!(
            uncompared_sentence(&view(matching.clone(), 0, &[]), &broken),
            None,
            "没有这种行就没有这一句"
        );

        // 既有差异、又有人没有系统数：两句都写
        let mixed = vec![
            row(
                1,
                "T0001",
                "测试甲",
                Some("1.00"),
                Some("1.00"),
                Some("2.00"),
                Some("1.00"),
                false,
            ),
            row(6, "T0006", "测试己", None, None, Some("88.00"), None, false),
        ];
        assert_eq!(
            summary_text(&view(mixed, 1, &[]), &nobody()),
            "税款所属期 2027-02 · 共 2 人 · 已录入扣缴端税额 2 人 · 还有 1 处差异没处理 · 其中 1 人没有系统数，先点「计算」"
        );

        // 一行都没有：没有人，谈不上一致
        let empty = view(Vec::new(), 0, &[]);
        assert_eq!(
            summary_text(&empty, &nobody()),
            "税款所属期 2027-02 · 共 0 人 · 已录入扣缴端税额 0 人"
        );
        assert!(!all_matched(&empty));
        assert!(
            !all_matched(&view(all_entered, 0, &[])),
            "有人没录，不算全部一致"
        );
        assert!(all_matched(&view(matching, 0, &[])));
    }

    /// 页面横幅那一句：每一行都对得上才写成功色的"一致"；只录了一部分人写还有几人没录；有人录了却没有系统数可比
    /// 提醒先计算；这个月没有计发的人时没有这一条。
    #[test]
    fn the_notice_is_success_only_when_every_row_matches() {
        let matched = |id: i64, name: &str| {
            row(
                id,
                "T0001",
                name,
                Some("1.00"),
                Some("1.00"),
                Some("1.00"),
                Some("0.00"),
                false,
            )
        };
        let unentered = |id: i64, name: &str| {
            row(
                id,
                "T0001",
                name,
                Some("1.00"),
                Some("1.00"),
                None,
                None,
                false,
            )
        };
        let notice = |rows: Vec<TaxCheckRow>, unresolved: usize| {
            notice_text(&view(rows, unresolved, &[]), &nobody())
        };

        // 没有计发的人：不画横幅
        assert_eq!(notice(Vec::new(), 0), None);

        // 一个人都没录
        assert_eq!(
            notice(vec![unentered(1, "测试甲")], 0),
            Some((TaxNotice::Info, "还没有录入扣缴端算出的税额。".to_string()))
        );

        // 有没处理的差异：警示
        let different = row(
            2,
            "T0002",
            "测试乙",
            Some("1.00"),
            Some("1.00"),
            Some("2.00"),
            Some("1.00"),
            false,
        );
        assert_eq!(
            notice(
                vec![
                    matched(1, "测试甲"),
                    different.clone(),
                    unentered(3, "测试丙")
                ],
                1
            ),
            Some((
                TaxNotice::Warning,
                "税额核对：还有 1 处差异没处理。".to_string()
            ))
        );

        // 没有差异，但录了的那个没有系统数可比（没点过计算）：不是成功色，提醒先计算
        let never_calculated = row(6, "T0006", "测试己", None, None, Some("88.00"), None, false);
        assert_eq!(
            notice(vec![never_calculated.clone(), unentered(2, "测试乙")], 0),
            Some((
                TaxNotice::Info,
                "税额核对：已录入 1 人的扣缴端税额，其中 1 人没有系统数，先点「计算」。"
                    .to_string()
            ))
        );
        // 算过、他仍然算不出来：同样不是成功色，话换成"算不出来"
        let mut broken = BTreeSet::new();
        broken.insert(EmployeeId(6));
        assert_eq!(
            notice_text(&view(vec![never_calculated], 0, &[]), &broken),
            Some((
                TaxNotice::Info,
                "税额核对：已录入 1 人的扣缴端税额，其中 1 人算不出来，没有系统数可比。"
                    .to_string()
            ))
        );

        // 只录了一部分人，录了的都对得上：不能说"一致（N 人）"，N 个人里大半没录
        assert_eq!(
            notice(
                vec![
                    matched(1, "测试甲"),
                    unentered(2, "测试乙"),
                    unentered(3, "测试丙")
                ],
                0
            ),
            Some((
                TaxNotice::Info,
                "税额核对：已录入 1 人，还有 2 人没有录入扣缴端税额。".to_string()
            ))
        );

        // 每一行都对得上：成功色，N 是计发的人数
        assert_eq!(
            notice(vec![matched(1, "测试甲"), matched(2, "测试乙")], 0),
            Some((TaxNotice::Success, "税额核对一致（2 人）。".to_string()))
        );

        // 服务层数的未处理差异和行对不上（按理不会）：都录了，服务层说没有差异，可有一行的差额不是 0——不报成功
        assert_eq!(
            notice(vec![matched(1, "测试甲"), different], 0),
            Some((
                TaxNotice::Warning,
                "税额核对：还有 1 行没有对上。".to_string()
            ))
        );
    }

    #[test]
    fn the_siblings_text_names_the_other_payments_in_the_tax_period() {
        let only = view(Vec::new(), 0, &[]);
        assert_eq!(
            siblings_text(&only, &[]),
            None,
            "只有这一份工资表时没有说明"
        );

        let closed_before = view(Vec::new(), 0, &["2026-12"]);
        assert_eq!(
            siblings_text(&closed_before, &[]).as_deref(),
            Some(
                "这个税款所属期里还有 2026-12 工资表：几份合并计税，本月的三列是这几份合起来的数。"
            )
        );

        let before_it = view(Vec::new(), 0, &[]);
        assert_eq!(
            siblings_text(&before_it, &[month("2027-02"), month("2027-03")]).as_deref(),
            Some(
                "扣缴端的数录在后一笔（2027-02、2027-03）上，本月只看自己的数，不能录入、也不能按扣缴端的数改 R。"
            )
        );
        assert_eq!(
            later_month_tip(&[month("2027-02")]).as_deref(),
            Some("扣缴端的数录在后一笔 2027-02 上，本月不用录；到后一笔的税额核对里录入、改 R")
        );
        assert_eq!(later_month_tip(&[]), None);
    }

    #[test]
    fn the_apply_impact_starts_with_the_warning_and_caps_the_names() {
        let impact = apply_impact(&names(&["测试甲", "测试乙"]));
        assert_eq!(impact.len(), 3);
        assert_eq!(impact[0], APPLY_WARNING, "第一条是警示");
        assert_eq!(
            impact[1],
            "将把以下 2 人的「代扣个人所得税」改成扣缴端的数：测试甲、测试乙。"
        );
        assert_eq!(
            impact[2],
            "系统数留着，随时可以在这里恢复；这次修改记进操作日志。"
        );

        let seven: Vec<String> = (1..=7).map(|ix| format!("测试{ix}")).collect();
        let capped = apply_impact(&seven);
        assert!(capped[1].starts_with("将把以下 7 人的「代扣个人所得税」改成扣缴端的数：测试1、测试2、测试3、测试4、测试5……等 7 人。"), "{}", capped[1]);
        assert!(!capped[1].contains("测试6"), "只列 5 个：{}", capped[1]);

        let restore = restore_impact(&names(&["测试甲"]));
        assert_eq!(
            restore,
            vec![
                "将把 1 人的「代扣个人所得税」恢复成系统计算的数，实发按它重算。".to_string(),
                "这次修改记进操作日志。".to_string(),
            ]
        );
    }

    /// 和服务层拒绝时的话一字不差（`crates/hr-app/src/pay/tax_check.rs` 的 `earlier_months_still_open`）：
    /// 那边是模块私有的，界面自己拼；两边走样了这条测试指不出来，要靠评审对照——所以把那边的两句原样抄在这里。
    #[test]
    fn the_still_open_tip_reads_like_the_service_refusal() {
        assert_eq!(still_open_tip(&[]), None);
        assert_eq!(
            still_open_tip(&[month("2026-12")]).as_deref(),
            Some("同一税款所属期的 2026-12 还没有封账，先封账它，再按扣缴端的数改 R")
        );
        assert_eq!(
            still_open_tip(&[month("2026-11"), month("2026-12")]).as_deref(),
            Some(
                "同一税款所属期的 2026-11、2026-12 还没有封账，先按月份先后封账，再按扣缴端的数改 R"
            )
        );
    }

    fn agent_row(row_no: u32, id: i64, no: &str, name: &str, cents: i64) -> AgentTaxRow {
        AgentTaxRow {
            row_no,
            employee: EmployeeId(id),
            employee_no: no.to_string(),
            name: name.to_string(),
            agent_cents: cents,
        }
    }

    fn preview() -> AgentTaxImportPreview {
        AgentTaxImportPreview {
            file_name: "扣缴端税额（编造）.xlsx".to_string(),
            rows: vec![
                agent_row(2, 1, "T0001", "测试甲", 11_100),
                agent_row(4, 3, "T0003", "测试丙", 22_200),
                agent_row(7, 5, "T0005", "测试戊", 0),
            ],
            duplicate_numbers: vec![(5, "T0001".to_string())],
            name_mismatches: vec![(4, "测试丙写错了".to_string(), "测试丙".to_string())],
            unmatched: vec![(3, "T9999".to_string()), (6, "T0002".to_string())],
            bad_amounts: vec![(8, "abc".to_string()), (9, String::new())],
            has_errors: true,
        }
    }

    #[test]
    fn the_import_rows_list_writable_rows_first_and_skipped_ones_by_line() {
        let rows = import_rows(&preview());
        let lines: Vec<(u32, &str, ImportTone)> = rows
            .iter()
            .map(|row| (row.row_no, row.employee_no.as_str(), row.tone))
            .collect();
        assert_eq!(
            lines,
            vec![
                (2, "T0001", ImportTone::Plain),
                // 姓名和档案不一致：照样写（在 `rows` 里），橙色提醒
                (4, "T0003", ImportTone::Reminder),
                (7, "T0005", ImportTone::Plain),
                // 不写入的行按文件里的行号排
                (3, "T9999", ImportTone::Reminder),
                (5, "T0001", ImportTone::Reminder),
                (6, "T0002", ImportTone::Reminder),
                (8, "", ImportTone::Error),
                (9, "", ImportTone::Error),
            ]
        );
        // 可写入的行带姓名和金额（千分位、两位小数）；不写入的行这两格空着（表里画成"—"）
        assert_eq!(
            (rows[0].name.as_str(), rows[0].amount.as_str()),
            ("测试甲", "111.00")
        );
        assert_eq!(
            rows[1].note,
            "可写入；文件里的姓名是「测试丙写错了」，和档案不一致，以工号为准"
        );
        assert_eq!((rows[2].amount.as_str()), ("0.00"));
        assert_eq!((rows[3].name.as_str(), rows[3].amount.as_str()), ("", ""));
        assert!(rows[3].note.contains("不在名单里"), "{}", rows[3].note);
        assert!(rows[4].note.contains("工号重复"), "{}", rows[4].note);
        assert_eq!(
            rows[6].note,
            "税额「abc」不是数字或为负：这一批不会写入，先在文件里改好"
        );
        assert!(
            rows[7].note.starts_with("税额（空着）不是数字或为负"),
            "{}",
            rows[7].note
        );
    }

    #[test]
    fn the_import_summary_counts_writable_skipped_and_bad_rows() {
        let preview = preview();
        assert_eq!(
            import_summary(&preview),
            "可写入 3 人 · 跳过 3 行（提醒）· 税额不是数字或为负 2 行（错误）"
        );
        assert_eq!(
            import_nothing_text(&preview),
            None,
            "有可写入的人时没有那句"
        );

        let empty = AgentTaxImportPreview {
            rows: Vec::new(),
            duplicate_numbers: Vec::new(),
            name_mismatches: Vec::new(),
            unmatched: Vec::new(),
            bad_amounts: Vec::new(),
            has_errors: false,
            ..preview
        };
        assert_eq!(
            import_nothing_text(&empty).as_deref(),
            Some("文件里一行数据都没有，没有可以写入的人。")
        );
        let none_matched = AgentTaxImportPreview {
            unmatched: vec![(2, "T9999".to_string())],
            ..empty
        };
        assert_eq!(
            import_nothing_text(&none_matched).as_deref(),
            Some(
                "文件里没有可以写入的人：对得上的工号一个都没有。请核对文件里的工号，改好再导入一次。"
            )
        );
    }

    /// 组件库给对话框四周留的内边距（`gpui-component-1.0.0/src/dialog/dialog.rs:748`，`Edges::all(px(16.))`），
    /// 正文区左右各这么多；对话框自己的样式是空的，不会被别的值覆盖。
    const DIALOG_PADDING: f32 = 16.;
    /// 各表单自己的内边距（`p_4()`）。
    const FORM_PADDING: f32 = 16.;
    /// 对话框左右各 1px 的边框（`border_1()`）。
    const DIALOG_BORDER: f32 = 1.;
    /// 各列铺满表格时留的余量（`crate::table_fit` 里的 `FILL_SLACK`，那边是模块私有的，这里照着写一份）。
    const FILL_SLACK: f32 = 2.;

    fn table_width(dialog: Pixels) -> f32 {
        f32::from(dialog) - 2. * (DIALOG_PADDING + FORM_PADDING + DIALOG_BORDER)
    }

    #[test]
    fn the_columns_fit_their_dialogs_without_scrolling() {
        // 各列基准宽度的合计不超过表格的宽度：超了表底会多出一条横向滚动条
        for editable in [true, false] {
            let columns = table_columns(editable);
            let base_sum: f32 = columns.iter().map(|column| column.base).sum();
            let width = table_width(CHECK_WIDTH);
            assert!(
                base_sum <= width - FILL_SLACK,
                "核对表（{}）：各列基准宽度合计 {base_sum} 超过表格的宽度 {width}",
                if editable { "编辑中" } else { "只读" }
            );
        }
        let editable_columns = table_columns(true);
        let titles: Vec<&str> = editable_columns
            .iter()
            .map(|column| column.title.as_ref())
            .collect();
        assert_eq!(
            titles,
            [
                "选中",
                "工号",
                "姓名",
                "系统数",
                "生效的 R",
                "扣缴端数",
                "差额",
                "状态"
            ]
        );
        let readonly_columns = table_columns(false);
        let titles: Vec<&str> = readonly_columns
            .iter()
            .map(|column| column.title.as_ref())
            .collect();
        assert_eq!(
            titles,
            [
                "工号",
                "姓名",
                "系统数",
                "生效的 R",
                "扣缴端数",
                "差额",
                "状态"
            ]
        );

        let base_sum: f32 = IMPORT_COLUMNS.iter().map(|column| column.base).sum();
        let width = table_width(IMPORT_WIDTH);
        assert!(
            base_sum <= width - FILL_SLACK,
            "导入预览：各列基准宽度合计 {base_sum} 超过表格的宽度 {width}"
        );
    }
}
