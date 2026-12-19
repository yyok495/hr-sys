//! 主题：从内置的 JSON 主题文件装载"蓝灰底 + 青绿强调色"的深浅两套配色。
//!
//! 颜色、字号、字体、圆角都写在 `themes/hr-sys.theme.json` 里，通过组件库自带的主题机制生效。
//! 色值见 `docs/phase1-design.md` 第 5.8 节。
//!
//! 外观有三种选择（[`Appearance`]）：浅色、深色、跟随系统。默认浅色；选了跟随系统之后，
//! 系统切换深浅色时窗口跟着变（外壳在窗口上登记了系统外观的观察者，收到通知就调
//! [`follow_system_if_chosen`]）。选择本身由外壳经服务层存进界面设置，下次启动还是这个选择。

use std::rc::Rc;

use gpui_kit::component::{Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use gpui_kit::{App, SharedString, Window};

/// 内置主题文件。
const THEME_JSON: &str = include_str!("../themes/hr-sys.theme.json");
const LIGHT_THEME: &str = "HR_SYS 浅色";
const DARK_THEME: &str = "HR_SYS 深色";

/// 外观的选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    /// 浅色（默认）。
    Light,
    /// 深色。
    Dark,
    /// 跟随系统：系统用深色就是深色，系统改了也跟着改。
    System,
}

/// 外观选择存进界面设置时用的键。
pub const APPEARANCE_SETTING: &str = "ui.appearance";

/// 现在的选择。放在全局里：窗口收到系统外观变化的通知时要读它。
#[derive(Debug, Clone, Copy)]
struct Chosen(Appearance);

impl gpui_kit::Global for Chosen {}

impl Appearance {
    /// 存进设置时用的词。
    pub fn code(self) -> &'static str {
        match self {
            Appearance::Light => "light",
            Appearance::Dark => "dark",
            Appearance::System => "system",
        }
    }

    /// 界面上的说法。
    pub fn label(self) -> &'static str {
        match self {
            Appearance::Light => "浅色",
            Appearance::Dark => "深色",
            Appearance::System => "跟随系统",
        }
    }

    /// 从设置里存的词读回来；不是这三种之一时是 `None`。
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "light" => Some(Appearance::Light),
            "dark" => Some(Appearance::Dark),
            "system" => Some(Appearance::System),
            _ => None,
        }
    }
}

/// 选择写进设置里的样子。设置按 JSON 文本保存，界面层不引 JSON 库，这里只存一个带引号的词。
pub fn encode(mode: Appearance) -> String {
    format!("\"{}\"", mode.code())
}

/// 从设置里读出选择；没存过或者认不出时是 `None`。
pub fn decode(text: &str) -> Option<Appearance> {
    Appearance::from_code(text.trim().trim_matches('"'))
}

/// 装载内置主题，并按规范约定默认使用浅色。
pub fn apply(cx: &mut App) -> Result<(), String> {
    let light = register(cx, LIGHT_THEME)?;
    let dark = register(cx, DARK_THEME)?;
    // 把深浅两个模式指向我们自己的主题文件
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    cx.set_global(Chosen(Appearance::Light));
    // 重新装载一次当前模式，让文件里的字体、字号、圆角和颜色生效
    Theme::change(ThemeMode::Light, None, cx);
    Ok(())
}

/// 把主题文件登记进组件库的主题注册表，并取出指定名称的那一套。
fn register(cx: &mut App, name: &str) -> Result<Rc<ThemeConfig>, String> {
    let registry = ThemeRegistry::global_mut(cx);
    // 同名主题只登记一次，重复装载不会报错
    registry
        .load_themes_from_str(THEME_JSON)
        .map_err(|error| format!("主题文件解析失败：{error}"))?;
    let key = SharedString::from(name.to_string());
    registry
        .themes()
        .get(&key)
        .cloned()
        .ok_or_else(|| format!("主题文件里找不到「{name}」"))
}

/// 当前是否为深色模式。
pub fn is_dark(cx: &App) -> bool {
    Theme::global(cx).is_dark()
}

/// 现在选的外观。
pub fn appearance(cx: &App) -> Appearance {
    cx.try_global::<Chosen>()
        .map_or(Appearance::Light, |chosen| chosen.0)
}

/// 换一种外观并记住这个选择（只在内存里；存盘由外壳经服务层做）。
pub fn set_appearance(mode: Appearance, window: &mut Window, cx: &mut App) {
    cx.set_global(Chosen(mode));
    match mode {
        Appearance::Light => Theme::change(ThemeMode::Light, None, cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, None, cx),
        Appearance::System => Theme::sync_system_appearance(Some(window), cx),
    }
}

/// 系统的深浅色变了（窗口观察者收到通知时调用）：选了"跟随系统"才跟着变。
pub fn follow_system_if_chosen(window: &mut Window, cx: &mut App) {
    if appearance(cx) == Appearance::System {
        Theme::sync_system_appearance(Some(window), cx);
    }
}

/// 在浅色和深色之间切换（选了跟随系统时，这一下等于改成明确的一种）。
pub fn toggle_theme(cx: &mut App) {
    let mode = if is_dark(cx) {
        Appearance::Light
    } else {
        Appearance::Dark
    };
    cx.set_global(Chosen(mode));
    let theme_mode = match mode {
        Appearance::Light => ThemeMode::Light,
        _ => ThemeMode::Dark,
    };
    Theme::change(theme_mode, None, cx);
}
