// 发布版（--release）不分配命令窗：双击 exe 直接出主界面。调试版保留命令窗，
// cargo run 时的崩溃原因和提示文字才看得见。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! HR_SYS 程序入口：只负责启动应用外壳。
//!
//! 分层见 AGENTS.md 第 2 节：界面在 `hr-ui`，取数在 `hr-app`。本文件不含任何业务逻辑。

use gpui_kit::component::TitleBar;
use gpui_kit::{
    AppContext, Bounds, TaskExt, TitlebarOptions, WindowBounds, WindowOptions, point, px, size,
};
use hr_ui::AppShell;

/// 主窗口的初始大小（规范约定 1366 × 768 完整可用）。
const WINDOW_SIZE: (f32, f32) = (1366., 768.);
/// 最小窗口大小（暂定，可在第 1 期调整）。
const MIN_WINDOW_SIZE: (f32, f32) = (1024., 640.);

fn main() {
    gpui_kit::application()
        // 左侧菜单用到了默认图标集以外的图标，所以注册完整图标集
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            hr_ui::init(cx);

            // 数据目录：环境变量指定的位置优先，否则程序旁边的 data，再否则 %LOCALAPPDATA%\HR_SYS。
            // 打开时按需更新结构（更新之前自动备份）、首次启动预置字典；备份在退出程序时先问、同意再做。
            let (service, notes) = match hr_app::HrService::open_default() {
                Ok((service, startup)) => (service, startup.notices()),
                // 没有可用的数据位置，或者数据库打不开：开一个窗口说明原因，不带着问题往下走
                Err(error) => {
                    hr_ui::startup::open_failure(error.to_string(), cx);
                    return;
                }
            };

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(120.), px(80.)),
                    size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1)),
                ))),
                window_min_size: Some(size(px(MIN_WINDOW_SIZE.0), px(MIN_WINDOW_SIZE.1))),
                // 自绘标题栏：标题栏透明，由组件库的 TitleBar 负责拖动、双击和窗口按钮
                titlebar: Some(TitlebarOptions {
                    title: Some("HR_SYS 人事管理系统".into()),
                    ..TitleBar::title_bar_options()
                }),
                ..TitleBar::window_options()
            };

            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| AppShell::new(service, notes, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
