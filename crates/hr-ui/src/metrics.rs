//! 全局尺寸。规范约定表格行高 44px、按钮高 36px，其余控件按同一比例。
//!
//! 组件库的控件高度按"根字号 × 倍数"计算：根字号是 14px 时默认按钮只有 28px，所以这里
//! 统一显式给定像素值，想整体调整只改这一处。

use gpui_kit::component::ActiveTheme;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{App, ElementId, Entity, Pixels, Styled, px};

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
/// 员工详情分栏默认的宽度。再宽一点，左边的列表就放不下全部列。分隔条可以拖动，拖过的宽度
/// 记在界面设置里，下次打开沿用；这里只是没拖过时的宽度。
pub const DETAIL_WIDTH: Pixels = px(360.);
/// 员工详情分栏最窄能拖到多少：再窄，标签和值就挤成两行。
pub const DETAIL_MIN_WIDTH: Pixels = px(280.);
/// 员工列表卡片最窄保留多少：筛选条要放得下（部门、状态、类别三个下拉加关键字框）。
pub const LIST_MIN_WIDTH: Pixels = px(380.);
/// 员工列表卡片和详情卡片之间的空隙。分隔条的分界线落在空隙右边、贴着详情卡片的边框。
pub const SPLIT_GAP: Pixels = px(12.);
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

/// 不起眼的不可逆操作按钮（作废、隐藏这类）：平时和普通按钮一样，鼠标停上去才变成红色。
///
/// 实心的红按钮（`danger`）只用在二次确认对话框的确认按钮上，平时摆在页面上的不可逆操作
/// 用这一种。平时不着色：一页里到处是红字，反而分不清哪一个才要当心；停上去变红，
/// 按规范里"红 = 错误与不可逆"的约定提醒这一次点击是不可逆的。
pub fn quiet_danger_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let theme = cx.theme();
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                // 这一个颜色同时决定边框和淡淡的底色，取输入框边框的颜色，和普通按钮一个样子
                .color(theme.input)
                .foreground(theme.button_foreground)
                .hover_foreground(theme.danger)
                .hover(theme.danger.opacity(0.12))
                .active(theme.danger.opacity(0.2)),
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

/// 统一高度（[`CONTROL_HEIGHT`]）的单行输入框，和下拉框、按钮一样高。
///
/// 不能写成 `Input::new(..).h(..)`：组件库的 `Input` 自带一个同名的 `h` 方法，只管多行输入框，
/// 点号调到的是它，单行输入框的高度不会变，一直是默认的 28px，摆在同一行里比下拉框、按钮矮一截
/// （使用者 2026-12-19 指出筛选区高度不一致）。这里显式调用样式 trait 上的那一个。
pub fn standard_input(state: &Entity<InputState>) -> Input {
    Styled::h(Input::new(state), CONTROL_HEIGHT)
}
