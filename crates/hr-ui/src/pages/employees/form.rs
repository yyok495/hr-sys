//! 员工档案的新增 / 修改表单（对话框内容）。
//!
//! 部门、职务、职级、类别、在岗状态这几项修改时不能在这里直接改（要走「状态变动」留履历），
//! 所以修改时它们只读显示，提交时原样带回去。服务层按字段报回的问题就地显示在对应输入项下面。

use gpui_kit::Focusable as _;
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::select::SelectEvent;
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    Styled, TestSupportExt, Window, div,
};

use hr_app::EmployeeInput;
use hr_domain::civil::Date;
use hr_domain::dates::{self, YearMonth};

use super::ocr::FormRecognition;
use crate::support::{
    DateFieldState, FormReader, MonthFieldState, Pick, date_field, locked_text_field, month_field,
    pick_field, text_field,
};
use crate::widgets;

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
    /// 备注可以写好几行。
    remark: Entity<TextareaState>,
    /// 表单里待定的照片：选了新图、清掉，或没动。保存档案时一起写库。
    pub(super) photo: PhotoEdit,
    /// 刚选的图正在后台解码、压缩（手机照片有好几 MB）：这时预览位置写着"正在处理"。
    photo_loading: bool,
    /// 照片区下面的那条红字：这次照片没选成的原因（读不出文件、格式读不了）。
    photo_note: Option<String>,
    /// 现行照片的字节（没有照片是 `None`）；预览显示待定的新图，没有才显示它。
    current_photo: Option<Vec<u8>>,
    /// "识别入职表"：识别中的状态、填进去的项的核对提醒、整体说明（逻辑在 `super::ocr`）。
    pub(super) ocr: FormRecognition,
    /// 服务层按字段报回的问题。
    issues: Option<hr_domain::Issues>,
    /// 界面自己查出来的问题（日期写得认不出来）。
    local_errors: Vec<(&'static str, String)>,
    /// 不属于某个字段的问题。
    problem: Option<String>,
}

/// 表单对照片的待定改动。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) enum PhotoEdit {
    /// 没动照片。
    #[default]
    Untouched,
    /// 选了 / 粘贴了新图：`raw` 是使用者给的原始字节（保存时交给服务层压缩入库），
    /// `preview` 是按入库规则先压好的 JPEG，表单里的预览画它——选好还没保存就看得到效果。
    New { raw: Vec<u8>, preview: Vec<u8> },
    /// 清掉现行照片。
    Cleared,
}

/// 下拉里的编号：选项就是数字写成的文字，选中的话一定能解析回编号。
fn id_of(pick: &Pick, cx: &App) -> Option<i64> {
    pick.value(cx).and_then(|value| value.parse().ok())
}

/// 剪贴板里的第一张图片：截图直接是 PNG 字节，复制的是图片文件就读第一个文件。
/// 读不到时返回给使用者看的那句话。员工照片和入职表照片共用它。
pub(super) fn clipboard_image(cx: &App) -> Result<Vec<u8>, &'static str> {
    let Some(item) = cx.read_from_clipboard() else {
        return Err("剪贴板里没有内容");
    };
    match item.entries().first() {
        // 图片直接用（Windows 平台读成 PNG 字节）
        Some(gpui_kit::ClipboardEntry::Image(image)) => Ok(image.bytes.clone()),
        // 文件路径：读第一张图片文件
        Some(gpui_kit::ClipboardEntry::ExternalPaths(paths)) => paths
            .paths()
            .first()
            .and_then(|path| std::fs::read(path).ok())
            .ok_or("剪贴板里没有图片"),
        _ => Err("剪贴板里没有图片"),
    }
}

impl EmployeeForm {
    pub(super) fn new(
        employee: &hr_app::Employee,
        current_photo: Option<Vec<u8>>,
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
        // 占位文字给个例子，比只写"必填"好懂；必不必填看字段名后面的红星
        let name = text(&input.name, "如：王芳", cx);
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
        // 备注用多行输入框：一行的输入框写不下一段话
        let remark = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(input.remark.clone())
                .placeholder("可以写好几行，回车换行")
        });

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
        )
        .must_choose(window, cx);
        let status = Pick::new(
            &options.statuses,
            Some(input.employment_status.as_str()),
            window,
            cx,
        )
        .must_choose(window, cx);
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
        )
        .must_choose(window, cx);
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

        // 任何一项一改，上一次的问题提示就该消失；识别入职表挂在这一项上的提醒也一起消失
        for (state, field) in [
            (&employee_no, "employee_no"),
            (&name, "name"),
            (&native_place, "native_place"),
            (&birth_date.read(cx).input().clone(), "birth_date"),
            (&id_number, "id_number"),
            (&work_start_date.read(cx).input().clone(), "work_start_date"),
            (
                &group_entry_date.read(cx).input().clone(),
                "group_entry_date",
            ),
            (
                &company_entry_date.read(cx).input().clone(),
                "company_entry_date",
            ),
            (&address, "address"),
            (&emergency_contact_name, "emergency_contact_name"),
            (&emergency_contact_phone, "emergency_contact_phone"),
        ] {
            cx.subscribe_in(state, window, move |this, _, event: &InputEvent, _, cx| {
                // 只认内容改动：光标移进、移出不清提示（见 support::content_changed）
                if crate::support::content_changed(event) {
                    this.clear_problems(cx);
                    this.clear_hint(field, cx);
                }
            })
            .detach();
        }
        // 备注是多行输入框，类型和上面的单行输入框不同，单独订阅
        cx.subscribe_in(&remark, window, |this, _, event: &InputEvent, _, cx| {
            if crate::support::content_changed(event) {
                this.clear_problems(cx);
            }
        })
        .detach();
        // 下拉：使用者选了一项之后，这一项的识别提醒才消失。程序按识别结果选中不发这个事件，
        // 所以刚填进去的提醒不会被自己冲掉
        for (pick, field) in [
            (&gender, "gender"),
            (&ethnicity, "ethnicity"),
            (&political_status, "political_status"),
            (
                &emergency_contact_relationship,
                "emergency_contact_relationship",
            ),
            (&department, "department"),
            (&position, "position"),
            (&category, "category_code"),
            (&status, "employment_status"),
        ] {
            cx.subscribe_in(
                pick.entity(),
                window,
                move |this, _, _: &SelectEvent<Vec<String>>, _, cx| {
                    this.clear_hint(field, cx);
                },
            )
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
            photo: PhotoEdit::Untouched,
            photo_loading: false,
            photo_note: None,
            current_photo,
            ocr: FormRecognition::default(),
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
            remark: self.remark.read(cx).value().trim().to_string(),
            // 初次进入本公司日期和退休计划几项不在这个表单里改：原样带回去（服务层保存时也会从库里的原值补上）
            first_entry_date: original.first_entry_date,
            retirement_category: original.retirement_category.clone(),
            planned_retire_date: original.planned_retire_date,
            retire_plan_confirmed_on: original.retire_plan_confirmed_on,
            retire_plan_note: original.retire_plan_note.clone(),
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

    /// 单行文字和日期栏的输入框；`field` 是校验时用的字段名。
    fn text_state(&self, field: &'static str, cx: &App) -> Option<Entity<InputState>> {
        [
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
        ]
        .into_iter()
        .find(|(_, name)| *name == field)
        .map(|(state, _)| state.clone())
    }

    /// 字段名对应的下拉（校验时用的字段名）。
    pub(super) fn pick_of(&self, field: &'static str) -> Option<&Pick> {
        Some(match field {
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
            _ => return None,
        })
    }

    /// 往表单里填一项（界面测试用）：`field` 是校验时用的字段名，文字字段直接写入，下拉按编码选中。
    pub(super) fn fill(
        &mut self,
        field: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.text_state(field, cx) {
            state.update(cx, |input, cx| input.set_value(value, window, cx));
        } else if let Some(pick) = self.pick_of(field) {
            pick.select(value, window, cx);
        } else if field == "remark" {
            // 备注是多行输入框，类型和单行的不同
            self.remark
                .update(cx, |input, cx| input.set_value(value, window, cx));
        } else {
            return;
        }
        // 和使用者亲手改动一样：一改，上一次的提示和这一项的识别提醒就消失
        self.clear_problems(cx);
        self.clear_hint(field, cx);
    }

    /// 某个字段此刻填的内容（界面测试用）：文字和日期栏是输入框里的文字，下拉是选中项的名称。
    pub(super) fn field_text(&self, field: &'static str, cx: &App) -> Option<String> {
        if let Some(state) = self.text_state(field, cx) {
            return Some(state.read(cx).value().trim().to_string());
        }
        if field == "remark" {
            return Some(self.remark.read(cx).value().trim().to_string());
        }
        self.pick_of(field).map(|pick| pick.name(cx))
    }

    /// 保存没成功时，把光标送到第一个有问题的字段上。
    ///
    /// 这个对话框比窗口高，出错的字段可能在看不见的地方；光标跳过去，对话框会跟着滚到那里，
    /// 不用自己找是哪一项没填对。
    pub(super) fn focus_first_problem(&self, window: &mut Window, cx: &mut Context<Self>) {
        let reported = self
            .issues
            .as_ref()
            .and_then(|issues| issues.errors.iter().find_map(|error| error.field));
        let Some(field) = reported.or_else(|| self.local_errors.first().map(|(field, _)| *field))
        else {
            return;
        };
        let handle = if let Some(state) = self.text_state(field, cx) {
            Some(state.read(cx).focus_handle(cx))
        } else if field == "remark" {
            Some(self.remark.read(cx).focus_handle(cx))
        } else {
            None
        };
        if let Some(handle) = handle {
            handle.focus(window, cx);
        } else if let Some(pick) = self.pick_of(field) {
            pick.focus(window, cx);
        }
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

    /// 字段下面除了出错说明，还可能有一句核对提醒（入职表识别出来、把握不够大的项）；两个都有时出错说明优先。
    fn with_hint(&self, id: &'static str, fields: &[&'static str], field: Field) -> Field {
        match self.hint_of(fields) {
            Some(hint) if self.error(fields).is_none() => {
                // 画的时候才取主题色（字段构造函数手里没有 cx）
                let hint = hint.to_string();
                field.description_fn(move |_, cx| {
                    crate::widgets::hint_line(crate::support::hint_id(id), &hint, cx)
                })
            }
            _ => field,
        }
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
        self.with_hint(
            id,
            fields,
            text_field(
                id,
                label,
                state,
                required,
                self.error(fields).as_deref(),
                cx,
            ),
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
        self.with_hint(
            id,
            fields,
            date_field(
                id,
                label,
                state,
                required,
                self.error(fields).as_deref(),
                cx,
            ),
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
        self.with_hint(
            id,
            fields,
            month_field(
                id,
                label,
                state,
                required,
                self.error(fields).as_deref(),
                cx,
            ),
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
        self.with_hint(
            id,
            fields,
            pick_field(
                id,
                label,
                pick,
                required,
                locked,
                self.error(fields).as_deref(),
            ),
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

    /// 待定照片现在显示的图（都是 JPEG）：选了新图显示压好的预览，清掉显示空，没动显示现行照片。
    pub(super) fn preview_photo(&self) -> Option<Vec<u8>> {
        match &self.photo {
            PhotoEdit::New { preview, .. } => Some(preview.clone()),
            PhotoEdit::Cleared => None,
            PhotoEdit::Untouched => self.current_photo.clone(),
        }
    }

    /// 刚选的照片是不是还在后台处理。
    pub(super) fn photo_loading(&self) -> bool {
        self.photo_loading
    }

    /// 选一张图片文件。对话框是系统的"打开"，选中的文件读出来交给 [`Self::set_new_photo`]；取消什么都不做。
    pub(super) fn pick_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(crate::support::pick_files(false));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            // 读文件放到后台线程：手机照片有好几 MB
            let read = cx
                .background_executor()
                .spawn(async move { std::fs::read(path) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match read {
                Ok(bytes) => this.set_new_photo(bytes, "照片没换成", window, cx),
                Err(error) => {
                    this.photo_note = Some(format!("照片没读出来：{error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 从剪贴板粘贴一张图片（截图、聊天工具里复制过来的照片）。
    pub(super) fn paste_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match clipboard_image(cx) {
            Ok(bytes) => self.set_new_photo(bytes, "粘贴的照片没用上", window, cx),
            Err(message) => {
                self.photo_note = Some(message.to_string());
                cx.notify();
            }
        }
    }

    /// 照片区下面此刻的说明：照片没选成的原因（界面测试用）；没有就是 `None`。
    pub(super) fn photo_note(&self) -> Option<String> {
        self.photo_note.clone()
    }

    /// 把一张图设为"新照片"（选文件、粘贴共用）。解码和压缩放到后台线程，不占界面的线程；
    /// 压出来的是按入库规则生成的 JPEG，和保存后库里那份一样，选好还没保存就看得到。
    /// `failure` 是没成功时那句话的开头。以前预览直接拿原始字节按 JPEG 去画，PNG 文件和
    /// 剪贴板截图（Windows 上读出来就是 PNG）画不出来，只有恰好选的是 JPG 文件才有预览；
    /// 没选成的缘故又写在整个表单的最底下，照片区这里什么都不变，看着就像"选了没反应"。
    pub(super) fn set_new_photo(
        &mut self,
        raw: Vec<u8>,
        failure: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.photo_note = None;
        self.photo_loading = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let prepared = cx
                .background_executor()
                .spawn(async move { hr_app::photo::preview(&raw).map(|preview| (raw, preview)) })
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                // 处理期间点过"清掉 / 不换了"的，这张不作数
                if !this.photo_loading {
                    return;
                }
                this.photo_loading = false;
                match prepared {
                    Ok((raw, preview)) => this.photo = PhotoEdit::New { raw, preview },
                    Err(error) => this.photo_note = Some(format!("{failure}：{error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "清掉照片 / 不换了"：现行照片还在就改成清掉它；本来没有照片（新图是从空选的）就回到没动。
    fn clear_photo(&mut self, cx: &mut Context<Self>) {
        // 还在后台处理的那张不作数了
        self.photo_loading = false;
        self.photo_note = None;
        self.photo = if self.current_photo.is_some() {
            PhotoEdit::Cleared
        } else {
            PhotoEdit::Untouched
        };
        cx.notify();
    }

    /// 照片的预览和操作：96px 的预览图加"选图片 / 粘贴图片 / 清掉"。
    fn render_photo(&self, cx: &Context<Self>) -> gpui_kit::Div {
        let hint = if self.photo_loading {
            "正在处理照片，马上就好…"
        } else {
            match &self.photo {
                PhotoEdit::Untouched if self.current_photo.is_none() => {
                    "还没有照片。可以选一张图片文件，或把截图直接粘贴过来。"
                }
                PhotoEdit::New { .. } => "新照片，保存档案后生效。",
                PhotoEdit::Cleared => "保存档案后就没有照片了。",
                PhotoEdit::Untouched => "现行照片。可以换一张，或保存前清掉。",
            }
        };
        let preview = div()
            .id("employee-photo-preview")
            .test_support()
            .size(gpui_kit::px(96.))
            .rounded(gpui_kit::px(12.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().input)
            .overflow_hidden()
            .when_some(self.preview_photo(), |this, bytes| {
                this.child(gpui_kit::StyledImage::object_fit(
                    gpui_kit::img(std::sync::Arc::new(gpui_kit::Image::from_bytes(
                        gpui_kit::ImageFormat::Jpeg,
                        bytes,
                    )))
                    .size_full(),
                    gpui_kit::ObjectFit::Cover,
                ))
            });
        // 说明那一栏：一句提示；照片没选成时下面再加一行红字。原因写在这里而不是表单最底下——
        // 人正看着这一块，写在最底下根本不知道出了什么事
        let mut notes = div().v_flex().gap_1().child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(hint),
        );
        if let Some(note) = self.photo_note.clone() {
            notes = notes.child(widgets::problem_line("employee-photo-problem", &note, cx));
        }
        div().v_flex().gap_2().child(
            div().h_flex().items_start().gap_2().child(preview).child(
                notes.child(
                    div()
                        .h_flex()
                        .gap_1()
                        .flex_wrap()
                        .child(
                            crate::metrics::inline_button("employee-photo-pick")
                                .label("选图片…")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.pick_photo(window, cx)),
                                ),
                        )
                        .child(
                            crate::metrics::inline_button("employee-photo-paste")
                                .label("粘贴图片")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.paste_photo(window, cx)),
                                ),
                        )
                        .when(self.preview_photo().is_some(), |row| {
                            row.child(
                                crate::metrics::inline_button("employee-photo-clear")
                                    .label(if self.current_photo.is_some() {
                                        "清掉照片"
                                    } else {
                                        "不换了"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.clear_photo(cx))),
                            )
                        }),
                ),
            ),
        )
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
            .child(if locked {
                // 工号保存后不能修改：录错了只能作废后重新登记（服务层也会拒绝）
                self.with_hint(
                    "emp-employee-no",
                    &["employee_no"],
                    locked_text_field(
                        "emp-employee-no",
                        "工号",
                        &self.employee_no,
                        "工号保存后不能修改；确属录错，只能作废后重新登记",
                    ),
                )
            } else {
                self.text(
                    "emp-employee-no",
                    "工号",
                    &self.employee_no,
                    false,
                    &["employee_no"],
                    cx,
                )
            })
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
                gpui_kit::component::form::field()
                    .label("备注")
                    .child(
                        Textarea::new(&self.remark)
                            .h(gpui_kit::px(76.))
                            .when(self.error(&["remark"]).is_some(), |area| {
                                area.border_color(cx.theme().danger)
                            }),
                    )
                    .when_some(self.error(&["remark"]), |this, error| {
                        let error = error.clone();
                        this.description_fn(move |_, cx| {
                            crate::widgets::problem_line("emp-remark-problem", &error, cx)
                        })
                    })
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
            // 识别入职表只在做登记时有：修改档案时内容早就填好了
            .when(!locked, |form| form.child(self.render_ocr(cx)))
            .child(Self::section("照片", cx))
            .child(self.render_photo(cx))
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
