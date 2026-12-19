//! 员工档案的新增 / 修改表单（对话框内容）。
//!
//! 部门、职务、职级、类别、在岗状态这几项修改时不能在这里直接改（要走「状态变动」留履历），
//! 所以修改时它们只读显示，提交时原样带回去。服务层按字段报回的问题就地显示在对应输入项下面。

use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    Styled, TestSupportExt, Window, div,
};

use hr_app::EmployeeInput;
use hr_domain::civil::Date;
use hr_domain::dates::{self, YearMonth};

use crate::support::{
    DateFieldState, FormReader, MonthFieldState, Pick, date_field, month_field, pick_field,
    text_field,
};

/// 表单要用的各个下拉的选项。
pub(super) struct FormOptions {
    /// 性别、民族、政治面貌、证件类型、与紧急联系人的关系、人员类别、在岗状态：编码和名称。
    pub gender: Vec<(String, String)>,
    pub ethnicity: Vec<(String, String)>,
    pub political_status: Vec<(String, String)>,
    pub id_types: Vec<(String, String)>,
    pub relationships: Vec<(String, String)>,
    pub categories: Vec<(String, String)>,
    pub statuses: Vec<(String, String)>,
    /// 单位、部门、职务、职级：编号（文字形式）和名称。
    pub units: Vec<(String, String)>,
    pub departments: Vec<(String, String)>,
    pub positions: Vec<(String, String)>,
    pub grades: Vec<(String, String)>,
}

/// 员工档案的新增 / 修改表单。
pub(super) struct EmployeeForm {
    /// 正在修改的员工的编号；新增时是 0。
    pub(super) id: i64,
    /// 修改时只读的那几项提交时原样带回去，所以留一份打开表单时的值。
    original: EmployeeInput,
    employee_no: Entity<InputState>,
    name: Entity<InputState>,
    gender: Pick,
    ethnicity: Pick,
    native_place: Entity<InputState>,
    birth_date: Entity<DateFieldState>,
    political_status: Pick,
    id_type: Pick,
    id_number: Entity<InputState>,
    work_start_date: Entity<MonthFieldState>,
    group_entry_date: Entity<MonthFieldState>,
    company_entry_date: Entity<DateFieldState>,
    unit: Pick,
    department: Pick,
    position: Pick,
    job_grade: Pick,
    category: Pick,
    status: Pick,
    address: Entity<InputState>,
    emergency_contact_name: Entity<InputState>,
    emergency_contact_relationship: Pick,
    emergency_contact_phone: Entity<InputState>,
    remark: Entity<InputState>,
    /// 服务层按字段报回的问题。
    issues: Option<hr_domain::Issues>,
    /// 界面自己查出来的问题（日期写得认不出来）。
    local_errors: Vec<(&'static str, String)>,
    /// 不属于某个字段的问题。
    problem: Option<String>,
}

/// 下拉里的编号：选项就是数字写成的文字，选中的话一定能解析回编号。
fn id_of(pick: &Pick, cx: &App) -> Option<i64> {
    pick.value(cx).and_then(|value| value.parse().ok())
}

impl EmployeeForm {
    pub(super) fn new(
        employee: &hr_app::Employee,
        options: &FormOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = &employee.input;
        let month_text =
            |value: Option<YearMonth>| value.map_or(String::new(), |month| month.display());
        let day_text = |value: Option<Date>| value.map_or_else(String::new, dates::format_day);
        let mut text = |value: &str, placeholder: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_string())
                    .placeholder(placeholder)
            })
        };
        let employee_no = text(&input.employee_no, "留空则按进入本公司的年份自动生成", cx);
        let name = text(&input.name, "必填", cx);
        let native_place = text(&input.native_place, "省 / 市", cx);
        let birth_input = text(&day_text(input.birth_date), "YYYY-MM-DD", cx);
        let birth_date = cx.new(|_| DateFieldState::wrap(birth_input));
        let id_number = text(&input.id_number, "必填；18 位居民身份证号", cx);
        let work_start_input = text(&month_text(input.work_start_date), "YYYY-MM", cx);
        let work_start_date = cx.new(|_| MonthFieldState::wrap(work_start_input));
        let group_entry_input = text(&month_text(input.group_entry_date), "YYYY-MM", cx);
        let group_entry_date = cx.new(|_| MonthFieldState::wrap(group_entry_input));
        let company_entry_input = text(&day_text(input.company_entry_date), "YYYY-MM-DD", cx);
        let company_entry_date = cx.new(|_| DateFieldState::wrap(company_entry_input));
        let address = text(&input.address, "", cx);
        let emergency_contact_name = text(&input.emergency_contact_name, "姓名", cx);
        let emergency_contact_phone = text(&input.emergency_contact_phone, "", cx);
        let remark = text(&input.remark, "", cx);

        let gender = Pick::new(&options.gender, input.gender.as_deref(), window, cx);
        let ethnicity = Pick::new(&options.ethnicity, input.ethnicity.as_deref(), window, cx);
        let political_status = Pick::new(
            &options.political_status,
            input.political_status.as_deref(),
            window,
            cx,
        );
        let id_type = Pick::new(&options.id_types, input.id_type.as_deref(), window, cx);
        let emergency_contact_relationship = Pick::new(
            &options.relationships,
            input.emergency_contact_relationship.as_deref(),
            window,
            cx,
        );
        let category = Pick::new(
            &options.categories,
            input.category_code.as_deref(),
            window,
            cx,
        );
        let status = Pick::new(
            &options.statuses,
            Some(input.employment_status.as_str()),
            window,
            cx,
        );
        let unit = Pick::new(
            &options.units,
            input.unit_id.map(|id| id.0.to_string()).as_deref(),
            window,
            cx,
        );
        let department = Pick::new(
            &options.departments,
            input.department_id.map(|id| id.0.to_string()).as_deref(),
            window,
            cx,
        );
        let position = Pick::new(
            &options.positions,
            input.position_id.map(|id| id.0.to_string()).as_deref(),
            window,
            cx,
        );
        let job_grade = Pick::new(
            &options.grades,
            input.job_grade_id.map(|id| id.0.to_string()).as_deref(),
            window,
            cx,
        );

        // 任何一项一改，上一次的问题提示就该消失
        for state in [
            &employee_no,
            &name,
            &native_place,
            &birth_date.read(cx).input().clone(),
            &id_number,
            &work_start_date.read(cx).input().clone(),
            &group_entry_date.read(cx).input().clone(),
            &company_entry_date.read(cx).input().clone(),
            &address,
            &emergency_contact_name,
            &emergency_contact_phone,
            &remark,
        ] {
            cx.subscribe_in(state, window, |this, _, _: &InputEvent, _, cx| {
                this.clear_problems(cx);
            })
            .detach();
        }
        Self {
            id: employee.id.0,
            original: input.clone(),
            employee_no,
            name,
            gender,
            ethnicity,
            native_place,
            birth_date,
            political_status,
            id_type,
            id_number,
            work_start_date,
            group_entry_date,
            company_entry_date,
            unit,
            department,
            position,
            job_grade,
            category,
            status,
            address,
            emergency_contact_name,
            emergency_contact_relationship,
            emergency_contact_phone,
            remark,
            issues: None,
            local_errors: Vec::new(),
            problem: None,
        }
    }

    /// 是不是在修改已有的档案：这时几项组织信息只读。
    fn locked(&self) -> bool {
        self.id != 0
    }

    fn clear_problems(&mut self, cx: &mut Context<Self>) {
        if self.issues.is_some() || !self.local_errors.is_empty() || self.problem.is_some() {
            self.issues = None;
            self.local_errors.clear();
            self.problem = None;
            cx.notify();
        }
    }

    /// 表单里填的内容。日期写得认不出来时返回那些字段的问题。
    pub(super) fn input(&self, cx: &App) -> Result<EmployeeInput, Vec<(&'static str, String)>> {
        let mut reader = FormReader::new(cx);
        let birth_date = reader.day(self.birth_date.read(cx).input(), "birth_date", "出生日期");
        let work_start_date = reader.month(
            self.work_start_date.read(cx).input(),
            "work_start_date",
            "参加工作时间",
        );
        let group_entry_date = reader.month(
            self.group_entry_date.read(cx).input(),
            "group_entry_date",
            "进入上级体系时间",
        );
        let company_entry_date = reader.day(
            self.company_entry_date.read(cx).input(),
            "company_entry_date",
            "进入本公司时间",
        );
        if !reader.errors.is_empty() {
            return Err(reader.errors);
        }
        // 修改时只读的几项原样带回去，免得被当成"要变动"而保存不了
        let original = &self.original;
        let (department_id, position_id, job_grade_id, category_code, employment_status) =
            if self.locked() {
                (
                    original.department_id,
                    original.position_id,
                    original.job_grade_id,
                    original.category_code.clone(),
                    original.employment_status.clone(),
                )
            } else {
                (
                    id_of(&self.department, cx).map(hr_app::DepartmentId),
                    id_of(&self.position, cx).map(hr_app::PositionId),
                    id_of(&self.job_grade, cx).map(hr_app::JobGradeId),
                    self.category.value(cx),
                    self.status.value(cx).unwrap_or_default(),
                )
            };
        Ok(EmployeeInput {
            employee_no: reader.text(&self.employee_no),
            unit_id: id_of(&self.unit, cx).map(hr_app::UnitId),
            name: reader.text(&self.name),
            gender: self.gender.value(cx),
            ethnicity: self.ethnicity.value(cx),
            native_place: reader.text(&self.native_place),
            birth_date,
            id_type: self.id_type.value(cx),
            id_number: reader.text(&self.id_number),
            political_status: self.political_status.value(cx),
            work_start_date,
            group_entry_date,
            company_entry_date,
            department_id,
            position_id,
            job_grade_id,
            category_code,
            employment_status,
            address: reader.text(&self.address),
            emergency_contact_name: reader.text(&self.emergency_contact_name),
            emergency_contact_relationship: self.emergency_contact_relationship.value(cx),
            emergency_contact_phone: reader.text(&self.emergency_contact_phone),
            remark: reader.text(&self.remark),
        })
    }

    /// 服务层按字段报回的问题；同时清掉界面自己查出来的那部分。
    pub(super) fn set_issues(&mut self, issues: hr_domain::Issues, cx: &mut Context<Self>) {
        self.issues = Some(issues);
        self.local_errors.clear();
        self.problem = None;
        cx.notify();
    }

    /// 界面自己查出来的问题。
    pub(super) fn set_local_errors(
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
    pub(super) fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// 往表单里填一项（界面测试用）：`field` 是校验时用的字段名，文字字段直接写入，下拉按编码选中。
    pub(super) fn fill(
        &mut self,
        field: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = [
            (&self.employee_no, "employee_no"),
            (&self.name, "name"),
            (&self.native_place, "native_place"),
            (&self.birth_date.read(cx).input().clone(), "birth_date"),
            (&self.id_number, "id_number"),
            (
                &self.work_start_date.read(cx).input().clone(),
                "work_start_date",
            ),
            (
                &self.group_entry_date.read(cx).input().clone(),
                "group_entry_date",
            ),
            (
                &self.company_entry_date.read(cx).input().clone(),
                "company_entry_date",
            ),
            (&self.address, "address"),
            (&self.emergency_contact_name, "emergency_contact_name"),
            (&self.emergency_contact_phone, "emergency_contact_phone"),
            (&self.remark, "remark"),
        ]
        .into_iter()
        .find(|(_, name)| *name == field)
        .map(|(state, _)| state.clone());
        if let Some(state) = text {
            state.update(cx, |input, cx| input.set_value(value, window, cx));
        } else {
            let pick = match field {
                "gender" => &self.gender,
                "ethnicity" => &self.ethnicity,
                "political_status" => &self.political_status,
                "id_type" => &self.id_type,
                "emergency_contact_relationship" => &self.emergency_contact_relationship,
                "unit" => &self.unit,
                "department" | "department_id" => &self.department,
                "position" | "position_id" => &self.position,
                "job_grade" | "job_grade_id" => &self.job_grade,
                "category" | "category_code" => &self.category,
                "employment_status" => &self.status,
                _ => return,
            };
            pick.select(value, window, cx);
        }
        // 和使用者亲手改动一样：一改，上一次的提示就消失
        self.clear_problems(cx);
    }

    /// 某个字段此刻的问题说明（界面测试用）。
    pub(super) fn problem_of(&self, field: &'static str) -> Option<String> {
        self.error(&[field])
    }

    /// 表单里某个字段的当前文字，只认日期和年月栏（界面测试用）。
    pub(super) fn text_of(&self, field: &'static str, cx: &App) -> Option<String> {
        let input = match field {
            "birth_date" => self.birth_date.read(cx).input().clone(),
            "company_entry_date" => self.company_entry_date.read(cx).input().clone(),
            "work_start_date" => self.work_start_date.read(cx).input().clone(),
            "group_entry_date" => self.group_entry_date.read(cx).input().clone(),
            _ => return None,
        };
        Some(input.read(cx).value().trim().to_string())
    }

    /// 不属于某个字段的那条问题（界面测试用）。
    pub(super) fn general_problem(&self) -> Option<String> {
        self.problem.clone()
    }

    /// 某个字段的问题说明：服务层报的（一个字段可能有两个名字）和界面自己查出来的合在一起。
    fn error(&self, fields: &[&'static str]) -> Option<String> {
        let reported = self
            .issues
            .as_ref()
            .and_then(|issues| {
                issues
                    .errors
                    .iter()
                    .find(|error| error.field.is_some_and(|field| fields.contains(&field)))
            })
            .map(|error| error.message.clone());
        reported.or_else(|| {
            self.local_errors
                .iter()
                .find(|(field, _)| fields.contains(field))
                .map(|(_, message)| message.clone())
        })
    }

    fn text(
        &self,
        id: &'static str,
        label: &'static str,
        state: &Entity<InputState>,
        required: bool,
        fields: &[&'static str],
        cx: &App,
    ) -> Field {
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
    ) -> Field {
        date_field(
            id,
            label,
            state,
            required,
            self.error(fields).as_deref(),
            cx,
        )
    }

    /// 年月栏：能直接输入，也能点右边的年历按钮选一个。
    fn month(
        &self,
        id: &'static str,
        label: &'static str,
        state: &Entity<MonthFieldState>,
        required: bool,
        fields: &[&'static str],
        cx: &App,
    ) -> Field {
        month_field(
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
        required: bool,
        locked: bool,
        fields: &[&'static str],
    ) -> Field {
        pick_field(
            id,
            label,
            pick,
            required,
            locked,
            self.error(fields).as_deref(),
        )
    }

    fn section(title: &'static str, cx: &App) -> impl IntoElement {
        div()
            .pt_3()
            .pb_2()
            .text_sm()
            .font_semibold()
            .text_color(cx.theme().muted_foreground)
            .child(title)
    }
}

impl Render for EmployeeForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 修改时这几项只读：要变动请到「状态变动」办理，由系统写履历
        let locked = self.locked();
        let note = div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(
                "部门、职务、职级、人员类别、在岗状态修改时不在这里改：请到「人员信息 › 状态变动」办理，由系统留下履历。",
            );
        let basic = Form::new()
            .columns(3)
            .child(self.text(
                "emp-employee-no",
                "工号",
                &self.employee_no,
                false,
                &["employee_no"],
                cx,
            ))
            .child(self.text("emp-name", "姓名", &self.name, true, &["name"], cx))
            .child(self.pick(
                "emp-gender",
                "性别",
                &self.gender,
                false,
                false,
                &["gender"],
            ))
            .child(self.pick(
                "emp-ethnicity",
                "民族",
                &self.ethnicity,
                false,
                false,
                &["ethnicity"],
            ))
            .child(self.text(
                "emp-native-place",
                "籍贯",
                &self.native_place,
                false,
                &["native_place"],
                cx,
            ))
            .child(self.date(
                "emp-birth-date",
                "出生日期",
                &self.birth_date,
                false,
                &["birth_date"],
                cx,
            ))
            .child(self.pick(
                "emp-id-type",
                "证件类型",
                &self.id_type,
                false,
                false,
                &["id_type"],
            ))
            .child(self.text(
                "emp-id-number",
                "身份证号",
                &self.id_number,
                true,
                &["id_number"],
                cx,
            ))
            .child(self.pick(
                "emp-political-status",
                "政治面貌",
                &self.political_status,
                false,
                false,
                &["political_status"],
            ));
        let dates = Form::new()
            .columns(3)
            .child(self.month(
                "emp-work-start-date",
                "参加工作时间",
                &self.work_start_date,
                false,
                &["work_start_date"],
                cx,
            ))
            .child(self.month(
                "emp-group-entry-date",
                "进入上级体系时间",
                &self.group_entry_date,
                false,
                &["group_entry_date"],
                cx,
            ))
            .child(self.date(
                "emp-company-entry-date",
                "进入本公司时间",
                &self.company_entry_date,
                false,
                &["company_entry_date"],
                cx,
            ));
        let post = Form::new()
            .columns(3)
            .child(self.pick("emp-unit", "单位", &self.unit, false, false, &["unit"]))
            .child(self.pick(
                "emp-department",
                "部门",
                &self.department,
                true,
                locked,
                &["department", "department_id"],
            ))
            .child(self.pick(
                "emp-position",
                "职务",
                &self.position,
                false,
                locked,
                &["position", "position_id"],
            ))
            .child(self.pick(
                "emp-job-grade",
                "职级",
                &self.job_grade,
                false,
                locked,
                &["job_grade", "job_grade_id"],
            ))
            .child(self.pick(
                "emp-category",
                "人员类别",
                &self.category,
                true,
                locked,
                &["category", "category_code"],
            ))
            .child(self.pick(
                "emp-status",
                "在岗状态",
                &self.status,
                true,
                locked,
                &["employment_status"],
            ));
        let contact = Form::new()
            .columns(3)
            .child(
                self.text(
                    "emp-address",
                    "联系地址",
                    &self.address,
                    false,
                    &["address"],
                    cx,
                )
                .col_span(2),
            )
            .child(self.text(
                "emp-emergency-contact-name",
                "紧急联系人",
                &self.emergency_contact_name,
                false,
                &["emergency_contact_name"],
                cx,
            ))
            .child(self.pick(
                "emp-emergency-relationship",
                "与紧急联系人的关系",
                &self.emergency_contact_relationship,
                false,
                false,
                &["emergency_contact_relationship"],
            ))
            .child(self.text(
                "emp-emergency-phone",
                "紧急联系人电话",
                &self.emergency_contact_phone,
                false,
                &["emergency_contact_phone"],
                cx,
            ))
            .child(
                self.text("emp-remark", "备注", &self.remark, false, &["remark"], cx)
                    .col_span(3),
            );
        div()
            .id("employee-form")
            .test_support()
            .v_flex()
            .py_2()
            .pr_2()
            .gap_4()
            .when(locked, |form| form.child(note))
            .child(Self::section("身份", cx))
            .child(basic)
            .child(Self::section("时间", cx))
            .child(dates)
            .child(Self::section("单位与岗位", cx))
            .child(post)
            .child(Self::section("联系", cx))
            .child(contact)
            .when_some(self.problem.clone(), |this, problem| {
                this.child(div().text_sm().text_color(cx.theme().danger).child(problem))
            })
    }
}
