//! 页面要展示的数据结构（查询结果）。
//!
//! 这些结构只描述"界面上显示什么"，由服务层从数据库取数、关联名称、算好之后再交给界面，
//! 界面不再做二次计算。名称类字段（部门、职务、人员类别、在岗状态）放的是显示名称；
//! 敏感字段（身份证号、电话、地址、补偿金额）在这里已经是掩码后的文字，完整号码要单独申请查看并记日志。

use hr_domain::civil::Date;
use hr_domain::model::codes;

/// 领域模型里界面直接用得到的类型。
pub use hr_domain::model::{
    Assessment, ChangeFields, Contract, Department, DepartmentId, Departure, DictItem, DictType,
    DictionaryGroup, EarlyRetirement, Education, Employee, EmployeeId, EmployeeInput,
    EmploymentChange, ItemStatus, JobGrade, JobGradeId, Position, PositionId, Qualification,
    RecordId, RosterKind, Unit, UnitId,
};

/// 劳动合同到期情况的展示口径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractExpiry {
    /// 固定期限合同，`expires_on` 为到期日。
    Fixed { expires_on: String },
    /// 无固定期限。
    OpenEnded,
    /// 固定期限合同只登记了签订时间（从离职花名册导入的历史合同）。
    EndUnknown,
    /// 还没有登记合同。
    NotRecorded,
}

impl ContractExpiry {
    /// 列表里"合同到期"一列显示的文字。
    pub fn display(&self) -> &str {
        match self {
            ContractExpiry::Fixed { expires_on } => expires_on,
            ContractExpiry::OpenEnded => "无固定期限",
            ContractExpiry::EndUnknown => "结束日期未登记",
            ContractExpiry::NotRecorded => "未登记",
        }
    }

    /// 有到期日时的到期日。
    pub fn expires_on(&self) -> Option<Date> {
        let ContractExpiry::Fixed { expires_on } = self else {
            return None;
        };
        match hr_domain::dates::parse_date_text(expires_on) {
            Some(hr_domain::dates::ParsedDate::Day(day)) => Some(day),
            _ => None,
        }
    }
}

/// 员工档案列表里的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmployeeRow {
    pub id: EmployeeId,
    /// 工号。
    pub employee_no: String,
    pub name: String,
    pub department: String,
    pub post: String,
    /// 职级，含通道时形如 `R7（管理）`。
    pub level: String,
    /// 人员类别名称（高管 / 中层 / 员工）。
    pub category: String,
    /// 在岗状态名称（在岗 / 离职 / 内退 / 待岗 / 未正式入职）。
    pub status: String,
    /// 在岗状态的编码，界面按它着色和筛选。
    pub status_code: String,
    /// 进入本公司的日期。
    pub joined_company_on: String,
    pub contract: ContractExpiry,
    pub gender: String,
    /// 截至今天的周岁。
    pub age: Option<u32>,
    /// 工龄，例如 `16年零6个月`。
    pub tenure: String,
    /// 这份档案已经作废（只有勾选了"显示已作废的档案"才会列出来）。
    pub voided: bool,
}

/// 一份员工档案的完整内容：列表那一行加上各页签的明细。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmployeeDetail {
    pub row: EmployeeRow,
    pub ethnicity: String,
    pub native_place: String,
    pub birth_date: String,
    /// 已掩码的身份证号；完整号码要单独申请查看并记日志。
    pub id_number_masked: String,
    pub political_status: String,
    /// 参加工作时间，精确到月（`YYYY-MM`）。
    pub work_start_on: String,
    /// 进入上级体系时间。
    pub system_start_on: String,
    /// 体系内工作时间。
    pub system_tenure: String,
    /// 初次进入本公司的日期；复职过（和现在的"进入本公司时间"不同）时才有值。
    pub first_joined_company_on: Option<String>,
    /// 已掩码的联系地址。
    pub address: String,
    pub emergency_contact_name: String,
    pub emergency_contact_relation: String,
    /// 已掩码的联系电话。
    pub emergency_contact_phone: String,
    pub note: String,
    pub contracts: Vec<ContractRecord>,
    pub education: Vec<EducationRecord>,
    pub qualifications: Vec<QualificationRecord>,
    pub changes: Vec<StatusChangeRecord>,
    pub assessments: Vec<AssessmentRecord>,
    /// 现行一段的离职信息（日期最新的一条）；没有办理过离职时是 `None`。
    pub departure: Option<LeaveRecord>,
    /// 复职前各段的离职记录，日期新的在前；没复职过时是空的。
    pub past_departures: Vec<LeaveRecord>,
    /// 现行一段的内退信息；没有办理过内退时是 `None`。
    pub early_retirement: Option<EarlyRetireRecord>,
    /// 办了内退的人的"现行生活费"：现行薪酬标准的每月金额（WP33 起生活费由薪酬标准维护）。
    /// 没办内退、或还没有现行的一段薪酬标准（升级前办的）时是 `None`。
    pub early_current_cents: Option<i64>,
    /// 办了内退的人的"最近一期实发"：最近一期已封账工资表里算出来的实发；还没有已封账的工资表时是 `None`。
    pub early_last_net_cents: Option<i64>,
    /// 退休年龄类别、法定退休日期和退休计划。
    pub retirement: RetirementView,
}

/// 一段劳动合同。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractRecord {
    pub id: RecordId,
    /// 第几次签订，0 是首次。
    pub seq: u32,
    /// 次序说明，如"首次""第一次续签"。
    pub sequence: String,
    /// 合同类型编码。
    pub contract_type_code: String,
    /// 合同类型名称（固定期限 / 无固定期限 …）。
    pub contract_type: String,
    pub start_on: String,
    /// 无固定期限合同没有终止日。
    pub end_on: Option<String>,
    /// 是否现行合同。
    pub is_current: bool,
    /// 到期情况：`2026-03-14 到期（还有 86 天）`、`已到期 3 天`、`无固定期限`。
    pub expiry_text: String,
}

/// 一条教育背景。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EducationRecord {
    pub id: RecordId,
    pub kind_code: String,
    /// 教育形式名称（全日制 / 在职）。
    pub form: String,
    pub level_code: Option<String>,
    pub degree_code: Option<String>,
    pub education: String,
    pub degree: String,
    pub school: String,
    pub major: String,
}

/// 一条职称或资格证书。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualificationRecord {
    pub id: RecordId,
    pub kind_code: String,
    pub level_code: Option<String>,
    /// 类别名称（职称 / 职业资格）。
    pub category: String,
    pub name: String,
    pub level: String,
    pub obtained_on: String,
    /// 有效期；没有有效期时为空串。
    pub expiry_on: String,
}

/// 一条变动履历。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusChangeRecord {
    pub id: RecordId,
    pub date: String,
    /// 变动类型名称（入职、部门调整、内退 …）。
    pub title: String,
    /// 变动前后的说明，例如 `部门：财务部 → 审计部；状态：在岗 → 待岗`。
    pub description: String,
    pub reason: String,
    pub operator: String,
    /// 已经撤销：内容留着，但不再算数。
    pub voided: bool,
    /// 撤销时填的原因；没撤销过时是空串。
    pub void_reason: String,
    /// 现在能不能撤销：是这个人的最新一条、没撤销过、带编号快照，并且档案没有作废。
    pub can_undo: bool,
    /// 撤销之后会变回什么样（`状态：待岗 → 在岗`），确认框里写明；没有编号快照的记录没有。
    pub undo_description: Option<String>,
}

/// 一条年度考核记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssessmentRecord {
    pub id: RecordId,
    pub year: i16,
    pub grade_code: String,
    /// 考核等次名称，取值来自数据字典。
    pub grade: String,
}

/// 一名员工名下已有的记录数量。作废对话框用它提醒"有履历的人应该办离职，不要作废"。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EmployeeHistoryCount {
    /// 变动履历的条数（含已撤销的）。
    pub changes: usize,
    /// 劳动合同的份数（不含作废的）。
    pub contracts: usize,
    /// 办过离职（含复职前的各段）。
    pub departure: bool,
    /// 办过内退。
    pub early_retirement: bool,
}

impl EmployeeHistoryCount {
    /// 名下有没有任何记录。
    pub fn has_history(&self) -> bool {
        self.changes > 0 || self.contracts > 0 || self.departure || self.early_retirement
    }
}

/// 劳动合同页里的一行：一个人的现行合同和到期情况。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractRow {
    pub id: EmployeeId,
    pub employee_no: String,
    pub name: String,
    pub department: String,
    pub post: String,
    /// 在岗状态名称。
    pub status: String,
    pub status_code: String,
    /// 算不算在职（口径在「在岗状态」字典上）：劳动合同页默认只列这些人。
    pub active: bool,
    /// 现行合同；一份都没登记时是 `None`。
    pub current: Option<ContractRecord>,
    /// 一共登记了几份合同（含已经到期的，不含作废的）。
    pub total: usize,
    /// 要不要进到期提醒、缓急如何；不在提醒范围内时是 `None`。
    pub reminder: Option<hr_domain::contract::ReminderLevel>,
}

/// 离职信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaveRecord {
    pub id: RecordId,
    pub leave_on: String,
    pub reason_code: String,
    pub reason: String,
    pub severance_note: String,
    /// 经济补偿金（"分"），按权限显示；没有登记时是 `None`。
    pub severance_amount_cents: Option<i64>,
}

/// 内退信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlyRetireRecord {
    pub id: RecordId,
    pub start_on: String,
    pub allowance_before_tax_cents: Option<i64>,
    pub allowance_after_tax_cents: Option<i64>,
}

/// 退休年龄表的一行按某个人的出生日期算出来的几个日期（详情显示、退休计划对话框里挑选类别用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetirementOption {
    /// 年龄表里这一行的标识（有编码的是编码，旧格式的行是"性别-岁-月"）。
    pub key: String,
    /// 年龄表里这一行的名称（`男职工`、`女职工（原法定 50 岁）`）。
    pub label: String,
    /// 改革前的法定退休日期。
    pub original_on: Date,
    /// 现行的法定退休日期（含渐进式延迟）。
    pub statutory_on: Date,
    /// 计划退休日期最早可以到这一天（改革前的法定退休日期）。
    pub earliest_on: Date,
    /// 计划退休日期最晚可以到这一天（现行法定退休日期往后 3 年）。
    pub latest_on: Date,
}

/// 要保存的退休计划。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetirementPlan {
    /// 退休年龄类别：年龄表里某一行的标识；`None` 或空串表示没设置（按退休最早的那一类估算）。
    pub category_key: Option<String>,
    /// 计划退休日期；没定时是 `None`。
    pub planned_on: Option<Date>,
    /// 这个日期是哪天和本人确认的。
    pub confirmed_on: Option<Date>,
    pub note: String,
}

/// 详情里的退休信息。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetirementView {
    /// 年龄表里适用于这个人性别（或类别）的各行；表是空的、性别或出生日期没填时是空的，退休日期就都算不出来。
    pub options: Vec<RetirementOption>,
    /// 现在适用的那一行；算不出来时是 `None`。
    pub current: Option<RetirementOption>,
    /// 明确设置了退休年龄类别（库里存的标识在年龄表里找得到）。
    pub category_set: bool,
    /// 类别没设置而同性别有好几行时，是按退休最早的那一行估算的，要提示核对。
    pub estimated: bool,
    /// 计划退休日期和现行法定日期比是提前、按法定还是延迟（`弹性提前` …）；没设计划时是空串。
    pub plan_kind: String,
    pub planned_on: Option<Date>,
    pub confirmed_on: Option<Date>,
    pub note: String,
    /// 提醒用的日期：计划退休日期；没设计划、或者计划日期已经过了人还在职时，是现行法定退休日期。
    pub due_on: Option<Date>,
}

/// 一条到期提醒。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reminder {
    pub employee: EmployeeId,
    pub employee_name: String,
    pub department: String,
    /// 提醒类型编码（数据字典「提醒类型」）。
    pub kind_code: String,
    /// 提醒类型名称（合同到期 / 临近退休 / 资格证到期）。
    pub kind: String,
    /// 这一条提醒说的是什么，例如 `劳动合同 2026-03-14 到期`。
    pub subject: String,
    /// 到期日或退休日期。
    pub due_on: Date,
    /// 还有几天；已经过了的是负数。
    pub days_left: i64,
    /// 已过期 / 紧急 / 即将到期。
    pub level: hr_domain::contract::ReminderLevel,
}

/// 在岗状态的一个编码和名称。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusOption {
    pub code: String,
    pub name: String,
}

/// 状态变动里可以选的一个去向：目标状态和办理它时可以登记的变动类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusTarget {
    pub to: String,
    pub to_name: String,
    /// 可以登记的变动类型，第一个是默认的。
    pub change_types: Vec<(String, String)>,
}

/// 系统参数在界面上的样子：当前生效的值和它的定义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterView {
    pub key: String,
    pub label: String,
    pub description: String,
    pub group: String,
    /// 界面上使用的类型。
    pub kind: &'static hr_domain::params::ParamKind,
    /// 现在生效的值（使用者设过就是设的值，否则是默认值）。
    pub value: String,
    pub default: String,
    /// 使用者有没有改过。
    pub customized: bool,
    pub note: String,
}

/// 一次备份的信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupInfo {
    pub path: std::path::PathBuf,
    pub name: String,
    pub size: u64,
    /// 是手动做的还是程序自动做的。
    pub manual: bool,
}

impl From<&hr_storage::backup::BackupFile> for BackupInfo {
    fn from(file: &hr_storage::backup::BackupFile) -> Self {
        BackupInfo {
            path: file.path.clone(),
            name: file.name.clone(),
            size: file.size,
            manual: file.kind == hr_storage::backup::BackupKind::Manual,
        }
    }
}

/// 合同第几次签订的说法。
pub fn sequence_label(seq: u32) -> String {
    match seq {
        0 => "首次".to_string(),
        1 => "第一次续签".to_string(),
        2 => "第二次续签".to_string(),
        other => format!("第 {other} 次续签"),
    }
}

/// 某个在岗状态是不是"在职类"（在岗、待岗）：详情页据此决定哪些办理按钮可用。
pub fn is_active_status(code: &str) -> bool {
    code == codes::status::ON_DUTY || code == codes::status::STANDBY
}
