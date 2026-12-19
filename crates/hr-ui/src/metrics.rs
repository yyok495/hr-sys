//! 全局尺寸。规范约定表格行高 44px、按钮高 36px，其余控件按同一比例。
//!
//! 组件库的控件高度按"根字号 × 倍数"计算：根字号是 14px 时默认按钮只有 28px，所以这里
//! 统一显式给定像素值，想整体调整只改这一处。

use gpui_kit::component::ActiveTheme;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::{App, ElementId, Pixels, Styled, px};

/// 表格行高。
pub const ROW_HEIGHT: Pixels = px(44.);
/// 表头行高。
pub const HEADER_ROW_HEIGHT: Pixels = px(36.);
/// 按钮、输入框、下拉框的高度。
pub const CONTROL_HEIGHT: Pixels = px(36.);
/// 页头大标题的字号。
pub const TITLE_SIZE: Pixels = px(22.);
/// 卡片圆角。
pub const CARD_RADIUS: Pixels = px(12.);
/// 侧栏宽度。
pub const SIDEBAR_WIDTH: Pixels = px(232.);
/// 面包屑栏高度。
pub const HEADER_BAR_HEIGHT: Pixels = px(52.);
/// 员工详情分栏的宽度。再宽一点，左边的列表就放不下全部列。
pub const DETAIL_WIDTH: Pixels = px(360.);
/// 标题栏里图标按钮的边长。标题栏本身只有 34px 高，放不下 36px 的标准按钮。
pub const TITLE_CONTROL_SIZE: Pixels = px(28.);
/// 详情里每条记录后面的"修改 / 作废"按钮的高度：比标准按钮矮一截，免得一条记录占太高。
pub const INLINE_CONTROL_HEIGHT: Pixels = px(28.);

/// 标题栏里的正方形图标按钮（和窗口的最小化、最大化、关闭按钮同一高度带）。
pub fn title_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .ghost()
        .h(TITLE_CONTROL_SIZE)
        .w(TITLE_CONTROL_SIZE)
        .p_0()
}

/// 详情里每条记录后面的文字按钮（修改、作废）：比标准按钮矮一截。
pub fn inline_button(id: impl Into<ElementId>) -> Button {
    Button::new(id).ghost().h(INLINE_CONTROL_HEIGHT)
}

/// 不起眼的不可逆操作按钮（作废、隐藏这类）：红字、透明底，悬停时淡红底。
///
/// 实心的红按钮（`danger`）只用在二次确认对话框的确认按钮上，平时摆在页面上的不可逆操作
/// 用这一种，看上去是次要操作，颜色仍然按规范说明"这是不可逆的"。
pub fn quiet_danger_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let danger = cx.theme().danger;
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .color(danger)
                .foreground(danger)
                .hover(danger.opacity(0.12))
                .active(danger.opacity(0.2)),
        )
        .h(CONTROL_HEIGHT)
}

/// 详情里每条记录后面的"作废"按钮：同 [`quiet_danger_button`]，矮一截。
pub fn inline_danger_button(id: impl Into<ElementId>, cx: &App) -> Button {
    quiet_danger_button(id, cx).h(INLINE_CONTROL_HEIGHT)
}

/// 统一高度的文字按钮：主操作再接 `.primary()`，次要操作接 `.secondary()` 或 `.ghost()`。
pub fn standard_button(id: impl Into<ElementId>) -> Button {
    Button::new(id).h(CONTROL_HEIGHT)
}
