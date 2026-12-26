//! HR_SYS 存储层：SQLite 数据库的打开、迁移、备份和各表的读写。
//!
//! 打开数据库（[`Storage::open`]）的顺序是固定的：先看库的结构版本 → 有还没执行的迁移就先备份一份 →
//! 执行迁移。迁移在一个事务里完成，任何一步出错库都不会被改动（规范第 1、5 节）。
//!
//! 平时不再每次打开都备份：使用者 2026-12-19 要求改成退出时先问、同意了再备份
//! （见 [`Storage::backup_into`] 和 `hr-app` 的退出备份）。导入、合并、恢复之前的自动备份不变。
//!
//! 各表的读写函数在 [`repo`] 里，都是接受 `&Connection` 的自由函数；[`Storage`] 上的同名方法
//! 只是转调。要把几步写入放进一个事务，用 [`Storage::transaction`]。

pub mod backup;
pub mod data_dir;
mod error;
pub mod migrate;
pub mod repo;

use std::path::{Path, PathBuf};

use hr_domain::civil::Date;
use hr_domain::dates::YearMonth;
use hr_domain::model::{
    Assessment, AuditEntry, Contract, Department, DepartmentId, Departure, DictItem, DictType,
    EarlyRetirement, Education, Employee, EmployeeId, EmploymentChange, HeadcountRow, ImportBatch,
    ImportRow, JobGrade, Parameter, Position, Qualification, RecordId, Unit, UnitId,
};
use hr_domain::pay_model::{
    PayAdjustment, PayAdjustmentId, PayEntry, PayItem, PayItemId, PayMember, PayMemberId, PayMonth,
    PayPeriod, PayPeriodId, PayRule, PayRuleId, PaySnapshot, SalaryStandard, SalaryStandardId,
    SnapshotId, SocialArrears, SocialArrearsId, SocialBase, SocialBaseId, SocialEnrollment,
    SocialEnrollmentId, TaxDeduction, TaxDeductionId, TaxOpening, TaxPeriod,
};
use rusqlite::{Connection, Transaction};

pub use error::StorageError;
use repo::dict::MergeReport;
pub use repo::employee::EmployeePhoto;
use repo::employee::EmployeeQuery;

/// 打开的数据库。
#[derive(Debug)]
pub struct Storage {
    conn: Connection,
    path: PathBuf,
}

/// 打开数据库时的设置。
#[derive(Debug, Clone)]
pub struct OpenOptions {
    /// 数据目录，数据库文件和默认的备份文件夹都放在这里。
    pub data_dir: PathBuf,
    /// 备份目录；`None` 表示数据目录下的 `backups`。
    pub backup_dir: Option<PathBuf>,
    /// 备份保留份数；0 表示不限制。
    pub backup_keep: u32,
    /// 这一次打开的时间，`YYYY-MM-DD HH:MM:SS`，用在备份文件名里。
    pub now: String,
}

impl OpenOptions {
    /// 数据目录和当前时间之外的设置都用默认值。
    pub fn new(data_dir: impl Into<PathBuf>, now: impl Into<String>) -> Self {
        Self {
            data_dir: data_dir.into(),
            backup_dir: None,
            backup_keep: 10,
            now: now.into(),
        }
    }
}

/// 打开数据库后的情况，界面提示用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenReport {
    pub database_path: PathBuf,
    /// 这次打开时、升级数据结构之前做的备份；没有升级（或空库第一次打开）时是 `None`。
    pub backup: Option<PathBuf>,
    /// 这次执行了的迁移版本。
    pub migrated: Vec<i64>,
    /// 因为超过保留份数而删掉的旧备份。
    pub pruned: Vec<PathBuf>,
    /// 不影响使用、但应该让使用者知道的事。
    pub warnings: Vec<String>,
}

impl Storage {
    /// 打开（第一次是新建）数据目录里的数据库，把它更新到本程序的结构版本。
    ///
    /// 只有在要升级数据结构时才先备份一份（`pre-migrate-`）：升级改的是全部数据的存放方式，
    /// 出错了要能回到升级之前。那一份备份做不成就不升级。
    pub fn open(options: &OpenOptions) -> Result<(Storage, OpenReport), StorageError> {
        let dir = options.data_dir.clone();
        if !data_dir::ensure_writable(&dir) {
            return Err(StorageError::NoDataDir(dir.display().to_string()));
        }
        let path = dir.join(data_dir::DB_FILE);
        let is_new = match std::fs::metadata(&path) {
            // 文件还没有，或者是个空文件：当作新库
            Ok(metadata) => metadata.len() == 0,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
            Err(err) => return Err(StorageError::io(&path, err)),
        };
        let mut conn = Connection::open(&path)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        let current = migrate::current_version(&conn)?;
        if current > migrate::latest_version() {
            return Err(StorageError::NewerSchema(current));
        }
        let needs_migration = migrate::pending(current).next().is_some();

        let mut report = OpenReport {
            database_path: path.clone(),
            backup: None,
            migrated: Vec::new(),
            pruned: Vec::new(),
            warnings: Vec::new(),
        };
        if !is_new && needs_migration {
            // 已经有数据、又要动结构：先备份，再迁移。备份做不成就不迁移
            let (backup, pruned) = Self::backup_into(
                &conn,
                &data_dir::backup_dir(options.backup_dir.as_deref(), &dir),
                backup::PREFIX_PRE_MIGRATE,
                &options.now,
                options.backup_keep,
            )?;
            report.backup = Some(backup);
            report.pruned = pruned;
        }

        report.migrated = migrate::apply(&mut conn)?;
        Ok((Storage { conn, path }, report))
    }

    /// 把数据库在线备份到 `dir`，并按份数轮转。返回备份文件和因为超过份数而删掉的旧备份。
    pub fn backup_into(
        conn: &Connection,
        dir: &Path,
        prefix: &str,
        at: &str,
        keep: u32,
    ) -> Result<(PathBuf, Vec<PathBuf>), StorageError> {
        std::fs::create_dir_all(dir).map_err(|err| StorageError::io(dir, err))?;
        let target = backup::unique_path(dir, &backup::file_name(prefix, at));
        copy_database(conn, &target)?;
        let pruned = backup::prune(dir, keep as usize)?;
        Ok((target, pruned))
    }

    /// 做一份会按份数轮转的备份（退出时的备份走这里），返回备份文件的位置。
    pub fn backup_rotating(
        &self,
        dir: &Path,
        prefix: &str,
        at: &str,
        keep: u32,
    ) -> Result<PathBuf, StorageError> {
        Self::backup_into(&self.conn, dir, prefix, at, keep).map(|(target, _)| target)
    }

    /// 数据库文件的位置。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 底层的连接，给 [`repo`] 里接受 `&Connection` 的函数用。
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// 开一个事务。事务对象可以直接传给 [`repo`] 里的函数，全部成功后 `commit()`。
    pub fn transaction(&mut self) -> Result<Transaction<'_>, StorageError> {
        Ok(self.conn.transaction()?)
    }

    /// 手动备份到指定目录（目录不存在就建），返回备份文件的位置。手动备份不参与轮转。
    pub fn backup_to(&self, dir: &Path, at: &str) -> Result<PathBuf, StorageError> {
        self.backup_as(dir, backup::PREFIX_MANUAL, at)
    }

    /// 按给定的文件名前缀备份到指定目录。恢复前做的备份以 `before-restore-` 开头，
    /// 和手动备份、退出时的备份区分得开。
    pub fn backup_as(&self, dir: &Path, prefix: &str, at: &str) -> Result<PathBuf, StorageError> {
        std::fs::create_dir_all(dir).map_err(|err| StorageError::io(dir, err))?;
        let target = backup::unique_path(dir, &backup::file_name(prefix, at));
        copy_database(&self.conn, &target)?;
        Ok(target)
    }

    /// 用一个备份文件覆盖当前的数据库，返回恢复时执行的迁移版本。
    ///
    /// 备份是更新版本的程序做的时拒绝（旧程序读不懂新库，写进去可能把数据弄坏）；备份是旧版本时，
    /// 恢复后把它更新到当前版本。调用方负责在恢复之前先把现在的数据备份一份。
    pub fn restore(&mut self, path: &Path) -> Result<Vec<i64>, StorageError> {
        let flags =
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let source = Connection::open_with_flags(path, flags)?;
        let version = migrate::current_version(&source)?;
        drop(source);
        if version > migrate::latest_version() {
            return Err(StorageError::NewerSchema(version));
        }
        self.conn.restore(
            rusqlite::MAIN_DB,
            path,
            None::<fn(rusqlite::backup::Progress)>,
        )?;
        migrate::apply(&mut self.conn)
    }

    /// 库里的表名，按名字排列。
    pub fn table_names(&self) -> Result<Vec<String>, StorageError> {
        repo::query(
            &self.conn,
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            [],
            |row| row.get("name"),
        )
    }

    /// SQLite 自检有没有发现问题。
    pub fn integrity_ok(&self) -> Result<bool, StorageError> {
        let result: String = self
            .conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        Ok(result == "ok")
    }
}

/// 在不打开（也就不迁移、不备份）的情况下，读出库里已经保存的一个系统参数。
///
/// 程序启动时先用它读出"备份保留份数"之类的设置，再去打开数据库。库还不存在、
/// 是空文件，或者参数表还没有建出来时返回 `None`。
pub fn peek_parameter(db_path: &Path, key: &str) -> Result<Option<String>, StorageError> {
    let Ok(metadata) = std::fs::metadata(db_path) else {
        return Ok(None);
    };
    if metadata.len() == 0 {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    match conn.query_row(
        "SELECT value_text FROM app_parameter WHERE key = ?1",
        [key],
        |row| row.get::<_, String>(0),
    ) {
        Ok(value) => Ok(Some(value)),
        Err(rusqlite::Error::SqliteFailure(err, _))
            if err.extended_code.get() == rusqlite::ffi::SQLITE_ERROR =>
        {
            // 没有这张表：库还没被这个版本的程序建出来
            Ok(None)
        }
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// 用 SQLite 自己的备份接口把库完整地复制一份（连接开着的时候也是一致的）。
fn copy_database(conn: &Connection, target: &Path) -> Result<(), StorageError> {
    conn.backup(
        rusqlite::MAIN_DB,
        target,
        None::<fn(rusqlite::backup::Progress)>,
    )
    .map_err(|source| StorageError::Backup {
        path: target.to_path_buf(),
        source,
    })
}

/// 把 [`repo`] 里的函数变成 [`Storage`] 上的同名方法，省得每个都手写一遍转调。
/// 只读的拿 `&self`，写入的拿 `&mut self`。
macro_rules! storage_methods {
    (read $module:ident => { $(
        $(#[$meta:meta])*
        fn $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;
    )* }) => {
        impl Storage {
            $(
                #[doc = concat!("见 [`repo::", stringify!($module), "::", stringify!($name), "`]。")]
                pub fn $name(&self $(, $arg: $ty)*) -> $ret {
                    repo::$module::$name(&self.conn $(, $arg)*)
                }
            )*
        }
    };
    (write $module:ident => { $(
        $(#[$meta:meta])*
        fn $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;
    )* }) => {
        impl Storage {
            $(
                #[doc = concat!("见 [`repo::", stringify!($module), "::", stringify!($name), "`]。")]
                pub fn $name(&mut self $(, $arg: $ty)*) -> $ret {
                    repo::$module::$name(&mut self.conn $(, $arg)*)
                }
            )*
        }
    };
}

storage_methods!(read org => {
    fn units() -> Result<Vec<Unit>, StorageError>;
    fn unit(id: UnitId) -> Result<Option<Unit>, StorageError>;
    fn departments(unit_id: Option<UnitId>) -> Result<Vec<Department>, StorageError>;
    fn department(id: DepartmentId) -> Result<Option<Department>, StorageError>;
    fn positions() -> Result<Vec<Position>, StorageError>;
    fn job_grades() -> Result<Vec<JobGrade>, StorageError>;
});

storage_methods!(write org => {
    fn insert_unit(unit: &mut Unit, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_unit(unit: &Unit, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_department(department: &mut Department, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_department(department: &Department, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_position(position: &mut Position, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_position(position: &Position, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_job_grade(grade: &mut JobGrade, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_job_grade(grade: &JobGrade, at: &str, by: &str) -> Result<(), StorageError>;
});

storage_methods!(read dict => {
    fn dict_types() -> Result<Vec<DictType>, StorageError>;
    fn dict_items(type_code: &str) -> Result<Vec<DictItem>, StorageError>;
    fn all_dict_items() -> Result<Vec<DictItem>, StorageError>;
});

storage_methods!(write dict => {
    fn insert_dict_type(kind: &DictType, at: &str) -> Result<(), StorageError>;
    fn insert_dict_item(item: &mut DictItem, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_dict_item(item: &DictItem, at: &str, by: &str) -> Result<(), StorageError>;
    fn merge_dict_item(type_code: &str, from_code: &str, to_code: &str, at: &str, by: &str) -> Result<MergeReport, StorageError>;
});

storage_methods!(read employee => {
    fn employees(filter: &EmployeeQuery) -> Result<Vec<Employee>, StorageError>;
    fn employee(id: EmployeeId) -> Result<Option<Employee>, StorageError>;
    fn employee_by_no(employee_no: &str) -> Result<Option<Employee>, StorageError>;
    fn employee_by_id_number(id_number: &str) -> Result<Option<Employee>, StorageError>;
    fn employee_count(statuses: &[String]) -> Result<u32, StorageError>;
    fn employee_photo(id: EmployeeId) -> Result<Option<EmployeePhoto>, StorageError>;
    fn employee_thumbs(ids: &[EmployeeId]) -> Result<Vec<(EmployeeId, Vec<u8>)>, StorageError>;
});

storage_methods!(write employee => {
    fn insert_employee(employee: &mut Employee, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_employee(employee: &Employee, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_employee(id: EmployeeId, at: &str, by: &str) -> Result<(), StorageError>;
    fn set_employee_photo(photo: &EmployeePhoto, at: &str, by: &str) -> Result<(), StorageError>;
    fn clear_employee_photo(id: EmployeeId) -> Result<(), StorageError>;
});

storage_methods!(read records => {
    fn contracts(employee_id: EmployeeId, include_voided: bool) -> Result<Vec<Contract>, StorageError>;
    fn educations(employee_id: EmployeeId, include_voided: bool) -> Result<Vec<Education>, StorageError>;
    fn qualifications(employee_id: EmployeeId, include_voided: bool) -> Result<Vec<Qualification>, StorageError>;
    fn assessments(employee_id: EmployeeId, include_voided: bool) -> Result<Vec<Assessment>, StorageError>;
    fn changes(employee_id: EmployeeId) -> Result<Vec<EmploymentChange>, StorageError>;
    fn departure(employee_id: EmployeeId, include_voided: bool) -> Result<Option<Departure>, StorageError>;
    fn early_retirement(employee_id: EmployeeId, include_voided: bool) -> Result<Option<EarlyRetirement>, StorageError>;
});

storage_methods!(write records => {
    fn insert_contract(contract: &mut Contract, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_contract(contract: &Contract, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_contract(id: RecordId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_education(record: &mut Education, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_education(record: &Education, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_education(id: RecordId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_qualification(record: &mut Qualification, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_qualification(record: &Qualification, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_qualification(id: RecordId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_assessment(record: &mut Assessment, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_assessment(record: &Assessment, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_assessment(id: RecordId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_change(change: &mut EmploymentChange, at: &str) -> Result<(), StorageError>;
    fn insert_departure(record: &mut Departure, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_departure(record: &Departure, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_departure(id: RecordId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_early_retirement(record: &mut EarlyRetirement, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_early_retirement(record: &EarlyRetirement, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_early_retirement(id: RecordId, at: &str, by: &str) -> Result<(), StorageError>;
});

storage_methods!(read system => {
    fn parameters() -> Result<Vec<Parameter>, StorageError>;
    fn parameter(key: &str) -> Result<Option<Parameter>, StorageError>;
    fn setting(key: &str) -> Result<Option<String>, StorageError>;
    fn settings_with_prefix(prefix: &str) -> Result<Vec<(String, String)>, StorageError>;
    fn audit_log(before_id: Option<i64>, limit: u32) -> Result<Vec<AuditEntry>, StorageError>;
    fn import_batches() -> Result<Vec<ImportBatch>, StorageError>;
    fn import_rows(batch_id: i64) -> Result<Vec<ImportRow>, StorageError>;
    fn headcount(period: &YearMonth) -> Result<Vec<HeadcountRow>, StorageError>;
});

storage_methods!(write system => {
    fn set_parameter(key: &str, value: &str, effective_from: Option<Date>, note: &str, at: &str, by: &str) -> Result<(), StorageError>;
    fn clear_parameter(key: &str) -> Result<(), StorageError>;
    fn set_setting(key: &str, value_json: &str, at: &str) -> Result<(), StorageError>;
    fn add_audit(entry: &AuditEntry) -> Result<i64, StorageError>;
    fn insert_import_batch(batch: &mut ImportBatch) -> Result<(), StorageError>;
    fn insert_import_row(row: &ImportRow) -> Result<(), StorageError>;
    fn save_headcount(period: &YearMonth, rows: &[HeadcountRow], at: &str) -> Result<(), StorageError>;
});

// 二期工资的十张表（repo/pay.rs）。写入名单、工资表、补差记录、快照的函数在月份不是编辑中时
// 会被迁移 004 的触发器拒绝，用 repo::pay::is_locked_period 认出来。
storage_methods!(read pay => {
    fn pay_items() -> Result<Vec<PayItem>, StorageError>;
    fn pay_item(id: PayItemId) -> Result<Option<PayItem>, StorageError>;
    fn pay_rules() -> Result<Vec<PayRule>, StorageError>;
    fn pay_rule(id: PayRuleId) -> Result<Option<PayRule>, StorageError>;
    fn salary_standards(employee: Option<EmployeeId>, include_voided: bool) -> Result<Vec<SalaryStandard>, StorageError>;
    fn salary_standard(id: SalaryStandardId) -> Result<Option<SalaryStandard>, StorageError>;
    fn pay_periods() -> Result<Vec<PayPeriod>, StorageError>;
    fn pay_period(id: PayPeriodId) -> Result<Option<PayPeriod>, StorageError>;
    fn pay_period_by_month(month: PayMonth) -> Result<Option<PayPeriod>, StorageError>;
    fn last_pay_period() -> Result<Option<PayPeriod>, StorageError>;
    fn pay_periods_in_tax_period(tax_period: TaxPeriod) -> Result<Vec<PayPeriod>, StorageError>;
    fn pay_members(period_id: PayPeriodId) -> Result<Vec<PayMember>, StorageError>;
    fn pay_member(id: PayMemberId) -> Result<Option<PayMember>, StorageError>;
    fn pay_member_of(period_id: PayPeriodId, employee: EmployeeId) -> Result<Option<PayMember>, StorageError>;
    fn pay_entries(period_id: PayPeriodId) -> Result<Vec<PayEntry>, StorageError>;
    fn pay_entries_of(member_id: PayMemberId) -> Result<Vec<PayEntry>, StorageError>;
    fn pay_adjustments(period: Option<PayPeriodId>, employee: Option<EmployeeId>, include_voided: bool) -> Result<Vec<PayAdjustment>, StorageError>;
    fn pay_adjustment(id: PayAdjustmentId) -> Result<Option<PayAdjustment>, StorageError>;
    fn tax_differences_for_origins(origin_period_ids: &[PayPeriodId]) -> Result<Vec<PayAdjustment>, StorageError>;
    fn tax_deductions(employee: Option<EmployeeId>, include_voided: bool) -> Result<Vec<TaxDeduction>, StorageError>;
    fn tax_deduction(id: TaxDeductionId) -> Result<Option<TaxDeduction>, StorageError>;
    fn tax_openings(tax_year: i16) -> Result<Vec<TaxOpening>, StorageError>;
    fn tax_opening(employee: EmployeeId, tax_year: i16) -> Result<Option<TaxOpening>, StorageError>;
    fn pay_snapshots(period_id: PayPeriodId) -> Result<Vec<PaySnapshot>, StorageError>;
    fn pay_snapshot(period_id: PayPeriodId, employee: EmployeeId) -> Result<Option<PaySnapshot>, StorageError>;
});

storage_methods!(write pay => {
    fn insert_pay_item(item: &mut PayItem, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_item(item: &PayItem, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_rule(rule: &mut PayRule, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_rule(rule: &PayRule, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_pay_rule(id: PayRuleId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_salary_standard(standard: &mut SalaryStandard, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_salary_standard(standard: &SalaryStandard, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_salary_standard(id: SalaryStandardId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_period(period: &mut PayPeriod, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_period(period: &PayPeriod, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_member(member: &mut PayMember, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_member(member: &PayMember, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_entry(entry: &mut PayEntry, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_entry(entry: &PayEntry, at: &str, by: &str) -> Result<(), StorageError>;
    fn upsert_pay_entries(entries: &[PayEntry], at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_adjustment(adjustment: &mut PayAdjustment, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_adjustment(adjustment: &PayAdjustment, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_pay_adjustment(id: PayAdjustmentId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_tax_deduction(record: &mut TaxDeduction, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_tax_deduction(record: &TaxDeduction, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_tax_deduction(id: TaxDeductionId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_tax_opening(record: &mut TaxOpening, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_tax_opening(record: &TaxOpening, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_snapshot(snapshot: &mut PaySnapshot) -> Result<(), StorageError>;
    fn update_snapshot_appendix(id: SnapshotId, appendix_json: &str) -> Result<(), StorageError>;
});

// 二期第 2 步的三张社保表（repo/social.rs，迁移 005）。参保信息和缴费基数是主数据的日期段，
// 没有封账触发器；欠款台账是计算结果，所属月份不是编辑中时写入被触发器拒绝（用 repo::pay::is_locked_period 认）。
storage_methods!(read social => {
    fn social_enrollments(employee: Option<EmployeeId>, include_voided: bool) -> Result<Vec<SocialEnrollment>, StorageError>;
    fn social_enrollment(id: SocialEnrollmentId) -> Result<Option<SocialEnrollment>, StorageError>;
    fn social_enrollment_in(employee: EmployeeId, kind: hr_domain::pay_model::SocialKind, month: YearMonth) -> Result<Option<SocialEnrollment>, StorageError>;
    fn social_bases(employee: Option<EmployeeId>, include_voided: bool) -> Result<Vec<SocialBase>, StorageError>;
    fn social_base(id: SocialBaseId) -> Result<Option<SocialBase>, StorageError>;
    fn social_base_in(employee: EmployeeId, kind: hr_domain::pay_model::SocialKind, month: YearMonth) -> Result<Option<SocialBase>, StorageError>;
    fn social_arrears_list(period: Option<PayPeriodId>, employee: Option<EmployeeId>, include_voided: bool) -> Result<Vec<SocialArrears>, StorageError>;
    fn social_arrears(id: SocialArrearsId) -> Result<Option<SocialArrears>, StorageError>;
    fn social_arrears_of(period: PayPeriodId, employee: EmployeeId) -> Result<Vec<SocialArrears>, StorageError>;
});

storage_methods!(write social => {
    fn insert_social_enrollment(row: &mut SocialEnrollment, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_social_enrollment(row: &SocialEnrollment, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_social_enrollment(id: SocialEnrollmentId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_social_base(row: &mut SocialBase, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_social_base(row: &SocialBase, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_social_base(id: SocialBaseId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_social_arrears(row: &mut SocialArrears, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_social_arrears(row: &SocialArrears, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_social_arrears(id: SocialArrearsId, reason: &str, at: &str, by: &str) -> Result<(), StorageError>;
});
