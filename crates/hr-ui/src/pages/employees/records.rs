//! 员工详情各页签里一条记录的新增 / 修改表单（对话框内容）：劳动合同、教育背景、职称资格、
//! 年度考核、离职信息、内退信息。
//!
//! 离职和内退正常应到「状态变动」办理（那里会同时改状态、留履历）；这里的表单用于补录和更正。
//! 服务层按字段报回的问题就地显示在对应输入项下面。

use gpui_kit::component::form::{Field, Form, field};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, TestSupportExt, Window, div,
};

use hr_app::{
    AppError, Assessment, AssessmentRecord, Contract, ContractRecord, Departure, EarlyRetireRecord,
    EarlyRetirement, Education, EducationRecord, EmployeeDetail, EmployeeId, HrService,
    LeaveRecord, Qualification, QualificationRecord, RecordId,
};
use hr_domain::dates;

use crate::metrics::standard_input;
use crate::support::{
    DateFieldState, FormReader, Pick, date_field, locked_text_field, pick_field, text_field,
};

/// 员工详情页签里的一类记录。界面测试按它指明要新增、修改或作废的是哪一种。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKind {
    Contract,
    Education,
    Qualification,
    Assessment,
    Departure,
    EarlyRetirement,
}

impl RecordKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            RecordKind::Contract => "劳动合同",
            RecordKind::Education => "教育背景",
            RecordKind::Qualification => "职称资格",
            RecordKind::Assessment => "年度考核",
            RecordKind::Departure => "离职信息",
            RecordKind::EarlyRetirement => "内退信息",
        }
    }

    /// 新增时的按钮文字：离职、内退是补录，其余是新增。
    pub(super) fn add_label(self) -> &'static str {
        match self {
            RecordKind::Contract => "新增合同",
            RecordKind::Education => "新增教育背景",
            RecordKind::Qualification => "新增职称资格",
            RecordKind::Assessment => "登记考核",
            RecordKind::Departure => "补录离职信息",
            RecordKind::EarlyRetirement => "补录内退信息",
        }
    }

    /// 种类的英文简称，用来说明文字以外的元素编号。
    pub(super) fn key(self) -> &'static str {
        match self {
            RecordKind::Contract => "contract",
            RecordKind::Education => "education",
            RecordKind::Qualification => "qualification",
            RecordKind::Assessment => "assessment",
            RecordKind::Departure => "departure",
            RecordKind::EarlyRetirement => "early-retirement",
        }
    }

    /// 在员工的详情里找到这一种记录里编号为 `id` 的那一条。
    pub(super) fn find(self, detail: &EmployeeDetail, id: RecordId) -> Option<Current<'_>> {
        match self {
            RecordKind::Contract => detail
                .contracts
                .iter()
                .find(|record| record.id == id)
                .map(Current::Contract),
            RecordKind::Education => detail
                .education
                .iter()
                .find(|record| record.id == id)
                .map(Current::Education),
            RecordKind::Qualification => detail
                .qualifications
                .iter()
                .find(|record| record.id == id)
                .map(Current::Qualification),
            RecordKind::Assessment => detail
                .assessments
                .iter()
                .find(|record| record.id == id)
                .map(Current::Assessment),
            RecordKind::Departure => detail
                .departure
                .as_ref()
                .filter(|record| record.id == id)
                .map(Current::Departure),
            RecordKind::EarlyRetirement => detail
                .early_retirement
                .as_ref()
                .filter(|record| record.id == id)
                .map(Current::EarlyRetirement),
        }
    }

    /// 把表单填好的一条记录交给服务层保存。
    pub(super) fn save(self, record: Record, service: &HrService) -> Result<(), AppError> {
        match record {
            Record::Contract(mut record) => service.save_contract(&mut record),
            Record::Education(mut record) => service.save_education(&mut record),
            Record::Qualification(mut record) => service.save_qualification(&mut record),
            Record::Assessment(mut record) => service.save_assessment(&mut record),
            Record::Departure(mut record) => service.save_departure(&mut record),
            Record::EarlyRetirement(mut record) => service.save_early_retirement(&mut record),
        }
    }

    /// 作废这一种记录里的一条。原因必填，记进操作日志；记录只是打了标记，还留在库里。
    pub(super) fn void(
        self,
        service: &HrService,
        id: RecordId,
        reason: &str,
    ) -> Result<(), AppError> {
        match self {
            RecordKind::Contract => service.void_contract(id, reason),
            RecordKind::Education => service.void_education(id, reason),
            RecordKind::Qualification => service.void_qualification(id, reason),
            RecordKind::Assessment => service.void_assessment(id, reason),
            RecordKind::Departure => service.void_departure(id, reason),
            RecordKind::EarlyRetirement => service.void_early_retirement(id, reason),
        }
    }

    /// 作废之后会怎样：二次确认对话框里逐条列出。第一条是最要紧的话（见 `support::impact_block`）。
    pub(super) fn void_impact(self, what: &str) -> Vec<String> {
        vec![
            "作废撤不回来：确属误作废时，只能重新补录这条记录，或者从作废之前的备份恢复。"
                .to_string(),
            format!(
                "作废后，这条记录（{what}）不再显示在这名员工的档案里，相关统计和提醒随之变化。"
            ),
            "记录仍保留在数据库里，只是打了作废标记，不会被物理删除。".to_string(),
            "这次作废（含原因）会记进操作日志。".to_string(),
        ]
    }

    /// 补录用的表单（离职、内退）上方的一句说明；其余没有。
    fn note(self) -> Option<&'static str> {
        match self {
            RecordKind::Departure => Some(
                "离职正常应到「状态变动」办理，那里会同时改在岗状态并留下履历。这里只用于补录或更正离职信息。",
            ),
            RecordKind::EarlyRetirement => Some(
                "内退正常应到「状态变动」办理，那里会同时改在岗状态并留下履历。这里只用于补录或更正内退信息。",
            ),
            _ => None,
        }
    }
}

/// 表单要用的各个下拉的选项：编码和名称。
#[derive(Default)]
pub(super) struct RecordOptions {
    pub contract_types: Vec<(String, String)>,
    pub education_modes: Vec<(String, String)>,
    pub education_levels: Vec<(String, String)>,
    pub degrees: Vec<(String, String)>,
    pub qualification_kinds: Vec<(String, String)>,
    pub title_levels: Vec<(String, String)>,
    pub assessment_grades: Vec<(String, String)>,
    pub departure_reasons: Vec<(String, String)>,
}

/// 正在修改的那一条（取自员工的详情）；新增时是 `None`。
pub(super) enum Current<'a> {
    Contract(&'a ContractRecord),
    Education(&'a EducationRecord),
    Qualification(&'a QualificationRecord),
    Assessment(&'a AssessmentRecord),
    Departure(&'a LeaveRecord),
    EarlyRetirement(&'a EarlyRetireRecord),
}

/// 表单填好的一条记录，已经带上员工的编号和（修改时的）记录编号。
pub(super) enum Record {
    Contract(Box<Contract>),
    Education(Box<Education>),
    Qualification(Box<Qualification>),
    Assessment(Box<Assessment>),
    Departure(Box<Departure>),
    EarlyRetirement(Box<EarlyRetirement>),
}

/// 按种类分的输入项。
enum Fields {
    Contract {
        contract_type: Pick,
        start_on: Entity<DateFieldState>,
        end_on: Entity<DateFieldState>,
    },
    Education {
        mode: Pick,
        level: Pick,
        degree: Pick,
        school: Entity<InputState>,
        major: Entity<InputState>,
    },
    Qualification {
        kind: Pick,
        level: Pick,
        name: Entity<InputState>,
        obtained_on: Entity<DateFieldState>,
        expiry_on: Entity<DateFieldState>,
    },
    Assessment {
        year: Entity<InputState>,
        grade: Pick,
    },
    Departure {
        leave_on: Entity<DateFieldState>,
        reason: Pick,
        severance_amount: Entity<InputState>,
        severance_note: Entity<InputState>,
    },
    EarlyRetirement {
        start_on: Entity<DateFieldState>,
        allowance_before: Entity<InputState>,
        allowance_after: Entity<InputState>,
    },
}

/// 一条记录的新增 / 修改表单。
pub(super) struct RecordForm {
    employee: EmployeeId,
    /// 正在修改的记录的编号；新增时是 0。
    id: RecordId,
    /// 合同是第几次签订（0 是首次）；修改时原样带回去，新增时由服务层接在已有合同后面。
    seq: u32,
    fields: Fields,
    /// 服务层按字段报回的问题。
    issues: Option<hr_domain::Issues>,
    /// 界面自己查出来的问题（日期、金额写得认不出来）。
    local_errors: Vec<(&'static str, String)>,
    /// 不属于某个字段的问题。
    problem: Option<String>,
}

impl RecordForm {
    pub(super) fn new(
        kind: RecordKind,
        employee: EmployeeId,
        current: Option<Current<'_>>,
        options: &RecordOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (id, seq, fields) = match current {
            Some(Current::Contract(record)) => (
                record.id,
                record.seq,
                Fields::Contract {
                    contract_type: Pick::new(
                        &options.contract_types,
                        Some(&record.contract_type_code),
                        window,
                        cx,
                    ),
                    start_on: Self::date_state(&record.start_on, "YYYY-MM-DD", window, cx),
                    end_on: Self::date_state(
                        record.end_on.as_deref().unwrap_or_default(),
                        "无固定期限合同留空",
                        window,
                        cx,
                    ),
                },
            ),
            Some(Current::Education(record)) => (
                record.id,
                0,
                Fields::Education {
                    mode: Pick::new(
                        &options.education_modes,
                        Some(&record.kind_code),
                        window,
                        cx,
                    ),
                    level: Pick::new(
                        &options.education_levels,
                        record.level_code.as_deref(),
                        window,
                        cx,
                    ),
                    degree: Pick::new(&options.degrees, record.degree_code.as_deref(), window, cx),
                    school: Self::text_state(&record.school, "", window, cx),
                    major: Self::text_state(&record.major, "", window, cx),
                },
            ),
            Some(Current::Qualification(record)) => (
                record.id,
                0,
                Fields::Qualification {
                    kind: Pick::new(
                        &options.qualification_kinds,
                        Some(&record.kind_code),
                        window,
                        cx,
                    ),
                    level: Pick::new(
                        &options.title_levels,
                        record.level_code.as_deref(),
                        window,
                        cx,
                    ),
                    name: Self::text_state(&record.name, "", window, cx),
                    obtained_on: Self::date_state(&record.obtained_on, "YYYY-MM-DD", window, cx),
                    expiry_on: Self::date_state(&record.expiry_on, "没有有效期就留空", window, cx),
                },
            ),
            Some(Current::Assessment(record)) => (
                record.id,
                0,
                Fields::Assessment {
                    year: Self::text_state(&record.year.to_string(), "", window, cx),
                    grade: Pick::new(
                        &options.assessment_grades,
                        Some(&record.grade_code),
                        window,
                        cx,
                    ),
                },
            ),
            Some(Current::Departure(record)) => (
                record.id,
                0,
                Fields::Departure {
                    leave_on: Self::date_state(&record.leave_on, "YYYY-MM-DD", window, cx),
                    reason: Pick::new(
                        &options.departure_reasons,
                        Some(&record.reason_code),
                        window,
                        cx,
                    ),
                    severance_amount: Self::text_state(
                        &money_text(record.severance_amount_cents),
                        "没有补偿就留空",
                        window,
                        cx,
                    ),
                    severance_note: Self::text_state(&record.severance_note, "", window, cx),
                },
            ),
            Some(Current::EarlyRetirement(record)) => (
                record.id,
                0,
                Fields::EarlyRetirement {
                    start_on: Self::date_state(&record.start_on, "YYYY-MM-DD", window, cx),
                    allowance_before: Self::text_state(
                        &money_text(record.allowance_before_tax_cents),
                        "元 / 月",
                        window,
                        cx,
                    ),
                    allowance_after: Self::text_state(
                        &money_text(record.allowance_after_tax_cents),
                        "元 / 月",
                        window,
                        cx,
                    ),
                },
            ),
            None => (RecordId(0), 0, Self::blank(kind, options, window, cx)),
        };

        // 任何一项一改，上一次的问题提示就该消失
        for state in text_states(&fields, cx) {
            cx.subscribe_in(&state, window, |this, _, event: &InputEvent, _, cx| {
                // 只认内容改动：光标移进、移出不清提示（见 support::content_changed）
                if crate::support::content_changed(event) {
                    this.clear_problems(cx);
                }
            })
            .detach();
        }
        Self {
            employee,
            id,
            seq,
            fields,
            issues: None,
            local_errors: Vec::new(),
            problem: None,
        }
    }

    /// 一个带初始文字的输入框。
    fn text_state(
        value: &str,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<InputState> {
        cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(value.to_string())
                .placeholder(placeholder)
        })
    }

    /// 一个带初始文字的日期栏状态（输入框 + 日历选择）。
    fn date_state(
        value: &str,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<DateFieldState> {
        let input = Self::text_state(value, placeholder, window, cx);
        cx.new(|_| DateFieldState::wrap(input))
    }

    /// 新增时的空白表单：下拉停在第一个选项上，日期默认今天。
    fn blank(
        kind: RecordKind,
        options: &RecordOptions,
        window: &mut Window,
        cx: &mut App,
    ) -> Fields {
        let today = hr_domain::clock::today();
        let today_text = dates::format_day(today);
        let first = |list: &[(String, String)]| list.first().map(|(code, _)| code.clone());
        // 输入框和下拉都要用窗口和上下文：这里用函数而不是闭包，免得谁一直占着它们
        let text = Self::text_state;
        let date = Self::date_state;
        match kind {
            RecordKind::Contract => Fields::Contract {
                contract_type: Pick::new(
                    &options.contract_types,
                    first(&options.contract_types).as_deref(),
                    window,
                    cx,
                ),
                start_on: date(&today_text, "YYYY-MM-DD", window, cx),
                end_on: date("", "无固定期限合同留空", window, cx),
            },
            RecordKind::Education => Fields::Education {
                mode: Pick::new(
                    &options.education_modes,
                    first(&options.education_modes).as_deref(),
                    window,
                    cx,
                ),
                level: Pick::new(&options.education_levels, None, window, cx),
                degree: Pick::new(&options.degrees, None, window, cx),
                school: text("", "", window, cx),
                major: text("", "", window, cx),
            },
            RecordKind::Qualification => Fields::Qualification {
                kind: Pick::new(
                    &options.qualification_kinds,
                    first(&options.qualification_kinds).as_deref(),
                    window,
                    cx,
                ),
                level: Pick::new(&options.title_levels, None, window, cx),
                name: text("", "", window, cx),
                obtained_on: date("", "YYYY-MM-DD", window, cx),
                expiry_on: date("", "没有有效期就留空", window, cx),
            },
            RecordKind::Assessment => Fields::Assessment {
                year: text(&today.year().to_string(), "四位数的年份", window, cx),
                grade: Pick::new(
                    &options.assessment_grades,
                    first(&options.assessment_grades).as_deref(),
                    window,
                    cx,
                ),
            },
            RecordKind::Departure => Fields::Departure {
                leave_on: date(&today_text, "YYYY-MM-DD", window, cx),
                reason: Pick::new(
                    &options.departure_reasons,
                    first(&options.departure_reasons).as_deref(),
                    window,
                    cx,
                ),
                severance_amount: text("", "没有补偿就留空", window, cx),
                severance_note: text("", "", window, cx),
            },
            RecordKind::EarlyRetirement => Fields::EarlyRetirement {
                start_on: date(&today_text, "YYYY-MM-DD", window, cx),
                allowance_before: text("", "元 / 月", window, cx),
                allowance_after: text("", "元 / 月", window, cx),
            },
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
        fn write(state: &Entity<InputState>, value: &str, window: &mut Window, cx: &mut App) {
            state.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        match &self.fields {
            Fields::Contract {
                contract_type,
                start_on,
                end_on,
            } => match field {
                "contract_type" => contract_type.select(value, window, cx),
                "start_date" => write(&start_on.read(cx).input().clone(), value, window, cx),
                "contract_end" => write(&end_on.read(cx).input().clone(), value, window, cx),
                _ => {}
            },
            Fields::Education {
                mode,
                level,
                degree,
                school,
                major,
            } => match field {
                "kind" => mode.select(value, window, cx),
                "level" => level.select(value, window, cx),
                "degree" => degree.select(value, window, cx),
                "school" => write(school, value, window, cx),
                "major" => write(major, value, window, cx),
                _ => {}
            },
            Fields::Qualification {
                kind,
                level,
                name,
                obtained_on,
                expiry_on,
            } => match field {
                "kind" => kind.select(value, window, cx),
                "level" => level.select(value, window, cx),
                "name" => write(name, value, window, cx),
                "obtained_date" => write(&obtained_on.read(cx).input().clone(), value, window, cx),
                "expiry_date" => write(&expiry_on.read(cx).input().clone(), value, window, cx),
                _ => {}
            },
            Fields::Assessment { year, grade } => match field {
                "year" => write(year, value, window, cx),
                "grade_code" => grade.select(value, window, cx),
                _ => {}
            },
            Fields::Departure {
                leave_on,
                reason,
                severance_amount,
                severance_note,
            } => match field {
                "leave_date" => write(&leave_on.read(cx).input().clone(), value, window, cx),
                "reason" => reason.select(value, window, cx),
                "severance_amount_cents" => write(severance_amount, value, window, cx),
                "severance_note" => write(severance_note, value, window, cx),
                _ => {}
            },
            Fields::EarlyRetirement {
                start_on,
                allowance_before,
                allowance_after,
            } => match field {
                "start_date" => write(&start_on.read(cx).input().clone(), value, window, cx),
                "allowance_before_tax_cents" => write(allowance_before, value, window, cx),
                "allowance_after_tax_cents" => write(allowance_after, value, window, cx),
                _ => {}
            },
        }
        // 和使用者亲手改动一样：一改，上一次的提示就消失
        self.clear_problems(cx);
    }

    /// 某个字段此刻的问题说明（界面测试用）。
    pub(super) fn problem_of(&self, field: &'static str) -> Option<String> {
        self.error(&[field])
    }

    /// 不属于某个字段的那条问题（界面测试用）。
    pub(super) fn general_problem(&self) -> Option<String> {
        self.problem.clone()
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

    /// 表单里填的内容。日期或金额写得认不出来时返回那些字段的问题。
    pub(super) fn record(&self, cx: &App) -> Result<Record, Vec<(&'static str, String)>> {
        let mut reader = FormReader::new(cx);
        let id = self.id;
        let employee_id = self.employee;
        let record = match &self.fields {
            Fields::Contract {
                contract_type,
                start_on,
                end_on,
            } => Record::Contract(Box::new(Contract {
                id,
                employee_id,
                seq: self.seq,
                contract_type: contract_type.value(cx).unwrap_or_default(),
                start_date: reader.required_day(
                    start_on.read(cx).input(),
                    "start_date",
                    "开始日期",
                ),
                end_date: reader.day(end_on.read(cx).input(), "contract_end", "结束日期"),
                voided: false,
            })),
            Fields::Education {
                mode,
                level,
                degree,
                school,
                major,
            } => Record::Education(Box::new(Education {
                id,
                employee_id,
                kind: mode.value(cx).unwrap_or_default(),
                level: level.value(cx),
                degree: degree.value(cx),
                school: reader.text(school),
                major: reader.text(major),
                voided: false,
            })),
            Fields::Qualification {
                kind,
                level,
                name,
                obtained_on,
                expiry_on,
            } => Record::Qualification(Box::new(Qualification {
                id,
                employee_id,
                kind: kind.value(cx).unwrap_or_default(),
                name: reader.text(name),
                level: level.value(cx),
                obtained_date: reader.day(
                    obtained_on.read(cx).input(),
                    "obtained_date",
                    "取得时间",
                ),
                expiry_date: reader.day(expiry_on.read(cx).input(), "expiry_date", "有效期"),
                voided: false,
            })),
            Fields::Assessment { year, grade } => Record::Assessment(Box::new(Assessment {
                id,
                employee_id,
                year: reader.required_year(year, "year", "年度"),
                grade_code: grade.value(cx).unwrap_or_default(),
                voided: false,
            })),
            Fields::Departure {
                leave_on,
                reason,
                severance_amount,
                severance_note,
            } => Record::Departure(Box::new(Departure {
                id,
                employee_id,
                leave_date: reader.required_day(
                    leave_on.read(cx).input(),
                    "leave_date",
                    "离职日期",
                ),
                reason: reason.value(cx).unwrap_or_default(),
                severance_note: reader.text(severance_note),
                severance_amount_cents: reader.cents(
                    severance_amount,
                    "severance_amount_cents",
                    "经济补偿",
                ),
                voided: false,
            })),
            Fields::EarlyRetirement {
                start_on,
                allowance_before,
                allowance_after,
            } => Record::EarlyRetirement(Box::new(EarlyRetirement {
                id,
                employee_id,
                start_date: reader.required_day(
                    start_on.read(cx).input(),
                    "start_date",
                    "开始日期",
                ),
                allowance_before_tax_cents: reader.cents(
                    allowance_before,
                    "allowance_before_tax_cents",
                    "内退月生活费（税前）",
                ),
                allowance_after_tax_cents: reader.cents(
                    allowance_after,
                    "allowance_after_tax_cents",
                    "内退月生活费（税后）",
                ),
                voided: false,
            })),
        };
        if reader.errors.is_empty() {
            Ok(record)
        } else {
            Err(reader.errors)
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

    fn pick(
        &self,
        id: &'static str,
        label: &'static str,
        pick: &Pick,
        required: bool,
        fields: &[&'static str],
    ) -> Field {
        pick_field(
            id,
            label,
            pick,
            required,
            false,
            self.error(fields).as_deref(),
        )
    }

    fn render_contract(&self, fields: &Fields, cx: &App) -> AnyElement {
        let Fields::Contract {
            contract_type,
            start_on,
            end_on,
        } = fields
        else {
            return div().into_any_element();
        };
        Form::new()
            .columns(2)
            .child(
                self.pick(
                    "rec-contract-type",
                    "合同类型",
                    contract_type,
                    true,
                    &["contract_type"],
                )
                .col_span(2),
            )
            .child(self.date(
                "rec-start-on",
                "开始日期",
                start_on,
                true,
                &["start_date"],
                cx,
            ))
            .child(self.date(
                "rec-end-on",
                "结束日期",
                end_on,
                false,
                &["contract_end"],
                cx,
            ))
            .into_any_element()
    }

    fn render_education(&self, fields: &Fields, cx: &App) -> AnyElement {
        let Fields::Education {
            mode,
            level,
            degree,
            school,
            major,
        } = fields
        else {
            return div().into_any_element();
        };
        Form::new()
            .columns(2)
            .child(self.pick("rec-mode", "教育形式", mode, true, &["kind"]))
            .child(self.pick("rec-level", "学历", level, false, &["level"]))
            .child(self.pick("rec-degree", "学位", degree, false, &["degree"]))
            .child(self.text("rec-school", "学校", school, false, &["school"], cx))
            .child(self.text("rec-major", "专业", major, false, &["major"], cx))
            .into_any_element()
    }

    fn render_qualification(&self, fields: &Fields, cx: &App) -> AnyElement {
        let Fields::Qualification {
            kind,
            level,
            name,
            obtained_on,
            expiry_on,
        } = fields
        else {
            return div().into_any_element();
        };
        Form::new()
            .columns(2)
            .child(self.pick("rec-kind", "类别", kind, true, &["kind"]))
            .child(self.pick("rec-title-level", "级别", level, false, &["level"]))
            .child(
                self.text("rec-name", "名称", name, true, &["name"], cx)
                    .col_span(2),
            )
            .child(self.date(
                "rec-obtained-on",
                "取得时间",
                obtained_on,
                false,
                &["obtained_date"],
                cx,
            ))
            .child(self.date(
                "rec-expiry-on",
                "有效期至",
                expiry_on,
                false,
                &["expiry_date"],
                cx,
            ))
            .into_any_element()
    }

    fn render_assessment(&self, fields: &Fields, cx: &App) -> AnyElement {
        let Fields::Assessment { year, grade } = fields else {
            return div().into_any_element();
        };
        Form::new()
            .columns(2)
            .child(self.text("rec-year", "年度", year, true, &["year"], cx))
            .child(self.pick("rec-grade", "考核等次", grade, true, &["grade_code"]))
            .into_any_element()
    }

    fn render_departure(&self, fields: &Fields, cx: &App) -> AnyElement {
        let Fields::Departure {
            leave_on,
            reason,
            severance_amount,
            severance_note,
        } = fields
        else {
            return div().into_any_element();
        };
        Form::new()
            .columns(2)
            .child(self.date(
                "rec-leave-on",
                "离职日期",
                leave_on,
                true,
                &["leave_date"],
                cx,
            ))
            .child(self.pick("rec-reason", "离职原因", reason, true, &["reason"]))
            .child(self.text(
                "rec-severance-amount",
                "经济补偿（元）",
                severance_amount,
                false,
                &["severance_amount_cents"],
                cx,
            ))
            .child(self.text(
                "rec-severance-note",
                "补偿说明",
                severance_note,
                false,
                &[],
                cx,
            ))
            .into_any_element()
    }

    fn render_early_retirement(&self, fields: &Fields, cx: &App) -> AnyElement {
        let Fields::EarlyRetirement {
            start_on,
            allowance_before,
            allowance_after,
        } = fields
        else {
            return div().into_any_element();
        };
        // WP34：两个金额是"办内退时的标准"，只读——发的时候由系统按月计算，
        // 现在的生活费到「工资 › 薪酬标准」里改，改这里不影响发放
        Form::new()
            .columns(2)
            .child(self.date(
                "rec-early-start-on",
                "开始日期",
                start_on,
                true,
                &["start_date"],
                cx,
            ))
            .child(locked_text_field(
                "rec-allowance-before",
                "办内退时的标准（税前）",
                allowance_before,
                "发的时候由系统按月计算，现行的生活费到「工资 › 薪酬标准」修改",
            ))
            .child(
                field().label("办内退时的标准（税后）").child(
                    standard_input(allowance_after)
                        .readonly(true)
                        .id("rec-allowance-after"),
                ),
            )
            .into_any_element()
    }

    /// 这张表单是哪一种记录（由输入项反推）。
    pub(super) fn kind(&self) -> RecordKind {
        match self.fields {
            Fields::Contract { .. } => RecordKind::Contract,
            Fields::Education { .. } => RecordKind::Education,
            Fields::Qualification { .. } => RecordKind::Qualification,
            Fields::Assessment { .. } => RecordKind::Assessment,
            Fields::Departure { .. } => RecordKind::Departure,
            Fields::EarlyRetirement { .. } => RecordKind::EarlyRetirement,
        }
    }
}

/// 金额（"分"）显示成元；没有登记时是空串。
fn money_text(cents: Option<i64>) -> String {
    cents.map_or_else(String::new, hr_domain::money::format_cents)
}

/// 表单里全部的文字输入框（订阅它们的改动，用来清掉上一次的问题提示）。
/// 日期栏取里面包着的输入框；返回自有实体，免得借用横跨调用方的可改操作。
fn text_states(fields: &Fields, cx: &App) -> Vec<Entity<InputState>> {
    match fields {
        Fields::Contract {
            start_on, end_on, ..
        } => vec![
            start_on.read(cx).input().clone(),
            end_on.read(cx).input().clone(),
        ],
        Fields::Education { school, major, .. } => vec![school.clone(), major.clone()],
        Fields::Qualification {
            name,
            obtained_on,
            expiry_on,
            ..
        } => vec![
            name.clone(),
            obtained_on.read(cx).input().clone(),
            expiry_on.read(cx).input().clone(),
        ],
        Fields::Assessment { year, .. } => vec![year.clone()],
        Fields::Departure {
            leave_on,
            severance_amount,
            severance_note,
            ..
        } => vec![
            leave_on.read(cx).input().clone(),
            severance_amount.clone(),
            severance_note.clone(),
        ],
        Fields::EarlyRetirement {
            start_on,
            allowance_before,
            allowance_after,
        } => vec![
            start_on.read(cx).input().clone(),
            allowance_before.clone(),
            allowance_after.clone(),
        ],
    }
}

impl Render for RecordForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fields = &self.fields;
        let body = match fields {
            Fields::Contract { .. } => self.render_contract(fields, cx),
            Fields::Education { .. } => self.render_education(fields, cx),
            Fields::Qualification { .. } => self.render_qualification(fields, cx),
            Fields::Assessment { .. } => self.render_assessment(fields, cx),
            Fields::Departure { .. } => self.render_departure(fields, cx),
            Fields::EarlyRetirement { .. } => self.render_early_retirement(fields, cx),
        };
        div()
            .id("record-form")
            .test_support()
            .v_flex()
            .gap_3()
            .p_4()
            .when_some(self.kind().note(), |this, note| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(note),
                )
            })
            .child(body)
            .when_some(self.problem.clone(), |this, problem| {
                this.child(div().text_sm().text_color(cx.theme().danger).child(problem))
            })
    }
}
