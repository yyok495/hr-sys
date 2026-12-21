//! 界面测试共用的小工具：临时目录里的示例数据服务、挂好外壳的无头窗口。
//!
//! 示例数据全部是编造的（见 `hr-app` 的 `sample` 模块），写在本进程专属的临时目录里，不碰真实数据文件。
//! 这里只放每个测试文件都用到的两样；个别文件才用的工具写在各自文件里，免得有的文件用不到。
//!
//! 注意：组件事件的订阅回调要等当前界面事务结束才触发，
//! 所以"触发事件"与"断言结果"要拆成两次独立的窗口操作。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::{AnyWindowHandle, AppContext, Entity, TestAppContext};
use hr_app::HrService;
use hr_ui::AppShell;

/// 建一个带编造示例数据的服务，数据写在本用例自己的临时目录里。
///
/// 目录名是 `prefix` + 进程号 + 序号。以前运行留下的目录（进程号不是本次的）在这里顺手清掉；
/// 本次运行的目录数据库文件一直被打开着，删不掉，留给下一次运行清。
pub fn sample_service(prefix: &str) -> Arc<HrService> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let mine = format!("{prefix}{}", std::process::id());
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(prefix) && !name.starts_with(&mine) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let dir: PathBuf =
        std::env::temp_dir().join(format!("{mine}_{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    let (service, _) = HrService::with_sample(dir, "界面测试").expect("在临时目录里建示例数据");
    service
}

/// 打开一个 1366 × 768 的无头窗口并挂上应用外壳（示例数据）。
pub fn open_shell(prefix: &str, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AppShell>) {
    cx.update(hr_ui::init);
    open_shell_with(sample_service(prefix), cx)
}

/// 打开一个 1366 × 768 的无头窗口并挂上应用外壳，用给定的服务；不初始化界面，
/// 调用前要先初始化过一次（同一个测试里再开一个连着同一个数据库的窗口时用它）。
pub fn open_shell_with(
    service: Arc<HrService>,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<AppShell>) {
    let mut shell = None;
    let window = cx.open_window(
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
        |window, cx| {
            let view = cx.new(|cx| AppShell::new(service, Vec::new(), window, cx));
            shell = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        },
    );
    (window.into(), shell.expect("the window ran its builder"))
}
