//! 结构化规则的编辑表单（对话框内容）：在岗状态的流转表、法定退休年龄表、敏感信息的掩码规则。
//!
//! 表单只负责采集和显示；写出来的规则交给服务层校验后存库。

use gpui_kit::component::IndexPath;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::Form;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, TestSupportExt, Window, div, px,
};

use hr_domain::mask::MaskRules;
use hr_domain::roster::RetirementRule;
use hr_domain::status_flow::Transition;

use crate::metrics::{CONTROL_HEIGHT, standard_button};
use crate::support::text_field;

/// 哪一种规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuleKind {
    Mask,
    Retirement,
    Transitions,
}

/// 掩码规则的四项。
struct MaskFields {
    id_head: Entity<InputState>,
    id_tail: Entity<InputState>,
    phone_tail: Entity<InputState>,
    address_head: Entity<InputState>,
}

/// 退休年龄表的一行：性别 + 岁数 + 月数。
struct RetireRow {
    gender: Entity<SelectState<Vec<String>>>,
    years: Entity<InputState>,
    months: Entity<InputState>,
}

/// 流转表的一行：变动前 → 变动后 + 可以登记的变动类型（编码、名称、是否勾选）。
struct FlowRow {
    from: Entity<SelectState<Vec<String>>>,
    to: Entity<SelectState<Vec<String>>>,
    change_types: Vec<(String, String, bool)>,
}

/// 结构化规则的编辑表单。
pub(super) struct StructuredForm {
    kind: RuleKind,
    mask: Option<MaskFields>,
    retire: Vec<RetireRow>,
    flow: Vec<FlowRow>,
    /// 性别的选项：编码和名称，和下拉一一对应。
    genders: Vec<(String, String)>,
    /// 在岗状态的选项。
    statuses: Vec<(String, String)>,
    /// 变动类型的选项。
    change_types: Vec<(String, String)>,
    /// 不属于某个输入框的问题，显示在表单最下面。
    pub(super) problem: Option<String>,
}

fn text_input(value: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()))
}

/// 建一个下拉，选项是 `names`，默认选第 `selected` 项。
fn dropdown<T: 'static>(
    names: Vec<String>,
    selected: Option<usize>,
    window: &mut Window,
    cx: &mut Context<T>,
) -> Entity<SelectState<Vec<String>>> {
    cx.new(|cx| {
        let mut state = SelectState::new(names, Some(IndexPath::new(0)), window, cx);
        if let Some(ix) = selected {
            state.set_selected_index(Some(IndexPath::new(ix)), window, cx);
        }
        state
    })
}

/// 下拉此刻选中的是第几项。
fn picked(state: &Entity<SelectState<Vec<String>>>, cx: &App) -> Option<usize> {
    state.read(cx).selected_index(cx).map(|ix| ix.row)
}

fn input_text(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().trim().to_string()
}

impl StructuredForm {
    pub(super) fn new(
        kind: RuleKind,
        value: &str,
        genders: Vec<(String, String)>,
        statuses: Vec<(String, String)>,
        change_types: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut form = Self {
            kind,
            mask: None,
            retire: Vec::new(),
            flow: Vec::new(),
            genders,
            statuses,
            change_types,
            problem: None,
        };
        match kind {
            RuleKind::Mask => {
                let rules = hr_domain::params::parse_mask_rules(value);
                form.mask = Some(MaskFields {
                    id_head: text_input(&rules.id_head.to_string(), window, cx),
                    id_tail: text_input(&rules.id_tail.to_string(), window, cx),
                    phone_tail: text_input(&rules.phone_tail.to_string(), window, cx),
                    address_head: text_input(&rules.address_head.to_string(), window, cx),
                });
            }
            RuleKind::Retirement => {
                for rule in hr_domain::params::parse_retirement_rules(value) {
                    let row = form.new_retire_row(rule, window, cx);
                    form.retire.push(row);
                }
            }
            RuleKind::Transitions => {
                for transition in hr_domain::params::parse_transitions(value).transitions() {
                    let row = form.new_flow_row(transition.clone(), window, cx);
                    form.flow.push(row);
                }
            }
        }
        form
    }

    fn new_retire_row(
        &self,
        rule: RetirementRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> RetireRow {
        RetireRow {
            gender: dropdown(
                self.genders.iter().map(|(_, name)| name.clone()).collect(),
                self.genders
                    .iter()
                    .position(|(code, _)| *code == rule.gender),
                window,
                cx,
            ),
            years: text_input(&rule.years.to_string(), window, cx),
            months: text_input(&rule.months.to_string(), window, cx),
        }
    }

    fn new_flow_row(
        &self,
        transition: Transition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FlowRow {
        let status_names = || self.statuses.iter().map(|(_, name)| name.clone()).collect();
        let status_ix = |code: &str| self.statuses.iter().position(|(found, _)| found == code);
        FlowRow {
            from: dropdown(status_names(), status_ix(&transition.from), window, cx),
            to: dropdown(status_names(), status_ix(&transition.to), window, cx),
            change_types: self
                .change_types
                .iter()
                .map(|(code, name)| {
                    (
                        code.clone(),
                        name.clone(),
                        transition.change_types.contains(code),
                    )
                })
                .collect(),
        }
    }

    /// 表单里填的规则，写成参数值的形式。有问题时返回给使用者看的说明。
    pub(super) fn value(&self, cx: &App) -> Result<String, String> {
        match self.kind {
            RuleKind::Mask => {
                let Some(mask) = &self.mask else {
                    return Err("表单还没有建好".to_string());
                };
                let number = |state: &Entity<InputState>, what: &str| -> Result<usize, String> {
                    input_text(state, cx)
                        .parse::<usize>()
                        .map_err(|_| format!("{what}要填 0 或正整数"))
                };
                let rules = MaskRules {
                    id_head: number(&mask.id_head, "身份证号保留的前几位")?,
                    id_tail: number(&mask.id_tail, "身份证号保留的后几位")?,
                    phone_tail: number(&mask.phone_tail, "电话保留的后几位")?,
                    address_head: number(&mask.address_head, "地址保留的前几位")?,
                };
                if rules.id_head + rules.id_tail >= 18 {
                    return Err(
                        "身份证号一共 18 位：保留的前几位加后几位要少于 18 位，否则等于没有遮挡"
                            .to_string(),
                    );
                }
                Ok(hr_domain::params::mask_rules_json(&rules))
            }
            RuleKind::Retirement => {
                let mut rules = Vec::new();
                for (ix, row) in self.retire.iter().enumerate() {
                    let Some((gender, _)) =
                        picked(&row.gender, cx).and_then(|picked| self.genders.get(picked))
                    else {
                        return Err(format!("第 {} 行没有选性别", ix + 1));
                    };
                    let years: i32 = input_text(&row.years, cx)
                        .parse()
                        .map_err(|_| format!("第 {} 行的退休年龄（岁）要填整数", ix + 1))?;
                    let months: i32 = input_text(&row.months, cx).parse().unwrap_or(0);
                    if !(40..=80).contains(&years) {
                        return Err(format!(
                            "第 {} 行的退休年龄（岁）应在 40 到 80 之间",
                            ix + 1
                        ));
                    }
                    if months > 11 {
                        return Err(format!("第 {} 行不足一年的月数应在 0 到 11 之间", ix + 1));
                    }
                    rules.push(RetirementRule {
                        gender: gender.clone(),
                        years,
                        months,
                    });
                }
                if rules.is_empty() {
                    // 空表表示不算退休提醒；清除时直接存空值
                    return Ok(String::new());
                }
                Ok(hr_domain::params::retirement_rules_json(&rules))
            }
            RuleKind::Transitions => {
                let mut transitions = Vec::new();
                for row in &self.flow {
                    let status = |state: &Entity<SelectState<Vec<String>>>| -> Option<String> {
                        picked(state, cx)
                            .and_then(|picked| self.statuses.get(picked))
                            .map(|(code, _)| code.clone())
                    };
                    let (Some(from), Some(to)) = (status(&row.from), status(&row.to)) else {
                        return Err("流转表里有没填完整的行：变动前、变动后都要选状态".to_string());
                    };
                    transitions.push(Transition {
                        from,
                        to,
                        change_types: row
                            .change_types
                            .iter()
                            .filter(|(_, _, checked)| *checked)
                            .map(|(code, _, _)| code.clone())
                            .collect(),
                    });
                }
                Ok(hr_domain::params::transitions_json(&transitions))
            }
        }
    }

    /// 表单此刻有几行（结构化规则里的条数；掩码规则没有行）。
    pub(super) fn row_count(&self) -> usize {
        match self.kind {
            RuleKind::Retirement => self.retire.len(),
            RuleKind::Transitions => self.flow.len(),
            RuleKind::Mask => 0,
        }
    }

    fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.kind {
            RuleKind::Retirement => {
                let rule = RetirementRule {
                    gender: self
                        .genders
                        .first()
                        .map_or_else(String::new, |(code, _)| code.clone()),
                    years: 60,
                    months: 0,
                };
                self.retire.push(self.new_retire_row(rule, window, cx));
            }
            RuleKind::Transitions => {
                let first = self
                    .statuses
                    .first()
                    .map_or_else(String::new, |(code, _)| code.clone());
                let transition = Transition {
                    from: first.clone(),
                    to: first,
                    change_types: Vec::new(),
                };
                self.flow.push(self.new_flow_row(transition, window, cx));
            }
            RuleKind::Mask => {}
        }
        cx.notify();
    }

    fn remove_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        match self.kind {
            RuleKind::Retirement => {
                self.retire.remove(ix);
            }
            RuleKind::Transitions => {
                self.flow.remove(ix);
            }
            RuleKind::Mask => {}
        }
        cx.notify();
    }

    fn render_mask(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(mask) = &self.mask else {
            return div().into_any_element();
        };
        div()
            .id("rule-form")
            .test_support()
            .p_4()
            .child(
                Form::new()
                    .child(text_field(
                        "mask-id-head",
                        "身份证号保留前几位",
                        &mask.id_head,
                        true,
                        None,
                        cx,
                    ))
                    .child(text_field(
                        "mask-id-tail",
                        "身份证号保留后几位",
                        &mask.id_tail,
                        true,
                        None,
                        cx,
                    ))
                    .child(text_field(
                        "mask-phone-tail",
                        "电话保留后几位",
                        &mask.phone_tail,
                        true,
                        None,
                        cx,
                    ))
                    .child(text_field(
                        "mask-address-head",
                        "地址保留前几位",
                        &mask.address_head,
                        true,
                        None,
                        cx,
                    )),
            )
            .child(self.render_problem(cx))
            .into_any_element()
    }

    fn render_retire(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut list = div().v_flex().gap_2();
        for (ix, row) in self.retire.iter().enumerate() {
            list = list.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(140.))
                            .child(Select::new(&row.gender).h(CONTROL_HEIGHT)),
                    )
                    .child(
                        div().w(px(90.)).child(
                            Input::new(&row.years)
                                .id(format!("retire-years-{ix}"))
                                .h(CONTROL_HEIGHT),
                        ),
                    )
                    .child(div().text_sm().child("岁"))
                    .child(
                        div().w(px(90.)).child(
                            Input::new(&row.months)
                                .id(format!("retire-months-{ix}"))
                                .h(CONTROL_HEIGHT),
                        ),
                    )
                    .child(div().text_sm().child("个月"))
                    .child(self.remove_button(ix, cx)),
            );
        }
        if self.retire.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("还没有录入。不录入就不做临近退休的提醒。"),
            );
        }
        div()
            .id("rule-form")
            .test_support()
            .v_flex()
            .gap_3()
            .p_4()
            .child(div().text_sm().text_color(theme.muted_foreground).child(
                "按性别给出退休年龄；不足一年的月数填在「个月」里。请按现行政策录入，系统不预置。",
            ))
            .child(list)
            .child(self.add_button(cx))
            .child(self.render_problem(cx))
            .into_any_element()
    }

    fn render_flow(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut list = div().v_flex().gap_3();
        for (ix, row) in self.flow.iter().enumerate() {
            let mut types = div().h_flex().items_center().gap_3().flex_wrap();
            for (at, (_code, name, checked)) in row.change_types.iter().enumerate() {
                types = types.child(
                    Checkbox::new(format!("flow-type-{ix}-{at}"))
                        .label(name.clone())
                        .checked(*checked)
                        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                            if let Some((_, _, was)) = this
                                .flow
                                .get_mut(ix)
                                .and_then(|row| row.change_types.get_mut(at))
                            {
                                *was = *checked;
                            }
                            cx.notify();
                        })),
                );
            }
            list = list.child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(170.))
                                    .child(Select::new(&row.from).h(CONTROL_HEIGHT)),
                            )
                            .child(div().text_sm().child("可以变更为"))
                            .child(
                                div()
                                    .w(px(170.))
                                    .child(Select::new(&row.to).h(CONTROL_HEIGHT)),
                            )
                            .child(self.remove_button(ix, cx)),
                    )
                    .child(types),
            );
        }
        div()
            .id("rule-form")
            .test_support()
            .v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("每一行是一种允许的变动：从这个状态可以办到那个状态，办理时可以登记成下面勾选的变动类型。不在表里的变动办不了。"),
            )
            .child(list)
            .child(self.add_button(cx))
            .child(self.render_problem(cx))
            .into_any_element()
    }

    fn add_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        standard_button("rule-add-row")
            .label("添加一条")
            .on_click(cx.listener(|this, _, window, cx| this.add_row(window, cx)))
    }

    fn remove_button(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement {
        standard_button(format!("rule-remove-row-{ix}"))
            .label("移除")
            .on_click(cx.listener(move |this, _, _, cx| this.remove_row(ix, cx)))
    }

    fn render_problem(&self, cx: &mut Context<Self>) -> AnyElement {
        self.problem.as_ref().map_or_else(
            || div().into_any_element(),
            |problem| {
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(problem.clone())
                    .into_any_element()
            },
        )
    }
}

impl Render for StructuredForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.kind {
            RuleKind::Mask => self.render_mask(cx),
            RuleKind::Retirement => self.render_retire(cx),
            RuleKind::Transitions => self.render_flow(cx),
        }
    }
}
