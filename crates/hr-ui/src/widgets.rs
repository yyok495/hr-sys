//! 页面通用构件：页头、卡片、卡片标题、字段说明。
//!
//! 组件库没有独立的卡片组件，卡片是用主题色拼出来的容器；颜色一律取自主题，这里不出现色值。

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Div, ElementId, InteractiveElement, IntoElement, ParentElement, SharedString,
    Styled, TestSupportExt, div, px,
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

/// 带操作按钮的标题行：左边是标题行，右边是按钮。
fn actions_row(body: Div, actions: impl IntoElement) -> Div {
    div()
        .h_flex()
        .items_center()
        .gap_3()
        .px_4()
        .pt_4()
        .pb_3()
        .flex_shrink_0()
        .child(body.flex_1().min_w_0())
        .child(actions)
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
    actions_row(card_header(title, subtitle, cx), actions)
}

/// 卡片的标题行，补充说明是一个自己拼的元素：说明里有一段要单独上色时用
/// （例如校验汇总里"有 N 行有错误"要写成红色）。
pub fn card_header_with(title: impl Into<SharedString>, subtitle: impl IntoElement) -> Div {
    div()
        .h_flex()
        .items_center()
        .gap_2()
        .px_4()
        .pt_4()
        .pb_3()
        .flex_shrink_0()
        .child(div().text_sm().font_semibold().child(title.into()))
        .child(div().min_w_0().child(subtitle))
}

/// 卡片的标题行，补充说明是自己拼的元素，右侧放操作按钮。
pub fn card_header_actions_with(
    title: impl Into<SharedString>,
    subtitle: impl IntoElement,
    actions: impl IntoElement,
) -> Div {
    actions_row(card_header_with(title, subtitle), actions)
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

/// 一条记录（合同、履历、考核等）：标题、紧跟标题的状态标签，标题行最右边是"修改 / 作废"按钮，
/// 下面一行说明。
///
/// 标签是这条记录的状态（如合同的"现行"），读的时候紧跟标题才看得到；以前它和按钮挤在最右边，
/// 离标题太远，窄一点的分栏里还对不上行。`trailing` 放操作按钮；标题太长时先挤标题，按钮始终看得见。
pub fn record_line(
    title: impl Into<SharedString>,
    tag: Option<AnyElement>,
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
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .flex_1()
                        .min_w_0()
                        // 标题不让按钮把它挤走：太长时在这里折行
                        .child(div().min_w_0().text_sm().child(title.into()))
                        .children(tag),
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

/// 一行"分几步做"的提示：带圈序号加一句话，步骤之间用箭头隔开。
///
/// 用在不是向导、但操作有先后顺序的页面上（状态变动）：比一长句说明容易照着做。
pub fn steps_hint(steps: &[&str], cx: &App) -> Div {
    let theme = cx.theme().clone();
    let mut row = div().h_flex().items_center().gap_2().flex_wrap();
    for (ix, step) in steps.iter().enumerate() {
        if ix > 0 {
            row = row.child(
                Icon::new(IconName::ChevronRight)
                    .xsmall()
                    .text_color(theme.muted_foreground),
            );
        }
        row = row
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(20.))
                    .rounded_full()
                    .bg(theme.tokens.accent)
                    .text_size(px(12.))
                    .text_color(theme.accent_foreground)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child((ix + 1).to_string()),
            )
            .child(div().text_sm().child(step.to_string()));
    }
    row
}

/// 时间线上的一条：什么时候、什么事、具体说明。
pub struct TimelineEntry {
    /// 日期，显示在最左边一列。
    pub when: String,
    /// 这一条的标题，如变动的类型。
    pub title: String,
    /// 标题下面的说明。
    pub text: String,
}

/// 一列按时间排好的记录（新的在前）：左边是日期，中间一条竖线串起圆点，右边是标题和说明。
///
/// 组件库没有时间线组件，这里用主题色拼：竖线取边框色，最新的一条是实心圆点，其余是空心圆点。
/// 整块要放进滚动容器时自己加 `flex_shrink_0`（滚动容器里的直接子元素不能收缩）。
pub fn timeline(entries: Vec<TimelineEntry>, cx: &App) -> Div {
    let theme = cx.theme().clone();
    let last = entries.len().saturating_sub(1);
    div()
        .v_flex()
        .children(entries.into_iter().enumerate().map(|(ix, entry)| {
            let is_last = ix == last;
            div()
                .h_flex()
                .items_stretch()
                .child(
                    div()
                        .w(px(96.))
                        .flex_shrink_0()
                        .pt(px(2.))
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(entry.when),
                )
                .child(
                    // 竖线：最后一条只画到圆点为止
                    div()
                        .relative()
                        .w(px(14.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .absolute()
                                .left(px(6.))
                                .top_0()
                                .when(is_last, |line| line.h(px(8.)))
                                .when(!is_last, |line| line.bottom_0())
                                .w(px(2.))
                                .bg(theme.border),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(px(1.))
                                .top(px(5.))
                                .size(px(12.))
                                .rounded_full()
                                .border_2()
                                .border_color(theme.primary)
                                // 最新的（第一条）实心，一眼看出最近一次变动
                                .when(ix == 0, |dot| dot.bg(theme.primary)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pb_4()
                        .v_flex()
                        .gap_1()
                        .child(div().text_sm().child(entry.title))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(entry.text),
                        ),
                )
        }))
}

/// 字段下面的出错说明：红色的叉号加一句话。
///
/// 字号 13px，比字段名（12px）大一号。以前用的是组件库表单自带的出错说明（12px），红字太小，
/// 不熟悉的人常常没看见错在哪一项；组件库的那一个字号改不了，所以这里自己画，样子沿用它的
/// （叉号加红字，不只靠颜色区分）。
///
/// `id` 用"字段编号-problem"。它带元素编号，界面测试靠它确认说明**真的画在字段下面**——
/// 只查表单内部的状态发现不了"状态记下了、界面上没画出来"的情况（组织页的编码框出过）。
/// 测试构建里带编号的元素会被包一层，所以返回类型写成 `impl IntoElement`；`use<>` 说明它不借用
/// 传进来的主题（它是按值画的），否则放进组件库的绘制闭包里会被判成借用了闭包的参数。
pub fn problem_line<I: Into<ElementId>>(id: I, text: &str, cx: &App) -> impl IntoElement + use<I> {
    div()
        .id(id)
        .test_support()
        .h_flex()
        .items_start()
        .gap_1()
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(cx.theme().danger)
        .child(Icon::new(IconName::CircleX).xsmall())
        .child(div().min_w_0().child(text.to_string()))
}

/// 字段下面的核对提醒：橙色的三角图标加一句话（大小和出错说明一样）。
///
/// 入职表识别出来、把握不够大的项用它。它不是出错（照样能保存），所以用"橙 = 提醒"、图标也换成三角，
/// 和红色的出错说明分得开。`id` 用"字段编号-hint"，界面测试靠它确认提醒画在了字段下面。
pub fn hint_line<I: Into<ElementId>>(id: I, text: &str, cx: &App) -> impl IntoElement + use<I> {
    div()
        .id(id)
        .test_support()
        .h_flex()
        .items_start()
        .gap_1()
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(cx.theme().warning)
        .child(Icon::new(IconName::TriangleAlert).xsmall())
        .child(div().min_w_0().child(text.to_string()))
}

/// 要紧的那句话：红色的三角图标加一句加粗的话。
///
/// 二次确认对话框的最上面一行和状态变动表单里"办理后"的最后一行都用它，两处一个样子；
/// 有图标又加粗，不只靠颜色区分。`id` 是这一行的元素编号（同屏只应出现一条）。
///
/// 文字占剩下的宽度、长了折行：以前它按自然宽度放，句子一长就伸出对话框被切掉
/// （"这个人名下已经有履历…不要作废"那句在真实窗口里看不到最后几个字）。
/// 测试构建里带编号的元素会被包一层，所以返回类型写成 `impl IntoElement`。
pub fn warning_line(id: &'static str, text: &str, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(id)
        .test_support()
        .h_flex()
        .items_start()
        .gap_2()
        .child(
            div().flex_shrink_0().child(
                Icon::new(IconName::TriangleAlert)
                    .small()
                    .text_color(cx.theme().danger),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .font_semibold()
                .child(text.to_string()),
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

/// 什么事情都没有时的说明：图标、一句标题、一句引导，放在卡片中间。
///
/// 传进来的文字按第一句分开：到第一个句号为止是标题，后面的是引导说明；只有一句时就只有标题。
/// 各处的空状态写法统一成这样，调用处不必分别拆好再传。
pub fn nothing_here(text: impl Into<SharedString>, _cx: &App) -> AnyElement {
    let text = text.into();
    let (title, description) = first_sentence(&text);
    empty_state(IconName::Inbox, title.to_string(), description, None)
}

/// 空状态：图标、标题、说明，下面可以放一个引导按钮（"去登记"之类）。
///
/// 用的是组件库的 `Empty`；外面再包一层是为了在定高的区域里垂直居中（卡片里放空状态的位置
/// 都是 `flex_1` 的容器）。
pub fn empty_state(
    icon: IconName,
    title: impl Into<SharedString>,
    description: &str,
    action: Option<AnyElement>,
) -> AnyElement {
    div()
        .size_full()
        .h_flex()
        .items_center()
        .justify_center()
        .p_6()
        .child(
            Empty::new()
                .header(
                    // 说明最宽 36rem：组件库默认的 24rem 太窄，一两句引导要折成三四行
                    EmptyHeader::new()
                        .max_w(px(576.))
                        .media(
                            EmptyMedia::new()
                                .with_variant(EmptyMediaVariant::Icon)
                                .child(Icon::new(icon)),
                        )
                        .title(EmptyTitle::new().child(title.into()))
                        .when(!description.is_empty(), |header| {
                            header
                                .description(EmptyDescription::new().child(description.to_string()))
                        }),
                )
                .when_some(action, |empty, action| {
                    empty.content(EmptyContent::new().child(action))
                }),
        )
        .into_any_element()
}

/// 把一段文字分成"第一句"和"其余"。第一句连同句号一起返回；没有句号时整段是第一句。
fn first_sentence(text: &str) -> (&str, &str) {
    match text.find('。') {
        Some(end) => (
            &text[..end + '。'.len_utf8()],
            text[end + '。'.len_utf8()..].trim(),
        ),
        None => (text, ""),
    }
}
