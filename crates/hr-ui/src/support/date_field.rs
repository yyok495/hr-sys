//! 日期栏：一个控件，两种输入方式。
//!
//! 使用者的要求（2026-12-19）：日期栏既可以像原来那样直接输入，也可以点开日历选一个，
//! 由用的人自己挑。组件库的日期选择器是私有的（`gpui-component` 的 `time` 模块没有导出，
//! 弹层定位 helper 也是 `pub(crate)`），所以这里用公开的积木搭：
//!
//! - 文字输入沿用现有的 `InputState`，校验逻辑一行不改（`FormReader` 还是读它）；
//! - 右边的日历按钮弹出一个用 `gpui_kit::base::Popup` 承载的月历（官方的锚定弹层宿主，
//!   自带测量、贴边和延迟渲染），月历格子用组件库的 `Button` 和主题色拼成，不手绘颜色；
//! - 在月历里选中的日期写回输入框，之后照常走原有的保存与校验路径。
//!
//! 已知取舍：日历按钮只负责打开（选中、点弹层外面都会关闭），不在"开/关"之间来回切；
//! 星期行从周一开始。

use gpui_kit::assets::IconName;
use gpui_kit::base::{POPUP_PRIORITY, Popup};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::form::{Field, field};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, Context, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Styled, Window, deferred, div, px,
};
use hr_domain::civil;
use hr_domain::dates::{ParsedDate, YearMonth, parse_date_text};

use crate::metrics::{CONTROL_HEIGHT, standard_input};

/// 日历格子的宽度。七列加间隙，弹层总宽由此决定。
const CELL_WIDTH: f32 = 30.;
/// 日历格子的高度。
const CELL_HEIGHT: f32 = 26.;
/// 星期一行有七天。
const WEEKDAYS: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];

/// 一个日期栏的状态：包着原有的文字输入框，外加日历弹层的开关和当前显示的年月。
pub struct DateFieldState {
    input: Entity<InputState>,
    open: bool,
    view_year: i32,
    view_month: u8,
}

impl DateFieldState {
    /// 包住一个现有的日期输入框。
    pub fn wrap(input: Entity<InputState>) -> Self {
        Self {
            input,
            open: false,
            view_year: 2026,
            view_month: 1,
        }
    }

    /// 里面的文字输入框。取值、校验都还从它走，原有逻辑不用改。
    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// 现在输入框里的日期；写得认不出来时是 `None`。
    pub fn selected_day(&self, cx: &App) -> Option<civil::Date> {
        let raw = self.input.read(cx).value().trim().to_string();
        match parse_date_text(&raw) {
            Some(ParsedDate::Day(date)) => Some(date),
            _ => None,
        }
    }

    /// 日历当前显示的年月。
    fn view(&self) -> (i32, u8) {
        (self.view_year, self.view_month)
    }

    /// 打开日历：把显示的年月对到输入框里的日期，没填就对到今天。
    fn open_calendar(&mut self, cx: &mut Context<Self>) {
        let (year, month) = match self.selected_day(cx) {
            Some(day) => (i32::from(day.year()), day.month() as u8),
            None => {
                let today = hr_domain::clock::today();
                (i32::from(today.year()), today.month() as u8)
            }
        };
        self.view_year = year;
        self.view_month = month;
        self.open = true;
        cx.notify();
    }

    /// 关闭日历。
    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            cx.notify();
        }
    }

    /// 日历往前或往后翻一个月。
    fn shift_month(&mut self, delta: i32, cx: &mut Context<Self>) {
        let total = self.view_year * 12 + i32::from(self.view_month) - 1 + delta;
        self.view_year = total.div_euclid(12);
        self.view_month = (total.rem_euclid(12) as u8) + 1;
        cx.notify();
    }

    /// 在日历里选中一天：写回输入框并关闭。
    fn pick(&mut self, date: civil::Date, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value(date.to_string(), window, cx)
        });
        self.open = false;
        cx.notify();
    }
}

/// 日期栏的控件部分：输入框加日历按钮，点按钮弹出月历。`has_error` 为真时输入框描红。
pub fn date_control(
    id: &'static str,
    state: &Entity<DateFieldState>,
    has_error: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme().clone();
    let input = standard_input(state.read(cx).input())
        .id(id)
        .when(has_error, |input| {
            // 出错的输入框拿到光标时也保持红框（见 support::text_field）
            input.border_color(theme.danger).focus_bordered(false)
        });
    let pick = Button::new(ElementId::from(format!("{id}-pick")))
        .ghost()
        .h(CONTROL_HEIGHT)
        .w(CONTROL_HEIGHT)
        .p_0()
        .icon(
            Icon::new(IconName::Calendar)
                .small()
                .text_color(theme.muted_foreground),
        )
        .tooltip("点这里选日期；也可以直接在左边输入")
        .on_click({
            let state = state.clone();
            move |_, _, cx| state.update(cx, |s, cx| s.open_calendar(cx))
        });
    let trigger = div().h_flex().gap_1().child(input).child(pick);
    Popup::new(ElementId::from(format!("{id}-popup")), trigger)
        .anchor(Anchor::TopLeft)
        .offset(px(4.))
        .when(state.read(cx).open, |popup| {
            popup.content(calendar_grid(id, state, cx))
        })
}

/// 带说明的日期栏，摆进 `Form` 用；参数同 [`crate::support::text_field`]。
pub fn date_field(
    id: &'static str,
    label: &'static str,
    state: &Entity<DateFieldState>,
    required: bool,
    error: Option<&str>,
    cx: &App,
) -> Field {
    field()
        .label(label)
        .required(required)
        .child(date_control(id, state, error.is_some(), cx))
        .when_some(error, |this, error| {
            // 画的时候才取主题色（字段构造函数手里没有 cx）
            let error = error.to_string();
            this.description_fn(move |_, cx| {
                crate::widgets::problem_line(crate::support::problem_id(id), &error, cx)
            })
        })
}

/// 月历弹层：翻月的头部、星期行和当月的日期格子。
fn calendar_grid(id: &'static str, state: &Entity<DateFieldState>, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let (year, month) = state.read(cx).view();
    let selected = state.read(cx).selected_day(cx);
    let first = civil::date(year as i16, month as i8, 1);
    let lead = i32::from(first.weekday().to_monday_zero_offset());
    let days = first.days_in_month();

    let header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .mb_1()
        .child(
            Button::new(ElementId::from(format!("{id}-prev")))
                .label("‹")
                .ghost()
                .small()
                .on_click({
                    let state = state.clone();
                    move |_, _, cx| state.update(cx, |s, cx| s.shift_month(-1, cx))
                }),
        )
        .child(
            div()
                .text_sm()
                .font_medium()
                .child(format!("{year} 年 {month} 月")),
        )
        .child(
            Button::new(ElementId::from(format!("{id}-next")))
                .label("›")
                .ghost()
                .small()
                .on_click({
                    let state = state.clone();
                    move |_, _, cx| state.update(cx, |s, cx| s.shift_month(1, cx))
                }),
        );

    let weekday_row = div().h_flex().gap_1().mb_1().children(
        WEEKDAYS
            .iter()
            .map(|name| {
                div()
                    .w(px(CELL_WIDTH))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child((*name).to_string())
                    .into_any_element()
            })
            .collect::<Vec<_>>(),
    );

    // 日期格子：按"周一在第一列"排布，当月每一天一个按钮，
    // 月初的空位用占位元素补齐，排满七列就换行。
    let mut day: i8 = 1;
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut row = div().h_flex().gap_1();
    let mut column = 0i32;
    for index in 0..(lead + i32::from(days)) {
        if index < lead {
            row = row.child(div().w(px(CELL_WIDTH)).h(px(CELL_HEIGHT)));
        } else {
            let picked = selected == Some(civil::date(year as i16, month as i8, day));
            let button = Button::new(ElementId::from(format!("{id}-day-{day}")))
                .label(day.to_string())
                .ghost()
                .small()
                .w(px(CELL_WIDTH))
                .h(px(CELL_HEIGHT))
                .p_0()
                .when(picked, |button| {
                    button.custom(
                        ButtonCustomVariant::new(cx)
                            .color(theme.accent)
                            .foreground(theme.accent_foreground),
                    )
                })
                .on_click({
                    let state = state.clone();
                    move |_, window, cx| {
                        let date = civil::date(year as i16, month as i8, day);
                        state.update(cx, |s, cx| s.pick(date, window, cx))
                    }
                });
            row = row.child(button);
            day += 1;
        }
        column += 1;
        if column == 7 {
            rows.push(row.into_any_element());
            row = div().h_flex().gap_1();
            column = 0;
        }
    }
    if column > 0 {
        rows.push(row.into_any_element());
    }

    div()
        .id(ElementId::from(format!("{id}-calendar")))
        .w(px(250.))
        .p_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        // 点弹层外面（包括点输入框）就关掉
        .on_mouse_down_out({
            let state = state.clone();
            move |_, _, cx| state.update(cx, DateFieldState::close)
        })
        .child(header)
        .child(weekday_row)
        // 格子整体延迟渲染、画在最上层，免得被对话框的滚动容器裁掉
        .child(deferred(div().v_flex().children(rows)).with_priority(POPUP_PRIORITY))
        .into_any_element()
}

/// 一个年月栏的状态：包着原有的文字输入框（`YYYY-MM`），外加年历弹层的开关和显示的年份。
pub struct MonthFieldState {
    input: Entity<InputState>,
    open: bool,
    view_year: i32,
}

impl MonthFieldState {
    /// 包住一个现有的年月输入框。
    pub fn wrap(input: Entity<InputState>) -> Self {
        Self {
            input,
            open: false,
            view_year: 2026,
        }
    }

    /// 里面的文字输入框。取值、校验都还从它走。
    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// 现在输入框里的年月；写得认不出来时是 `None`。
    fn selected_month(&self, cx: &App) -> Option<YearMonth> {
        let raw = self.input.read(cx).value().trim().to_string();
        YearMonth::parse(&raw)
    }

    /// 打开年历：显示的年份对到输入框里的年份，没填就对到今年。
    fn open_calendar(&mut self, cx: &mut Context<Self>) {
        self.view_year = match self.selected_month(cx) {
            Some(month) => i32::from(month.year),
            None => i32::from(hr_domain::clock::today().year()),
        };
        self.open = true;
        cx.notify();
    }

    /// 关闭年历。
    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            cx.notify();
        }
    }

    /// 年历往前或往后翻一年。
    fn shift_year(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.view_year += delta;
        cx.notify();
    }

    /// 在年历里选中一个月：写回输入框并关闭。
    fn pick(&mut self, year: i32, month: u8, window: &mut Window, cx: &mut Context<Self>) {
        let text = format!("{year}-{month:02}");
        self.input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.open = false;
        cx.notify();
    }
}

/// 年月栏的控件部分：输入框加年历按钮，点按钮弹出十二个月的格子。`has_error` 为真时输入框描红。
pub fn month_control(
    id: &'static str,
    state: &Entity<MonthFieldState>,
    has_error: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme().clone();
    let input = standard_input(state.read(cx).input())
        .id(id)
        .when(has_error, |input| {
            // 出错的输入框拿到光标时也保持红框（见 support::text_field）
            input.border_color(theme.danger).focus_bordered(false)
        });
    let pick = Button::new(ElementId::from(format!("{id}-pick")))
        .ghost()
        .h(CONTROL_HEIGHT)
        .w(CONTROL_HEIGHT)
        .p_0()
        .icon(
            Icon::new(IconName::Calendar)
                .small()
                .text_color(theme.muted_foreground),
        )
        .tooltip("点这里选年月；也可以直接在左边输入")
        .on_click({
            let state = state.clone();
            move |_, _, cx| state.update(cx, MonthFieldState::open_calendar)
        });
    let trigger = div().h_flex().gap_1().child(input).child(pick);
    Popup::new(ElementId::from(format!("{id}-popup")), trigger)
        .anchor(Anchor::TopLeft)
        .offset(px(4.))
        .when(state.read(cx).open, |popup| {
            popup.content(month_grid(id, state, cx))
        })
}

/// 带说明的年月栏，摆进 `Form` 用；参数同 [`crate::support::text_field`]。
pub fn month_field(
    id: &'static str,
    label: &'static str,
    state: &Entity<MonthFieldState>,
    required: bool,
    error: Option<&str>,
    cx: &App,
) -> Field {
    field()
        .label(label)
        .required(required)
        .child(month_control(id, state, error.is_some(), cx))
        .when_some(error, |this, error| {
            // 画的时候才取主题色（字段构造函数手里没有 cx）
            let error = error.to_string();
            this.description_fn(move |_, cx| {
                crate::widgets::problem_line(crate::support::problem_id(id), &error, cx)
            })
        })
}

/// 年历弹层：翻年的头部和十二个月的格子，一行三个月。
fn month_grid(id: &'static str, state: &Entity<MonthFieldState>, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let year = state.read(cx).view_year;
    let selected = state.read(cx).selected_month(cx);

    let header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .mb_1()
        .child(
            Button::new(ElementId::from(format!("{id}-prev")))
                .label("‹")
                .ghost()
                .small()
                .on_click({
                    let state = state.clone();
                    move |_, _, cx| state.update(cx, |s, cx| s.shift_year(-1, cx))
                }),
        )
        .child(div().text_sm().font_medium().child(format!("{year} 年")))
        .child(
            Button::new(ElementId::from(format!("{id}-next")))
                .label("›")
                .ghost()
                .small()
                .on_click({
                    let state = state.clone();
                    move |_, _, cx| state.update(cx, |s, cx| s.shift_year(1, cx))
                }),
        );

    let mut rows: Vec<AnyElement> = Vec::new();
    let mut row = div().h_flex().gap_1();
    for month in 1u8..=12 {
        let picked = selected
            .is_some_and(|m| i32::from(m.year) == year && i32::from(m.month) == i32::from(month));
        let button = Button::new(ElementId::from(format!("{id}-month-{month}")))
            .label(format!("{month} 月"))
            .ghost()
            .small()
            .w(px(64.))
            .h(px(CELL_HEIGHT))
            .p_0()
            .when(picked, |button| {
                button.custom(
                    ButtonCustomVariant::new(cx)
                        .color(theme.accent)
                        .foreground(theme.accent_foreground),
                )
            })
            .on_click({
                let state = state.clone();
                move |_, window, cx| state.update(cx, |s, cx| s.pick(year, month, window, cx))
            });
        row = row.child(button);
        if month % 3 == 0 {
            rows.push(row.into_any_element());
            row = div().h_flex().gap_1();
        }
    }

    div()
        .id(ElementId::from(format!("{id}-calendar")))
        .w(px(206.))
        .p_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        // 点弹层外面（包括点输入框）就关掉
        .on_mouse_down_out({
            let state = state.clone();
            move |_, _, cx| state.update(cx, MonthFieldState::close)
        })
        .child(header)
        // 格子整体延迟渲染、画在最上层，免得被对话框的滚动容器裁掉
        .child(deferred(div().v_flex().children(rows)).with_priority(POPUP_PRIORITY))
        .into_any_element()
}
