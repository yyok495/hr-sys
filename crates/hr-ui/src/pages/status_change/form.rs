//! 「状态变动」的办理表单（对话框内容）：办理一次状态变动，或者状态不变、只调整部门、职务、职级、类别。
//!
//! 对话框下半部分始终列出"办理后会变成什么"，确认按钮在右下角；服务层按字段报回的问题就地显示。
//! 离职、内退的附加信息跟着"变动为"出现；退休不用选离职原因；复职（离职、退休→在岗）多出本次入职日期
//! 和复职后的部门、职务、职级、类别。

use gpui_kit::component::form::Form;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::SelectEvent;
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, TestSupportExt, Window, div,
};

use hr_app::{
    DepartmentId, Employee, EmployeeId, EmployeeInput, FieldChange, JobGradeId, PositionId,
    StatusExtra, StatusTarget,
};
use hr_domain::civil::Date;
use hr_domain::dates;
use hr_domain::model::codes;

use crate::support::{
    Choice, DateFieldState, FormReader, Pick, choice_field, date_field, pick_field, text_field,
};
use crate::widgets;

/// 办哪一种：改变在岗状态，还是状态不变只调整几项组织信息。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Status,
    Adjust,
}

impl ChangeKind {
    pub fn title(self) -> &'static str {
        match self {
            ChangeKind::Status => "办理状态变动",
            ChangeKind::Adjust => "调整部门、职务、职级、类别",
        }
    }
}

/// "办理后"说明的最后一条：办完怎么撤、撤的时候注意什么。先说最要紧的那件事（不会自动撤销）。
const IRREVERSIBLE_NOTE: &str = "办完不会自动撤销：办错了，到员工档案的「履历」页签撤销最新的一次变动（要填原因）；之后又办过别的变动的，要先撤销后面的。";

/// 表单填好的一次变动，已经带上生效日期和原因。
pub enum Change {
    Status {
        to: String,
        change_type: Option<String>,
        effective_date: Date,
        reason: String,
        extra: StatusExtra,
    },
    Adjust {
        change_type: String,
        effective_date: Date,
        reason: String,
        change: FieldChange,
    },
}

/// 建表单要的材料。
pub struct ChangeInput<'a> {
    pub kind: ChangeKind,
    pub employee: &'a Employee,
    /// 在岗状态的名称（写进"办理后"的说明）。
    pub status_name: &'a str,
    /// 这个人现在可以变更为哪些状态。
    pub targets: &'a [StatusTarget],
    /// 组织信息的可选项：编号或编码的文字形式，加名称。
    pub departments: &'a [(String, String)],
    pub positions: &'a [(String, String)],
    pub grades: &'a [(String, String)],
    pub categories: &'a [(String, String)],
    /// 离职原因（数据字典）。
    pub departure_reasons: &'a [(String, String)],
    /// 变动类型（数据字典）：编码和名称。
    pub change_types: &'a [(String, String)],
}

/// 状态变动的办理表单。
pub struct ChangeForm {
    pub kind: ChangeKind,
    employee: EmployeeId,
    /// 办理的人的姓名，写进"办理后"的说明。
    person: String,
    /// 办理的人的工号（复职时说明"工号不变"）。
    employee_no: String,
    /// 打开表单时的档案，用来判断调整时哪几项真的改了。
    original: EmployeeInput,
    /// 打开表单时的在岗状态编码：离职、退休的人变回在岗是复职。
    from_status: String,
    status_name: String,
    targets: Vec<StatusTarget>,
    target: Choice,
    change_type: Choice,
    effective_on: Entity<DateFieldState>,
    /// 写进展历的说明。
    note: Entity<InputState>,
    leave_reason: Choice,
    severance_amount: Entity<InputState>,
    severance_note: Entity<InputState>,
    allowance_before: Entity<InputState>,
    allowance_after: Entity<InputState>,
    department: Pick,
    position: Pick,
    job_grade: Pick,
    category: Pick,
    /// 打开表单时四项的名称，和现在选的比较就知道改没改。
    before: [(&'static str, String); 4],
    change_types: Vec<(String, String)>,
    /// 服务层按字段报回的问题。
    issues: Option<hr_domain::Issues>,
    /// 界面自己查出来的问题（日期、金额写得认不出来）。
    local_errors: Vec<(&'static str, String)>,
    /// 不属于某个字段的问题。
    problem: Option<String>,
}

impl ChangeForm {
    pub fn new(material: ChangeInput<'_>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = &material.employee.input;
        let today_text = dates::format_day(hr_domain::clock::today());
        let mut text = |value: &str, placeholder: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_string())
                    .placeholder(placeholder)
            })
        };
        let effective_input = text(&today_text, "YYYY-MM-DD", cx);
        let effective_on = cx.new(|_| DateFieldState::wrap(effective_input));
        let note = text("", "写进展历，可以留空", cx);
        let severance_amount = text("", "没有补偿就留空", cx);
        let severance_note = text("", "", cx);
        let allowance_before = text("", "元 / 月", cx);
        let allowance_after = text("", "元 / 月", cx);

        // 变动为：能去哪些状态由流转表决定；变动类型跟着它变
        let targets: Vec<StatusTarget> = material.targets.to_vec();
        let target_options: Vec<(String, String)> = targets
            .iter()
            .map(|target| (target.to.clone(), target.to_name.clone()))
            .collect();
        let target = Choice::new(
            &target_options,
            targets.first().map(|target| target.to.as_str()),
            window,
            cx,
        );
        let first_types = targets
            .first()
            .map(|target| target.change_types.clone())
            .unwrap_or_default();
        let change_type = Choice::new(&first_types, None, window, cx);
        let leave_reason = Choice::new(material.departure_reasons, None, window, cx);
        let department = Pick::new(
            material.departments,
            input.department_id.map(|id| id.0.to_string()).as_deref(),
            window,
            cx,
        );
        let position = Pick::new(
            material.positions,
            input.position_id.map(|id| id.0.to_string()).as_deref(),
            window,
            cx,
        );
        let job_grade = Pick::new(
            material.grades,
            input.job_grade_id.map(|id| id.0.to_string()).as_deref(),
            window,
            cx,
        );
        let category = Pick::new(
            material.categories,
            input.category_code.as_deref(),
            window,
            cx,
        );
        let before = [
            ("部门", department.name(cx)),
            ("职务", position.name(cx)),
            ("职级", job_grade.name(cx)),
            ("类别", category.name(cx)),
        ];

        cx.subscribe_in(
            target.entity(),
            window,
            |this, _, _: &SelectEvent<Vec<String>>, window, cx| this.on_target_changed(window, cx),
        )
        .detach();
        // 任何一项一改，上一次的问题提示就该消失
        for state in [
            &effective_on.read(cx).input().clone(),
            &note.clone(),
            &severance_amount.clone(),
            &severance_note.clone(),
            &allowance_before.clone(),
            &allowance_after.clone(),
        ] {
            cx.subscribe_in(state, window, |this, _, event: &InputEvent, _, cx| {
                // 只认内容改动：光标移进、移出不清提示（见 support::content_changed）
                if crate::support::content_changed(event) {
                    this.clear_problems(cx);
                }
            })
            .detach();
        }
        Self {
            kind: material.kind,
            employee: material.employee.id,
            person: input.name.clone(),
            employee_no: input.employee_no.clone(),
            original: input.clone(),
            from_status: input.employment_status.clone(),
            status_name: material.status_name.to_string(),
            targets,
            target,
            change_type,
            effective_on,
            note,
            leave_reason,
            severance_amount,
            severance_note,
            allowance_before,
            allowance_after,
            department,
            position,
            job_grade,
            category,
            before,
            change_types: material.change_types.to_vec(),
            issues: None,
            local_errors: Vec::new(),
            problem: None,
        }
    }

    fn clear_problems(&mut self, cx: &mut Context<Self>) {
        if self.issues.is_some() || !self.local_errors.is_empty() || self.problem.is_some() {
            self.issues = None;
            self.local_errors.clear();
            self.problem = None;
            cx.notify();
        }
    }

    /// 服务层按字段报回的问题。
    pub fn set_issues(&mut self, issues: hr_domain::Issues, cx: &mut Context<Self>) {
        self.issues = Some(issues);
        self.local_errors.clear();
        self.problem = None;
        cx.notify();
    }

    /// 界面自己查出来的问题。
    pub fn set_local_errors(
        &mut self,
        errors: Vec<(&'static str, String)>,
        cx: &mut Context<Self>,
    ) {
        self.local_errors = errors;
        self.issues = None;
        self.problem = None;
        cx.notify();
    }

    /// 不属于某个字段的问题。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// 某个字段的问题说明：服务层报的和界面自己查出来的合在一起。
    fn error(&self, fields: &[&'static str]) -> Option<String> {
        self.issues
            .as_ref()
            .and_then(|issues| {
                issues
                    .errors
                    .iter()
                    .find(|error| error.field.is_some_and(|field| fields.contains(&field)))
            })
            .map(|error| error.message.clone())
            .or_else(|| {
                self.local_errors
                    .iter()
                    .find(|(field, _)| fields.contains(field))
                    .map(|(_, message)| message.clone())
            })
    }

    /// "变动为"换人之后：变动类型换成新目标允许的那些（尽量保留原来选的那一种）。
    fn on_target_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.target.code(cx) else {
            return;
        };
        let types: Vec<(String, String)> = self
            .targets
            .iter()
            .find(|target| target.to == to)
            .map(|target| target.change_types.clone())
            .unwrap_or_default();
        let kept = self
            .change_type
            .code(cx)
            .filter(|code| types.iter().any(|(value, _)| value == code));
        let selected = kept.or_else(|| types.first().map(|(code, _)| code.clone()));
        self.change_type
            .replace(&types, selected.as_deref(), window, cx);
        self.clear_problems(cx);
        cx.notify();
    }

    /// 办理的人的编号。
    pub fn employee(&self) -> EmployeeId {
        self.employee
    }

    /// 选中的目标状态是不是离职、内退。
    fn is_leave(&self, cx: &App) -> bool {
        self.target.code(cx).as_deref() == Some(codes::status::LEFT)
    }

    fn is_early_retirement(&self, cx: &App) -> bool {
        self.target.code(cx).as_deref() == Some(codes::status::EARLY_RETIRED)
    }

    /// 选中的目标状态是不是退休：离职原因固定记"退休"，不用选。
    fn is_retire(&self, cx: &App) -> bool {
        self.target.code(cx).as_deref() == Some(codes::status::RETIRED)
    }

    /// 这次变动是不是复职：离职、退休的人变回在岗（使用者 2026-12-21 定：沿用原工号，本公司工龄不连续）。
    fn is_rehire(&self, cx: &App) -> bool {
        let Some(to) = self.target.code(cx) else {
            return false;
        };
        hr_domain::status_flow::is_rehire(&self.from_status, &to)
    }

    /// 对话框的标题：复职单独叫"办理复职"，其余按办的事叫。
    pub fn title(&self) -> &'static str {
        match self.kind {
            ChangeKind::Adjust => ChangeKind::Adjust.title(),
            // 离职、退休的人按默认流转表只有"复职"一个去向；流转表改过、另有去向的仍叫"办理状态变动"
            ChangeKind::Status
                if self.targets.len() == 1
                    && self.targets[0].to == codes::status::ON_DUTY
                    && hr_domain::status_flow::is_departure(&self.from_status) =>
            {
                "办理复职"
            }
            ChangeKind::Status => ChangeKind::Status.title(),
        }
    }

    /// 调整时真正改了的几项；没改的不给值。
    fn field_change(&self, cx: &App) -> FieldChange {
        let original = &self.original;
        let changed = |pick: &Pick, before: Option<i64>| -> Option<i64> {
            let now = pick.value(cx).and_then(|value| value.parse().ok());
            // 改成"（未填）"不算：这一项只能改成别的，不能在这里清空
            (now != before).then_some(now).flatten()
        };
        let category = self.category.value(cx);
        FieldChange {
            department_id: changed(&self.department, original.department_id.map(|id| id.0))
                .map(DepartmentId),
            position_id: changed(&self.position, original.position_id.map(|id| id.0))
                .map(PositionId),
            job_grade_id: changed(&self.job_grade, original.job_grade_id.map(|id| id.0))
                .map(JobGradeId),
            category_code: (category != original.category_code)
                .then_some(category)
                .flatten(),
        }
    }

    /// 调整时登记成哪一种变动：按改动的先后取第一项（部门、职务、职级、类别）。
    fn adjust_change_type(&self, cx: &App) -> Option<&'static str> {
        let change = self.field_change(cx);
        [
            (
                change.department_id.is_some(),
                codes::change_type::DEPARTMENT_CHANGE,
            ),
            (
                change.position_id.is_some(),
                codes::change_type::POSITION_CHANGE,
            ),
            (
                change.job_grade_id.is_some(),
                codes::change_type::GRADE_CHANGE,
            ),
            (
                change.category_code.is_some(),
                codes::change_type::CATEGORY_CHANGE,
            ),
        ]
        .into_iter()
        .find(|(changed, _)| *changed)
        .map(|(_, code)| code)
    }

    /// 表单里填的内容。日期或金额写得认不出来时返回那些字段的问题。
    pub fn input(&self, cx: &App) -> Result<Change, Vec<(&'static str, String)>> {
        let mut reader = FormReader::new(cx);
        let effective_date = reader.required_day(
            self.effective_on.read(cx).input(),
            "effective_date",
            "生效日期",
        );
        let note = reader.text(&self.note);
        let change = match self.kind {
            ChangeKind::Status => {
                let to = self.target.code(cx).unwrap_or_default();
                let extra = if self.is_rehire(cx) {
                    // 复职：带了部门、职务、职级、类别里改过的几项，没改的沿用上次的
                    StatusExtra::Rehire {
                        fields: self.field_change(cx),
                    }
                } else if self.is_retire(cx) {
                    // 退休：离职原因固定记"退休"，服务层登记离职信息
                    StatusExtra::None
                } else if self.is_leave(cx) {
                    StatusExtra::Leave {
                        reason: self.leave_reason.code(cx).unwrap_or_default(),
                        severance_note: reader.text(&self.severance_note),
                        severance_amount_cents: reader.cents(
                            &self.severance_amount,
                            "severance_amount_cents",
                            "经济补偿",
                        ),
                    }
                } else if self.is_early_retirement(cx) {
                    StatusExtra::EarlyRetire {
                        allowance_before_tax_cents: reader.cents(
                            &self.allowance_before,
                            "allowance_before_tax_cents",
                            "内退月生活费（税前）",
                        ),
                        allowance_after_tax_cents: reader.cents(
                            &self.allowance_after,
                            "allowance_after_tax_cents",
                            "内退月生活费（税后）",
                        ),
                    }
                } else {
                    StatusExtra::None
                };
                Change::Status {
                    to,
                    change_type: self.change_type.code(cx),
                    effective_date,
                    reason: note,
                    extra,
                }
            }
            ChangeKind::Adjust => Change::Adjust {
                change_type: self.adjust_change_type(cx).unwrap_or_default().to_string(),
                effective_date,
                reason: note,
                change: self.field_change(cx),
            },
        };
        if reader.errors.is_empty() {
            Ok(change)
        } else {
            Err(reader.errors)
        }
    }

    /// "办理后"的说明，一条一行：会变成什么、同时登记什么、撤不回来。
    pub fn impact(&self, cx: &App) -> Vec<String> {
        let reader = FormReader::new(cx);
        let date = reader.text(self.effective_on.read(cx).input());
        let type_name = |code: &str| {
            self.change_types
                .iter()
                .find(|(value, _)| value == code)
                .map_or_else(|| code.to_string(), |(_, name)| name.clone())
        };
        let mut lines = Vec::new();
        match self.kind {
            ChangeKind::Status => {
                let to_name = self.target.name(cx);
                let date_label = if self.is_rehire(cx) {
                    "本次入职日期"
                } else {
                    "生效日期"
                };
                lines.push(format!(
                    "{}：在岗状态由「{}」变为「{to_name}」。",
                    self.person, self.status_name
                ));
                lines.push(format!(
                    "登记为「{}」，{date_label} {date}。",
                    type_name(&self.change_type.code(cx).unwrap_or_default())
                ));
                // 调整过的组织信息，"由什么变为什么"（调整那一种办法的同一个说法）
                let differences = self.differences(cx);
                if self.is_rehire(cx) {
                    lines.push(format!(
                        "工号不变（{}）；进入本公司时间改为 {date}，本公司工龄从这次入职重新算，最初进入本公司的日期单独保留。",
                        self.employee_no
                    ));
                    if !differences.is_empty() {
                        lines.push(format!("{}：{}。", self.person, differences.join("，")));
                    }
                } else if self.is_retire(cx) {
                    lines.push(
                        "同时登记离职信息：离职原因固定为「退休」。上报的离职人员花名册里照常有这个人，系统里可以按状态单独筛出退休的。".to_string(),
                    );
                } else if self.is_leave(cx) {
                    let amount = reader.text(&self.severance_amount);
                    let compensation = if amount.is_empty() {
                        String::new()
                    } else {
                        format!("，经济补偿 {amount} 元")
                    };
                    lines.push(format!(
                        "同时登记离职信息：离职原因「{}」{compensation}。",
                        self.leave_reason.name(cx)
                    ));
                } else if self.is_early_retirement(cx) {
                    // 没填的写"未登记"，填了的带上单位，拼进同一句话才读得顺
                    let money = |text: String| {
                        if text.is_empty() {
                            "未登记".to_string()
                        } else {
                            format!("{text} 元")
                        }
                    };
                    lines.push(format!(
                        "同时登记内退信息：月生活费（税前）{}、（税后）{}。",
                        money(reader.text(&self.allowance_before)),
                        money(reader.text(&self.allowance_after))
                    ));
                }
            }
            ChangeKind::Adjust => {
                let differences = self.differences(cx);
                if differences.is_empty() {
                    lines.push("还没有改动任何一项：选了和现在不一样的才会登记。".to_string());
                } else {
                    // 和状态变动那一句同一个说法："由什么变为什么"
                    lines.push(format!("{}：{}。", self.person, differences.join("，")));
                    if let Some(code) = self.adjust_change_type(cx) {
                        lines.push(format!("登记为「{}」，生效日期 {date}。", type_name(code)));
                    }
                }
            }
        }
        lines.push(IRREVERSIBLE_NOTE.to_string());
        lines
    }

    /// 部门、职务、职级、类别里和打开表单时不一样的几项：`部门由「财务部」变为「审计部」`。
    fn differences(&self, cx: &App) -> Vec<String> {
        let now = [
            ("部门", self.department.name(cx)),
            ("职务", self.position.name(cx)),
            ("职级", self.job_grade.name(cx)),
            ("类别", self.category.name(cx)),
        ];
        self.before
            .iter()
            .zip(now)
            .filter(|((_, before), (_, now))| before != now)
            .map(|((label, before), (_, now))| format!("{label}由「{before}」变为「{now}」"))
            .collect()
    }

    // --- 界面测试用的入口 -------------------------------------------------------

    /// 往表单里填一项（界面测试用）：`field` 是校验时用的字段名，下拉按编码选中。
    pub fn fill(
        &mut self,
        field: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        fn write(state: &Entity<InputState>, value: &str, window: &mut Window, cx: &mut App) {
            state.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        match field {
            "effective_date" => write(
                &self.effective_on.read(cx).input().clone(),
                value,
                window,
                cx,
            ),
            "note" => write(&self.note, value, window, cx),
            "to" => self.target.select(value, window, cx),
            "change_type" => self.change_type.select(value, window, cx),
            "reason" => self.leave_reason.select(value, window, cx),
            "severance_amount_cents" => write(&self.severance_amount, value, window, cx),
            "severance_note" => write(&self.severance_note, value, window, cx),
            "allowance_before_tax_cents" => write(&self.allowance_before, value, window, cx),
            "allowance_after_tax_cents" => write(&self.allowance_after, value, window, cx),
            "department" => self.department.select(value, window, cx),
            "position" => self.position.select(value, window, cx),
            "job_grade" => self.job_grade.select(value, window, cx),
            "category" => self.category.select(value, window, cx),
            _ => {}
        }
        // 程序改动不会触发下拉的选择事件，这里自己把跟着变的那一项同步一下
        if field == "to" {
            self.on_target_changed(window, cx);
        } else {
            self.clear_problems(cx);
        }
    }

    /// 某个字段此刻的问题说明（界面测试用）。
    pub fn problem_of(&self, field: &'static str) -> Option<String> {
        self.error(&[field])
    }

    /// 不属于某个字段的那条问题（界面测试用）。
    pub fn general_problem(&self) -> Option<String> {
        self.problem.clone()
    }

    fn text(
        &self,
        id: &'static str,
        label: &'static str,
        state: &Entity<InputState>,
        required: bool,
        fields: &[&'static str],
        cx: &App,
    ) -> gpui_kit::component::form::Field {
        text_field(
            id,
            label,
            state,
            required,
            self.error(fields).as_deref(),
            cx,
        )
    }

    /// 日期栏：能直接输入，也能点右边的日历按钮选一个。
    fn date(
        &self,
        id: &'static str,
        label: &'static str,
        state: &Entity<DateFieldState>,
        required: bool,
        fields: &[&'static str],
        cx: &App,
    ) -> gpui_kit::component::form::Field {
        date_field(
            id,
            label,
            state,
            required,
            self.error(fields).as_deref(),
            cx,
        )
    }

    fn pick(
        &self,
        id: &'static str,
        label: &'static str,
        pick: &Pick,
        fields: &[&'static str],
    ) -> gpui_kit::component::form::Field {
        pick_field(id, label, pick, false, false, self.error(fields).as_deref())
    }

    /// "办理状态变动"的输入项。
    fn render_status(&self, cx: &App) -> AnyElement {
        let rehire = self.is_rehire(cx);
        let mut form = Form::new()
            .columns(2)
            .child(choice_field(
                "change-target",
                "变动为",
                &self.target,
                self.error(&["employment_status", "to"]).as_deref(),
            ))
            .child(choice_field(
                "change-type",
                "变动类型",
                &self.change_type,
                self.error(&["change_type"]).as_deref(),
            ))
            // 复职时这个日期是本次入职的日期：进入本公司时间改成它，本公司工龄从它重新算
            .child(self.date(
                "change-effective-on",
                if rehire {
                    "本次入职日期"
                } else {
                    "生效日期"
                },
                &self.effective_on,
                true,
                &["effective_date"],
                cx,
            ))
            .child(self.text("change-note", "说明", &self.note, false, &[], cx));
        if rehire {
            // 复职后的部门、职务、职级、类别：预填上次的，改了的才生效
            form = form
                .child(self.pick(
                    "change-department",
                    "部门",
                    &self.department,
                    &["department_id"],
                ))
                .child(self.pick("change-position", "职务", &self.position, &["position_id"]))
                .child(self.pick(
                    "change-job-grade",
                    "职级",
                    &self.job_grade,
                    &["job_grade_id"],
                ))
                .child(self.pick(
                    "change-category",
                    "类别",
                    &self.category,
                    &["category_code"],
                ));
        } else if self.is_leave(cx) {
            form = form
                .child(choice_field(
                    "change-leave-reason",
                    "离职原因",
                    &self.leave_reason,
                    self.error(&["reason"]).as_deref(),
                ))
                .child(self.text(
                    "change-severance-amount",
                    "经济补偿（元）",
                    &self.severance_amount,
                    false,
                    &["severance_amount_cents"],
                    cx,
                ))
                .child(self.text(
                    "change-severance-note",
                    "补偿说明",
                    &self.severance_note,
                    false,
                    &[],
                    cx,
                ));
        } else if self.is_early_retirement(cx) {
            form = form
                .child(self.text(
                    "change-allowance-before",
                    "内退月生活费（税前，元）",
                    &self.allowance_before,
                    false,
                    &["allowance_before_tax_cents"],
                    cx,
                ))
                .child(self.text(
                    "change-allowance-after",
                    "内退月生活费（税后，元）",
                    &self.allowance_after,
                    false,
                    &["allowance_after_tax_cents"],
                    cx,
                ));
        }
        form.into_any_element()
    }

    /// "调整部门、职务、职级、类别"的输入项。
    fn render_adjust(&self, cx: &App) -> AnyElement {
        Form::new()
            .columns(2)
            .child(self.pick(
                "change-department",
                "部门",
                &self.department,
                &["department_id"],
            ))
            .child(self.pick("change-position", "职务", &self.position, &["position_id"]))
            .child(self.pick(
                "change-job-grade",
                "职级",
                &self.job_grade,
                &["job_grade_id"],
            ))
            .child(self.pick(
                "change-category",
                "类别",
                &self.category,
                &["category_code"],
            ))
            .child(self.date(
                "change-effective-on",
                "生效日期",
                &self.effective_on,
                true,
                &["effective_date"],
                cx,
            ))
            .child(self.text("change-note", "说明", &self.note, false, &[], cx))
            .into_any_element()
    }
}

impl Render for ChangeForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.kind {
            ChangeKind::Status => self.render_status(cx),
            ChangeKind::Adjust => self.render_adjust(cx),
        };
        let theme = cx.theme().clone();
        let impact = self.impact(cx);
        // 最后一条固定是"办完怎么撤"的提示，其余是会变成什么；第一条最要紧，加粗
        let (notes, warning) = impact
            .split_last()
            .map_or((&impact[..], None), |(last, rest)| {
                (rest, Some(last.as_str()))
            });
        let impact = widgets::card(cx)
            .p_3()
            .v_flex()
            .gap_2()
            .child(div().text_sm().font_semibold().child("办理后"))
            .children(notes.iter().enumerate().map(|(ix, line)| {
                div()
                    .text_sm()
                    .when(ix == 0, |line| line.font_semibold())
                    .child(line.clone())
            }))
            .when_some(warning, |card, warning| {
                card.child(widgets::warning_line("change-warning", warning, cx))
            });
        div()
            .id("change-form")
            .test_support()
            .v_flex()
            .gap_4()
            .p_4()
            .child(body)
            .child(impact)
            .when_some(self.problem.clone(), |this, problem| {
                this.child(div().text_sm().text_color(theme.danger).child(problem))
            })
    }
}
