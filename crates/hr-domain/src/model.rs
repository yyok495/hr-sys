//! 领域模型：各张表对应的数据结构和编码常量。
//!
//! 这里只有数据和它们的简单派生方法，不含业务计算（计算在各自主的模块里）。
//! 日期用 [`jiff::civil::Date`]，按月登记的日期用 [`crate::dates::YearMonth`]，金额一律是整数"分"。
//! 新建一条记录、还没存进数据库时，编号填 0，由数据库分配。

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::dates::YearMonth;
use crate::pay_model::PayPolicy;

// 全部的编号类型都从这里定义。派生 serde 是给二期用的：封账快照里要带员工编号、名单编号这些编号，
// 单字段的元组结构序列化成它里面那个整数（一期没有开着 jiff 的 serde 特性，日期另走文本，见 ChangeRef）。
// 路径写成全限定的，别的模块经文件末尾的 `pub(crate) use define_id;` 用它时不必各自 `use serde::..`。
macro_rules! define_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            Hash,
            PartialOrd,
            Ord,
            serde::Serialize,
            serde::Deserialize,
        )]
        pub struct $name(pub i64);

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

define_id! {
    /// 员工主数据的编号。
    EmployeeId
}
define_id! {
    /// 单位的编号。
    UnitId
}
define_id! {
    /// 部门的编号。
    DepartmentId
}
define_id! {
    /// 职务的编号。
    PositionId
}
define_id! {
    /// 职级的编号。
    JobGradeId
}
define_id! {
    /// 从表记录（合同、教育背景、履历等）的编号。
    RecordId
}

/// 基础档案和字典取值的启用状态。停用后不再出现在下拉里，历史数据仍然显示原名称。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    #[default]
    Active,
    Inactive,
}

impl ItemStatus {
    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            ItemStatus::Active => "active",
            ItemStatus::Inactive => "inactive",
        }
    }

    /// 从库里读出来；认不出来按停用处理。
    pub fn parse(text: &str) -> Self {
        match text {
            "active" => ItemStatus::Active,
            _ => ItemStatus::Inactive,
        }
    }

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            ItemStatus::Active => "启用",
            ItemStatus::Inactive => "停用",
        }
    }
}

/// 单位（公司）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub id: UnitId,
    pub code: String,
    pub name: String,
    pub short_name: String,
    pub sort_order: u32,
    pub status: ItemStatus,
}

/// 部门，树形。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Department {
    pub id: DepartmentId,
    pub unit_id: UnitId,
    /// 一级部门的上级为空。
    pub parent_id: Option<DepartmentId>,
    pub code: String,
    pub name: String,
    pub sort_order: u32,
    pub status: ItemStatus,
}

/// 职务。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    pub id: PositionId,
    pub code: String,
    pub name: String,
    pub sort_order: u32,
    pub status: ItemStatus,
}

/// 职级，例如 R7（管理）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobGrade {
    pub id: JobGradeId,
    /// 职级编码，例如 `R7`。
    pub code: String,
    pub name: String,
    /// 职级通道（数据字典「职级通道」的编码），通用职级为空。
    pub track: Option<String>,
    pub sort_order: u32,
    pub status: ItemStatus,
}

/// 数据字典的分组。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictionaryGroup {
    /// 来自现有表格的业务取值，使用者可维护。
    Business,
    /// 国家标准的预置取值。
    NationalStandard,
    /// 系统自己使用的取值，只读。
    SystemBuiltIn,
}

impl DictionaryGroup {
    pub fn label(self) -> &'static str {
        match self {
            DictionaryGroup::Business => "业务字典",
            DictionaryGroup::NationalStandard => "国家标准",
            DictionaryGroup::SystemBuiltIn => "系统内置",
        }
    }

    /// 系统内置的字典只读。
    pub fn read_only(self) -> bool {
        self == DictionaryGroup::SystemBuiltIn
    }

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            DictionaryGroup::Business => "business",
            DictionaryGroup::NationalStandard => "national_standard",
            DictionaryGroup::SystemBuiltIn => "system_builtin",
        }
    }

    /// 从库里读出来；认不出来按业务字典处理。
    pub fn parse(text: &str) -> Self {
        match text {
            "national_standard" => DictionaryGroup::NationalStandard,
            "system_builtin" => DictionaryGroup::SystemBuiltIn,
            _ => DictionaryGroup::Business,
        }
    }
}

/// 一种数据字典（一组取值）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictType {
    /// 字典编码，一经使用不再修改。
    pub code: String,
    pub name: String,
    /// 用途说明，给录入人员看。
    pub usage: String,
    pub group: DictionaryGroup,
}

/// 字典取值上挂的属性。只有需要属性的字典才填（目前是「在岗状态」），其余都是 `None`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemAttrs {
    /// 这个状态的人是否计入在职人数。
    pub counts_as_active: Option<bool>,
    /// 这个状态的人归进哪张名册。
    pub roster: Option<RosterKind>,
    /// 这个状态的人进不进工资表、按哪一种发法（二期）。升级前存下的属性 JSON 没有这一项，
    /// 读出来是 `None`，由 [`crate::pay_model::default_policy`] 按状态编码兜底。
    pub pay: Option<PayPolicy>,
}

/// 数据字典里的一个取值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictItem {
    pub type_code: String,
    /// 取值编码，数据里实际保存的值。
    pub code: String,
    /// 界面上显示的名称。
    pub name: String,
    pub sort_order: u32,
    pub description: String,
    pub enabled: bool,
    pub attrs: ItemAttrs,
    /// 程序依赖的取值（原有在岗状态、系统内置字典的取值）：不能停用，合并时只能作为保留的那一个。
    pub builtin: bool,
    /// 有多少条业务数据在用这个取值（查询时算出来，不入库）。
    pub reference_count: u32,
}

/// 四张花名册。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RosterKind {
    /// 在职人员名册。
    Active,
    /// 离职人员花名册。
    Left,
    /// 内退人员花名册。
    EarlyRetired,
    /// 未正式入职人员花名册。
    NotJoined,
}

impl RosterKind {
    /// 全部名册，按上报习惯排列。
    pub const ALL: [RosterKind; 4] = [
        RosterKind::Active,
        RosterKind::Left,
        RosterKind::EarlyRetired,
        RosterKind::NotJoined,
    ];

    /// 数据字典「名册类型」里的编码。
    pub const fn code(self) -> &'static str {
        match self {
            RosterKind::Active => "active",
            RosterKind::Left => "left",
            RosterKind::EarlyRetired => "early_retired",
            RosterKind::NotJoined => "not_joined",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }

    /// 界面上显示的名称（不带单位名称）。
    pub const fn name(self) -> &'static str {
        match self {
            RosterKind::Active => "在职人员名册",
            RosterKind::Left => "离职人员花名册",
            RosterKind::EarlyRetired => "内退人员花名册",
            RosterKind::NotJoined => "未正式入职人员花名册",
        }
    }
}

/// 员工的业务字段。已存的员工（[`Employee`]）和登记新员工用的是同一组字段。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmployeeInput {
    pub employee_no: String,
    pub unit_id: Option<UnitId>,
    pub name: String,
    /// 数据字典的编码：性别、民族、政治面貌、人员类别、在岗状态、紧急联系人关系。
    pub gender: Option<String>,
    pub ethnicity: Option<String>,
    pub native_place: String,
    pub birth_date: Option<Date>,
    /// 证件类型（数据字典「证件类型」的编码），默认居民身份证。
    pub id_type: Option<String>,
    pub id_number: String,
    pub political_status: Option<String>,
    /// 参加工作时间，月精度。
    pub work_start_date: Option<YearMonth>,
    /// 进入上级体系时间，月精度。
    pub group_entry_date: Option<YearMonth>,
    /// 进入本公司时间，日精度。
    pub company_entry_date: Option<Date>,
    pub department_id: Option<DepartmentId>,
    pub position_id: Option<PositionId>,
    pub job_grade_id: Option<JobGradeId>,
    pub category_code: Option<String>,
    /// 在岗状态（数据字典的编码）。
    pub employment_status: String,
    pub address: String,
    pub emergency_contact_name: String,
    pub emergency_contact_relationship: Option<String>,
    pub emergency_contact_phone: String,
    pub remark: String,
    /// 初次进入本公司的日期。复职时"进入本公司时间"改成最近一次入职的日期（本公司工龄不连续，
    /// 使用者 2026-12-21 定），这一项保持最初的日期。
    pub first_entry_date: Option<Date>,
    /// 退休年龄类别（系统参数「法定退休年龄表」里某一行的编码）。为空表示没有指定，按性别估算。
    pub retirement_category: Option<String>,
    /// 计划退休日期（弹性提前或延迟退休时由使用者登记）；为空表示按法定退休日期。
    pub planned_retire_date: Option<Date>,
    /// 退休计划经职工确认的日期。
    pub retire_plan_confirmed_on: Option<Date>,
    pub retire_plan_note: String,
}

impl EmployeeInput {
    /// 不在登记表单里、由程序维护的几项（初次入职日期、退休计划）。修改档案时从库里的原值带过去，
    /// 不让表单提交上来的空值把它们覆盖掉。
    pub fn keep_program_managed_fields_from(&mut self, stored: &EmployeeInput) {
        self.first_entry_date = stored.first_entry_date;
        self.retirement_category = stored.retirement_category.clone();
        self.planned_retire_date = stored.planned_retire_date;
        self.retire_plan_confirmed_on = stored.retire_plan_confirmed_on;
        self.retire_plan_note = stored.retire_plan_note.clone();
    }
}

/// 员工主数据：保存当前状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Employee {
    pub id: EmployeeId,
    pub input: EmployeeInput,
    /// 作废后仍然留在库里，只是不再出现在各处列表中。
    pub voided: bool,
    pub created_at: String,
    pub updated_at: String,
    pub updated_by: String,
}

impl Employee {
    /// 用业务字段拼一条还没存库的员工记录，时间和操作人由调用方填。
    pub fn new(input: EmployeeInput) -> Self {
        Self {
            id: EmployeeId(0),
            input,
            voided: false,
            created_at: String::new(),
            updated_at: String::new(),
            updated_by: String::new(),
        }
    }

    /// 这名员工的姓名和工号，写日志和提示用。
    pub fn label(&self) -> String {
        format!("{}（{}）", self.input.name, self.input.employee_no)
    }
}

/// 一段劳动合同。逐次登记，续签次数不限。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    pub id: RecordId,
    pub employee_id: EmployeeId,
    /// 第几次签订，0 是首次。
    pub seq: u32,
    /// 合同类型（数据字典「劳动合同类型」的编码）。
    pub contract_type: String,
    pub start_date: Date,
    /// 无固定期限合同没有终止日。
    pub end_date: Option<Date>,
    pub voided: bool,
}

impl Contract {
    /// 没有终止日的合同。固定期限和以完成任务为期限的合同一定有终止日；它们没有终止日，
    /// 说明是从只登记了签订时间的表格导入的历史合同，不能当成无固定期限。
    pub fn is_open_ended(&self) -> bool {
        self.end_date.is_none()
            && !matches!(
                self.contract_type.as_str(),
                codes::contract_type::FIXED | codes::contract_type::TASK_BASED
            )
    }
}

/// 一条教育背景。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Education {
    pub id: RecordId,
    pub employee_id: EmployeeId,
    /// 教育形式（数据字典「教育形式」的编码）。
    pub kind: String,
    /// 学历（数据字典「学历」的编码）。
    pub level: Option<String>,
    /// 学位（数据字典「学位」的编码）。
    pub degree: Option<String>,
    pub school: String,
    pub major: String,
    pub voided: bool,
}

/// 一条职称或职业资格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Qualification {
    pub id: RecordId,
    pub employee_id: EmployeeId,
    /// 类别（数据字典「证书类别」的编码）。
    pub kind: String,
    pub name: String,
    /// 职称级别（数据字典「职称级别」的编码），职业资格可以没有。
    pub level: Option<String>,
    pub obtained_date: Option<Date>,
    /// 证书有效期，没有有效期的为空；到期提醒用它。
    pub expiry_date: Option<Date>,
    pub voided: bool,
}

/// 一次变动前后变动的几项。存库时写成 JSON 文本，这里只放取值的名称（部门名、职务名、状态名）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeFields {
    pub department: Option<String>,
    pub position: Option<String>,
    pub job_grade: Option<String>,
    pub category: Option<String>,
    pub employment_status: Option<String>,
    /// 变动当时的进入本公司日期（`YYYY-MM-DD`）；复职会改它。升级前的履历里没有这一项。
    #[serde(default)]
    pub company_entry_date: Option<String>,
}

/// 变动前后各项的"身份"：编号、ID、日期。和只存名称的 [`ChangeFields`] 相对——
/// 名称查不回原来的部门、职务，撤销变动时要靠这一份把档案恢复到变动前。
/// 日期写成 `YYYY-MM-DD` 文本（不为 jiff 开 serde 特性）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRef {
    pub department_id: Option<i64>,
    pub position_id: Option<i64>,
    pub job_grade_id: Option<i64>,
    pub category_code: Option<String>,
    pub employment_status: String,
    /// 变动当时的进入本公司日期。
    pub company_entry_date: Option<String>,
}

impl ChangeRef {
    /// 从档案的现行字段取一份快照。
    pub fn of(input: &EmployeeInput) -> Self {
        Self {
            department_id: input.department_id.map(|id| id.0),
            position_id: input.position_id.map(|id| id.0),
            job_grade_id: input.job_grade_id.map(|id| id.0),
            category_code: input.category_code.clone(),
            employment_status: input.employment_status.clone(),
            company_entry_date: input.company_entry_date.map(crate::dates::format_day),
        }
    }
}

/// 一条变动履历。登记之后内容不改写；办错了用"撤销"：标成已撤销并把档案恢复到变动前，记录本身留着。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmploymentChange {
    pub id: RecordId,
    pub employee_id: EmployeeId,
    /// 变动类型（数据字典「变动类型」的编码）。
    pub change_type: String,
    pub effective_date: Date,
    pub before: ChangeFields,
    pub after: ChangeFields,
    /// 变动前后的编号、ID 和入职日期，撤销时按它恢复；升级前登记的履历为空，不能撤销。
    pub before_ref: Option<ChangeRef>,
    pub after_ref: Option<ChangeRef>,
    pub reason: String,
    pub operator: String,
    pub created_at: String,
    pub voided: bool,
    pub voided_at: String,
    pub voided_by: String,
    pub void_reason: String,
}

/// 离职信息。复职后再次离职会有第二条，日期最新的那一条是现行的离职记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Departure {
    pub id: RecordId,
    pub employee_id: EmployeeId,
    pub leave_date: Date,
    /// 离职原因（数据字典「离职原因」的编码）。
    pub reason: String,
    pub severance_note: String,
    /// 经济补偿金，单位"分"。
    pub severance_amount_cents: Option<i64>,
    pub voided: bool,
}

/// 一条年度考核，一人一年一条。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assessment {
    pub id: RecordId,
    pub employee_id: EmployeeId,
    pub year: i16,
    /// 考核等次（数据字典「年度考核等次」的编码）。
    pub grade_code: String,
    pub voided: bool,
}

/// 内退信息。复职后再次内退会有第二条，日期最新的那一条是现行的内退记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlyRetirement {
    pub id: RecordId,
    pub employee_id: EmployeeId,
    pub start_date: Date,
    /// 内退月生活费，单位"分"。
    pub allowance_before_tax_cents: Option<i64>,
    pub allowance_after_tax_cents: Option<i64>,
    pub voided: bool,
}

/// 一条系统参数。带生效日期的数值和规则都放在这里，不写死在代码里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    pub key: String,
    pub value: String,
    pub effective_from: Option<Date>,
    pub note: String,
}

/// 一条操作日志。日志里不保存敏感值本身。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    pub id: i64,
    /// `YYYY-MM-DD HH:MM:SS`，本机时间。
    pub acted_at: String,
    pub actor: String,
    /// 操作类型（数据字典「操作类型」的编码）。
    pub action: String,
    /// 对象种类，例如 `employee`、`dict_item`。
    pub entity_type: String,
    pub entity_id: String,
    /// 一句话说清做了什么。
    pub summary: String,
    /// 改动了哪些字段（JSON 文本），不含敏感值。
    pub changed_fields: String,
}

/// 一次导入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportBatch {
    pub id: i64,
    pub file_name: String,
    pub file_hash: String,
    pub imported_at: String,
    pub operator: String,
}

/// 导入的一行：原始值原样保存，日后可以回查"当时导进来的是什么"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRow {
    pub batch_id: i64,
    /// Excel 里的行号。
    pub row_no: u32,
    pub sheet: String,
    /// 原始值（JSON 文本）。
    pub raw_json: String,
    /// `imported` 或 `skipped`。
    pub status: String,
    /// 跳过的原因。
    pub errors: String,
}

/// 一行月末人数快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadcountRow {
    /// `YYYY-MM`。
    pub period: String,
    pub unit_id: Option<UnitId>,
    pub department_id: Option<DepartmentId>,
    pub category_code: Option<String>,
    pub employment_status: String,
    pub headcount: i64,
}

/// 程序里固定使用的编码。预置数据把它们写进字典，使用者可以改名称、可以增补，但这几个编码不再变。
pub mod codes {
    /// 数据字典的类型编码。
    pub mod dict {
        pub const EMPLOYMENT_STATUS: &str = "employment_status";
        pub const PERSON_CATEGORY: &str = "person_category";
        pub const DEPARTURE_REASON: &str = "departure_reason";
        pub const CHANGE_TYPE: &str = "change_type";
        pub const CONTRACT_TYPE: &str = "contract_type";
        pub const EDUCATION_MODE: &str = "education_mode";
        pub const JOB_TRACK: &str = "job_track";
        pub const QUALIFICATION_KIND: &str = "qualification_kind";
        pub const GENDER: &str = "gender";
        pub const ETHNICITY: &str = "ethnicity";
        pub const POLITICAL_STATUS: &str = "political_status";
        pub const EDUCATION_LEVEL: &str = "education_level";
        pub const DEGREE: &str = "degree";
        pub const ID_TYPE: &str = "id_type";
        pub const CONTACT_RELATIONSHIP: &str = "contact_relationship";
        pub const TITLE_LEVEL: &str = "title_level";
        pub const ASSESSMENT_GRADE: &str = "assessment_grade";
        pub const ROSTER_TYPE: &str = "roster_type";
        pub const REMINDER_TYPE: &str = "reminder_type";
        pub const AUDIT_ACTION: &str = "audit_action";
        // 二期新增的三种字典（二期开发方案 3.8）
        pub const PAY_ITEM_CATEGORY: &str = "pay_item_category";
        pub const DEDUCTION_KIND: &str = "deduction_kind";
        pub const PAY_OFF_REASON: &str = "pay_off_reason";
    }

    /// 和工资项目的编码有关的约定。预置的 25 个项目的编码常量在 [`crate::pay_model::codes::pay_item`]。
    pub mod pay_item {
        /// 使用者后来新增的工资项目，编码由服务层起：这个前缀加三位流水号（`custom_001`、`custom_002`……）。
        /// 预置项目的编码没有一个以它开头，所以凭前缀就分得出是不是预置项目。
        pub const CUSTOM_PREFIX: &str = "custom_";
    }

    /// 「在岗状态」的取值编码。
    pub mod status {
        pub const ON_DUTY: &str = "on_duty";
        pub const EARLY_RETIRED: &str = "early_retired";
        pub const STANDBY: &str = "standby";
        pub const NOT_JOINED: &str = "not_joined";
        pub const LEFT: &str = "left";
        /// 退休（使用者 2026-12-21 定为独立状态；仍归入离职人员花名册）。
        pub const RETIRED: &str = "retired";
    }

    /// 「离职原因」的取值编码。
    pub mod departure_reason {
        pub const RETIRE: &str = "retire";
    }

    /// 「变动类型」的取值编码。
    pub mod change_type {
        pub const ONBOARD: &str = "onboard";
        pub const REGULARIZE: &str = "regularize";
        pub const DEPARTMENT_CHANGE: &str = "department_change";
        pub const POSITION_CHANGE: &str = "position_change";
        pub const GRADE_CHANGE: &str = "grade_change";
        pub const CATEGORY_CHANGE: &str = "category_change";
        pub const EARLY_RETIRE: &str = "early_retire";
        pub const STANDBY: &str = "standby";
        pub const RESUME: &str = "resume";
        pub const LEAVE: &str = "leave";
        pub const RETIRE: &str = "retire";
        /// 复职：离职或退休后再次入职，沿用原来的档案和工号。
        pub const REHIRE: &str = "rehire";
    }

    /// 「劳动合同类型」的取值编码。
    pub mod contract_type {
        pub const FIXED: &str = "fixed";
        pub const OPEN_ENDED: &str = "open_ended";
        pub const TASK_BASED: &str = "task_based";
    }

    /// 「证件类型」里做校验位校验的那一种。
    pub const ID_TYPE_RESIDENT: &str = "resident_id";

    /// 「教育形式」的取值编码。
    pub mod education_mode {
        pub const FULL_TIME: &str = "full_time";
        pub const IN_SERVICE: &str = "in_service";
    }

    /// 「证书类别」的取值编码。
    pub mod qualification_kind {
        pub const TITLE: &str = "title";
        pub const CERTIFICATE: &str = "certificate";
        /// 职业技能等级（终端用户 2026-12-20 评审意见新增）。
        pub const SKILL_LEVEL: &str = "skill_level";
    }

    /// 「提醒类型」的取值编码。
    pub mod reminder {
        pub const CONTRACT: &str = "contract";
        pub const RETIREMENT: &str = "retirement";
        pub const QUALIFICATION: &str = "qualification";
    }

    /// 「职级通道」的取值编码。
    pub mod job_track {
        pub const MANAGEMENT: &str = "management";
        pub const NON_MANAGEMENT: &str = "non_management";
    }

    /// 「操作类型」的取值编码。
    pub mod audit {
        pub const REGISTER: &str = "register";
        pub const MODIFY: &str = "modify";
        pub const VOID: &str = "void";
        /// 撤销作废：把作废的档案恢复回来。
        pub const UNVOID: &str = "unvoid";
        /// 撤销一次办错的状态变动。
        pub const UNDO_CHANGE: &str = "undo_change";
        /// 设置或修改一个人的退休计划（类别、计划退休日期）。
        pub const RETIRE_PLAN: &str = "retire_plan";
        pub const STATUS_CHANGE: &str = "status_change";
        pub const IMPORT: &str = "import";
        pub const EXPORT: &str = "export";
        pub const VIEW_SENSITIVE: &str = "view_sensitive";
        pub const BACKUP: &str = "backup";
        pub const RESTORE: &str = "restore";
        pub const DICT_MAINTAIN: &str = "dict_maintain";
        pub const PARAMETER: &str = "parameter";
        // 二期新增的五种操作类型（二期开发方案 3.8）
        pub const CALCULATE: &str = "calculate";
        pub const CLOSE_PERIOD: &str = "close_period";
        pub const TAX_CHECK: &str = "tax_check";
        pub const ADJUST: &str = "adjust";
        pub const REPLAY: &str = "replay";
    }

    /// 操作日志里的对象种类。
    pub mod entity {
        pub const EMPLOYEE: &str = "employee";
        pub const CONTRACT: &str = "contract";
        pub const EDUCATION: &str = "education";
        pub const QUALIFICATION: &str = "qualification";
        pub const ASSESSMENT: &str = "assessment";
        pub const DEPARTURE: &str = "departure";
        pub const EARLY_RETIREMENT: &str = "early_retirement";
        pub const UNIT: &str = "unit";
        pub const DEPARTMENT: &str = "department";
        pub const POSITION: &str = "position";
        pub const JOB_GRADE: &str = "job_grade";
        pub const DICT_TYPE: &str = "dict_type";
        pub const DICT_ITEM: &str = "dict_item";
        pub const PARAMETER: &str = "parameter";
        pub const IMPORT: &str = "import";
        pub const BACKUP: &str = "backup";
        // 二期十张表的对象种类（二期开发方案 3.8），和表名相同
        pub const PAY_PERIOD: &str = "pay_period";
        pub const PAY_MEMBER: &str = "pay_member";
        pub const PAY_ENTRY: &str = "pay_entry";
        pub const PAY_ITEM: &str = "pay_item";
        pub const PAY_RULE: &str = "pay_rule";
        pub const SALARY_STANDARD: &str = "salary_standard";
        pub const PAY_ADJUSTMENT: &str = "pay_adjustment";
        pub const TAX_DEDUCTION: &str = "tax_deduction";
        pub const TAX_OPENING: &str = "tax_opening";
        pub const PAY_SNAPSHOT: &str = "pay_snapshot";
        // 二期第 2 步的三张社保表（对象种类和表名相同）
        pub const SOCIAL_ENROLLMENT: &str = "social_enrollment";
        pub const SOCIAL_BASE: &str = "social_base";
        pub const SOCIAL_ARREARS: &str = "social_arrears";
    }
}

// `macro_rules!` 的宏默认只在定义之后的代码里可见；转出之后 `pay_model.rs` 可以按路径用它定义二期的编号类型，
// 编号类型的写法（派生、Display）只维护这一处。
pub(crate) use define_id;
