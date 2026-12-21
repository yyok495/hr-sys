//! 主题：从内置的 JSON 主题文件装载"蓝灰底 + 强调色"的配色。
//!
//! 颜色、字号、字体、圆角都写在 `themes/hr-sys.theme.json` 里，通过组件库自带的主题机制生效。
//! 色值见 `docs/phase1-design.md` 第 5.8 节。
//!
//! 强调色有两套（[`Accent`]）：青绿（默认）和蓝。使用者 2026-12-19 要求增加一套蓝色系配色。
//!
//! 外观有三种选择（[`Appearance`]）：浅色、深色、跟随系统。默认浅色；选了跟随系统之后，
//! 系统切换深浅色时窗口跟着变（外壳在窗口上登记了系统外观的观察者，收到通知就调
//! [`follow_system_if_chosen`]）。两个选择都由外壳经服务层存进界面设置，下次启动还是它们。

use std::rc::Rc;

use gpui_kit::component::{Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use gpui_kit::{App, Hsla, Rgba, SharedString, Window};

/// 内置主题文件。
const THEME_JSON: &str = include_str!("../themes/hr-sys.theme.json");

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

/// 强调色的选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accent {
    /// 青绿（默认）。
    Teal,
    /// 蓝。
    Blue,
}

/// 强调色选择存进界面设置时用的键。
pub const ACCENT_SETTING: &str = "ui.accent";

/// 全部强调色，菜单里按这个顺序列出。
pub const ACCENTS: [Accent; 2] = [Accent::Teal, Accent::Blue];

/// 现在的外观选择。放在全局里：窗口收到系统外观变化的通知时要读它。
#[derive(Debug, Clone, Copy)]
struct Chosen(Appearance);

impl gpui_kit::Global for Chosen {}

/// 现在的强调色选择。
#[derive(Debug, Clone, Copy)]
struct ChosenAccent(Accent);

impl gpui_kit::Global for ChosenAccent {}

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

impl Accent {
    /// 存进设置时用的词。
    pub fn code(self) -> &'static str {
        match self {
            Accent::Teal => "teal",
            Accent::Blue => "blue",
        }
    }

    /// 界面上的说法。
    pub fn label(self) -> &'static str {
        match self {
            Accent::Teal => "青绿",
            Accent::Blue => "蓝色",
        }
    }

    /// 从设置里存的词读回来；不是这两种之一时是 `None`。
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "teal" => Some(Accent::Teal),
            "blue" => Some(Accent::Blue),
            _ => None,
        }
    }

    /// 这一套强调色里，浅色、深色两个主题的名字。
    fn theme_names(self) -> (&'static str, &'static str) {
        match self {
            Accent::Teal => ("HR_SYS 浅色", "HR_SYS 深色"),
            Accent::Blue => ("HR_SYS 浅色·蓝", "HR_SYS 深色·蓝"),
        }
    }
}

/// 选择写进设置里的样子。设置按 JSON 文本保存，界面层不引 JSON 库，这里只存一个带引号的词。
pub fn encode<T: Choice>(choice: T) -> String {
    format!("\"{}\"", choice.setting_code())
}

/// 从设置里读出选择；没存过或者认不出时是 `None`。
pub fn decode<T: Choice>(text: &str) -> Option<T> {
    T::from_setting_code(text.trim().trim_matches('"'))
}

/// 能存进界面设置的一个选择。只给 [`encode`]、[`decode`] 约束类型用，界面上用不到。
pub trait Choice: Sized {
    fn setting_code(self) -> &'static str;
    fn from_setting_code(code: &str) -> Option<Self>;
}

impl Choice for Appearance {
    fn setting_code(self) -> &'static str {
        self.code()
    }

    fn from_setting_code(code: &str) -> Option<Self> {
        Appearance::from_code(code)
    }
}

impl Choice for Accent {
    fn setting_code(self) -> &'static str {
        self.code()
    }

    fn from_setting_code(code: &str) -> Option<Self> {
        Accent::from_code(code)
    }
}

/// 装载内置主题文件里的四套主题，并按规范约定默认使用青绿、浅色。
pub fn apply(cx: &mut App) -> Result<(), String> {
    let (light, dark) = config_pair(Accent::Teal, cx)?;
    // 把深浅两个模式指向我们自己的主题文件
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    cx.set_global(Chosen(Appearance::Light));
    cx.set_global(ChosenAccent(Accent::Teal));
    // 重新装载一次当前模式，让文件里的字体、字号、圆角和颜色生效
    Theme::change(ThemeMode::Light, None, cx);
    Ok(())
}

/// 取某一套强调色里浅色、深色两个主题的配置；主题文件还没登记过就先登记。
fn config_pair(accent: Accent, cx: &mut App) -> Result<(Rc<ThemeConfig>, Rc<ThemeConfig>), String> {
    let (light, dark) = accent.theme_names();
    let registry = ThemeRegistry::global_mut(cx);
    if registry
        .themes()
        .get(&SharedString::from(light.to_string()))
        .is_none()
    {
        registry
            .load_themes_from_str(THEME_JSON)
            .map_err(|error| format!("主题文件解析失败：{error}"))?;
    }
    let found = |name: &str| {
        registry
            .themes()
            .get(&SharedString::from(name.to_string()))
            .cloned()
            .ok_or_else(|| format!("主题文件里找不到「{name}」"))
    };
    let light = found(light);
    let dark = found(dark);
    Ok((light?, dark?))
}

/// 某一套强调色在某种外观下主操作按钮的颜色，给"配色"菜单里的小色块用。
///
/// 颜色读自已登记的主题文件，代码里不出现色值；读不到时是 `None`（菜单里就不画色块）。
pub fn accent_swatch(accent: Accent, dark: bool, cx: &App) -> Option<Hsla> {
    let (light, dark_name) = accent.theme_names();
    let name = if dark { dark_name } else { light };
    let config = ThemeRegistry::global(cx)
        .themes()
        .get(&SharedString::from(name.to_string()))?;
    let text = config.colors.primary.as_ref()?;
    let rgba = Rgba::try_from(text.as_ref()).ok()?;
    Some(rgba.into())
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

/// 现在选的强调色。
pub fn accent(cx: &App) -> Accent {
    cx.try_global::<ChosenAccent>()
        .map_or(Accent::Teal, |chosen| chosen.0)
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

/// 换一套强调色并记住这个选择（只在内存里；存盘由外壳经服务层做）。外观选择不变。
pub fn set_accent(choice: Accent, window: &mut Window, cx: &mut App) -> Result<(), String> {
    let (light, dark) = config_pair(choice, cx)?;
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    cx.set_global(ChosenAccent(choice));
    // 让当前外观重新装载一遍：组件库换主题时会读现在指向的那一套
    match appearance(cx) {
        Appearance::Light => Theme::change(ThemeMode::Light, None, cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, None, cx),
        Appearance::System => Theme::sync_system_appearance(Some(window), cx),
    }
    Ok(())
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
