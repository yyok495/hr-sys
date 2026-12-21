//! 控件尺寸的回归（无头界面测试）：同一行里的输入框、下拉框必须一样高、底边对齐。
//!
//! 背景（使用者 2026-12-19 指出筛选区高度不一致）：组件库的 `Input` 自带一个只管多行输入框的 `h` 方法，
//! 写 `Input::new(..).h(..)` 调到的是它，单行输入框一直是默认的 28px，比旁边的下拉框矮 8px。
//! 现在统一经 `metrics::standard_input` 设高度；这里把量出来的尺寸钉住。

#![cfg(windows)]

mod common;

use common::open_shell;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AppContext, Role, TestAppContext, px};

const PREFIX: &str = "hr_sys_sizes_";

/// 员工档案页的筛选条：关键字输入框和三个下拉框都是 36px 高，底边在同一条线上。
#[gpui_kit::test]
fn filter_controls_share_one_height_and_bottom(cx: &mut TestAppContext) {
    let (window, _shell) = open_shell(PREFIX, cx);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let keyword = window.find("employee-keyword").bounds();
        assert_eq!(
            keyword.size.height,
            px(36.),
            "关键字输入框应和下拉框一样高：{keyword:?}"
        );
        let combos: Vec<_> = window
            .find_all_by_role(Role::ComboBox)
            .into_iter()
            .filter(|combo| combo.bounds().top() > keyword.top() - px(2.))
            .collect();
        assert_eq!(combos.len(), 3, "筛选条里应有部门、状态、类别三个下拉框");
        for combo in &combos {
            let bounds = combo.bounds();
            assert_eq!(bounds.size.height, px(36.), "下拉框的高度：{bounds:?}");
            assert_eq!(
                bounds.bottom(),
                keyword.bottom(),
                "底边应对齐：{bounds:?} 对 {keyword:?}"
            );
        }
    })
    .unwrap();
}
