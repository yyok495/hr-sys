//! 第 0 期技术验证中可被测试直接调用的部分：Decimal 金额运算、SQLite 读写、Excel 导出与读回，
//! 以及验证程序的界面状态（仅 Windows）。
//!
//! 这样拆分是为了让同一套检查既能被验证程序的界面调用，也能被 `--selftest` 和
//! `cargo test` 直接执行；界面放进库里是为了让无头界面测试能驱动真实的界面逻辑。

pub mod checks;

#[cfg(windows)]
pub mod app;

#[cfg(windows)]
pub mod win;

/// 可编辑表格小验证（二期 WP0）的页面，`--shot` 自动截图和无头界面测试都靠它的公开方法驱动。
pub mod editable;
