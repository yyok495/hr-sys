//! 参保信息页的两个对话框内容：新增 / 修改参保信息的表单，以及欠款块里"登记收回"的表单。
//!
//! 只管收集输入和显示就地提示；保存由页面去做，被拒时页面把问题写回来：按字段的问题画在字段下面，
//! 不属于某个字段的（同一个人同一险种的两段重叠……）画在整个表单下面。校验的口径（哪一栏必填、
//! 月份写成什么样、截止早于起始）以服务层为准（`hr_app::pay::social`），这里只是提前一遍同样的检查，
//! 让人保存之前就看到。

use gpui_kit::component::IndexPath;
use gpui_kit::component::form::{Field, Form, field};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled, TestSupportExt, Window, div, px,
};

use hr_app::EmployeeId;
use hr_app::pay::social::{FIELD_END_MONTH, FIELD_SEGMENT};
use hr_domain::dates::YearMonth;
use hr_domain::money::format_cents;
use hr_domain::pay_model::{EnrollStatus, SocialEnrollment, SocialEnrollmentId, SocialKind};

use crate::metrics::{CONTROL_HEIGHT, standard_input};
use crate::support::{
    Choice, FormReader, MonthFieldState, SearchableNames, choice_field, content_changed, hint_id,
    month_control, month_field, names_select, problem_id, text_input,
};
use crate::widgets;

use super::{FIELD_EMPLOYEE, FIELD_START_MONTH};

// ---------------------------------------------------------------------------
// 新增 / 修改参保信息（对话框 `se-form`）
// ---------------------------------------------------------------------------

/// 表单里填好的一段参保信息（还没交给服务层）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub employee: EmployeeId,
    pub kind: SocialKind,
    pub status: EnrollStatus,
    pub start_month: YearMonth,
    pub end_month: Option<YearMonth>,
    pub note: String,
}

/// 界面自己查出来的表单问题：字段名和原因（写回表单、画在字段下面）。
pub type FieldProblems = Vec<(&'static str, String)>;

/// 下拉里摆一个人的样子（"姓名（工号）· 部门"）。照薪酬标准页的做法；批量登记的范围筛选
/// 还要用到工号和部门，所以这两个字段也带着。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonOption {
    pub id: EmployeeId,
    pub name: String,
    pub employee_no: String,
    /// 档案上现在的部门名称。
    pub department: String,
    /// 摆出来的文字。
    pub label: String,
}

/// 下拉里摆一个人的样子；这里不标"已作废"——可选的名单本来就不含作废的。
pub fn person_option(
    id: EmployeeId,
    name: &str,
    employee_no: &str,
    department: &str,
) -> PersonOption {
    PersonOption {
        id,
        name: name.to_string(),
        employee_no: employee_no.to_string(),
        department: department.to_string(),
        label: format!("{name}（{employee_no}）· {department}"),
    }
}

/// 险种下拉里的六项：存库的文字和名称。
pub fn kind_options() -> Vec<(String, String)> {
    SocialKind::ALL
        .iter()
        .map(|kind| (kind.as_str().to_string(), kind.label().to_string()))
        .collect()
}

/// 参保状态下拉里的三项：存库的文字和名称。
pub fn status_options() -> Vec<(String, String)> {
    EnrollStatus::ALL
        .iter()
        .map(|status| (status.as_str().to_string(), status.label().to_string()))
        .collect()
}

/// 出错说明里对"自"一栏的叫法（和 `FormReader` 拼出来的一句话一致）。
const START_LABEL: &str = "起始月份";
/// 出错说明里对"至"一栏的叫法。
const END_LABEL: &str = "截止月份";
/// 参保状态下面的那句说明：三个状态各是什么意思。
const STATUS_HINT: &str =
    "本单位缴：工资表里对应的代扣按基数和比例算；其他单位缴、不缴：本单位不出数。";

/// 新增 / 修改参保信息的对话框内容。
pub struct EnrollmentForm {
    /// 正在修改的那一段；新增时是 `None`。
    editing: Option<SocialEnrollment>,
    /// 选人的下拉：新增时是档案里没作废的员工（可搜索），修改时只有这个人一项、控件只读。
    people: Entity<SelectState<SearchableNames>>,
    /// 下拉各项对应的人，顺序与下拉一致。
    options: Vec<PersonOption>,
    kind: Choice,
    status: Choice,
    start: Entity<MonthFieldState>,
    end: Entity<MonthFieldState>,
    note: Entity<TextareaState>,
    /// 界面自己查出来的问题。
    errors: FieldProblems,
    /// 不属于某个字段的问题，写在表单最下面。
    problem: Option<String>,
    /// 服务层把这一段当成一个整体拒绝（两段时间重叠……）：说明写在表单下面，两个月份栏描红。
    dates_conflict: bool,
}

impl EnrollmentForm {
    /// `editing` 是要修改的那一段（`None` 是新增）；`people` 是新增时可选的人（修改时只要带着这个人一项）。
    pub fn new(
        editing: Option<&SocialEnrollment>,
        people: Vec<PersonOption>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 修改时人员不可改：下拉里只有这个人一项，控件只读
        let labels: Vec<String> = match editing {
            Some(_) => people.iter().take(1).map(|p| p.label.clone()).collect(),
            None => people.iter().map(|p| p.label.clone()).collect(),
        };
        let people_state = cx.new(|cx| {
            // 新增时要在一两百个人里找，下拉可以搜索；修改时只有一项，用不着
            names_select(labels, editing.map(|_| 0), window, cx).searchable(editing.is_none())
        });
        let kind = Choice::new(
            &kind_options(),
            Some(editing.map_or(SocialKind::Pension.as_str(), |row| row.kind.as_str())),
            window,
            cx,
        );
        let status = Choice::new(
            &status_options(),
            Some(editing.map_or(EnrollStatus::Own.as_str(), |row| row.status.as_str())),
            window,
            cx,
        );
        let start_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(editing.map_or_else(String::new, |row| row.start_month.display()))
                .placeholder("YYYY-MM")
        });
        let start = cx.new(|_| MonthFieldState::wrap(start_input.clone()));
        let end_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(
                    editing
                        .and_then(|row| row.end_month)
                        .map_or_else(String::new, |month| month.display()),
                )
                .placeholder("不填表示一直有效")
        });
        let end = cx.new(|_| MonthFieldState::wrap(end_input.clone()));
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(editing.map_or_else(String::new, |row| row.note.clone()))
                .placeholder("可以留空")
        });

        // 任何一项一改，上一次的出错提示就该消失
        cx.subscribe_in(
            &people_state,
            window,
            |this, _, _: &SelectEvent<SearchableNames>, _, cx| this.clear_problems(cx),
        )
        .detach();
        for state in [&start_input, &end_input] {
            // 只认内容改动：光标移进、移出不清提示（见 support::content_changed）
            cx.subscribe_in(state, window, |this, _, event: &InputEvent, _, cx| {
                if content_changed(event) {
                    this.clear_problems(cx);
                }
            })
            .detach();
        }
        cx.subscribe_in(&note, window, |this, _, event: &InputEvent, _, cx| {
            if content_changed(event) {
                this.clear_problems(cx);
            }
        })
        .detach();
        // 从年历里选中一个月是程序填值，不发输入框的事件，但年月栏的实体会通知：盯着它清提示
        for state in [&start, &end] {
            cx.observe_in(state, window, |this, _, _, cx| this.month_changed(cx))
                .detach();
        }
        let kind_state = kind.entity().clone();
        cx.subscribe_in(
            &kind_state,
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.clear_problems(cx),
        )
        .detach();
        let status_state = status.entity().clone();
        cx.subscribe_in(
            &status_state,
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.clear_problems(cx),
        )
        .detach();

        Self {
            editing: editing.cloned(),
            people: people_state,
            options: people,
            kind,
            status,
            start,
            end,
            note,
            errors: Vec::new(),
            problem: None,
            dates_conflict: false,
        }
    }

    /// 是不是新增。
    pub fn is_new(&self) -> bool {
        self.editing.is_none()
    }

    /// 正在修改的那一段；新增时是 `None`。
    pub fn editing(&self) -> Option<&SocialEnrollment> {
        self.editing.as_ref()
    }

    /// 选中的人：修改时就是那一段所属的人；新增时看下拉选了谁，没选是 `None`。
    pub fn selected_employee(&self, cx: &App) -> Option<EmployeeId> {
        if let Some(enrollment) = &self.editing {
            return Some(enrollment.employee_id);
        }
        let ix = self.people.read(cx).selected_index(cx)?.row;
        self.options.get(ix).map(|person| person.id)
    }

    /// 选中的险种。
    pub fn selected_kind(&self, cx: &App) -> SocialKind {
        self.kind
            .code(cx)
            .and_then(|code| SocialKind::from_text(&code))
            .unwrap_or(SocialKind::Pension)
    }

    /// 选中的参保状态。
    pub fn selected_status(&self, cx: &App) -> EnrollStatus {
        self.status
            .code(cx)
            .and_then(|code| EnrollStatus::from_text(&code))
            .unwrap_or(EnrollStatus::Own)
    }

    /// 选中的险种的名称（通知里写"某某的养老保险参保……"用）。
    pub fn kind_label(&self, cx: &App) -> &'static str {
        self.selected_kind(cx).label()
    }

    /// 选中的人的姓名；说不准是谁时是 `None`。
    pub fn selected_name(&self, cx: &App) -> Option<&str> {
        let found = match &self.editing {
            Some(enrollment) => self
                .options
                .iter()
                .find(|person| person.id == enrollment.employee_id),
            None => self
                .people
                .read(cx)
                .selected_index(cx)
                .and_then(|ix| self.options.get(ix.row)),
        };
        found.map(|person| person.name.as_str())
    }

    /// 读表单。有问题时按表单上的先后逐项列出（字段名、原因）：没选人、起始月份没填或认不出、
    /// 截止早于起始。险种、状态下拉永远有值，不用查。
    pub fn read(&self, cx: &App) -> Result<Draft, FieldProblems> {
        let mut reader = FormReader::new(cx);
        let employee = self.selected_employee(cx);
        let start = reader.month(self.start.read(cx).input(), FIELD_START_MONTH, START_LABEL);
        let end = reader.month(self.end.read(cx).input(), FIELD_END_MONTH, END_LABEL);
        let mut errors = FieldProblems::new();
        if employee.is_none() {
            errors.push((FIELD_EMPLOYEE, "请选择人员".to_string()));
        }
        if start.is_none() {
            let problem = reader
                .errors
                .iter()
                .find(|(field, _)| *field == FIELD_START_MONTH)
                .map(|(_, problem)| problem.clone())
                .unwrap_or_else(|| format!("请填写{START_LABEL}"));
            errors.push((FIELD_START_MONTH, problem));
        }
        // 两个月都认得出来才比；认不出的那一栏已经记了问题，这时手里的月份不算
        if let (Some(start), Some(end)) = (start, end)
            && end < start
        {
            errors.push((FIELD_END_MONTH, format!("{END_LABEL}不能早于{START_LABEL}")));
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        // 走到这里人员、起始月都读到了（读不到的都已经记进了问题）；真有漏网的也按有问题处理
        let (Some(employee), Some(start)) = (employee, start) else {
            return Err(errors);
        };
        Ok(Draft {
            employee,
            kind: self.selected_kind(cx),
            status: self.selected_status(cx),
            start_month: start,
            end_month: end,
            note: self.note.read(cx).value().trim().to_string(),
        })
    }

    /// 把读出来的内容拼成要交给服务层的那一段。新增的编号是 0（保存后由服务层回填）；
    /// 作废标记服务层不采信（作废只走作废的用例），这里补齐字段。
    pub fn enrollment(&self, draft: Draft) -> SocialEnrollment {
        SocialEnrollment {
            id: self
                .editing
                .as_ref()
                .map_or(SocialEnrollmentId(0), |row| row.id),
            employee_id: draft.employee,
            kind: draft.kind,
            status: draft.status,
            start_month: draft.start_month,
            end_month: draft.end_month,
            note: draft.note,
            voided: false,
        }
    }

    /// 界面自己查出来的问题写回表单，光标送到第一个出错的字段上。
    pub fn set_errors(
        &mut self,
        errors: FieldProblems,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.errors = errors;
        self.problem = None;
        self.dates_conflict = false;
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 服务层按字段报回的问题写回表单：认得的字段（人员、截止月份）画在字段下面，其余的写在表单下面。
    pub fn set_issues(
        &mut self,
        issues: hr_domain::Issues,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut errors = FieldProblems::new();
        let mut general = Vec::new();
        for error in issues.errors {
            match error.field {
                Some(FIELD_EMPLOYEE) => errors.push((FIELD_EMPLOYEE, error.message)),
                Some(FIELD_END_MONTH) => errors.push((FIELD_END_MONTH, error.message)),
                Some(FIELD_SEGMENT) => {
                    // 两段重叠不针对某一栏：写在表单下面，两个月份栏一并描红
                    general.push(error.message);
                    self.dates_conflict = true;
                }
                _ => general.push(error.message),
            }
        }
        self.errors = errors;
        self.problem = (!general.is_empty()).then(|| general.join(" "));
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 服务层把这一段当成一个整体拒绝（两段时间重叠……）：说明写在表单下面，两个月份栏描红。
    pub fn set_conflict(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        self.errors.clear();
        self.problem = Some(message);
        self.dates_conflict = true;
        // 光标放到"自"上：多数时候要改的是新一段的起始月份
        let start = self.start.read(cx).input().clone();
        start.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// 不属于这个表单任何一栏的拒绝（这段参保信息已经被别人改掉、作废了……），写在表单最下面。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.errors.clear();
        self.dates_conflict = false;
        self.problem = Some(problem);
        cx.notify();
    }

    fn clear_problems(&mut self, cx: &mut Context<Self>) {
        if !self.errors.is_empty() || self.problem.is_some() || self.dates_conflict {
            self.errors.clear();
            self.problem = None;
            self.dates_conflict = false;
            cx.notify();
        }
    }

    fn month_changed(&mut self, cx: &mut Context<Self>) {
        self.clear_problems(cx);
    }

    /// 光标送到第一个出错的字段上（保存失败后光标正好停在那里，输入框要保持红框）。
    fn focus_first_problem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&(field, _)) = self.errors.first() else {
            return;
        };
        if field == FIELD_EMPLOYEE {
            self.people
                .update(cx, |people, cx| people.focus(window, cx));
            return;
        }
        let state: Entity<InputState> = if field == FIELD_START_MONTH {
            self.start.read(cx).input().clone()
        } else {
            self.end.read(cx).input().clone()
        };
        state.update(cx, |input, cx| input.focus(window, cx));
    }

    /// 某几个字段的出错说明（画在字段下面用）。
    fn error(&self, fields: &[&'static str]) -> Option<String> {
        self.errors
            .iter()
            .find(|(field, _)| fields.contains(field))
            .map(|(_, problem)| problem.clone())
    }

    // --- 界面测试读、填 ---------------------------------------------------------

    /// 选中某个人（界面测试用）；不在下拉里时什么都不动。程序改选中项不发下拉的事件，
    /// 所以这里替界面清掉上一次的提示。
    pub fn select_employee(
        &mut self,
        employee: EmployeeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.options.iter().position(|person| person.id == employee) {
            self.people.update(cx, |people, cx| {
                people.set_selected_index(Some(IndexPath::new(ix)), window, cx)
            });
        }
        self.clear_problems(cx);
    }

    /// 往表单里填一项（界面测试用）：`field` 是校验时用的字段名（起始月份、截止月份、备注），
    /// `kind` / `status` 按存库的文字选。程序填值不发事件，所以这里替界面把"内容改了之后"的事
    /// 走一遍：清掉上一次的提示。
    pub fn fill(
        &mut self,
        field: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let write = |state: &Entity<InputState>, window: &mut Window, cx: &mut Context<Self>| {
            state.update(cx, |input, cx| {
                input.set_value(value.to_string(), window, cx)
            });
        };
        let month_input =
            |state: &Entity<MonthFieldState>, cx: &App| state.read(cx).input().clone();
        match field {
            FIELD_START_MONTH => {
                let state = month_input(&self.start, cx);
                write(&state, window, cx)
            }
            FIELD_END_MONTH => {
                let state = month_input(&self.end, cx);
                write(&state, window, cx)
            }
            "note" => self
                .note
                .update(cx, |note, cx| note.set_value(value, window, cx)),
            "kind" => self.kind.select(value, window, cx),
            "status" => self.status.select(value, window, cx),
            _ => {}
        }
        self.clear_problems(cx);
        cx.notify();
    }

    /// 某个字段此刻的问题说明（界面测试用）。
    pub fn problem_of(&self, field: &'static str) -> Option<String> {
        self.error(&[field])
    }

    /// 写在表单最下面的那条问题（界面测试用）。
    pub fn general_problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 此刻是不是"日期段冲突"的状态：两个月份栏描红（界面测试用）。
    pub fn dates_conflict(&self) -> bool {
        self.dates_conflict
    }

    // --- 字段 -------------------------------------------------------------------

    fn person_field(&self) -> Field {
        let error = self.error(&[FIELD_EMPLOYEE]);
        field()
            .label("人员")
            .required(true)
            .child(
                Select::new(&self.people)
                    .id("se-employee")
                    .placeholder("请选择")
                    .w_full()
                    .h(CONTROL_HEIGHT)
                    .disabled(self.editing.is_some()),
            )
            .when_some(error, |this, error| {
                // 画的时候才取主题色（字段构造函数手里没有 cx）
                this.description_fn(move |_, cx| {
                    widgets::problem_line(problem_id("se-employee"), &error, cx)
                })
            })
    }

    /// 年月栏：属于这一栏的出错说明画在下面；只是因为"和别的段冲突"被拒时说明写在表单下面，这里只描红。
    fn month(
        &self,
        id: &'static str,
        label: &'static str,
        state: &Entity<MonthFieldState>,
        required: bool,
        key: &'static str,
        cx: &App,
    ) -> Field {
        match self.error(&[key]) {
            Some(error) => month_field(id, label, state, required, Some(error.as_str()), cx),
            None if self.dates_conflict => field()
                .label(label)
                .required(required)
                .child(month_control(id, state, true, cx)),
            None => month_field(id, label, state, required, None, cx),
        }
    }
}

impl Render for EnrollmentForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = self.problem.clone();
        let problem = problem.map(|problem| {
            widgets::problem_line("se-form-problem", &problem, cx).into_any_element()
        });
        let form = Form::new()
            .columns(2)
            .child(self.person_field())
            .child(choice_field("se-kind-field", "险种", &self.kind, None))
            .child(
                field()
                    .label("参保状态")
                    .required(true)
                    .child(self.status.control("se-status"))
                    // 三个状态各是什么意思：让人保存之前就看得懂（说明、核对提醒、出错说明画在同一个位置）
                    .description_fn(move |_, cx| {
                        div().v_flex().gap_1().child(widgets::hint_line(
                            hint_id("se-status"),
                            STATUS_HINT,
                            cx,
                        ))
                    }),
            )
            .child(self.month(
                "se-start",
                "自（起始缴费月份）",
                &self.start,
                true,
                FIELD_START_MONTH,
                cx,
            ))
            .child(self.month(
                "se-end",
                "至（截止月份，可不填）",
                &self.end,
                false,
                FIELD_END_MONTH,
                cx,
            ))
            .child(
                field()
                    .label("备注")
                    .child(Textarea::new(&self.note).h(px(76.))),
            );
        div()
            .id("se-form")
            .test_support()
            .v_flex()
            .gap_3()
            .p_4()
            .child(form)
            .child(div().v_flex().gap_2().children(problem))
    }
}

// ---------------------------------------------------------------------------
// 登记收回（欠款块的对话框 `se-recover-form`）
// ---------------------------------------------------------------------------

/// 表单里填好的一笔手工收回（还没交给服务层）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoverDraft {
    /// 登记在哪一个编辑中的工资月份。
    pub month: YearMonth,
    /// 收回的金额，单位"分"（正数）。
    pub amount_cents: i64,
    pub reason: String,
}

/// 欠款块"登记收回…"的对话框内容：登记在哪个月（编辑中的月份下拉）、金额、原因。
///
/// 影响范围在打开它的地方列出（欠款余额块那一行的说明文字）；这里只收集输入、显示就地提示。
/// 服务层会拒"金额超过余额""月份不是编辑中"，被拒时页面把服务层的话写回来。
pub struct RecoverForm {
    /// 编辑中的月份下拉：一项一个月份的显示文字（`YYYY-MM`），新的在前。
    months: Entity<SelectState<Vec<String>>>,
    /// 下拉各项对应的月份，顺序与下拉一致。
    month_values: Vec<YearMonth>,
    amount: Entity<InputState>,
    reason: Entity<InputState>,
    /// 这个人未还的余额（单位"分"）；提示行上写出来，让人登记前先看到。
    balance_cents: i64,
    /// 不属于某一栏的问题（金额超过余额、月份不是编辑中……），写在表单最下面。
    problem: Option<String>,
}

impl RecoverForm {
    /// `open_months` 是此刻编辑中的工资月份（新的在前）；`balance_cents` 是这个人未还的余额。
    pub fn new(
        open_months: &[YearMonth],
        balance_cents: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let month_values: Vec<YearMonth> = open_months.to_vec();
        let labels: Vec<String> = month_values.iter().map(|m| m.display()).collect();
        let months = cx.new(|cx| {
            SelectState::new(
                labels,
                (!month_values.is_empty()).then(|| IndexPath::new(0)),
                window,
                cx,
            )
        });
        let amount = cx.new(|cx| InputState::new(window, cx).placeholder("例如 300.00"));
        let reason =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如：本人交现金（编造的示例）"));
        for state in [&amount, &reason] {
            cx.subscribe_in(state, window, |this, _, event: &InputEvent, _, cx| {
                if content_changed(event) {
                    this.clear_problem(cx);
                }
            })
            .detach();
        }
        Self {
            months,
            month_values,
            amount,
            reason,
            balance_cents,
            problem: None,
        }
    }

    fn clear_problem(&mut self, cx: &mut Context<Self>) {
        if self.problem.is_some() {
            self.problem = None;
            cx.notify();
        }
    }

    /// 读表单：月份（下拉里没选中是没得登记，不会走到保存）、金额（正数）、原因（必填）。
    /// 有问题时返回一句话（画在表单下面），这个对话框的三个栏位少，不值得逐栏拆。
    pub fn read(&self, cx: &App) -> Result<RecoverDraft, String> {
        let month = self
            .months
            .read(cx)
            .selected_index(cx)
            .and_then(|ix| self.month_values.get(ix.row))
            .copied();
        let Some(month) = month else {
            return Err(
                "现在没有编辑中的工资月份，收回没法登记；请先在「工资」里建下一个月份".to_string(),
            );
        };
        let amount_text = self.amount.read(cx).value().trim().to_string();
        if amount_text.is_empty() {
            return Err("请填写收回的金额".to_string());
        }
        let amount = match hr_domain::money::parse_cents(&amount_text) {
            Ok(Some(cents)) => cents,
            Ok(None) => return Err("请填写收回的金额".to_string()),
            Err(error) => return Err(format!("收回的金额：{error}")),
        };
        if amount <= 0 {
            return Err("收回金额要填正数（登记他实际交回来的数）".to_string());
        }
        let reason = self.reason.read(cx).value().trim().to_string();
        if reason.is_empty() {
            return Err("请填写原因，原因会记进操作日志".to_string());
        }
        Ok(RecoverDraft {
            month,
            amount_cents: amount,
            reason,
        })
    }

    /// 写在表单最下面的那条问题（界面测试用）。
    pub fn general_problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 服务层拒绝时写回表单（金额超过余额、月份不是编辑中……）。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// 填一项（界面测试用）：金额、原因。
    pub fn fill(
        &mut self,
        field: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match field {
            "amount" => self.amount.update(cx, |input, cx| {
                input.set_value(value.to_string(), window, cx)
            }),
            "reason" => self.reason.update(cx, |input, cx| {
                input.set_value(value.to_string(), window, cx)
            }),
            _ => {}
        }
        self.clear_problem(cx);
        cx.notify();
    }

    // --- 字段 -------------------------------------------------------------------

    fn balance_line(&self, cx: &App) -> Field {
        field().label("未还余额").child(
            // 只显示不能改：金额是服务层算的，这里只是让人登记前先看到
            div()
                .id("se-recover-balance")
                .test_support()
                .h(CONTROL_HEIGHT)
                .h_flex()
                .items_center()
                .px_2()
                .rounded(px(6.))
                .bg(cx.theme().secondary)
                .text_color(cx.theme().secondary_foreground)
                .child(format_cents(self.balance_cents)),
        )
    }

    fn month_field_control(&self) -> Field {
        field().label("登记在哪一个月").required(true).child(
            Select::new(&self.months)
                .id("se-recover-month")
                .placeholder("请选择编辑中的月份")
                .w_full()
                .h(CONTROL_HEIGHT),
        )
    }
}

impl Render for RecoverForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = self.problem.clone();
        let problem = problem.map(|problem| {
            widgets::problem_line("se-recover-problem", &problem, cx).into_any_element()
        });
        let form = Form::new()
            .columns(2)
            .child(self.balance_line(cx))
            .child(self.month_field_control())
            .child(
                field()
                    .label("收回金额（元）")
                    .required(true)
                    .child(text_input(&self.amount, "se-recover-amount", false, cx)),
            )
            .child(
                field()
                    .label("原因")
                    .required(true)
                    .child(standard_input(&self.reason).id("se-recover-reason")),
            );
        div()
            .id("se-recover-form")
            .test_support()
            .v_flex()
            .gap_3()
            .p_4()
            .child(form)
            .child(div().v_flex().gap_2().children(problem))
    }
}

/// 欠款块"登记收回…"对话框的宽度。
pub const RECOVER_WIDTH: gpui_kit::Pixels = px(560.);
