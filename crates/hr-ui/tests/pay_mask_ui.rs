//! 掩码规则编辑器加上"银行卡号保留后几位"之后的界面过程：五个格子都画出来（默认 4）、
//! 预览里多出银行卡号一行、改过能保存进参数、清空保存被就地拦住；对话框在无障碍
//! 激活时叠画不撞号。
//!
//! 预览里的示例数据全是编造的：银行卡号是全 0 加末尾 1234，不含任何真实信息。
//!
//! 注意：往输入框打字和点保存要拆成两次窗口操作，否则打字的 Change 事件
//! 在保存之后才送到（`AGENTS.md` 第 10 节）。

#![cfg(windows)]

mod common;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, Entity, TestAppContext, VisualTestContext};
use hr_ui::{AppShell, Page};

use common::open_shell;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_mask_";

/// 打开示例库外壳并进入系统参数页。
fn open_params(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AppShell>) {
    let (window, shell) = open_shell(PREFIX, cx);
    let _unused = cx.update_window(window, |_, _, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::SystemParams, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
    (window, shell)
}

/// 打开掩码规则的编辑器对话框。
fn open_mask_editor_with_page(
    page: &Entity<hr_ui::pages::parameters::ParametersPage>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.open_structured("mask.rules", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "掩码规则的对话框应打开");
    });
}

#[gpui_kit::test]
fn the_mask_editor_has_five_fields_and_the_bank_card_tail_defaults_to_four(
    cx: &mut TestAppContext,
) {
    let (window, shell) = open_params(cx);
    let page = cx.update(|cx| shell.read(cx).pages().parameters.clone());
    open_mask_editor_with_page(&page, window, cx);
    let _unused = cx.update_window(window, |_, window, _| {
        // 五个格子都画出来了，银行卡号的默认值是 4
        window.find("mask-id-head");
        window.find("mask-id-tail");
        window.find("mask-phone-tail");
        window.find("mask-address-head");
        assert_eq!(
            window.find("mask-card-tail").value(),
            Some("4"),
            "银行卡号保留后几位的默认值是 4"
        );
        // 效果预览里画出了银行卡号这一行（示例号码：全 0 加末尾 1234）
        assert!(
            window.find("mask-preview-card").visible(),
            "预览里应有银行卡号一行"
        );
        assert!(
            window.find("mask-preview-id").visible()
                && window.find("mask-preview-phone").visible()
                && window.find("mask-preview-address").visible(),
            "原来的三行预览照旧"
        );
    });
}

/// 改了银行卡号保留的位数之后能保存进参数；重开编辑器回读到新值。
#[gpui_kit::test]
fn the_bank_card_tail_is_saved_into_the_parameter(cx: &mut TestAppContext) {
    let (window, shell) = open_params(cx);
    let page = cx.update(|cx| shell.read(cx).pages().parameters.clone());
    open_mask_editor_with_page(&page, window, cx);

    // 把默认的 4 改成 6：点进输入框，删掉一个字符再输入
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("mask-card-tail", cx);
        window.press("backspace", cx);
        window.input("6", cx);
        assert_eq!(window.find("mask-card-tail").value(), Some("6"));
    });
    // 打字和保存分两次窗口操作：打字的 Change 事件要等当前事务结束才送到
    click(window, "rule-save", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "保存成功后对话框应关掉");
    });
    let stored = cx.update(|cx| {
        page.read(cx)
            .value_of("mask.rules")
            .expect("参数里应有掩码规则")
    });
    assert!(
        stored.contains(r#""card_tail":6"#),
        "保存的 JSON 里应带上银行卡号的位数：{stored}"
    );

    // 参数页那一行的一句话概括跟着变（试-66 的期望："银行卡号保留后 N 位"）。
    // 掩码那行在"保密"组、列表深处，无头测试里 window.scroll 驱不动这层滚动条容器
    // （编号登记在外层 div、滚动状态在里面的包装器上，滚轮事件到不了它），
    // 所以按"带编号的元素存在加状态里的文本"断言：元素画了、画的句子内容对；
    // 在可视区里的样子由真实窗口截图核对（phase2-parameters-mask-light.png）。
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let summary = window.find("param-mask-rules-summary");
        let size = summary.bounds().size;
        assert!(
            f32::from(size.width) > 300. && f32::from(size.height) >= 20.,
            "概括画成了正常的一行，实际 {size:?}"
        );
        assert_eq!(
            summary.label(),
            Some(
                "身份证号保留前 6 位后 4 位；电话保留后 4 位；地址保留前 6 位；银行卡号保留后 6 位"
            ),
            "概括里应写明银行卡号保留后 6 位"
        );
    });

    // 重开编辑器：从库里回读到 6
    open_mask_editor_with_page(&page, window, cx);
    let _unused = cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("mask-card-tail").value(),
            Some("6"),
            "重开编辑器应回读保存过的值"
        );
    });
}

/// 银行卡号保留的位数清空了就保存不进去，对话框留在原地（就地提示，不弹窗）。
#[gpui_kit::test]
fn an_empty_bank_card_tail_is_refused(cx: &mut TestAppContext) {
    let (window, shell) = open_params(cx);
    let page = cx.update(|cx| shell.read(cx).pages().parameters.clone());
    open_mask_editor_with_page(&page, window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("mask-card-tail", cx);
        window.press("backspace", cx);
        assert_eq!(window.find("mask-card-tail").value(), Some(""));
    });
    click(window, "rule-save", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "必填的格子空着时不应保存");
    });
    // 保存被拒：参数还是原来的值（示例库的默认规则，银行卡号保留后 4 位）
    let stored = cx
        .update(|cx| page.read(cx).value_of("mask.rules"))
        .expect("参数里应有掩码规则");
    assert!(
        stored.contains(r#""card_tail":4"#),
        "保存被拒，参数应保持原值：{stored}"
    );
}

/// 模拟读屏软件接入后，掩码编辑器的对话框叠在系统参数页上画几帧；
/// 有重复的元素编号时引擎里当场 panic（发布版会静默丢节点，测试版会炸）。
#[gpui_kit::test]
fn the_mask_dialog_draws_a_unique_accessibility_tree(cx: &mut TestAppContext) {
    let (window, shell) = open_params(cx);
    let page = cx.update(|cx| shell.read(cx).pages().parameters.clone());
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    open_mask_editor_with_page(&page, window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
}

/// 画一帧再点一个元素（触发事件与断言拆开的老规矩）。
fn click(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}
