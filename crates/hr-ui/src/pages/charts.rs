//! "分析图表"页：人员、工资、社保的分析图表（2026-12-26 登记的空壳）。
//!
//! 图表要用的汇总口径已经做在共用底座里：分月序列用 `hr-domain::report::by_month`
//! （含"全体逐月"），险种构成用 `social_by_kind`，人员分桶用 `person_stats` + `count_by`。
//! 这个文件之后只补图表的选择与绘制。

use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    TestSupportExt, Window, div,
};

use hr_app::HrService;

use crate::support::{Bridge, DataHub, Navigator};
use crate::widgets;

/// "分析图表"页。
pub struct ChartsPage {
    /// 服务层句柄；空壳阶段还没有取数，界面实现时直接用（公开成字段，界面测试也读得到）。
    pub service: Arc<HrService>,
    /// 数据变化登记处：别的页面改了数据，这里要重新取数时用它。
    pub hub: Entity<DataHub>,
    /// 跳转出口。
    nav: Navigator,
}

impl ChartsPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        _: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
        }
    }

    /// 外壳建好之后登记跳转通道。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }
}

impl Render for ChartsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("charts-page")
            .test_support()
            .size_full()
            .flex_1()
            .child(
                widgets::card(cx)
                    .size_full()
                    .child(widgets::page_header(
                        "分析图表",
                        "人员结构、工资逐月走势、社保构成的图表，数据与报表同一套口径",
                        cx,
                    ))
                    .child(
                        div()
                            .px_4()
                            .pt_2()
                            .text_color(cx.theme().muted_foreground)
                            .child("正在建设中：图表随后提供"),
                    ),
            )
    }
}
