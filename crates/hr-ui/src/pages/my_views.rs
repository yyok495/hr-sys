//! "我的视图"页：四张名册各自保存的显示列和列宽，在这里看一眼、打开名册，或者恢复默认。
//!
//! 视图存在服务层的界面设置里（`HrService::roster_view`），随备份一起保存。名册页的"选列"
//! 对话框和拖列宽都会更新它；这里只读出来摆好，改的只有"恢复默认"。

use std::sync::Arc;

use gpui_kit::component::{Disableable, StyledExt};
use gpui_kit::{
    AnyElement, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div,
};

use hr_app::{HrService, RosterKind, RosterView};

use crate::grid::{self, TagKind};
use crate::metrics::{inline_button, standard_button};
use crate::pages::roster::page_of;
use crate::support::{self, Bridge, DataHub, Go, Navigator};
use crate::widgets;

/// 一张名册的视图情况。
struct ViewRow {
    kind: RosterKind,
    saved: Option<RosterView>,
    /// 名册一共多少列。
    total: usize,
}

/// "我的视图"页。
pub struct MyViewsPage {
    service: Arc<HrService>,
    hub: Entity<DataHub>,
    nav: Navigator,
    rows: Vec<ViewRow>,
    load_error: Option<String>,
}

impl MyViewsPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 名册页改了视图或恢复默认时会碰登记处，这里跟着重读
        cx.observe(hub, |this, _, cx| this.reload(cx)).detach();
        let mut page = Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
            rows: Vec::new(),
            load_error: None,
        };
        page.reload(cx);
        page
    }

    /// 外壳建好之后登记跳转通道："打开名册"经过它。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    /// 重新读四张名册的视图。
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_error = None;
        self.rows = Vec::new();
        for kind in RosterKind::ALL {
            let loaded = self
                .service
                .roster_view(kind)
                .and_then(|saved| Ok((saved, self.service.roster_columns(kind)?.len())));
            match loaded {
                Ok((saved, total)) => self.rows.push(ViewRow { kind, saved, total }),
                Err(error) => self.load_error = Some(error.to_string()),
            }
        }
        cx.notify();
    }

    /// 点"打开名册"：切到那张名册页。
    pub fn open(&mut self, row_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(row_ix) {
            self.nav.go(Go::Page(page_of(row.kind)), window, cx);
        }
    }

    /// 点"恢复默认"：清掉这张名册保存的视图（全部列、默认宽度）。
    pub fn reset(&mut self, row_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(row_ix) else {
            return;
        };
        let name = row.kind.name().to_string();
        match self
            .service
            .save_roster_view(row.kind, &RosterView::default())
        {
            // 名册页自己记着视图，碰一下登记处让它们重读
            Ok(()) => {
                self.hub.update(cx, |hub, cx| hub.touch(cx));
                self.reload(cx);
                support::success(format!("「{name}」已恢复成全部列"), window, cx);
            }
            Err(error) => support::failure(format!("没有恢复：{error}"), window, cx),
        }
    }

    /// 每张名册的视图说明，按名册顺序（界面测试用）：显示几列、调整过几列的宽度。
    pub fn descriptions(&self) -> Vec<String> {
        self.rows.iter().map(describe).collect()
    }

    /// 取数失败的原因。
    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }
}

/// 一张名册的视图说明。
fn describe(row: &ViewRow) -> String {
    match &row.saved {
        None => format!("还没有保存过：显示全部 {} 列", row.total),
        Some(view) => {
            let widths = view.widths.len();
            let columns = if view.columns.is_empty() {
                row.total
            } else {
                view.columns.len()
            };
            if widths == 0 {
                format!("显示 {columns} 列（名册共 {} 列）", row.total)
            } else {
                format!(
                    "显示 {columns} 列（名册共 {} 列），调整过 {widths} 列的宽度",
                    row.total
                )
            }
        }
    }
}

impl Render for MyViewsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut card = widgets::card(cx).child(widgets::card_header(
            "四张名册的显示设置",
            Some("在名册页点「选列…」或者拖动表头之间的边界，就会存成这张名册的视图；想回到全部列，在这里恢复。".into()),
            cx,
        ));
        for (ix, row) in self.rows.iter().enumerate() {
            let customized = row
                .saved
                .as_ref()
                .is_some_and(|view| !view.columns.is_empty() || !view.widths.is_empty());
            let actions: AnyElement = div()
                .h_flex()
                .items_center()
                .gap_2()
                .flex_shrink_0()
                .child(
                    standard_button(format!("view-open-{ix}"))
                        .label("打开名册")
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.open(ix, window, cx)),
                        ),
                )
                .child(
                    inline_button(format!("view-reset-{ix}"))
                        .label("恢复默认")
                        .disabled(!customized)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.reset(ix, window, cx)),
                        ),
                )
                .into_any_element();
            // 状态标签紧跟名称：哪张名册改过、哪张还是默认，扫一眼就分得开
            let state = if customized {
                grid::status_tag(TagKind::Info, "已自定义", cx)
            } else {
                grid::status_tag(TagKind::Neutral, "默认", cx)
            };
            card = card.child(widgets::record_line(
                row.kind.name(),
                Some(div().h_flex().child(state).into_any_element()),
                describe(row),
                Some(actions),
                cx,
            ));
        }
        if let Some(error) = &self.load_error {
            card = card.child(widgets::error_banner(error, cx));
        }
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "我的视图",
                "每张名册记住你选的列、顺序和列宽；这里能看到各自的情况，也可以恢复成全部列。",
                cx,
            ))
            .child(card)
    }
}
