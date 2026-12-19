//! 第 0 期技术验证程序（仅面向 Windows）。
//!
//! 用法：
//! - `p0-validation`：交互模式。按左侧菜单逐页人工验证，输入法实测清单见「中文输入」页。
//! - `p0-validation --autopilot <输出目录>`：自动巡航。在真实窗口里依次走一遍各验证页，
//!   逐步截图，把结果写入 `<输出目录>/report.txt` 后退出。
//! - `p0-validation --selftest`：只跑不依赖界面的自检项（Decimal / SQLite / Excel），打印报告后退出。
//! - `--out <目录>`：自检产物（数据库、Excel）的输出目录，默认 `./p0-output`。
//!
//! 自动巡航**不能**替代真实输入法的组合输入测试，那一步必须人工完成。

#![cfg(windows)]

mod autopilot;

use std::path::PathBuf;

use gpui_kit::component::Theme;
use gpui_kit::{AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size};
use p0_validation::app;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let option = |flag: &str| {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|index| args.get(index + 1))
            .map(PathBuf::from)
    };
    let out_dir = option("--out").unwrap_or_else(|| PathBuf::from("p0-output"));
    let autopilot_dir = option("--autopilot");

    let checks = p0_validation::checks::run_all(&out_dir);
    if args.iter().any(|arg| arg == "--selftest") {
        print!("{}", p0_validation::checks::render_report(&checks));
        let code = if checks.iter().all(|result| result.ok) {
            0
        } else {
            1
        };
        std::process::exit(code);
    }

    // 与正式应用一致：界面字体用 Microsoft YaHei（缺失时回退系统字体）
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            // 组件库自带语言包；不设置的话日期选择器等控件的占位文字是英文
            gpui_kit::component::set_locale("zh-CN");
            Theme::update(cx, |theme| {
                theme.font_family = "Microsoft YaHei".into();
                theme.font_size = px(14.);
            });
            // 快捷键绑定与无头界面测试共用同一处注册
            app::init(cx);

            let dir = autopilot_dir.clone();
            let opened = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(100.), px(60.)),
                        size(px(1280.), px(860.)),
                    ))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("HR_SYS 第 0 期技术验证".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| app::ValidationApp::new(window, cx, checks, out_dir)),
            );
            cx.spawn(async move |cx| {
                let Ok((handle, view)) = opened.await else {
                    return;
                };
                if let Some(dir) = dir {
                    autopilot::run(cx.clone(), view, handle, dir);
                }
            })
            .detach();
        });
}
