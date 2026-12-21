//! 名册页的画面：标题行、筛选区（截止日和两个导出选项）、预览表格。
//!
//! 只是把页面里已有的状态摆出来；取数、选列、导出由 [`RosterPage`] 的方法决定。

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Disableable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    SharedString, Styled, TestSupportExt, Window, div, px,
};

use hr_app::RosterKind;

use super::RosterPage;
use crate::grid;
use crate::metrics::standard_button;
use crate::support::{self, Go};
use crate::widgets;

/// 选列对话框的宽度。
pub(super) const COLUMNS_DIALOG_WIDTH: Pixels = px(680.);
/// 截止日输入框的宽度。
const DATE_WIDTH: Pixels = px(170.);

impl Render for RosterPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                self.kind.name(),
                "按截止日算出名册里的每一项（工龄、年龄、合同情况等）。先在这里核对，再导出 Excel；预览里的身份证号、地址、金额是掩码。",
                cx,
            ))
            .child(self.render_card(cx))
    }
}

impl RosterPage {
    /// 名册的卡片：标题行（服务层按截止日生成的名册标题）、筛选区、预览表格。
    fn render_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let subtitle: SharedString = format!(
            "共 {} 人 · 显示 {} 列（名册共 {} 列）",
            self.people_count(),
            self.shown_headers().len(),
            self.columns.len()
        )
        .into();
        // 没有人时没有东西可导出：按钮置灰，卡片里给出引导而不是一张空表
        let nobody = self.people_count() == 0;
        let actions: AnyElement = div()
            .h_flex()
            .gap_2()
            .child(
                standard_button("roster-columns")
                    .label("选列…")
                    .on_click(cx.listener(|this, _, window, cx| this.open_columns(window, cx))),
            )
            .child(
                standard_button("roster-export")
                    .primary()
                    .label("导出 Excel")
                    .disabled(self.busy || self.roster.is_none() || nobody)
                    .on_click(cx.listener(|this, _, window, cx| this.ask_export(window, cx))),
            )
            .into_any_element();
        let mut card = widgets::card(cx)
            .flex_1()
            .min_h_0()
            .child(widgets::card_header_actions(
                self.title(),
                Some(subtitle),
                actions,
                cx,
            ));
        card = card.child(self.render_filters(cx));
        if let Some(error) = &self.load_error {
            card = card.child(widgets::error_banner(error, cx));
        }
        if nobody && self.load_error.is_none() {
            return card.child(self.render_nobody(cx)).into_any_element();
        }
        card.child(grid::host(&self.table, &cx.entity()))
            .into_any_element()
    }

    /// 名册里一个人都没有时：图标加引导。在职名册给出到员工档案、导入向导的入口；
    /// 另外三张多半是"暂时没有这类人员"，说明哪种状态的人会计入。
    fn render_nobody(&self, cx: &mut Context<Self>) -> AnyElement {
        let active = self.kind == RosterKind::Active;
        let description = match self.kind {
            RosterKind::Active => {
                "在岗和待岗的人都在这张名册里。先在「员工档案」登记员工，或者用「数据导入」把现有资料导进来。"
            }
            RosterKind::Left | RosterKind::EarlyRetired => {
                "只有办理过这一类变动的人计入这张名册；办理请到「人员信息 › 状态变动」。"
            }
            RosterKind::NotJoined => {
                "状态为「未正式入职」的人计入这张名册。登记员工时把在岗状态选成「未正式入职」即可。"
            }
        };
        let go_employees = div().h_flex().items_center().child(
            standard_button("roster-go-employees")
                .label("去员工档案")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.nav
                        .go(Go::Page(crate::nav::Page::Employees), window, cx)
                })),
        );
        let go_import = div().h_flex().items_center().child(
            standard_button("roster-go-import")
                .label("去数据导入")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.nav
                        .go(Go::Page(crate::nav::Page::DataImport), window, cx)
                })),
        );
        div()
            .id("roster-nobody")
            .test_support()
            .flex_1()
            .flex_shrink_0()
            .child(widgets::empty_state(
                IconName::FileSpreadsheet,
                self.kind.name().to_string() + "里还没有人",
                description,
                active.then(|| {
                    div()
                        .h_flex()
                        .gap_2()
                        .child(go_employees)
                        .child(go_import)
                        .into_any_element()
                }),
            ))
            .into_any_element()
    }

    /// 筛选区：截止日；两个只影响导出的选项。
    fn render_filters(&self, cx: &mut Context<Self>) -> Div {
        let problem = self.problem.clone();
        let reveal = self.reveal_sensitive;
        div()
            .px_4()
            .pb_3()
            .v_flex()
            .gap_2()
            .flex_shrink_0()
            .child(
                div()
                    .h_flex()
                    .items_end()
                    .gap_4()
                    .flex_wrap()
                    .child(widgets::field(
                        "截止日",
                        div().w(DATE_WIDTH).child(support::date_control(
                            "roster-cutoff",
                            &self.cutoff,
                            false,
                            cx,
                        )),
                        cx,
                    ))
                    .child(
                        // 次要按钮：默认样式看上去像置灰的，其实点了就能用
                        standard_button("roster-apply-cutoff")
                            .secondary()
                            .label("应用")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.apply_cutoff(window, cx)),
                            ),
                    )
                    .child(
                        Checkbox::new("roster-merge-departments")
                            .label("导出时合并部门单元格")
                            .checked(self.merge_departments)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.set_merge_departments(*checked, cx)
                            })),
                    )
                    .child(
                        Checkbox::new("roster-reveal")
                            .label("导出身份证号、地址、金额的完整值")
                            .checked(reveal)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.set_reveal_sensitive(*checked, cx)
                            })),
                    ),
            )
            // 截止日写错时说明原因；勾了导出完整值时提醒保管好文件
            .when(problem.is_some() || reveal, |this| {
                this.child(div().id("roster-note").test_support().child(match problem {
                    Some(problem) => Alert::error("roster-problem-inner", problem),
                    None => Alert::warning(
                        "roster-reveal-note",
                        "导出完整值会记进操作日志，文件请妥善保管。",
                    ),
                }))
            })
    }
}
