//! 标题栏右侧的外观控件：外观分段控件（浅色 / 深色 / 跟随系统）和一个"配色"按钮。
//!
//! 配色是使用者 2026-12-19 要求加的：青绿（默认）和蓝色两套强调色，各有浅色、深色两个主题文件。
//! 点调色板按钮弹出一个菜单，每项带一个色块（颜色读自主题文件，代码里不写色值），当前的一项打勾。
//! 菜单用的是组件库的下拉菜单（`DropdownMenu`）。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Toggle, ToggleGroup, ToggleVariants as _};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, Size, StyledExt};
use gpui_kit::{
    Anchor, Context, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div, px,
};

use crate::metrics::title_button;
use crate::theme;

use super::AppShell;

/// 外观分段控件三格的元素编号：浅色、深色、跟随系统。
const APPEARANCE_IDS: [&str; 3] = ["theme-light", "theme-dark", "theme-system"];
/// 配色按钮的元素编号。
const ACCENT_BUTTON_ID: &str = "accent-picker";
/// 分段控件每一格的图标，顺序同 [`APPEARANCE_IDS`]。
const APPEARANCE_ICONS: [IconName; 3] = [IconName::Sun, IconName::Moon, IconName::SunMoon];
/// 三种外观，顺序同 [`APPEARANCE_IDS`]。
const APPEARANCES: [theme::Appearance; 3] = [
    theme::Appearance::Light,
    theme::Appearance::Dark,
    theme::Appearance::System,
];

impl AppShell {
    /// 标题栏里的外观分段控件和"配色"按钮。
    ///
    /// 这一小块要"遮挡"（occlude）：标题栏整条登记成了窗口拖动区，真实鼠标按在这条栏上会被系统
    /// 当作"拖动标题栏"，点击到不了控件（键盘 Tab 聚焦后回车不受影响）。遮挡之后命中测试不再
    /// 包含下层的拖动区，这块区域就还是普通的客户区，鼠标点击正常落到控件上。
    pub(super) fn render_appearance_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let chosen = theme::appearance(cx);
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .occlude()
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("外观"),
            )
            .child(self.appearance_control(chosen, cx))
            .child(self.accent_button(cx))
    }

    /// 外观分段控件：连在一起的三格，当前的外观那一格按下（强调色底）。
    ///
    /// 以前是三个各自独立的图标按钮，选中与否只靠图标颜色区分；分段控件一眼能看出"三选一"。
    ///
    /// 点击只能写在组上：组件库规定组里每一格自己的点击回调会被组覆盖（没有组的回调时点了
    /// 没有反应），回调拿到的是整组勾选状态，哪一格是"勾"就是选了哪种外观。
    /// 外观必须始终有一个选中，所以再点已经选中的那一格（组件库会把勾清掉）时保持不变。
    fn appearance_control(
        &self,
        chosen: theme::Appearance,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let shell = cx.entity();
        ToggleGroup::new("appearance")
            .accessibility_label("外观")
            .with_size(Size::Medium)
            .segmented()
            .outline()
            .single()
            .on_click({
                let shell = shell.clone();
                move |checks, window, cx| {
                    // 只有勾上的那一格算数；全都没勾说明点的是当前这一格，保持原样
                    let picked = checks
                        .iter()
                        .position(|checked| *checked)
                        .map_or(chosen, |ix| APPEARANCES[ix]);
                    shell.update(cx, |shell, cx| shell.set_appearance(picked, window, cx));
                }
            })
            .children(
                APPEARANCES
                    .into_iter()
                    .zip(APPEARANCE_ICONS)
                    .zip(APPEARANCE_IDS)
                    .map(|((mode, icon), id)| {
                        let tooltip: SharedString = if mode == chosen {
                            format!("{}（当前）", mode.label()).into()
                        } else {
                            format!("换成{}", mode.label()).into()
                        };
                        Toggle::new(id)
                            .icon(Icon::new(icon))
                            .tooltip(tooltip)
                            .checked(mode == chosen)
                    }),
            )
    }

    /// "配色"按钮和它的下拉菜单：青绿、蓝色两项，当前的一项打勾。
    fn accent_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = theme::accent(cx);
        let tooltip: SharedString = format!("配色：{}，点这里更换", current.label()).into();
        let shell = cx.entity();
        title_button(ACCENT_BUTTON_ID)
            .icon(Icon::new(IconName::Palette))
            .tooltip(tooltip)
            // 按钮在窗口右上方，菜单靠右挂下来才不会伸出窗口
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _window, cx| {
                let theme = cx.theme().clone();
                let mut menu = menu;
                for accent in theme::ACCENTS {
                    // 色块：该配色在当前外观下主按钮的颜色（读自主题文件，读不到就不画）。
                    // 画元素的函数会被反复调用，色块每次在里面现搭
                    let color = theme::accent_swatch(accent, theme::is_dark(cx), cx);
                    let border = theme.border;
                    let label = accent.label();
                    // 必须自己画内容再用 new 那一套的点击，不能用 PopupMenuItem::label：
                    // label 建的是不可点的说明文字，点击处理会被丢掉
                    let item = PopupMenuItem::element(move |_, _| {
                        let swatch = color.map(|color| {
                            div()
                                .flex_shrink_0()
                                .size(px(14.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(border)
                                .bg(color)
                        });
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .children(swatch)
                            .child(label)
                    })
                    .accessibility_label(label)
                    .checked(accent == current)
                    .on_click({
                        let shell = shell.clone();
                        move |_, window, cx| {
                            shell.update(cx, |shell, cx| shell.set_accent(accent, window, cx));
                        }
                    });
                    menu = menu.item(item);
                }
                menu
            })
    }
}
