//! HR_SYS 界面层：应用外壳（标题栏、侧栏、面包屑栏、状态栏）与各页面。
//!
//! 界面只负责采集输入和展示结果：数据一律从 `hr-app` 的服务层取，不在界面里做业务计算。
//! 颜色全部来自组件库主题（`themes/hr-sys.theme.json`），代码里不出现具体色值，也不手绘样式。

mod backups;
pub mod editable_grid;
mod grid;
mod metrics;
mod nav;
pub mod pages;
mod shell;
pub mod startup;
pub mod support;
mod table_fit;
pub mod theme;
mod widgets;

pub use nav::Page;
pub use shell::AppShell;
pub use theme::{is_dark, toggle_theme};

use gpui_kit::App;
use gpui_kit::component::Theme;
use gpui_kit::component::scroll::ScrollbarMode;

/// 初始化界面层：组件库、语言包、内置主题、快捷键。程序入口和无头界面测试都要先调用。
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    // 组件库自带语言包；不设置的话日期选择器等控件的占位文字是英文
    gpui_kit::component::set_locale("zh-CN");
    theme::apply(cx).expect("内置主题文件无法加载");
    // 滚动条常显。组件库默认跟随系统设置，在这台 Windows 上是"只在滚动的那一下出现"：
    // 登记对话框（1366 × 768 下要滚动）、员工详情、32 列的名册平时都看不出还能滚。
    // 使用者 2026-12-19 评审后要求改掉；滚动条盖在内容边缘上，不占版面宽度。
    Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
    shell::init(cx);
}
