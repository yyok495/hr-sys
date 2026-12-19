//! 启动失败时的窗口：数据位置不可用、数据库打不开时，说明原因并提供"退出"。
//!
//! 双击启动的程序没有控制台，出错原因只写在命令行里使用者看不到，所以单独开一个窗口说明。

use gpui_kit::component::StyledExt as _;
use gpui_kit::component::TitleBar;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::{
    App, AppContext, Bounds, Context, IntoElement, ParentElement, Render, Styled, TaskExt,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, point, px, size,
};

use crate::metrics::standard_button;

/// 说明启动失败原因的窗口内容。
struct StartupFailure {
    message: String,
}

impl Render for StartupFailure {
    fn render(&mut self, _: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_4()
            .p_8()
            .child(
                Alert::error(
                    "startup-failure",
                    format!(
                        "数据文件没有被改动。请按下面的原因处理后重新打开程序。\n{}",
                        self.message
                    ),
                )
                .title("HR_SYS 无法启动"),
            )
            .child(
                standard_button("startup-quit")
                    .primary()
                    .label("退出")
                    .on_click(|_, _, cx| cx.quit()),
            )
    }
}

/// 打开说明启动失败原因的窗口。调用方打开数据失败后不再打开主窗口。
pub fn open_failure(message: String, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(260.), px(220.)),
            size(px(680.), px(320.)),
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("HR_SYS 无法启动".into()),
            ..TitleBar::title_bar_options()
        }),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, move |_, cx| {
        cx.new(|_| StartupFailure { message })
    })
    .detach_and_log_err(cx);
}
