//! 缴费参数页的展示装配："自动计算"卡片、十个参数行的卡片，以及"历史版本"对话框和它里面那张表。
//!
//! 这里不计算任何数：现行值、参考值、各版本都来自服务层的 [`PayRuleView`]；每行的一句话摘要
//! （"单位 16% / 个人 8%"、"4,403.00 ～ 22,017.00"）是拿领域层的解码函数解出来再写成人话
//! （[`super::value_text`]），界面不拆 JSON。比例在输入框里填的就是存库的小数文本，界面不做任何换算。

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

use hr_domain::pay_model::PayRule;
use hr_domain::pay_model::PayRuleId;
use hr_domain::pay_rule::RuleSpec;

use crate::grid::{self, GridColumn, TagKind};
use crate::metrics::{self, HEADER_ROW_HEIGHT, ROW_HEIGHT, standard_button};
use crate::support::{self, month_control};
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};
use crate::widgets;

use super::{
    AUTO_BEHAVIOR, AUTO_NOT_ENABLED, AUTO_REPORT_HINT, PAGE_DESCRIPTION, ParamHistory, ParamRow,
    SocialParamsPage, element_id, value_text,
};

// ---------- 常量 ----------

/// 列表最宽多少：窗口最大化时每行不要跟着拉得太宽（同一期工资规则页）。
const LIST_MAX_WIDTH: f32 = 1180.;
/// 结构化键一句话摘要的宽度（长的摘要在这一块里折行）。
const SUMMARY_WIDTH: f32 = 340.;
/// 大病两个金额输入框的宽度。
const ILLNESS_WIDTH: f32 = 120.;
/// 档位下拉的宽度（同一期工资规则页的选择类参数）。
const CHOICE_WIDTH: f32 = 240.;
/// 「自（缴费月份）」这一段说明的宽度：留足八个汉字。
const FROM_LABEL_WIDTH: f32 = 104.;
/// 年月栏（输入框加年历按钮）的宽度。
const MONTH_FIELD_WIDTH: f32 = 150.;
/// 「自（缴费月份）」这一栏的宽度：说明加年月栏（中间隔着 `gap_2` 的 8px）。定死它，栏下面的出错说明才会折行、
/// 不会把这一栏撑开去挤左边的名称块。
const FROM_COLUMN_WIDTH: f32 = FROM_LABEL_WIDTH + 8. + MONTH_FIELD_WIDTH;
/// "保存"按钮的宽度（同一期系统参数页）。
const SAVE_WIDTH: f32 = 64.;
/// 历史版本对话框的宽度（同一期工资规则页）。
const HISTORY_DIALOG_WIDTH: f32 = 720.;
/// 历史版本对话框内容区的高度：定了高，里面的表才有高度。
const HISTORY_BODY_HEIGHT: f32 = 320.;
/// 历史版本对话框内容区的高度上限：窗口比"内容区加对话框的标题、页脚"还矮时按窗口算。
const DIALOG_CHROME_HEIGHT: f32 = 180.;

// ---------------------------------------------------------------------------
// 页面
// ---------------------------------------------------------------------------

impl Render for SocialParamsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().v_flex().gap_4().max_w(px(LIST_MAX_WIDTH));
        list = list.child(self.render_auto_card(cx));
        list = list.child(self.render_params_card(cx));
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header("缴费参数", PAGE_DESCRIPTION, cx))
            .when_some(self.load_error.clone(), |this, error| {
                this.child(widgets::error_banner(&error, cx))
            })
            // 带滚动条的滚动容器：普通 overflow_y_scroll 不画滚动条，使用者看不出能滚。
            // 登记测试用的编号放在外面这层定高的容器上，里面的卡片按内容的自然高度生长，超出可视区就滚。
            .child(
                div()
                    .id("sp-list")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(list.overflow_y_scrollbar()),
            )
    }
}

impl SocialParamsPage {
    /// "自动计算"卡片（放最上面：它是这一组三个页面的目的所在）。
    ///
    /// 没启用时是一句状态加「启用…」（点了先弹二次确认）；已启用时是绿色标签、启用的时间和人、
    /// 现在的行为说明——不给任何停用的入口（只做单向）。刚启用成功的报告和算不出来的提示也在这一张卡片上。
    fn render_auto_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut card = widgets::card(cx)
            .id("sp-auto-card")
            .aria_label("自动计算")
            .test_support()
            .flex_shrink_0()
            .child(widgets::card_header("自动计算", None, cx));
        let mut body = div().v_flex().gap_2().px_4().pb_4();
        if let Some(error) = &self.auto.status_error {
            body = body.child(
                widgets::problem_line(
                    "sp-auto-status-problem",
                    &format!("启用状态取不到：{error}"),
                    cx,
                )
                .into_any_element(),
            );
        }
        match self.auto.status.as_ref() {
            Some(status) if status.enabled => {
                body = body.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("sp-auto-tag")
                                .aria_label("已启用")
                                .test_support()
                                .child(grid::status_tag(TagKind::Success, "已启用", cx)),
                        )
                        .children(self.render_auto_meta(status, cx)),
                );
                body = body.child(
                    div()
                        .id("sp-auto-behavior")
                        .test_support()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(AUTO_BEHAVIOR),
                );
                if let Some(report) = &self.auto.report {
                    let text = self.report_text(report);
                    body = body.child(
                        div()
                            .id("sp-auto-report")
                            .aria_label(text.clone())
                            .test_support()
                            .text_sm()
                            .child(text),
                    );
                    if report.problem_employees > 0 {
                        body = body.child(
                            widgets::hint_line("sp-auto-report-hint", AUTO_REPORT_HINT, cx)
                                .into_any_element(),
                        );
                    }
                }
            }
            Some(_) => {
                body = body.child(
                    div()
                        .id("sp-auto-status")
                        .test_support()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(AUTO_NOT_ENABLED),
                );
                // 还有参数没设置：先提醒一句（十个参数都存过版本才有人算得出来）
                if let Some(text) = self.missing_text() {
                    body = body.child(widgets::hint_line("sp-auto-missing", &text, cx));
                }
                body = body.child(
                    standard_button("sp-auto-enable")
                        .primary()
                        .label("启用…")
                        .on_click(cx.listener(|this, _, window, cx| this.ask_enable(window, cx))),
                );
            }
            None => {}
        }
        // 启用失败的原因（服务层的话：重复启用、预置项目被改过等）两种状态下都显示——
        // 启用后按钮没有了，"重复启用被拒"多半是程序里再调一次才遇到的
        if let Some(error) = &self.auto.error {
            body =
                body.child(widgets::problem_line("sp-auto-problem", error, cx).into_any_element());
        }
        card = card.child(body);
        card.into_any_element()
    }

    /// 启用人和时间（日志里找不到时只说"已启用"，不编一个出来）。
    fn render_auto_meta(
        &self,
        status: &hr_app::pay::view::SocialAutoStatus,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let at = status.enabled_at.as_deref().unwrap_or("（时间没记下来）");
        let by = status.enabled_by.as_deref().unwrap_or("（操作人没记下来）");
        let text = format!("于 {at} 由 {by} 启用");
        Some(
            div()
                .id("sp-auto-meta")
                .aria_label(text.clone())
                .test_support()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .into_any_element(),
        )
    }

    /// 启用报告的一句话。
    fn report_text(&self, report: &hr_app::pay::view::SocialAutoReport) -> String {
        format!(
            "启用完成：{} 格手工数转为覆盖值；重算了 {} 个月；{} 个人算不出来。",
            report.overridden_cells, report.recalculated_months, report.problem_employees
        )
    }

    /// "缴费参数"卡片：十个参数各一行，按登记清单的顺序。
    fn render_params_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.rows.len();
        let count_text = format!("共 {count} 项");
        let title = "缴费参数（按缴费月份取值）";
        let mut card = widgets::card(cx)
            .id("sp-card")
            .aria_label(format!("{title}，{count_text}"))
            .test_support()
            .flex_shrink_0()
            .child(widgets::card_header(title, Some(count_text.into()), cx));
        for row in &self.rows {
            card = card.child(self.render_row(row, cx));
        }
        card.into_any_element()
    }

    /// 一行参数：一行之内左边是名称、说明、参考值，中间是值的摘要（结构化的键）或值控件加生效月份
    /// （行内表单的两个键），右边是「修改…」「历史…」「保存」；说明（可不填）在大病、档位两行的下面。
    fn render_row(&self, row: &ParamRow, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let key = row.spec.key;
        let structured = !row.is_simple();
        let unset = row.view.current.is_none();
        let dirty = row.dirty(cx);
        let can_fill = row.can_fill();
        let problem = row.problem.clone();
        let from_problem = row.from_problem.clone();
        let filled = row.filled;

        // 左边：名称、说明、参考值、现行这一版的说明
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
                    .when(unset, |this| {
                        this.child(
                            div()
                                .id(element_id(key, "-unset"))
                                .aria_label("还没有设置")
                                .test_support()
                                .child(grid::status_tag(TagKind::Warning, "还没有设置", cx)),
                        )
                    }),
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

        // 中间：值的摘要（结构化的键）或值控件（行内表单的两个键），下面挨着出错说明和提醒
        let value_width = if structured {
            SUMMARY_WIDTH
        } else if row.choice.is_some() {
            CHOICE_WIDTH
        } else {
            ILLNESS_WIDTH * 2. + 64.
        };
        let value_control: AnyElement = if let Some(choice) = &row.choice {
            choice.control(element_id(key, "-value")).into_any_element()
        } else if let (Some(unit), Some(person)) = (&row.unit, &row.person) {
            // 大病固定加项：两个金额格，旁边的小字写明哪一格是谁的
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(muted)
                        .child("单位"),
                )
                .child(div().w(px(ILLNESS_WIDTH)).child(support::text_input(
                    unit,
                    element_id(key, "-value-unit"),
                    problem.is_some(),
                    cx,
                )))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(muted)
                        .child("个人"),
                )
                .child(div().w(px(ILLNESS_WIDTH)).child(support::text_input(
                    person,
                    element_id(key, "-value-person"),
                    problem.is_some(),
                    cx,
                )))
                .into_any_element()
        } else {
            // 结构化的键：一句话摘要带编号登记、写进无障碍名称（测试断言得到，读屏软件也能读出）
            let summary = row_summary(row);
            div()
                .id(element_id(key, "-summary"))
                .aria_label(summary.clone())
                .test_support()
                .w(px(SUMMARY_WIDTH))
                .min_w_0()
                .text_sm()
                .child(summary)
                .into_any_element()
        };
        let mut messages: Vec<AnyElement> = Vec::new();
        if let Some(text) = &problem {
            messages.push(
                widgets::problem_line(element_id(key, "-problem"), text, cx).into_any_element(),
            );
        }
        if filled {
            messages.push(
                widgets::hint_line(element_id(key, "-fill-hint"), super::FILLED_HINT, cx)
                    .into_any_element(),
            );
        }
        let value_block = div()
            .flex_shrink_0()
            .v_flex()
            .gap_2()
            .w(px(value_width))
            .min_w_0()
            .child(div().min_w_0().child(value_control))
            .children(messages);

        // 中段的其余部分：行内表单的两个键带「自（缴费月份）」的年月栏，它的问题画在年月栏那一列下面。
        // 这一栏的宽度定死：栏下面画的出错说明是一句长话，栏没有定宽的话它会按整句的自然宽度把这一栏撑开，
        // 把左边的名称块挤成一条窄柱（2026-12-26 使用者在缴费参数页选"二类区"时看到的）
        let from_id = element_id(key, "-from");
        let from_problem_line = from_problem.as_ref().map(|text| {
            widgets::problem_line(element_id(key, "-from-problem"), text, cx).into_any_element()
        });
        let mut controls = div().h_flex().items_center().gap_2().child(value_block);
        if let Some(from) = &row.from {
            let from_column = div()
                .flex_shrink_0()
                .v_flex()
                .gap_2()
                .w(px(FROM_COLUMN_WIDTH))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id(element_id(key, "-from-label"))
                                .aria_label("自（缴费月份）")
                                .test_support()
                                .w(px(FROM_LABEL_WIDTH))
                                .text_sm()
                                .text_color(muted)
                                .child("自（缴费月份）"),
                        )
                        .child(div().w(px(MONTH_FIELD_WIDTH)).child(month_control(
                            from_id,
                            from,
                            from_problem.is_some(),
                            cx,
                        ))),
                )
                .children(from_problem_line);
            controls = controls.child(from_column);
        }
        // 生效月份的提醒（改过值才出现）是一句长话，独占一行画在整行下面：放进年月栏那一列的话，
        // 要么把那一栏撑宽、挤窄名称块，要么在 260px 里折成四行
        let month_hint = self.effective_month_hint(row, cx).map(|text| {
            widgets::hint_line(element_id(key, "-from-hint"), &text, cx).into_any_element()
        });

        // 右边：按钮。结构化的键是「修改…」「历史…」；行内表单的键是「填入」（还没有值时）、「历史…」、「保存」。
        let buttons = div()
            .h_flex()
            .items_center()
            .flex_shrink_0()
            .gap_2()
            .when(can_fill, |this| {
                this.child(
                    standard_button(element_id(key, "-fill"))
                        .label("按现行政策填入")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.fill_reference(key, window, cx)
                        })),
                )
            })
            .when(structured, |this| {
                this.child(
                    standard_button(element_id(key, "-edit"))
                        .label("修改…")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_structured(key, false, window, cx)
                        })),
                )
            })
            .child(
                standard_button(element_id(key, "-history"))
                    .label("历史…")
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

        // 第一行：名称块 + 值 + 「自…」 + 按钮；第二行是生效月份的提醒（改过值才有）；
        // 说明（可不填）在大病、档位两行的最后一行
        let mut top = div().h_flex().items_center().gap_3().child(name_block);
        top = top.child(controls);
        top = top.child(buttons);
        let bottom = row.note.as_ref().map(|note| {
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(support::text_input(
                    note,
                    element_id(key, "-note"),
                    false,
                    cx,
                )))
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
            .children(month_hint)
            .children(bottom)
            .into_any_element()
    }
}

/// 参数行上结构化键的一句话摘要：现行的一版写成什么、自几月起；还没有设置时照实说。
fn row_summary(row: &ParamRow) -> String {
    match &row.view.current {
        Some(current) => format!(
            "{}（自 {} 起）",
            value_text(row.spec, &current.value_text),
            current.effective_from.display()
        ),
        None => "还没有设置".to_string(),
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
    page: WeakEntity<SocialParamsPage>,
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
    pub(super) fn new(page: WeakEntity<SocialParamsPage>, spec: &'static RuleSpec) -> Self {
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
        metrics::inline_danger_button(ElementId::from(format!("sp-version-void-{row_ix}")), cx)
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

impl Render for ParamHistory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let muted = cx.theme().muted_foreground;
        let explanation = format!(
            "「{}」按{}取值。标着「现行」的是今天所在的月份用到的那一版；要换一个值，回到页面上点「修改…」，或者另存一版。",
            self.spec.label, self.view.scope
        );
        let reference = self
            .view
            .reference
            .as_deref()
            .map(|text| format!("参考值：{}", value_text(self.spec, text)));
        div()
            .id("sp-history")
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
                    .id("sp-history-table")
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

/// 打开"历史版本"的对话框：自己拼（底部只有"关闭"，不用 `support::form_dialog`），内容区定高，
/// 里面的表才有高度。它上面还要叠"作废这一版"的确认框，那一层才用 `form_dialog`。
///
/// 按 Esc、点外面、点右上角的叉也能关掉它：这几种关闭走 `on_close`，页面据此把"此刻打开着的对话框"清掉；
/// 底部"关闭"按钮则经页面关，两条路都清。
pub(super) fn open_history_dialog(
    history: &Entity<ParamHistory>,
    page: &WeakEntity<SocialParamsPage>,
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
                    .id("sp-history-body")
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
