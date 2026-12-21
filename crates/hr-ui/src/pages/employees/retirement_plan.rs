//! "设置退休计划"对话框：退休年龄类别、计划退休日期、确认日期、备注。
//!
//! 每一类的法定退休日期和可填范围由服务层算好、随详情带来（`RetirementView`）；这里只负责把它们
//! 显示出来，选中的类别一变就换成那一类的范围。保存时服务层再校验一遍
//! （`HrService::set_retirement_plan`），拒绝了就地显示原因。

use gpui_kit::component::form::{Form, field};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme, IndexPath, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    Styled, TestSupportExt, Window, div, px,
};

use hr_app::{RetirementOption, RetirementPlan, RetirementView};
use hr_domain::dates;

use crate::metrics::CONTROL_HEIGHT;
use crate::support::{self, DateFieldState, FormReader, date_control, date_field, text_field};
use crate::widgets;

/// 下拉里"没有设置类别"的那一项。
const UNSET_CATEGORY: &str = "未设置（按退休最早的一类估算）";

pub struct RetirementPlanForm {
    /// 可选的类别：年龄表里适用于这个人的各行。
    options: Vec<RetirementOption>,
    /// 选"未设置"时实际会用的那一类（按性别估算出来的）；算不出来时是 `None`。
    fallback: Option<RetirementOption>,
    /// 下拉：第一项是"未设置"，之后按 `options` 的顺序。
    category: Entity<SelectState<Vec<String>>>,
    planned: Entity<DateFieldState>,
    confirmed: Entity<DateFieldState>,
    note: Entity<InputState>,
    /// 字段的问题：字段编号和原因。
    errors: Vec<(&'static str, String)>,
    /// 不属于某个字段的问题（服务层拒绝的原因）。
    problem: Option<String>,
}

/// 建一个日期栏，一开始的文字是 `text`。
fn date_input(text: String, window: &mut Window, cx: &mut App) -> Entity<DateFieldState> {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
    cx.new(|_cx| DateFieldState::wrap(input))
}

impl RetirementPlanForm {
    pub fn new(view: &RetirementView, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let names: Vec<String> = std::iter::once(UNSET_CATEGORY.to_string())
            .chain(view.options.iter().map(|option| option.label.clone()))
            .collect();
        // 明确设置过类别的，一开始就选在那一类上；没设置的停在"未设置"上（保存后仍是估算）
        let selected = view
            .category_set
            .then_some(view.current.as_ref())
            .flatten()
            .and_then(|current| {
                view.options
                    .iter()
                    .position(|option| option.key == current.key)
            })
            .map(|ix| ix + 1);
        let category = cx.new(|cx| {
            let mut state = SelectState::new(names, Some(IndexPath::new(0)), window, cx);
            if let Some(ix) = selected {
                state.set_selected_index(Some(IndexPath::new(ix)), window, cx);
            }
            state
        });
        let day_text =
            |day: Option<hr_domain::civil::Date>| day.map_or_else(String::new, dates::format_day);
        let planned = date_input(day_text(view.planned_on), window, cx);
        let confirmed = date_input(day_text(view.confirmed_on), window, cx);
        let note = cx.new(|cx| InputState::new(window, cx).default_value(view.note.clone()));

        // 内容一改，上一次的出错提示就消失（只认内容改动，见 support::content_changed）；
        // 类别换了，计划退休日期的范围说明跟着换（重画时现读）
        cx.subscribe_in(
            &category,
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.clear_problems(cx),
        )
        .detach();
        for state in [
            &planned.read(cx).input().clone(),
            &confirmed.read(cx).input().clone(),
            &note,
        ] {
            cx.subscribe_in(state, window, |this, _, event: &InputEvent, _, cx| {
                if support::content_changed(event) {
                    this.clear_problems(cx);
                }
            })
            .detach();
        }
        Self {
            options: view.options.clone(),
            // 停在"未设置"上时按性别算出来的那一类（只有一类时它就在可选项里，这里照样留着）
            fallback: (!view.category_set)
                .then_some(view.current.clone())
                .flatten(),
            category,
            planned,
            confirmed,
            note,
            errors: Vec::new(),
            problem: None,
        }
    }

    /// 此刻选中的类别；停在"未设置"上时是 `None`。
    pub fn category_key(&self, cx: &App) -> Option<String> {
        let picked = self.picked(cx);
        self.options.get(picked?).map(|option| option.key.clone())
    }

    /// 下拉此刻选中的是可选项里的第几项；停在"未设置"上时是 `None`。
    fn picked(&self, cx: &App) -> Option<usize> {
        let ix = self.category.read(cx).selected_index(cx)?.row;
        usize::checked_sub(ix, 1)
    }

    /// 此刻按哪一类算：选中的那一类；停在"未设置"上时是估算用的那一类。
    fn effective(&self, cx: &App) -> Option<&RetirementOption> {
        self.picked(cx)
            .and_then(|ix| self.options.get(ix))
            .or(self.fallback.as_ref())
    }

    /// 是否停在"未设置"上。
    fn unset(&self, cx: &App) -> bool {
        self.picked(cx).is_none()
    }

    /// 类别下面那行说明（界面测试也用它断言文字）。
    pub fn category_note(&self, cx: &App) -> String {
        let estimated = self.unset(cx) && self.options.len() > 1;
        match self.effective(cx) {
            Some(option) if estimated => format!(
                "还没设置类别，先按退休最早的一类（{}）估算：法定退休日期 {}。女职工按 50 岁还是 55 岁退休各地认定口径不同，请按单位的口径选定类别。",
                option.label,
                dates::format_day(option.statutory_on)
            ),
            Some(option) if self.unset(cx) => format!(
                "按{}算：法定退休日期 {}（改革前 {}）。",
                option.label,
                dates::format_day(option.statutory_on),
                dates::format_day(option.original_on)
            ),
            Some(option) => format!(
                "现行法定退休日期 {}（改革前 {}）。",
                dates::format_day(option.statutory_on),
                dates::format_day(option.original_on)
            ),
            None => "算不出这个人的法定退休日期：请先到「系统管理 › 系统参数」录入法定退休年龄表，并确认档案里填了出生日期和性别。".to_string(),
        }
    }

    /// 类别下面的说明是不是要提醒核对（估算的、算不出来的用橙色提醒）。
    pub fn category_is_warning(&self, cx: &App) -> bool {
        match self.effective(cx) {
            None => true,
            Some(_) => self.unset(cx) && self.options.len() > 1,
        }
    }

    /// 计划退休日期下面那行范围说明（界面测试也用它断言文字）。
    pub fn range_note(&self, cx: &App) -> String {
        match self.effective(cx) {
            Some(option) => format!(
                "可以填 {} 到 {} 之间的日期：弹性提前最多 3 年、不能早于改革前的法定退休日期，弹性延迟最多 3 年。不填表示按法定退休日期。",
                dates::format_day(option.earliest_on),
                dates::format_day(option.latest_on)
            ),
            None => "算不出法定退休日期，暂时不能填计划退休日期。".to_string(),
        }
    }

    /// 此刻的问题说明（界面测试用）。
    pub fn problem(&self) -> Option<String> {
        self.problem.clone()
    }

    /// 读出要保存的退休计划。日期写得认不出来时记下问题、返回 `None`。
    pub fn plan(&mut self, cx: &App) -> Option<RetirementPlan> {
        let mut reader = FormReader::new(cx);
        let planned = reader.day(self.planned.read(cx).input(), "planned", "计划退休日期");
        let confirmed = reader.day(self.confirmed.read(cx).input(), "confirmed", "确认日期");
        let note = reader.text(&self.note);
        self.errors = reader.errors;
        if !self.errors.is_empty() {
            return None;
        }
        Some(RetirementPlan {
            category_key: self.category_key(cx),
            planned_on: planned,
            confirmed_on: confirmed,
            note,
        })
    }

    /// 显示一条不属于某个字段的问题。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// 内容一改，上一次的出错提示就消失。
    pub fn clear_problems(&mut self, cx: &mut Context<Self>) {
        if self.problem.is_some() || !self.errors.is_empty() {
            self.problem = None;
            self.errors.clear();
            cx.notify();
        }
    }

    // --- 界面测试用 -----------------------------------------------------------

    /// 把类别选到 `key` 上；`None` 选回"未设置"。
    pub fn set_category(&mut self, key: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let ix = key.and_then(|key| self.options.iter().position(|option| option.key == key));
        self.category.update(cx, |state, cx| {
            state.set_selected_index(Some(IndexPath::new(ix.map_or(0, |ix| ix + 1))), window, cx)
        });
        cx.notify();
    }

    /// 把计划退休日期填成 `text`。
    pub fn set_planned(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.planned
            .read(cx)
            .input()
            .clone()
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.clear_problems(cx);
    }

    /// 把确认日期填成 `text`。
    pub fn set_confirmed(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.confirmed
            .read(cx)
            .input()
            .clone()
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.clear_problems(cx);
    }

    fn error_of(&self, field: &'static str) -> Option<String> {
        self.errors
            .iter()
            .find(|(found, _)| *found == field)
            .map(|(_, message)| message.clone())
    }
}
impl Render for RetirementPlanForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        // 类别一换，这两行说明跟着换：每次重画时现算，闭包里各留一份文字
        let category_note = self.category_note(cx);
        let category_warning = self.category_is_warning(cx);
        let range_note = self.range_note(cx);
        let planned_error = self.error_of("planned");
        let planned_has_error = planned_error.is_some();
        let confirmed_error = self.error_of("confirmed");
        let note_error = self.error_of("note");
        let problem = self.problem.clone();
        let body = div()
            .id("retire-plan-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            .flex_shrink_0()
            .child(
                Form::new()
                    .child(
                        field()
                            .label("退休年龄类别")
                            .child(
                                Select::new(&self.category)
                                    .id("retire-plan-category")
                                    .w_full()
                                    .h(CONTROL_HEIGHT),
                            )
                            .description_fn(move |_, cx| {
                                if category_warning {
                                    widgets::hint_line(
                                        "retire-plan-category-note",
                                        &category_note,
                                        cx,
                                    )
                                    .into_any_element()
                                } else {
                                    div()
                                        .id("retire-plan-category-note")
                                        .test_support()
                                        .text_xs()
                                        .line_height(px(18.))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(category_note.clone())
                                        .into_any_element()
                                }
                            }),
                    )
                    .child(
                        field()
                            .label("计划退休日期")
                            .child(date_control(
                                "retire-plan-date",
                                &self.planned,
                                planned_has_error,
                                cx,
                            ))
                            .when_some(planned_error, |this, error| {
                                this.description_fn(move |_, cx| {
                                    widgets::problem_line(
                                        support::problem_id("retire-plan-date"),
                                        &error,
                                        cx,
                                    )
                                })
                            })
                            .when(!planned_has_error, |this| {
                                this.description_fn(move |_, cx| {
                                    div()
                                        .id("retire-plan-range")
                                        .test_support()
                                        .text_xs()
                                        .line_height(px(18.))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(range_note.clone())
                                        .into_any_element()
                                })
                            }),
                    )
                    .child(date_field(
                        "retire-plan-confirmed",
                        "确认日期",
                        &self.confirmed,
                        false,
                        confirmed_error.as_deref(),
                        cx,
                    ))
                    .child(text_field(
                        "retire-plan-note",
                        "备注",
                        &self.note,
                        false,
                        note_error.as_deref(),
                        cx,
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(px(18.))
                    .text_color(muted)
                    .child(format!(
                        "备注最多写 {} 个字。这次修改会记进操作日志。",
                        hr_app::retirement::NOTE_LIMIT
                    )),
            );
        // 服务层拒绝的原因（不属于某个字段），画在表单最下面
        match problem {
            Some(problem) => body.child(widgets::problem_line("retire-plan-problem", &problem, cx)),
            None => body,
        }
    }
}
