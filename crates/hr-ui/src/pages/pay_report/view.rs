//! "工资及社保报表"页的画面：页头、卡片（标题行、筛选区、说明行、结果表格、空状态、出错条）。
//!
//! 只是把页面里已有的状态摆出来；取数、导出、跳转由 [`PayReportPage`] 的方法决定。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::select::Select;
use gpui_kit::component::table::DataTable;
use gpui_kit::component::{ActiveTheme, Disableable as _, Sizable as _, StyledExt as _};
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, SharedString, Styled as _, TestSupportExt as _, Window, div, px,
};

use super::{NOTE_TEXT, PayReportPage};
use crate::metrics::{CONTROL_HEIGHT, HEADER_ROW_HEIGHT, ROW_HEIGHT, standard_button};
use crate::support;
use crate::table_fit;
use crate::widgets;

/// 起止月份栏的宽度（"YYYY-MM" 加年历按钮）。
const MONTH_WIDTH: Pixels = px(140.);
/// 统计维度下拉的宽度（"按人员类别"五个字加内边距）。
const DIMENSION_WIDTH: Pixels = px(150.);
/// 组织范围下拉的宽度（部门名带层级缩进，宽一点好认）。
const DEPARTMENT_WIDTH: Pixels = px(220.);
/// 显示方式下拉的宽度。
const MODE_WIDTH: Pixels = px(110.);
/// 指标下拉的宽度（"社保公积金（个人）"九个字加内边距）。
const MEASURE_WIDTH: Pixels = px(200.);

impl Render for PayReportPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("pay-report-page")
            .test_support()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "工资及社保报表",
                "按部门、人员类别、职级或逐人，统计一段期间里的工资与社保（含单位部分）",
                cx,
            ))
            .child(self.render_card(cx))
    }
}

impl PayReportPage {
    /// 卡片：标题行（右侧"导出 Excel"）、筛选区、出错条或空状态、说明行和结果表格。
    fn render_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let subtitle: SharedString = "统计结果可以先核对再导出，金额单位是元。".into();
        let actions = standard_button("pay-report-export")
            .primary()
            .label("导出 Excel")
            .disabled(self.busy || !self.has_result())
            .on_click(cx.listener(|this, _, window, cx| this.pick_export_path(window, cx)));
        let mut card = widgets::card(cx)
            .flex_1()
            .min_h_0()
            .child(widgets::card_header_actions(
                "工资及社保报表",
                Some(subtitle),
                actions,
                cx,
            ));
        card = card.child(self.render_filters(cx));
        // 服务层的错误原样摆出来，这时不画表格（底座交代的口径）
        if let Some(problem) = &self.problem {
            return card
                .child(
                    div()
                        .px_4()
                        .pb_2()
                        .flex_shrink_0()
                        .child(widgets::problem_line("pay-report-error", problem, cx)),
                )
                .into_any_element();
        }
        // 空状态：库里一个工资月份都没有，或这段时间里没有工资表
        if let Some((title, description)) = self.empty_text() {
            return card
                .child(
                    div()
                        .id("pay-report-empty")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .child(widgets::empty_state(
                            IconName::Inbox,
                            title,
                            description,
                            None,
                        )),
                )
                .into_any_element();
        }
        card.child(self.render_summary_line(cx))
            .child(self.render_table(cx))
            .into_any_element()
    }

    /// 空状态的标题和说明；有结果（除合计外还有行）时是 `None`。
    fn empty_text(&self) -> Option<(&'static str, &'static str)> {
        match self.table.as_ref() {
            None => Some(("还没有工资表", "先到「工资 › 工资表」建月份，再来看报表。")),
            // 只有合计一行 = 这段时间里一条事实都没有
            Some(table) if table.rows.iter().all(|row| row.is_total) => {
                Some(("这段时间里没有工资表", "请调整起止月份。"))
            }
            Some(_) => None,
        }
    }

    /// 筛选区：起止月份、统计维度、组织范围、显示方式，"分月"时多一个指标，
    /// 末尾是"只看已封账的月份"。条件一变页面自己重算（订阅在构造函数里登记）。
    fn render_filters(&self, cx: &mut Context<Self>) -> Div {
        let monthly = self.mode.read(cx).code(cx).as_deref() == Some("monthly");
        let has_error = self.problem.is_some();
        let mut row = div()
            .h_flex()
            .items_end()
            .gap_4()
            .flex_wrap()
            .child(widgets::field(
                "起始月份",
                div().w(MONTH_WIDTH).child(support::month_control(
                    "pay-report-from",
                    &self.from,
                    has_error,
                    cx,
                )),
                cx,
            ))
            .child(widgets::field(
                "结束月份",
                div().w(MONTH_WIDTH).child(support::month_control(
                    "pay-report-to",
                    &self.to,
                    has_error,
                    cx,
                )),
                cx,
            ))
            .child(widgets::field(
                "统计维度",
                div()
                    .w(DIMENSION_WIDTH)
                    .child(self.dimension.read(cx).control("pay-report-dimension")),
                cx,
            ))
            .child(widgets::field(
                "组织范围",
                div().w(DEPARTMENT_WIDTH).child(
                    Select::new(&self.department)
                        .id("pay-report-department")
                        .placeholder("输入部门查找")
                        .h(CONTROL_HEIGHT),
                ),
                cx,
            ))
            .child(widgets::field(
                "显示方式",
                div()
                    .w(MODE_WIDTH)
                    .child(self.mode.read(cx).control("pay-report-mode")),
                cx,
            ));
        if monthly {
            // 指标只在"分月"时有意义；汇总模式一张表八个口径全都有
            row = row.child(widgets::field(
                "指标",
                div()
                    .w(MEASURE_WIDTH)
                    .child(self.measure.read(cx).control("pay-report-measure")),
                cx,
            ));
        }
        row = row.child(
            Checkbox::new("pay-report-closed-only")
                .label("只看已封账的月份")
                .checked(self.closed_only)
                .on_click(cx.listener(|this, checked: &bool, window, cx| {
                    this.set_closed_only(*checked, window, cx)
                })),
        );
        div().px_4().pt_1().pb_3().flex_shrink_0().child(row)
    }

    /// 说明行：结果表的标题（含期间、维度、编辑中提醒）、行数、口径提醒；
    /// 逐人模式里选中一行后，右边多一个"查看这个人"的按钮。文字长了折行，不把按钮挤出去。
    fn render_summary_line(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let title = self
            .table
            .as_ref()
            .map(|table| table.title.clone())
            .unwrap_or_default();
        let jump = self.selected_employee().is_some();
        let mut line = div()
            .h_flex()
            .items_start()
            .gap_3()
            .px_4()
            .pt_3()
            .pb_2()
            .flex_shrink_0()
            .child(
                div()
                    .id("pay-report-summary")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .child(title),
            )
            .child(
                div()
                    .id("pay-report-row-count")
                    .test_support()
                    .flex_shrink_0()
                    .pt(px(1.))
                    .text_xs()
                    .text_color(muted)
                    .child(format!("共 {} 行", self.row_count())),
            )
            .child(
                div()
                    .id("pay-report-note")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .pt(px(1.))
                    .text_xs()
                    .text_color(muted)
                    .child(NOTE_TEXT),
            );
        if jump {
            line = line.child(
                standard_button("pay-report-open-employee")
                    .secondary()
                    .label("查看这个人的工资社保…")
                    .on_click(cx.listener(|this, _, window, cx| this.open_selected(window, cx))),
            );
        }
        line
    }

    /// 结果表格：外面这层容器量出表格的实际宽度、按基准宽度的比例分给各列（`table_fit::host`，
    /// 和 `grid::host` 同一套，只是这里的委托要给合计行加粗，表格数据是本页自己的类型）。
    fn render_table(&self, cx: &mut Context<Self>) -> AnyElement {
        table_fit::host(&self.grid, &cx.entity())
            .child(
                DataTable::new(&self.grid)
                    .bordered(false)
                    .with_size(ROW_HEIGHT)
                    .header_row_height(HEADER_ROW_HEIGHT),
            )
            .into_any_element()
    }
}
