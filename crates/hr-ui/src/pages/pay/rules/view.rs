//! 工资规则页面的展示装配：两张分组卡片里的参数行、页头到列表的排布，以及"历史版本"对话框和它里面那张表。
//!
//! 这里不计算任何数：现行值、参考值、各版本都来自服务层的 `PayRuleView`；结构化三项的"共 N 级"是拿领域层的
//! 解码函数数行数（界面分册 2.4.2、总纲 8.4 第 3 条），界面不拆 JSON。比例、税率在输入框里填的就是存库的小数文本，
//! 旁边只有一句写死的说明，界面不做任何换算。
//!
//! **接力位**："工资项目"那一张卡片（`item-card`）由 WP32 加进来了——[`PayRulesPage::items_card`] 转交给
//! `PayRulesPage::render_items_card`（`pay/items.rs`）。

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt, WindowExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled,
    TestSupportExt, WeakEntity, Window, div, px,
};

use hr_domain::pay_model::{PayRule, PayRuleId, Rounding};
use hr_domain::pay_rule::{self, RuleKind, RuleScope, RuleSpec};

use crate::grid::{self, GridColumn, TagKind};
use crate::metrics::{self, CONTROL_HEIGHT, HEADER_ROW_HEIGHT, ROW_HEIGHT, standard_button};
use crate::support::{self, month_control};
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};
use crate::widgets;

use super::{FILLED_HINT, PAGE_DESCRIPTION, PayRulesPage, RuleHistory, RuleRow, element_id};

// ---------- 常量 ----------

/// 列表最宽多少：窗口最大化时每行不要跟着拉得太宽，名称和输入框隔着半个屏幕不好对照（同一期系统参数页）。
const LIST_MAX_WIDTH: f32 = 1180.;
/// 值的输入框宽度（比例、数值、金额；界面分册 2.4.1）。
const VALUE_WIDTH: f32 = 160.;
/// 值的下拉宽度（选择、取整方式；界面分册 2.4.1）。
const CHOICE_WIDTH: f32 = 240.;
/// 结构化三项那一句话概括的宽度。
const SUMMARY_WIDTH: f32 = 240.;
/// 年月栏（输入框加年历按钮）的宽度，同一期工资表页的月份栏。
const MONTH_FIELD_WIDTH: f32 = 150.;
/// 「自（工资月份）」「自（税款所属期）」这一段说明的宽度：留足八个汉字。
const FROM_LABEL_WIDTH: f32 = 120.;
/// 值的控件和「自…」之间的间距。
const VALUE_GAP: f32 = 12.;
/// 「自…」和年月栏之间的间距。
const FROM_GAP: f32 = 8.;
/// "保存"按钮的宽度（同一期系统参数页）。
const SAVE_WIDTH: f32 = 64.;
/// 比例框下面那句写死的说明（界面分册 2.4.1；界面不做百分数换算）。
const RATIO_HINT: &str = "填 0 到 1 之间的小数，0.40 表示 40%";
/// 结构化的值解码不了时，历史版本表里"值"一列的文字（界面分册 2.4.2）。
const EDITOR_ONLY: &str = "（在编辑器里看）";
/// 历史版本对话框的宽度（界面分册 2.4.2）。
const HISTORY_DIALOG_WIDTH: f32 = 720.;
/// 历史版本对话框内容区的高度：定了高，里面的表才有高度（界面分册 2.4.2）。
const HISTORY_BODY_HEIGHT: f32 = 320.;
/// 历史版本对话框内容区的高度上限：窗口比"内容区加对话框的标题、页脚"还矮时按窗口算（同一个约数，见
/// `support::form_dialog`）。
const DIALOG_CHROME_HEIGHT: f32 = 180.;

fn group_id(scope: RuleScope) -> &'static str {
    match scope {
        RuleScope::PayMonth => "rule-group-pay",
        RuleScope::TaxPeriod => "rule-group-tax",
        // 社保的十个键归"缴费参数"页（S8），工资规则页把它们的行滤掉了；这里补全匹配只是为了穷尽
        RuleScope::Contribution => "rule-group-social",
    }
}

/// 参数行右边那一块的宽度：值的控件，加（结构化三项没有的）「自…」和年月栏。出错的说明、提醒也限制在这个宽度里折行。
fn controls_width(kind: RuleKind) -> f32 {
    let value = match kind {
        RuleKind::Choice(_) | RuleKind::Rounding => CHOICE_WIDTH,
        RuleKind::Structured => SUMMARY_WIDTH,
        RuleKind::Ratio | RuleKind::Number | RuleKind::Amount => VALUE_WIDTH,
    };
    if matches!(kind, RuleKind::Structured) {
        return value;
    }
    value + VALUE_GAP + FROM_LABEL_WIDTH + FROM_GAP + MONTH_FIELD_WIDTH
}

/// 分组的标题：写明这一组按哪种月份取值。
fn group_title(scope: RuleScope) -> &'static str {
    match scope {
        RuleScope::PayMonth => "工资规则（按工资月份取值）",
        RuleScope::TaxPeriod => "个税参数（按税款所属期取值）",
        // 同上：缴费参数页建好之前，工资规则页不显示社保的键
        RuleScope::Contribution => "缴费参数（按缴费月份取值）",
    }
}

/// 「填入」按钮的文字：工资规则叫"按现行工资表填入"，个税参数叫"按现行政策填入"（界面分册 2.4.1）。
fn fill_label(scope: RuleScope) -> &'static str {
    match scope {
        RuleScope::PayMonth => "按现行工资表填入",
        RuleScope::TaxPeriod => "按现行政策填入",
        RuleScope::Contribution => "按现行政策填入",
    }
}

// ---------------------------------------------------------------------------
// 文字
// ---------------------------------------------------------------------------

/// 一个值在界面上显示的样子（界面分册 2.4.2）。
///
/// 选择、取整方式存的是编码，显示成"名称（编码）"——名称取登记清单或领域层自己的叫法，不是界面翻译的；
/// 结构化的三项用领域层的解码函数数行数，写成"共 7 级""共 7 项""N 个日期"，解码不了的写"（在编辑器里看）"；
/// 其余（比例、数值、金额）就是存库的文字，不换写法。
pub(super) fn value_text(spec: &RuleSpec, text: &str) -> String {
    let text = text.trim();
    match spec.kind {
        RuleKind::Choice(options) => options
            .iter()
            .find(|(code, _)| *code == text)
            .map_or_else(|| text.to_string(), |(_, name)| format!("{name}（{text}）")),
        RuleKind::Rounding => Rounding::from_text(text).map_or_else(
            || text.to_string(),
            |rounding| format!("{}（{text}）", rounding.label()),
        ),
        RuleKind::Structured => structured_summary(spec.key, text),
        RuleKind::Ratio | RuleKind::Number | RuleKind::Amount => text.to_string(),
    }
}

/// 结构化三项的一句话：行数用领域层的解码函数数出来，界面不拆 JSON（总纲 8.4 第 3 条）。
fn structured_summary(key: &str, text: &str) -> String {
    let counted = match key {
        pay_rule::keys::WITHHOLDING_TABLE => pay_rule::parse_withholding_table(text)
            .map(|table| format!("共 {} 级", table.brackets.len())),
        pay_rule::keys::DEDUCTION_STANDARDS => pay_rule::parse_deduction_standards(text)
            .map(|standards| format!("共 {} 项", standards.len())),
        pay_rule::keys::HOLIDAYS => pay_rule::parse_holidays(text).map(|days| {
            if days.is_empty() {
                "空清单".to_string()
            } else {
                format!("{} 个日期", days.len())
            }
        }),
        _ => return EDITOR_ONLY.to_string(),
    };
    counted.unwrap_or_else(|_| EDITOR_ONLY.to_string())
}

/// 参数行上结构化三项的一句话：现行的一版数几行、自几月起；还没有设置时照实说。
fn row_summary(row: &RuleRow) -> String {
    match &row.view.current {
        Some(current) => format!(
            "{}（自 {} 起）",
            value_text(row.spec, &current.value_text),
            current.effective_from.display()
        ),
        None if row.spec.key == pay_rule::keys::HOLIDAYS => {
            "还没有设置（按没有节假日处理）".to_string()
        }
        None => "还没有设置".to_string(),
    }
}

/// 输入框下面那句写死的说明（次要色）：只有写法要交代的几种才有。比例的那句见界面分册 2.4.1。
fn value_hint(spec: &RuleSpec) -> Option<&'static str> {
    match spec.kind {
        RuleKind::Ratio => Some(RATIO_HINT),
        RuleKind::Amount => Some("单位是元，例如 5000.00"),
        RuleKind::Number if spec.key == pay_rule::keys::PAY_DAY => Some("1 到 31，31 表示月末"),
        RuleKind::Number if spec.key == pay_rule::keys::PAY_MONTH_LAG => {
            Some("0 是当月发当月，1 是次月发上个月")
        }
        RuleKind::Number | RuleKind::Choice(_) | RuleKind::Rounding | RuleKind::Structured => None,
    }
}

// ---------------------------------------------------------------------------
// 页面
// ---------------------------------------------------------------------------

impl Render for PayRulesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().v_flex().gap_4().max_w(px(LIST_MAX_WIDTH));
        for scope in [RuleScope::PayMonth, RuleScope::TaxPeriod] {
            list = list.child(self.render_group(scope, cx));
        }
        if let Some(items) = self.items_card(cx) {
            list = list.child(items);
        }
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header("工资规则", PAGE_DESCRIPTION, cx))
            .when_some(self.load_error.clone(), |this, error| {
                this.child(widgets::error_banner(&error, cx))
            })
            // 带滚动条的滚动容器：普通 overflow_y_scroll 不画滚动条，使用者看不出能滚。
            // 登记测试用的编号放在外面这层定高的容器上（组件库的包装器不登记），
            // 里面的列表按内容的自然高度生长，超出可视区就滚（同一期系统参数页）。
            .child(
                div()
                    .id("rule-list")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(list.overflow_y_scrollbar()),
            )
    }
}

impl PayRulesPage {
    /// 一张分组卡片：标题写明按哪种月份取值，下面是这个归期的各个参数行。
    fn render_group(&self, scope: RuleScope, cx: &mut Context<Self>) -> AnyElement {
        let count = self
            .rows
            .iter()
            .filter(|row| row.spec.scope == scope)
            .count();
        // 滚动容器里的子元素默认会被压缩塞进一屏（内容被裁掉、滚动条不出现），所以卡片必须禁止收缩。
        // 标题和汇总写进卡片的无障碍名称：界面测试据此断言画出来的标题（读屏软件也读得到这一组叫什么）
        let title = group_title(scope);
        let count_text = format!("共 {count} 项");
        let mut card = widgets::card(cx)
            .id(group_id(scope))
            .aria_label(format!("{title}，{count_text}"))
            .test_support()
            .flex_shrink_0()
            .child(widgets::card_header(title, Some(count_text.into()), cx));
        for row in self.rows.iter().filter(|row| row.spec.scope == scope) {
            card = card.child(self.render_row(row, cx));
        }
        card.into_any_element()
    }

    /// 一行参数：上面一行左边是名称、按哪种月份取值、说明、参考值，右边一块是值、「自…」的年月栏和紧挨着的
    /// 出错说明、提醒；下面一行是说明（可不填）和靠右的按钮。
    /// 结构化的三项没有输入框，只有一句话概括、「编辑…」和「历史版本…」。
    fn render_row(&self, row: &RuleRow, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let key = row.spec.key;
        let scope = row.spec.scope;
        let structured = row.is_structured();
        let unset = row.view.current.is_none();
        let dirty = row.dirty(cx);
        let can_fill = row.can_fill();
        let problem = row.problem.clone();
        let from_problem = row.from_problem.clone();
        let filled = row.filled;

        // 左边：名称、按哪种月份取值、说明、参考值、现行这一版的说明。
        // 标签的文字写进无障碍名称（外面套一层带编号的容器）：界面测试断言得到画出来的文字
        let reference = row
            .view
            .reference
            .as_deref()
            .map(|text| value_text(row.spec, text));
        let current_note = row
            .view
            .current
            .as_ref()
            .map(|rule| rule.note.trim())
            .filter(|note| !note.is_empty())
            .map(str::to_string);
        let scope_text = format!("按{}取值", row.view.scope);
        let scope_tag = div()
            .id(element_id(key, "-scope"))
            .aria_label(scope_text.clone())
            .test_support()
            .child(grid::status_tag(TagKind::Info, scope_text, cx));
        let unset_tag = |cx: &mut Context<Self>| {
            div()
                .id(element_id(key, "-unset"))
                .aria_label("还没有设置")
                .test_support()
                .child(grid::status_tag(TagKind::Warning, "还没有设置", cx))
        };
        let name_block = div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .id(element_id(key, "-name"))
                            .aria_label(row.spec.label)
                            .test_support()
                            .text_sm()
                            .font_semibold()
                            .child(row.spec.label),
                    )
                    .child(scope_tag)
                    .when(unset, |this| this.child(unset_tag(cx))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(row.spec.description),
            )
            .when_some(reference, |this, text| {
                let shown = format!("参考值：{text}");
                this.child(
                    div()
                        .id(element_id(key, "-reference"))
                        .aria_label(shown.clone())
                        .test_support()
                        .text_xs()
                        .text_color(muted)
                        .child(shown),
                )
            })
            .when_some(current_note, |this, note| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("现行这一版的说明：{note}")),
                )
            });

        // 右上：值的控件，「自（工资月份 / 税款所属期）」的年月栏
        let value_id = element_id(key, "-value");
        let value_control: AnyElement = match (&row.input, &row.choice) {
            (Some(input), _) => div()
                .w(px(VALUE_WIDTH))
                .child(support::text_input(input, value_id, problem.is_some(), cx))
                .into_any_element(),
            (None, Some(choice)) => div()
                .w(px(CHOICE_WIDTH))
                .child(choice.control(value_id))
                .into_any_element(),
            // 一句话概括带编号登记、写进无障碍名称：界面测试断言得到画出来的文字，读屏软件也能整句读出
            _ => {
                let summary = row_summary(row);
                div()
                    .id(element_id(key, "-summary"))
                    .aria_label(summary.clone())
                    .test_support()
                    .w(px(SUMMARY_WIDTH))
                    .h(CONTROL_HEIGHT)
                    .flex()
                    .items_center()
                    .text_sm()
                    .overflow_hidden()
                    .child(summary)
                    .into_any_element()
            }
        };
        // 控件下面紧挨着的：出错的说明（红）、提醒（橙）、写法的说明（次要色）。和控件放在同一块里、宽度就是
        // 控件那一块的宽度，长了在这一块里折行——左边的说明多半比控件高，说明画在整行下面的话就离控件太远了
        let mut messages: Vec<AnyElement> = Vec::new();
        if let Some(text) = &problem {
            messages.push(
                widgets::problem_line(element_id(key, "-problem"), text, cx).into_any_element(),
            );
        }
        if let Some(text) = &from_problem {
            messages.push(
                widgets::problem_line(element_id(key, "-from-problem"), text, cx)
                    .into_any_element(),
            );
        }
        if let Some(text) = self.effective_month_hint(row, cx) {
            messages.push(
                widgets::hint_line(element_id(key, "-from-hint"), &text, cx).into_any_element(),
            );
        }
        if filled {
            messages.push(
                widgets::hint_line(element_id(key, "-fill-hint"), FILLED_HINT, cx)
                    .into_any_element(),
            );
        }
        if let Some(text) = value_hint(row.spec) {
            messages.push(
                div()
                    .id(element_id(key, "-hint"))
                    .test_support()
                    .text_xs()
                    .text_color(muted)
                    .child(text)
                    .into_any_element(),
            );
        }

        // 右边这一块：值的控件、「自（工资月份 / 税款所属期）」的年月栏（文字用服务层给的名称，带编号登记；
        // 结构化的三项没有这一栏，生效月份在它们的编辑器里填），下面是出错说明和提醒。
        // 宽度定死（见 `controls_width`），上面的控件和下面的说明左右对齐
        let from_id = element_id(key, "-from");
        let from_label = format!("自（{}）", row.view.scope);
        let mut controls = div().h_flex().items_center().gap_3().child(value_control);
        if let Some(from) = &row.from {
            controls = controls.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id(element_id(key, "-from-label"))
                            .aria_label(from_label.clone())
                            .test_support()
                            .w(px(FROM_LABEL_WIDTH))
                            .text_sm()
                            .text_color(muted)
                            .child(from_label),
                    )
                    .child(div().w(px(MONTH_FIELD_WIDTH)).child(month_control(
                        from_id,
                        from,
                        from_problem.is_some(),
                        cx,
                    ))),
            );
        }
        let right = div()
            .flex_shrink_0()
            .v_flex()
            .gap_2()
            .w(px(controls_width(row.spec.kind)))
            .child(controls)
            .children(messages);
        let top = div()
            .h_flex()
            .items_start()
            .gap_4()
            .child(name_block)
            .child(right);

        // 下面：说明（可不填），按钮靠右。内容改过"保存"才是主按钮；没改是灰的次要按钮（同一期系统参数页）。
        // 结构化的三项没有说明栏，留一段空的把按钮推到右边
        let note_id = element_id(key, "-note");
        let mut bottom = div().h_flex().items_center().gap_2();
        if let Some(note) = &row.note {
            bottom = bottom.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(support::text_input(note, note_id, false, cx)),
            );
        } else {
            bottom = bottom.child(div().flex_1());
        }
        let bottom = bottom
            .when(can_fill, |this| {
                this.child(
                    standard_button(element_id(key, "-fill"))
                        .label(fill_label(scope))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.fill_reference(key, window, cx)
                        })),
                )
            })
            .when(structured, |this| {
                this.child(
                    standard_button(element_id(key, "-edit"))
                        .label("编辑…")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_structured(key, window, cx)
                        })),
                )
            })
            .child(
                standard_button(element_id(key, "-history"))
                    .label("历史版本…")
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_history(key, window, cx)),
                    ),
            )
            .when(!structured, |this| {
                this.child(
                    standard_button(element_id(key, "-save"))
                        .w(px(SAVE_WIDTH))
                        .when(dirty, |button| button.primary())
                        .when(!dirty, |button| button.secondary())
                        .label("保存")
                        .disabled(!dirty)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.save(key, window, cx)),
                        ),
                )
            });

        div()
            .id(element_id(key, "-row"))
            .test_support()
            .v_flex()
            .gap_2()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme.border)
            .child(top)
            .child(bottom)
            .into_any_element()
    }

    /// "工资项目"那一张卡片（界面分册 2.4.4）：清单表、新增 / 停用 / 修改都在 `pay/items.rs`（WP32 接力接入），
    /// 这里只做接力位上的转交。整页取数失败时不画它（上面已经画了失败的说明条）。
    fn items_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.load_error
            .is_none()
            .then(|| self.render_items_card(cx))
    }
}

// ---------------------------------------------------------------------------
// 历史版本对话框
// ---------------------------------------------------------------------------

/// 历史版本表的各列：键、标题、基准宽度（也是最窄宽度）。五列合计 640px，在 720 宽的对话框里不用横向滚动。
fn history_columns() -> Vec<GridColumn> {
    vec![
        GridColumn::new("from", "自（生效月份）", 100.),
        GridColumn::new("value", "值", 200.),
        GridColumn::new("note", "说明", 160.),
        GridColumn::new("status", "状态", 90.),
        GridColumn::new("actions", "操作", 90.),
    ]
}

/// 历史版本表的委托：各列的文字、状态标签，操作列里非现行、未作废的版本有"作废…"（点击交给页面弹确认框）。
/// 列宽跟着表格伸缩的做法和一期的通用表格（`grid`）一样；一期的通用表格单元格里放不了按钮，所以自己写委托。
pub(super) struct HistoryTable {
    /// 回到页面的通道："作废…"的点击交给页面。
    page: WeakEntity<PayRulesPage>,
    /// 哪一个参数：值一列的显示按它的种类定。
    spec: &'static RuleSpec,
    columns: Vec<GridColumn>,
    rows: Vec<PayRule>,
    /// 现行那一版的编号（按编号对）。
    current: Option<PayRuleId>,
    /// 各列宽度，跟着表格的实际宽度伸缩。
    widths: ColumnWidths,
}

impl HistoryTable {
    pub(super) fn new(page: WeakEntity<PayRulesPage>, spec: &'static RuleSpec) -> Self {
        let columns = history_columns();
        let widths = ColumnWidths::new(columns.iter().map(|column| px(column.base)));
        Self {
            page,
            spec,
            columns,
            rows: Vec::new(),
            current: None,
            widths,
        }
    }

    /// 换掉全部的行；`current` 是现行那一版的编号。
    pub(super) fn set(&mut self, rows: Vec<PayRule>, current: Option<PayRuleId>) {
        self.rows = rows;
        self.current = current;
    }
}

impl FitsColumns for HistoryTable {
    fn column_widths(&mut self) -> &mut ColumnWidths {
        &mut self.widths
    }
}

impl TableDelegate for HistoryTable {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    // 斑马纹只画在数据行上，见 grid::zebra_row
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
        let Some(rule) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let cell = |text: String| div().child(text);
        let dash = || cell("—".to_string()).text_color(theme.muted_foreground);
        let key = self.columns[col_ix].key;
        if key == "from" {
            return cell(rule.effective_from.display()).into_any_element();
        }
        if key == "value" {
            return cell(value_text(self.spec, &rule.value_text)).into_any_element();
        }
        if key == "note" {
            return if rule.note.trim().is_empty() {
                dash().into_any_element()
            } else {
                cell(rule.note.clone()).into_any_element()
            };
        }
        if key == "status" {
            // 现行 = 和页面上"今天所在的月份用到的那一版"是同一版（按编号对）；生效月份在今天之后的还没开始用
            let this_month = this_month();
            let (kind, text) = if rule.voided {
                (TagKind::Danger, "已作废")
            } else if Some(rule.id) == self.current {
                (TagKind::Success, "现行")
            } else if rule.effective_from > this_month {
                (TagKind::Neutral, "尚未生效")
            } else {
                return dash().into_any_element();
            };
            // 标签外面套一层横向布局才保持自身宽度：直接放进单元格会被拉伸成整格宽
            return div()
                .h_flex()
                .child(grid::status_tag(kind, text, cx))
                .into_any_element();
        }
        // 操作列：非现行、未作废的版本才有"作废…"
        if rule.voided || Some(rule.id) == self.current {
            return dash().into_any_element();
        }
        let page = self.page.clone();
        metrics::inline_danger_button(ElementId::from(format!("rule-version-void-{row_ix}")), cx)
            .label("作废…")
            .on_click(move |_, window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.ask_void(row_ix, window, cx));
                }
            })
            .into_any_element()
    }
}

/// 今天所在的年月：历史版本表里"生效月份在它之后的还没开始用"。
fn this_month() -> hr_domain::dates::YearMonth {
    hr_domain::dates::YearMonth::of(hr_domain::clock::today())
}

impl Render for RuleHistory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let muted = cx.theme().muted_foreground;
        let explanation = format!(
            "「{}」按{}取值。标着「现行」的是今天所在的月份用到的那一版；要换一个值，回到页面上改这一行、或者另存一版。",
            self.spec.label, self.view.scope
        );
        let reference = self
            .view
            .reference
            .as_deref()
            .map(|text| format!("参考值：{}", value_text(self.spec, text)));
        div()
            .id("rule-history")
            .test_support()
            .size_full()
            .v_flex()
            .gap_2()
            .p_4()
            .child(
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(muted)
                    .child(explanation),
            )
            .when_some(reference, |this, text| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(muted)
                        .child(text),
                )
            })
            // 表格拿剩下的高度；表格容器外不再套别的容器，它才有高度
            .child(
                div()
                    .id("rule-history-table")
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
    }
}

/// 打开"历史版本"的对话框：自己拼（底部只有"关闭"，不用 `support::form_dialog`），内容区定高，里面的表才有高度。
/// 它上面还要叠"作废这一版"的确认框，那一层才用 `form_dialog`（界面分册 0.2、6.1）。
///
/// 按 Esc、点外面、点右上角的叉也能关掉它：这几种关闭走 `on_close`，页面据此把"此刻打开着的对话框"清掉；
/// 底部"关闭"按钮则经页面关，两条路都清。
pub(super) fn open_history_dialog(
    history: &Entity<RuleHistory>,
    page: &WeakEntity<PayRulesPage>,
    window: &mut Window,
    cx: &mut App,
) {
    let body = history.clone();
    let title: SharedString = format!("「{}」的历史版本", history.read(cx).label()).into();
    // 窗口比"内容区加对话框的标题、页脚"还矮时，内容区按窗口的高度让一步
    let height =
        f32::from(window.bounds().size.height - px(DIALOG_CHROME_HEIGHT)).min(HISTORY_BODY_HEIGHT);
    let close_page = page.clone();
    let forget_page = page.clone();
    // 内容可能被重建多次：按钮和回调每次各拿一份句柄，外层的那两份不动
    window.open_dialog(cx, move |dialog, _, _| {
        let close_page = close_page.clone();
        let forget_page = forget_page.clone();
        dialog
            .title(title.clone())
            .w(px(HISTORY_DIALOG_WIDTH))
            .child(
                div()
                    .id("rule-history-body")
                    .test_support()
                    .h(px(height))
                    .child(body.clone()),
            )
            .footer(
                DialogFooter::new().child(standard_button("dialog-close").label("关闭").on_click(
                    move |_, window, cx| {
                        if let Some(page) = close_page.upgrade() {
                            page.update(cx, |page, cx| page.close_history(window, cx));
                        }
                    },
                )),
            )
            .on_close(move |_, _, cx| {
                if let Some(page) = forget_page.upgrade() {
                    page.update(cx, |page, cx| page.forget_history(cx));
                }
            })
    });
}
