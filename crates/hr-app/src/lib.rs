//! HR_SYS 用例编排层：界面与领域之间的服务层。
//!
//! 界面只通过这里的 [`HrService`] 取数、办业务，不直接接触数据库。数据在 SQLite 里
//! （`hr-storage`）。每个用例自己做三件事：取出需要的数据、调用 `hr-domain` 的规则、
//! 把结果写回去并记操作日志；涉及业务口径的计算都不在这里做。
//!
//! 用例按业务分在几个文件里（都是 `impl HrService`）：组织与字典、员工档案、从表、状态变动、
//! 到期提醒、花名册、导入、系统管理。页面要展示的数据结构在 [`model`]。

pub mod catalog;
pub mod employees;
mod error;
pub mod import;
pub mod model;
pub mod ocr;
pub mod onboarding;
pub mod pay;
pub mod photo;
pub mod records;
pub mod reminders;
pub mod retirement;
pub mod rosters;
pub mod sample;
mod seed;
pub mod service;
pub mod status;
pub mod system;

pub use error::AppError;
pub use hr_storage::OpenReport;
/// 备份文件的命名规则（前缀）：备份页按它说明每一份备份是何时、为何做的。
pub use hr_storage::backup;
/// 界面启动时要展示的存储层信息：数据放在哪里、打开数据库时的情况。
pub use hr_storage::data_dir::DataLocation;
pub use import::{
    ImportPlan, ImportPreview, ImportResult, OnExisting, PreviewRow, RowAction, ScannedSheet,
    ScannedWorkbook, SheetPlan,
};
pub use model::{
    Assessment, AssessmentRecord, BackupInfo, ChangeFields, Contract, ContractExpiry,
    ContractRecord, ContractRow, Department, DepartmentId, Departure, DictItem, DictType,
    DictionaryGroup, EarlyRetireRecord, EarlyRetirement, Education, EducationRecord, Employee,
    EmployeeDetail, EmployeeId, EmployeeInput, EmployeeRow, EmploymentChange, ItemStatus, JobGrade,
    JobGradeId, LeaveRecord, ParameterView, Position, PositionId, Qualification,
    QualificationRecord, RecordId, Reminder, RetirementOption, RetirementPlan, RetirementView,
    RosterKind, StatusChangeRecord, StatusOption, StatusTarget, Unit, UnitId,
};
pub use rosters::Roster;
pub use service::{EmployeeFilter, HrService, Startup, describe_change};
pub use status::{FieldChange, StatusExtra};
pub use system::RosterView;
