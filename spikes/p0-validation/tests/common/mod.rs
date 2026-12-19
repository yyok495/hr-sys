//! 测试夹具：沿用 gpui-kit 自身测试的做法，用同步测试窗口挂载 Base Root。
#![allow(dead_code)]

use std::path::PathBuf;

use gpui_kit::{
    App, Context, Entity, Pixels, Render, Size, TestAppContext, Window, WindowHandle, base::Root,
};

/// 输出目录用系统临时目录下带进程号的本项目专属目录，测完只清理自己创建的这一个目录。
pub fn temp_out_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hr_sys_p0_{tag}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("创建临时输出目录失败");
    dir
}

/// 打开一个无头测试窗口，把 `build` 返回的视图挂到窗口根上。
pub fn open_window<V: Render>(
    cx: &mut TestAppContext,
    size: Option<Size<Pixels>>,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> (WindowHandle<Root>, Entity<V>) {
    let mut content = None;
    let build = |window: &mut Window, cx: &mut Context<Root>| {
        let view = build(window, cx);
        content = Some(view.clone());
        Root::new(view, window, cx)
    };
    let window = match size {
        Some(size) => cx.open_window(size, build),
        None => cx.add_window(build),
    };
    (window, content.expect("the window ran its builder"))
}
