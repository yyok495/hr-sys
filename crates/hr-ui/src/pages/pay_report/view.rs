//! "工资及社保报表"页的画面：页头、卡片（筛选区、结果行、结果表格、空状态、出错条）
//! 和"口径说明"对话框。
//!
//! 只是把页面里已有的状态摆出来；取数、导出、跳转由 [`PayReportPage`] 的方法决定。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::Select;
use gpui_kit::component::table::DataTable;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _,
};
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, px,
};

use super::PayReportPage;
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
/// "口径说明"对话框的宽度。
const NOTES_WIDTH: Pixels = px(600.);

/// "口径说明"对话框的条目：术语和大白话解释（评审：看报表的人手上没有口径文档，
/// "费用合计""计发月数"这些词要在页面上点得到解释）。和 `docs/reports/dev-plan.md` 的口径表一致，
/// 改口径时两处一起改。
const NOTES: &[(&str, &str)] = &[
    (
        "统计范围",
        "期间里所有未作废的工资月份都算进来，包括还在编辑的月份（表头标「编辑中」，数字还会变）。\
         勾上「只看已封账的月份」就只算已经确认发放的月份。",
    ),
    (
        "人数 / 计发月数",
        "按部门、人员类别、职级统计时，「人数」是期间里至少一个月计发工资的人，一个人只算一次。\
         逐人统计时这一列是「计发月数」：这个人在期间里计发工资的月份数；最下面的合计行是各月\
         计发人数相加（人月数），不是人数。",
    ),
    (
        "应发工资 / 实发工资",
        "取工资表里的对应格。一次性发放、补发补扣只进实发工资，不进应发工资——有这样的月份，\
         实发会比应发大。",
    ),
    (
        "社保公积金（个人）",
        "工资表里「代扣代缴合计」那一格，也就是从工资里扣掉的个人部分。",
    ),
    (
        "社保公积金（单位）",
        "按参保信息、缴费基数和当月生效的比例现算，是单位为这个人出的钱。借调、待岗等当月\
         不计发工资的人也算在内（他们的工资是 0，社保照缴）。「其他单位缴」的险种和算不出来\
         的格不算。",
    ),
    ("费用合计", "应发工资 + 社保公积金（单位）。"),
    (
        "归属",
        "按部门统计时，一个人算在他该月月末所在的部门；按人员类别、职级统计时用档案里现在的值。\
         组织范围选了某个部门，包含它的所有下级部门。",
    ),
    (
        "「—」",
        "这个月没有工资表（不是 0）。期间里缺的月份会列在表格上方。",
    ),
    (
        "排序与导出",
        "点表头右端的排序图标，按这一列从大到小排；再点一次从小到大，第三次回到默认顺序\
         （部门按组织架构的顺序，人员按工号）；合计行始终在最后。导出的 Excel 和界面上的排序\
         一致，第一行带自动筛选。",
    ),
];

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
    /// 卡片：筛选区、出错条或空状态、结果行（短标题、行数、"只看已封账的月份"、"口径说明"、
    /// 导出）、缺月份的说明和结果表格。卡片自己不再写标题：它和页面的大标题重复（评审时看到的）。
    fn render_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let card = widgets::card(cx)
            .flex_1()
            .min_h_0()
            .child(self.render_filters(cx));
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
        // 期间里整月没有工资表的月份：表格里画"—"，这里说明一声（不是 0）
        let missing = self.missing_months_text();
        let card = card.child(self.render_summary_line(cx));
        let card = match missing {
            Some(text) => card.child(
                div()
                    .id("pay-report-note")
                    .test_support()
                    .px_4()
                    .pb_2()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child(text),
            ),
            None => card,
        };
        card.child(self.render_table(cx)).into_any_element()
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

    /// 筛选区：起止月份、统计维度、组织范围、显示方式，"分月"时多一个指标。
    /// 条件一变页面自己重算（订阅在构造函数里登记）。"只看已封账的月份"不放在这一行：
    /// 它是结果的口径而不是取数条件，放在结果行；放在这里时"分月"模式下这一行会折成两行。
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
        div().px_4().pt_4().pb_3().flex_shrink_0().child(row)
    }

    /// 结果行：左边是短标题（"汇总（2026-08 至 2026-12，按部门）"）、期间里有编辑中月份时的
    /// 橙色标签、行数；右边是"只看已封账的月份"、"口径说明"、逐人模式选中一行后的
    /// "查看这个人的工资社保…"和"导出 Excel"。放不下时折行，不把按钮挤出去。
    fn render_summary_line(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let caption: SharedString = self
            .table
            .as_ref()
            .map(|table| table.caption.clone().into())
            .unwrap_or_default();
        let has_open_months = self
            .table
            .as_ref()
            .is_some_and(|table| table.has_open_months);
        let jump = self.selected_employee(cx).is_some();
        let mut left = div()
            .id("pay-report-summary")
            .test_support()
            .h_flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(div().text_sm().font_semibold().child(caption));
        if has_open_months {
            left = left.child(
                div()
                    .id("pay-report-open-months")
                    .test_support()
                    .child(Tag::warning().child("含编辑中的月份")),
            );
        }
        left = left.child(
            div()
                .id("pay-report-row-count")
                .test_support()
                .text_xs()
                .text_color(muted)
                .child(format!("共 {} 行", self.row_count())),
        );
        let mut line = div()
            .h_flex()
            .items_center()
            .flex_wrap()
            .gap_3()
            .px_4()
            .pt_2()
            .pb_2()
            .flex_shrink_0()
            .child(left)
            .child(div().flex_1())
            .child(
                Checkbox::new("pay-report-closed-only")
                    .label("只看已封账的月份")
                    .checked(self.closed_only)
                    .on_click(cx.listener(|this, checked: &bool, window, cx| {
                        this.set_closed_only(*checked, window, cx)
                    })),
            )
            .child(
                standard_button("pay-report-notes")
                    .ghost()
                    .label("口径说明")
                    .on_click(cx.listener(|this, _, window, cx| this.open_notes(window, cx))),
            );
        if jump {
            line = line.child(
                standard_button("pay-report-open-employee")
                    .secondary()
                    .label("查看这个人的工资社保…")
                    .on_click(cx.listener(|this, _, window, cx| this.open_selected(window, cx))),
            );
        }
        line.child(
            standard_button("pay-report-export")
                .primary()
                .label("导出 Excel")
                .disabled(self.busy || !self.has_result())
                .on_click(cx.listener(|this, _, window, cx| this.pick_export_path(window, cx))),
        )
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

    /// "口径说明"对话框：把这张表里各个数的来历用大白话列出来。内容比窗口高时滚动。
    fn open_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 无头窗口里对话框的文字不进快照：把全文放进无障碍名称，界面测试据此断言内容
        let joined: SharedString = NOTES
            .iter()
            .map(|(term, text)| format!("{term}：{text}"))
            .collect::<Vec<_>>()
            .join("\n")
            .into();
        window.open_dialog(cx, move |dialog, window, cx| {
            let muted = cx.theme().muted_foreground;
            dialog
                .title("口径说明")
                .w(NOTES_WIDTH)
                .child(
                    div()
                        .id("pay-report-notes-body")
                        .test_support()
                        .aria_label(joined.clone())
                        // 高度上限写在里面的滚动容器上（包装器会把它保留到最外层）；
                        // 登记测试用的编号放在外面这层跟随内容高度的容器上
                        .child(
                            div()
                                .max_h(support::dialog_body_max_height(window))
                                .overflow_y_scrollbar()
                                .child(
                                    div()
                                        .p_4()
                                        .v_flex()
                                        .gap_3()
                                        // 在滚动容器里禁止收缩，否则一屏装不下时被压扁
                                        .flex_shrink_0()
                                        .children(NOTES.iter().map(|(term, text)| {
                                            div()
                                                .v_flex()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .child((*term).to_string()),
                                                )
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .text_color(muted)
                                                        .child((*text).to_string()),
                                                )
                                        })),
                                ),
                        ),
                )
                .footer(
                    DialogFooter::new().child(
                        standard_button("pay-report-notes-close")
                            .label("关闭")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
        });
    }
}
