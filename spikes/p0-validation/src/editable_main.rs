//! 可编辑表格小验证的程序入口（仅面向 Windows）。
//!
//! 用法：
//! - `editable-grid`：弹真实窗口，人工试手感：双击、打字、Tab 连续录几格、粘贴、在备注格里用中文输入法打字。
//! - `editable-grid --shot <输出目录>`：程序自己把页面依次摆成几种状态，每摆一次用 `PrintWindow`
//!   落一张截图（1366 × 768 和最大化各几种），把结果写进 `<输出目录>/report.txt` 后退出。
//!
//! 自动截图**不投递任何鼠标消息、不移动使用者的指针、不占剪贴板**：状态都靠调 [`EditableApp`] 自己的
//! 方法摆出来，和第 0 期自动巡航是一个做法。所以"双击进入编辑"在真实窗口里的样子只能人工试；
//! 中文输入法在单元格里的表现也只能人工试。

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::Theme;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, Context, Entity, TitlebarOptions, Window,
    WindowBounds, WindowOptions, point, px, size,
};
use p0_validation::editable::{
    COL_ATTENDANCE, COL_PENSION, COL_VILLAGE, COLUMNS, EditableApp, SAMPLE_PASTE, Step,
};
use p0_validation::win;

/// 窗口的内容区大小：规范约定的 1366 × 768。
const WINDOW_SIZE: (f32, f32) = (1366., 768.);

/// 一张截图：落在哪个文件、拍的是什么。
struct Shot {
    file: &'static str,
    what: &'static str,
}

/// 总纲要求的两张：1366 × 768、正在编辑一格；最大化、粘贴预览打开。
const SHOT_EDITING: Shot = Shot {
    file: "phase2-spike-1366.png",
    what: "1366 × 768，某一格正在编辑",
};
const SHOT_AFTER_TAB: Shot = Shot {
    file: "phase2-spike-1366-edit.png",
    what: "1366 × 768，Tab 跳过只读列之后停在下一格",
};
const SHOT_UNDO: Shot = Shot {
    file: "phase2-spike-undo.png",
    what: "1366 × 768，粘贴一批再撤销之后",
};
const SHOT_MAXIMIZED: Shot = Shot {
    file: "phase2-spike-maximized.png",
    what: "最大化，横向滚到最右边",
};
const SHOT_PASTE_PREVIEW: Shot = Shot {
    file: "phase2-spike-paste-preview.png",
    what: "最大化，粘贴预览打开",
};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let shot_dir = args
        .iter()
        .position(|arg| arg == "--shot")
        .and_then(|index| args.get(index + 1))
        .map(PathBuf::from);

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            // 组件库自带语言包；不设置的话控件的文案是英文
            gpui_kit::component::set_locale("zh-CN");
            Theme::update(cx, |theme| {
                theme.font_family = "Microsoft YaHei".into();
                theme.font_size = px(14.);
            });
            // 快捷键绑定与无头界面测试共用同一处注册
            p0_validation::editable::init(cx);

            let opened = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(100.), px(60.)),
                        size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1)),
                    ))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("可编辑表格小验证（二期 WP0）".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| EditableApp::new(window, cx)),
            );
            let shot_dir = shot_dir.clone();
            cx.spawn(async move |cx| {
                let Ok((handle, view)) = opened.await else {
                    return;
                };
                if let Some(dir) = shot_dir {
                    run_shots(cx.clone(), handle, view, dir).await;
                }
            })
            .detach();
        });
}

/// 截图报告：每一步一行，写一笔就落一次盘（中途卡住也能看到已完成的步骤）。
struct Log {
    text: String,
    path: PathBuf,
}

impl Log {
    fn line(&mut self, name: &str, ok: bool, detail: &str) {
        let tag = if ok { "通过" } else { "失败" };
        self.text.push_str(&format!("[{tag}] {name}: {detail}\n"));
        let _unused = std::fs::write(&self.path, &self.text);
    }

    /// 记下一件事的结果：`detail` 是给结果作证的页面状态。
    fn expect(&mut self, name: &str, ok: bool, detail: impl std::fmt::Display) {
        self.line(name, ok, &detail.to_string());
    }
}

/// 等一会儿（毫秒）。
async fn pause(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

/// 在窗口里做一件事；窗口已经不在了返回 `None`。
fn in_window<R>(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    action: impl FnOnce(&mut Window, &mut App) -> R,
) -> Option<R> {
    handle.update(cx, |_, window, cx| action(window, cx)).ok()
}

/// 让页面做一件事（状态由页面的方法摆出来，不投递消息）。
fn with_page(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    view: &Entity<EditableApp>,
    action: impl FnOnce(&mut EditableApp, &mut Window, &mut Context<EditableApp>),
) -> Option<()> {
    let view = view.clone();
    in_window(cx, handle, |window, cx| {
        view.update(cx, |app, cx| action(app, window, cx))
    })
}

/// 读页面的状态（`AsyncApp::update` 直接返回闭包的值，不是结果）。
fn page<R>(
    cx: &mut AsyncApp,
    view: &Entity<EditableApp>,
    read: impl FnOnce(&mut EditableApp, &mut App) -> R,
) -> R {
    cx.update(|cx| view.update(cx, |app, cx| read(app, cx)))
}

/// 刷新一帧，再用 `PrintWindow` 把窗口落成 PNG，尺寸记进报告。
async fn capture(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    hwnd: isize,
    out_dir: &Path,
    shot: &Shot,
    log: &mut Log,
) {
    // 页面摆好之后要给它时间画出来（对话框还有入场动画）
    pause(cx, 1200).await;
    let path = out_dir.join(shot.file);
    let name = format!("截图 {}（{}）", shot.file, shot.what);
    let Some(result) = in_window(cx, handle, |window, _| {
        window.refresh();
        win::capture_window(hwnd, &path)
    }) else {
        log.line(&name, false, "窗口已经不在了");
        return;
    };
    match result {
        Ok((width, height)) => log.line(&name, true, &format!("{width} × {height}")),
        Err(error) => log.line(&name, false, &error),
    }
}

/// 轮询到 `ready` 对窗口满意为止，最多等十秒。
async fn wait_window(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    mut ready: impl FnMut(&Window) -> Result<String, String>,
) -> Result<String, String> {
    for _ in 0..100 {
        match in_window(cx, handle, |window, _| ready(window)) {
            Some(Ok(detail)) => return Ok(detail),
            Some(Err(_)) => pause(cx, 100).await,
            None => return Err("窗口已经不在了".to_string()),
        }
    }
    Err("等了十秒窗口还没到位".to_string())
}

/// 窗口内容区现在的大小，写成"宽 × 高"。
fn content_size(window: &Window) -> String {
    let size = window.bounds().size;
    format!(
        "{:.0} × {:.0}",
        f32::from(size.width),
        f32::from(size.height)
    )
}

/// 自动截图：窗口打开后把页面依次摆成几种状态，每种落一张图，结果写进 `<out_dir>/report.txt`。
async fn run_shots(
    mut cx: AsyncApp,
    handle: AnyWindowHandle,
    view: Entity<EditableApp>,
    out_dir: PathBuf,
) {
    let _unused = std::fs::create_dir_all(&out_dir);
    let mut log = Log {
        text: String::from("可编辑表格小验证（自动截图；不投递鼠标消息、不占剪贴板）\n"),
        path: out_dir.join("report.txt"),
    };
    log.line("开始", true, &format!("输出目录 {}", out_dir.display()));
    pause(&mut cx, 1500).await;

    let Some(Ok(hwnd)) = in_window(&mut cx, handle, |window, _| win::hwnd_of(window)) else {
        log.line("取窗口句柄", false, "取不到，或者窗口已经不在了");
        finish(&mut cx, log);
        return;
    };

    // 1. 把窗口摆成 1366 × 768（内容区），等它稳定
    let _unused = with_page(&mut cx, handle, &view, |_, window, _| {
        window.resize(size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1)))
    });
    let placed = wait_window(&mut cx, handle, |window| {
        let size = window.bounds().size;
        let (width, height): (f32, f32) = (size.width.into(), size.height.into());
        ((width - WINDOW_SIZE.0).abs() < 2. && (height - WINDOW_SIZE.1).abs() < 2.)
            .then(|| format!("内容区 {}", content_size(window)))
            .ok_or_else(|| format!("现在 {}", content_size(window)))
    })
    .await;
    match &placed {
        Ok(detail) => log.line("窗口摆成 1366 × 768", true, detail),
        Err(error) => log.line("窗口摆成 1366 × 768", false, error),
    }

    // 2. 1366 × 768：某一格正在编辑
    let _unused = with_page(&mut cx, handle, &view, |app, window, cx| {
        app.select_cell(0, COL_VILLAGE, cx);
        app.begin_edit(2, COL_ATTENDANCE, window, cx);
        app.set_editing_value("1500.50", window, cx);
    });
    let editing = page(&mut cx, &view, |app, cx| {
        (app.editing_cell(cx), app.editing_value(cx))
    });
    log.expect(
        "某一格正在编辑",
        matches!(&editing, (Some((2, COL_ATTENDANCE)), value) if value == "1500.50"),
        format!("页面状态 {editing:?}"),
    );
    capture(&mut cx, handle, hwnd, &out_dir, &SHOT_EDITING, &mut log).await;

    // 3. 1366 × 768：Tab 跳过只读列。考勤扣款 → 驻村补贴 → （只读的应发工资跳过）→ 代扣养老
    let _unused = with_page(&mut cx, handle, &view, |app, window, cx| {
        app.commit_and_move(Step::Next, window, cx);
        app.set_editing_value("280.00", window, cx);
        app.commit_and_move(Step::Next, window, cx);
        app.set_editing_value("640.12", window, cx);
    });
    let after_tab = page(&mut cx, &view, |app, cx| {
        (
            app.editing_cell(cx),
            app.cell_value(2, COL_ATTENDANCE, cx),
            app.cell_value(2, COL_VILLAGE, cx),
        )
    });
    log.expect(
        "Tab 跳过只读列之后停在下一格",
        matches!(
            &after_tab,
            (Some((2, COL_PENSION)), attendance, village)
                if attendance == "1500.50" && village == "280.00"
        ),
        format!("页面状态 {after_tab:?}"),
    );
    capture(&mut cx, handle, hwnd, &out_dir, &SHOT_AFTER_TAB, &mut log).await;

    // 4. 1366 × 768：粘贴一批（2 行 × 2 列）再撤销
    let before = page(&mut cx, &view, |app, cx| {
        app.cell_value(1, COL_ATTENDANCE, cx)
    });
    let _unused = with_page(&mut cx, handle, &view, |app, window, cx| {
        app.cancel_edit(window, cx);
        app.select_cell(1, COL_ATTENDANCE, cx);
        app.paste_text("11.11\t22.22\n33.33\t44.44\n", window, cx);
        app.confirm_paste(window, cx);
        app.undo(window, cx);
    });
    let undone = page(&mut cx, &view, |app, cx| {
        (app.status(), app.cell_value(1, COL_ATTENDANCE, cx))
    });
    log.expect(
        "粘贴一批再撤销",
        matches!(&undone, (status, value) if value == &before && status.contains("已撤销 4 格")),
        format!("撤销前考勤扣款是 {before:?}，撤销后 {undone:?}"),
    );
    capture(&mut cx, handle, hwnd, &out_dir, &SHOT_UNDO, &mut log).await;

    // 5. 最大化，横向滚到最右边
    let _unused = in_window(&mut cx, handle, |window, _| window.zoom_window());
    let zoomed = wait_window(&mut cx, handle, |window| {
        window
            .is_maximized()
            .then(String::new)
            .ok_or_else(|| "还没有最大化".to_string())
    })
    .await;
    // 最大化是异步的，尺寸还要再变一次，等它停稳
    pause(&mut cx, 1000).await;
    let size = in_window(&mut cx, handle, |window, _| content_size(window));
    log.line(
        "窗口最大化",
        zoomed.is_ok(),
        &format!("内容区 {}", size.unwrap_or_default()),
    );
    let _unused = with_page(&mut cx, handle, &view, |app, _, cx| {
        app.scroll_to_far_right(cx)
    });
    pause(&mut cx, 800).await;
    let scrolled = page(&mut cx, &view, |app, cx| {
        (
            f32::from(app.horizontal_scroll(cx)),
            app.visible_columns(cx),
        )
    });
    log.expect(
        "横向滚到最右边",
        matches!(&scrolled, (offset, visible) if *offset > 0. && visible.end == COLUMNS.len()),
        format!("横向偏移和看得见的列 {scrolled:?}"),
    );
    capture(&mut cx, handle, hwnd, &out_dir, &SHOT_MAXIMIZED, &mut log).await;

    // 6. 最大化，粘贴预览打开（样例文本里有一格不是金额：确认按钮不能点）
    let _unused = with_page(&mut cx, handle, &view, |app, window, cx| {
        app.select_cell(0, COL_VILLAGE, cx);
        app.paste_text(SAMPLE_PASTE, window, cx);
    });
    let preview = page(&mut cx, &view, |app, cx| {
        (app.paste_is_open(), app.paste_summary(cx))
    });
    log.expect(
        "粘贴预览打开",
        matches!(&preview, (true, summary) if summary.starts_with("将写入 8 格")),
        format!("页面状态 {preview:?}"),
    );
    capture(
        &mut cx,
        handle,
        hwnd,
        &out_dir,
        &SHOT_PASTE_PREVIEW,
        &mut log,
    )
    .await;
    let _unused = with_page(&mut cx, handle, &view, |app, window, cx| {
        app.dismiss_paste(window, cx)
    });

    log.line("结束", true, "双击进入编辑、单元格里的中文输入法仍要人工试");
    finish(&mut cx, log);
}

/// 写完报告、打印到标准输出并退出；3 秒后仍有残留线程则强制结束进程。
fn finish(cx: &mut AsyncApp, log: Log) {
    log.text.lines().for_each(|line| println!("{line}"));
    let _unused = std::fs::write(&log.path, &log.text);
    cx.update(|app| app.quit());
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(3));
        std::process::exit(0);
    });
}
