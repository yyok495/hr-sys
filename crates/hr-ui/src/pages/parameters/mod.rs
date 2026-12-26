//! 系统参数页：带生效日期的数值和规则口径不放在数据字典里，在这里维护。
//!
//! 每个参数一行：名称和说明在左，当前值在右，按种类用不同的控件（文字、整数、整数列表、
//! 下拉、结构化规则）。改了之后点"保存"，设过的参数可以"恢复默认"。值先交给服务层校验，
//! 不合法时不保存，并就地说明原因。

mod structured;

use std::sync::Arc;

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, WindowExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, StatefulInteractiveElement as _, Styled, TestSupportExt, Window, div, px,
};

use hr_app::{HrService, ParameterView};
use hr_domain::model::codes;
use hr_domain::params::ParamKind;

use crate::metrics::{CONTROL_HEIGHT, standard_button, standard_input};
use crate::support::{self, DataHub, form_dialog};
use crate::widgets;
use structured::{RuleKind, StructuredForm};

/// 一个参数在页面上的一行。
struct ParamRow {
    view: ParameterView,
    /// 文字、整数、整数列表三种参数直接填在输入框里。
    input: Entity<InputState>,
    /// 选择题的参数才有下拉。
    select: Option<Entity<SelectState<Vec<String>>>>,
    /// 下拉的选项：编码和名称，和下拉一一对应。
    choices: Vec<(String, String)>,
    /// 保存时服务层指出的问题，写在这一行下面。
    problem: Option<String>,
}

impl ParamRow {
    fn new(view: ParameterView, window: &mut Window, cx: &mut Context<ParametersPage>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(view.value.clone()));
        let (select, choices) = match view.kind {
            ParamKind::Choice(options) => {
                let choices: Vec<(String, String)> = options
                    .iter()
                    .map(|(code, name)| ((*code).to_string(), (*name).to_string()))
                    .collect();
                let names: Vec<String> = choices.iter().map(|(_, name)| name.clone()).collect();
                let selected = choices
                    .iter()
                    .position(|(code, _)| *code == view.value)
                    .unwrap_or(0);
                let select = cx.new(|cx| {
                    use gpui_kit::component::IndexPath;
                    let mut state = SelectState::new(names, Some(IndexPath::new(0)), window, cx);
                    state.set_selected_index(Some(IndexPath::new(selected)), window, cx);
                    state
                });
                (Some(select), choices)
            }
            _ => (None, Vec::new()),
        };
        Self {
            view,
            input,
            select,
            choices,
            problem: None,
        }
    }

    /// 此刻填的值：下拉按选中的编码，其余按输入框里的文字。
    fn value(&self, cx: &App) -> String {
        if let Some(select) = &self.select {
            select
                .read(cx)
                .selected_index(cx)
                .map(|ix| ix.row)
                .and_then(|ix| self.choices.get(ix))
                .map_or_else(String::new, |(code, _)| code.clone())
        } else {
            self.input.read(cx).value().trim().to_string()
        }
    }
}

/// 参数键对应的元素编号前缀：点号换成连字符，可以用在编号里。
fn element_prefix(key: &str) -> String {
    format!("param-{}", key.replace('.', "-"))
}

/// 结构化规则此刻的内容，用一句话概括。
fn structured_summary(view: &ParameterView) -> String {
    match view.key.as_str() {
        "mask.rules" => {
            let rules = hr_domain::params::parse_mask_rules(&view.value);
            format!(
                "身份证号保留前 {} 位后 {} 位；电话保留后 {} 位；地址保留前 {} 位；银行卡号保留后 {} 位",
                rules.id_head, rules.id_tail, rules.phone_tail, rules.address_head, rules.card_tail
            )
        }
        "retirement.age_table" => {
            let count = hr_domain::params::parse_retirement_rules(&view.value).len();
            if count == 0 {
                "未设置（不做临近退休的提醒）".to_string()
            } else {
                format!("已设置 {count} 条")
            }
        }
        "status_flow.transitions" => format!(
            "已设置 {} 条允许的变动",
            hr_domain::params::parse_transitions(&view.value)
                .transitions()
                .len()
        ),
        _ => String::new(),
    }
}

/// 系统参数页。
pub struct ParametersPage {
    service: Arc<HrService>,
    hub: Entity<DataHub>,
    rows: Vec<ParamRow>,
    load_error: Option<String>,
    dialog: Option<Entity<StructuredForm>>,
}

impl ParametersPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 别的页面也可能改参数（导入时不改，但备份页会显示保留份数），统一在这里重新取数
        cx.observe_in(hub, window, |this, _, window, cx| this.reload(window, cx))
            .detach();
        let mut page = Self {
            service,
            hub: hub.clone(),
            rows: Vec::new(),
            load_error: None,
            dialog: None,
        };
        page.reload(window, cx);
        page
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.service.parameters() {
            Ok(views) => {
                self.load_error = None;
                self.rows = views
                    .into_iter()
                    .map(|view| ParamRow::new(view, window, cx))
                    .collect();
                // 哪一项一改，各行上一次保存时的问题提示就该消失
                for row in &self.rows {
                    cx.subscribe_in(&row.input, window, |this, _, event: &InputEvent, _, cx| {
                        // 只认内容改动：光标移进、移出不清提示（见 support::content_changed）
                        if crate::support::content_changed(event) {
                            this.clear_problems(cx);
                        }
                    })
                    .detach();
                }
            }
            Err(error) => self.load_error = Some(error.to_string()),
        }
        cx.notify();
    }

    fn clear_problems(&mut self, cx: &mut Context<Self>) {
        if self.rows.iter().any(|row| row.problem.is_some()) {
            for row in &mut self.rows {
                row.problem = None;
            }
            cx.notify();
        }
    }

    fn row_of(&self, key: &str) -> Option<usize> {
        self.rows.iter().position(|row| row.view.key == key)
    }

    /// 某个参数这一行此刻的问题说明：保存时服务层指出的原因（界面测试用）。
    pub fn problem_of(&self, key: &str) -> Option<String> {
        self.row_of(key)
            .and_then(|ix| self.rows[ix].problem.clone())
    }

    /// 打开着的结构化规则表单此刻有几行（界面测试用）。
    pub fn flow_rows(&self, cx: &App) -> usize {
        self.dialog
            .as_ref()
            .map_or(0, |form| form.read(cx).row_count())
    }

    /// 某个参数此刻生效的值（界面测试用）。
    pub fn value_of(&self, key: &str) -> Option<String> {
        self.row_of(key).map(|ix| self.rows[ix].view.value.clone())
    }

    /// 某个参数此刻填在控件里的值（界面测试用）。
    pub fn typed_value(&self, key: &str, cx: &App) -> Option<String> {
        self.row_of(key).map(|ix| self.rows[ix].value(cx))
    }

    /// 把某个参数的输入框填成 `value`（界面测试用）。
    pub fn type_value(
        &mut self,
        key: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.row_of(key) {
            self.rows[ix]
                .input
                .update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    /// 保存某个参数现在填的值（点"保存"、界面测试用）。
    pub fn save_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.row_of(key) else {
            return;
        };
        let (label, value) = {
            let row = &self.rows[ix];
            (row.view.label.clone(), row.value(cx))
        };
        match self.service.set_parameter(key, &value, None, "") {
            Ok(()) => {
                self.after_change(window, cx);
                support::success(format!("已保存「{label}」"), window, cx);
            }
            Err(error) => {
                self.rows[ix].problem = Some(error.to_string());
                cx.notify();
            }
        }
    }

    /// 把某个参数恢复成默认值（点"恢复默认"、界面测试用）。
    pub fn reset_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.row_of(key) else {
            return;
        };
        let label = self.rows[ix].view.label.clone();
        match self.service.reset_parameter(key) {
            Ok(()) => {
                self.after_change(window, cx);
                support::success(format!("「{label}」已恢复成默认值"), window, cx);
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    /// 打开结构化规则的编辑对话框（点"编辑"、界面测试用）。
    pub fn open_structured(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.row_of(key) else {
            return;
        };
        let kind = match key {
            "mask.rules" => RuleKind::Mask,
            "retirement.age_table" => RuleKind::Retirement,
            "status_flow.transitions" => RuleKind::Transitions,
            _ => return,
        };
        let loaded = self
            .service
            .dict_options(codes::dict::GENDER)
            .and_then(|genders| {
                Ok((
                    genders,
                    self.service.dict_options(codes::dict::EMPLOYMENT_STATUS)?,
                    self.service.dict_options(codes::dict::CHANGE_TYPE)?,
                ))
            });
        let (genders, statuses, change_types) = match loaded {
            Ok(found) => found,
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        let value = self.rows[ix].view.value.clone();
        let form = cx.new(|cx| {
            StructuredForm::new(kind, &value, genders, statuses, change_types, window, cx)
        });
        let page = cx.entity();
        let form_to_save = form.clone();
        let key = key.to_string();
        form_dialog(
            format!("编辑「{}」", self.rows[ix].view.label),
            px(780.),
            &form,
            ("rule-save", "保存", false),
            move |window, cx| {
                page.update(cx, |page, cx| {
                    page.save_structured(&form_to_save, &key, window, cx)
                });
            },
            window,
            cx,
        );
        self.dialog = Some(form);
    }

    fn save_structured(
        &mut self,
        form: &Entity<StructuredForm>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self
            .row_of(key)
            .map_or_else(|| key.to_string(), |ix| self.rows[ix].view.label.clone());
        let value = match form.read(cx).value(cx) {
            Ok(value) => value,
            Err(problem) => {
                form.update(cx, |form, cx| {
                    form.problem = Some(problem);
                    cx.notify();
                });
                return;
            }
        };
        match self.service.set_parameter(key, &value, None, "") {
            Ok(()) => {
                window.close_dialog(cx);
                self.dialog = None;
                self.after_change(window, cx);
                support::success(format!("已保存「{label}」"), window, cx);
            }
            Err(error) => form.update(cx, |form, cx| {
                form.problem = Some(error.to_string());
                cx.notify();
            }),
        }
    }

    /// 改了参数之后：登记变更、自己马上重新取数。
    fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.reload(window, cx);
    }

    /// 参数按登记的顺序排列；分组按第一次出现的先后。
    fn groups(&self) -> Vec<&str> {
        let mut groups: Vec<&str> = Vec::new();
        for row in &self.rows {
            if !groups.contains(&row.view.group.as_str()) {
                groups.push(row.view.group.as_str());
            }
        }
        groups
    }

    fn render_group(&self, ix: usize, group: &str, cx: &mut Context<Self>) -> AnyElement {
        let count = self
            .rows
            .iter()
            .filter(|row| row.view.group == group)
            .count();
        // 滚动容器里的子元素默认会被压缩塞进一屏（内容被裁掉、滚动条不出现），
        // 所以卡片必须禁止收缩，保持内容需要的自然高度。
        let mut card = widgets::card(cx)
            .id(format!("param-group-{ix}"))
            .test_support()
            .flex_shrink_0()
            .child(widgets::card_header(
                group,
                Some(format!("共 {count} 项").into()),
                cx,
            ));
        for row in self.rows.iter().filter(|row| row.view.group == group) {
            card = card.child(self.render_row(row, cx));
        }
        card.into_any_element()
    }

    /// 一行：名称和说明在左，当前值在中间，"保存 / 恢复默认"在右。
    fn render_row(&self, row: &ParamRow, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let key = row.view.key.clone();
        let prefix = element_prefix(&key);
        let open_key = key.clone();
        let customized = row.view.customized;
        let dirty = match row.view.kind {
            ParamKind::Structured => false,
            _ => row.value(cx) != row.view.value,
        };
        let description = div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(row.view.label.clone()),
                    )
                    .when(customized, |this| {
                        this.child(Tag::secondary().child("已修改"))
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(row.view.description.clone()),
            )
            .when(customized && !row.view.default.is_empty(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("默认值：{}", row.view.default)),
                )
            })
            .when_some(row.problem.clone(), |this, problem| {
                this.child(div().text_xs().text_color(theme.danger).child(problem))
            });

        // 输入区的宽度按内容的长短定：数字、下拉短，标题模板这类长文字才给宽的。
        // 以前一律 360px，填一两个数字的框也拖得很长，看上去像要填一句话
        let control_width = match row.view.kind {
            ParamKind::Integer | ParamKind::IntegerList => px(160.),
            ParamKind::Choice(_) => px(240.),
            ParamKind::Text => px(480.),
            ParamKind::Structured => px(520.),
        };
        let control: AnyElement = match row.view.kind {
            ParamKind::Choice(_) => div()
                .w(control_width)
                .child(
                    Select::new(row.select.as_ref().expect("选择题的参数有下拉")).h(CONTROL_HEIGHT),
                )
                .into_any_element(),
            ParamKind::Structured => {
                // 一句话概括带编号登记、写进无障碍名称：界面测试断言得到画出来的文字，读屏软件也能整句读出
                let summary = structured_summary(&row.view);
                div()
                    .w(control_width)
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id(format!("{prefix}-summary"))
                            .aria_label(summary.clone())
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .overflow_hidden()
                            .child(summary),
                    )
                    .child(
                        standard_button(format!("{prefix}-edit"))
                            .label("编辑…")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_structured(&open_key, window, cx)
                            })),
                    )
                    .into_any_element()
            }
            _ => div()
                .w(control_width)
                .child(standard_input(&row.input).id(prefix.clone()))
                .into_any_element(),
        };
        let save_key = key.to_string();
        div()
            .id(format!("{prefix}-row"))
            .test_support()
            .h_flex()
            .items_start()
            .gap_4()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme.border)
            .child(description)
            .child(control)
            // 两个按钮并排、整体靠右，占固定的宽度：没有"恢复默认"的行，"保存"也落在同一个位置
            .child(
                div()
                    .w(px(180.))
                    .flex_shrink_0()
                    .h_flex()
                    .justify_end()
                    .items_center()
                    .gap_2()
                    .when(customized, |this| {
                        this.child(
                            standard_button(format!("{prefix}-reset"))
                                .label("恢复默认")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.reset_key(&key, window, cx)
                                })),
                        )
                    })
                    .child(
                        // 改过之后"保存"才是主按钮；没改的时候是灰的次要按钮，
                        // 以前一排排淡色的主按钮看上去像每一项都急着要保存
                        standard_button(format!("{prefix}-save"))
                            .w(px(64.))
                            .when(dirty, |button| button.primary())
                            .when(!dirty, |button| button.secondary())
                            .label("保存")
                            .disabled(!dirty)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let key = save_key.clone();
                                this.save_key(&key, window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }
}
impl Render for ParametersPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = self.groups();
        // 窗口最大化时每行不要跟着拉得太宽：名称和输入框隔着半个屏幕不好对照
        let mut list = div().v_flex().gap_4().max_w(px(1180.));
        for (ix, group) in groups.iter().enumerate() {
            list = list.child(self.render_group(ix, group, cx));
        }
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "系统参数",
                "提醒天数、工龄截止规则、状态流转这些口径在这里维护，保存后立即生效，并记进操作日志。",
                cx,
            ))
            .when_some(self.load_error.clone(), |this, error| {
                this.child(widgets::error_banner(&error, cx))
            })
            // 带滚动条的滚动容器：普通 overflow_y_scroll 不画滚动条，使用者看不出能滚。
            // 登记测试用的编号放在外面这层定高的容器上（组件库的包装器不登记），
            // 里面的列表按内容的自然高度生长，超出可视区就滚。
            .child(
                div()
                    .id("parameter-list")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(list.overflow_y_scrollbar()),
            )
    }
}
