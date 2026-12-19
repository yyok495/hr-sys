//! 页面通用构件：页头、卡片、卡片标题、字段说明。
//!
//! 组件库没有独立的卡片组件，卡片是用主题色拼出来的容器；颜色一律取自主题，这里不出现色值。

use gpui_kit::component::alert::Alert;
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Styled,
    TestSupportExt, div, px,
};

use crate::metrics;

/// 页头：大标题加一句说明。规范约定不加英文装饰小标题。
pub fn page_header(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    cx: &App,
) -> Div {
    div()
        .v_flex()
        .gap_1()
        .flex_shrink_0()
        .child(
            div()
                .text_size(metrics::TITLE_SIZE)
                .line_height(px(28.))
                .font_semibold()
                .child(title.into()),
        )
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(description.into()),
        )
}

/// 卡片容器：圆角、细边框、内容色底。调用方继续往里加内容。
pub fn card(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .v_flex()
        .min_w_0()
        .min_h_0()
        .rounded(metrics::CARD_RADIUS)
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .overflow_hidden()
}

/// 卡片的标题行：标题、补充说明，右侧留空给操作按钮。
pub fn card_header(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    cx: &App,
) -> Div {
    div()
        .h_flex()
        .items_center()
        .gap_2()
        .px_4()
        .pt_4()
        .pb_3()
        .flex_shrink_0()
        .child(div().text_sm().font_semibold().child(title.into()))
        .when_some(subtitle, |this, subtitle| {
            this.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(subtitle),
            )
        })
}

/// 卡片的标题行，右侧放操作按钮（规范约定：新增在右上）。
pub fn card_header_actions(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    actions: impl IntoElement,
    cx: &App,
) -> Div {
    div()
        .h_flex()
        .items_center()
        .gap_3()
        .px_4()
        .pt_4()
        .pb_3()
        .flex_shrink_0()
        .child(card_header(title, subtitle, cx).flex_1().min_w_0())
        .child(actions)
}

/// 带说明文字的输入项：说明在上，控件在下（同输入框"说明文字在左上角"的约定）。
pub fn field(label: &'static str, control: impl IntoElement, cx: &App) -> Div {
    div()
        .v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(control)
}

/// 分区小标题的文字。
fn section_label(title: &'static str, cx: &App) -> Div {
    div()
        .text_xs()
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(title)
}

/// 详情里的分区小标题。
pub fn section_title(title: &'static str, cx: &App) -> Div {
    div().mt_4().mb_2().child(section_label(title, cx))
}

/// 详情里的分区小标题，右侧留一行给操作按钮（补录、修改、作废）。
pub fn section_header(title: &'static str, actions: Option<AnyElement>, cx: &App) -> Div {
    div()
        .mt_4()
        .mb_2()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(section_label(title, cx))
        .children(actions)
}

/// 一条记录（合同、履历、考核等）：标题行右侧可带标签和"修改 / 作废"按钮，下面一行说明。
///
/// `trailing` 放在标题行的最右边；标题太长时先挤标题，按钮始终看得见。
pub fn record_line(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    cx: &App,
) -> Div {
    div()
        .v_flex()
        .gap_1()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    // 标题不让按钮把它挤走：太长时在这里折行
                    div().flex_1().min_w_0().text_sm().child(title.into()),
                )
                .children(trailing),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(detail.into()),
        )
}

/// 取数失败时的说明条：红色，写明原因，放在原本放数据的位置。
///
/// 不用弹窗：读不到数据时列表保持原样，说明条留在卡片里，使用者看得到原因。
pub fn error_banner(message: &str, _cx: &App) -> AnyElement {
    div()
        .id("load-error")
        .test_support()
        .mx_4()
        .mt_3()
        .flex_shrink_0()
        .child(Alert::error(
            "load-error-inner",
            format!("数据读取失败：{message}"),
        ))
        .into_any_element()
}

/// 什么事情都没有时的说明：一句话加一句引导，放在卡片中间。
pub fn nothing_here(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .size_full()
        .h_flex()
        .items_center()
        .justify_center()
        .p_6()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
        .into_any_element()
}
