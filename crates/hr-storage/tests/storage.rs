//! 存储层的集成测试：在临时目录里真的建库、迁移、备份、读写。
//!
//! 测试数据全部是编造的：姓名是"测试甲/乙/丙"，身份证号用的是不存在的地址码 `000000`。

use std::path::{Path, PathBuf};

use hr_domain::civil::Date;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{
    Assessment, ChangeFields, ChangeRef, Contract, Department, DepartmentId, Departure, DictItem,
    DictType, DictionaryGroup, EarlyRetirement, Education, Employee, EmployeeId, EmployeeInput,
    EmploymentChange, HeadcountRow, ImportBatch, ImportRow, ItemAttrs, ItemStatus, JobGrade,
    JobGradeId, Position, PositionId, Qualification, RecordId, Unit, UnitId,
};
use hr_domain::pay_model::{
    AdjustmentKind, ArrearsSource, EnrollStatus, EntryOrigin, JoinSource, NoTaxCategory,
    PayAdjustment, PayAdjustmentId, PayEntry, PayEntryId, PayFormula, PayItem, PayItemId,
    PayItemKind, PayMember, PayMemberId, PayMethod, PayMonth, PayPeriod, PayPeriodId, PayRule,
    PayRuleId, PaySnapshot, PaySource, PeriodStatus, RoundMethod, Rounding, SalaryStandard,
    SalaryStandardId, SnapshotId, SocialArrears, SocialArrearsId, SocialBase, SocialBaseId,
    SocialEnrollment, SocialEnrollmentId, SocialKind, StandardSource, TaxAttribute, TaxDeduction,
    TaxDeductionId, TaxMethod, TaxOpening, TaxOpeningId, TaxPeriod,
};
use hr_storage::repo::{self, employee::EmployeeQuery, pay, records, system};
use hr_storage::{OpenOptions, OpenReport, Storage, StorageError, backup};
use rusqlite::{Connection, params};

const AT: &str = "2026-12-19 08:00:00";
const BY: &str = "测试员";

/// 每个测试自己的临时目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("hr_sys_storage_test_{}_{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建临时目录");
        TempDir(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn open(&self, at: &str) -> (Storage, OpenReport) {
        let options = OpenOptions::new(self.0.clone(), at);
        Storage::open(&options).expect("打开数据库")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn day(year: i16, month: i8, day: i8) -> Date {
    Date::new(year, month, day).expect("测试日期有效")
}

/// 编造的身份证号：不存在的地址码 + 不同的顺序码。
fn id_number(sequence: u32) -> String {
    format!("00000019800101{sequence:04}")
}

fn unit(code: &str, name: &str) -> Unit {
    Unit {
        id: UnitId(0),
        code: code.to_string(),
        name: name.to_string(),
        short_name: name.to_string(),
        sort_order: 0,
        status: ItemStatus::Active,
    }
}

fn department(code: &str, name: &str, unit_id: UnitId, parent: Option<DepartmentId>) -> Department {
    Department {
        id: DepartmentId(0),
        unit_id,
        parent_id: parent,
        code: code.to_string(),
        name: name.to_string(),
        sort_order: 0,
        status: ItemStatus::Active,
    }
}

fn position(code: &str, name: &str) -> Position {
    Position {
        id: PositionId(0),
        code: code.to_string(),
        name: name.to_string(),
        sort_order: 0,
        status: ItemStatus::Active,
    }
}

fn grade(code: &str, track: Option<&str>) -> JobGrade {
    JobGrade {
        id: JobGradeId(0),
        code: code.to_string(),
        name: code.to_string(),
        track: track.map(str::to_string),
        sort_order: 0,
        status: ItemStatus::Active,
    }
}

fn employee_input(no: &str, name: &str, sequence: u32) -> EmployeeInput {
    EmployeeInput {
        employee_no: no.to_string(),
        name: name.to_string(),
        id_number: id_number(sequence),
        employment_status: codes::status::ON_DUTY.to_string(),
        category_code: Some("staff".to_string()),
        work_start_date: YearMonth::new(2010, 5),
        company_entry_date: Some(day(2022, 3, 15)),
        emergency_contact_name: "李某某".to_string(),
        emergency_contact_phone: "13800001111".to_string(),
        ..EmployeeInput::default()
    }
}

fn dict_type(code: &str, group: DictionaryGroup) -> DictType {
    DictType {
        code: code.to_string(),
        name: code.to_string(),
        usage: String::new(),
        group,
    }
}

fn dict_item(type_code: &str, code: &str, name: &str) -> DictItem {
    DictItem {
        type_code: type_code.to_string(),
        code: code.to_string(),
        name: name.to_string(),
        sort_order: 0,
        description: String::new(),
        enabled: true,
        attrs: ItemAttrs::default(),
        builtin: false,
        reference_count: 0,
    }
}

/// 建好一套基础档案和两个字典，返回各部门的编号。
struct Fixture {
    unit: UnitId,
    finance: DepartmentId,
    audit: DepartmentId,
    position: hr_domain::model::PositionId,
    grade: JobGradeId,
}

fn fixture(storage: &mut Storage) -> Fixture {
    let mut company = unit("HQ", "示例公司");
    storage.insert_unit(&mut company, AT, BY).expect("单位");
    let mut finance = department("FIN", "财务部", company.id, None);
    storage
        .insert_department(&mut finance, AT, BY)
        .expect("部门");
    let mut audit = department("AUD", "审计部", company.id, None);
    storage.insert_department(&mut audit, AT, BY).expect("部门");
    let mut manager = position("MGR", "部门经理");
    storage.insert_position(&mut manager, AT, BY).expect("职务");
    let mut r7 = grade("R7", Some(codes::job_track::MANAGEMENT));
    storage.insert_job_grade(&mut r7, AT, BY).expect("职级");
    for (code, group) in [
        (codes::dict::EMPLOYMENT_STATUS, DictionaryGroup::Business),
        (codes::dict::PERSON_CATEGORY, DictionaryGroup::Business),
        (codes::dict::ROSTER_TYPE, DictionaryGroup::SystemBuiltIn),
    ] {
        storage
            .insert_dict_type(&dict_type(code, group), AT)
            .expect("字典类型");
    }
    for code in [
        codes::status::ON_DUTY,
        codes::status::STANDBY,
        codes::status::LEFT,
    ] {
        let mut item = dict_item(codes::dict::EMPLOYMENT_STATUS, code, code);
        item.builtin = true;
        storage
            .insert_dict_item(&mut item, AT, BY)
            .expect("在岗状态");
    }
    for code in ["staff", "worker"] {
        storage
            .insert_dict_item(
                &mut dict_item(codes::dict::PERSON_CATEGORY, code, code),
                AT,
                BY,
            )
            .expect("人员类别");
    }
    Fixture {
        unit: company.id,
        finance: finance.id,
        audit: audit.id,
        position: manager.id,
        grade: r7.id,
    }
}

fn add_employee(storage: &mut Storage, no: &str, name: &str, sequence: u32) -> Employee {
    let mut employee = Employee::new(employee_input(no, name, sequence));
    storage
        .insert_employee(&mut employee, AT, BY)
        .expect("登记员工");
    employee
}

// ---------- 打开、迁移、备份 ----------

#[test]
fn a_fresh_database_is_created_with_every_table() {
    let root = TempDir::new("fresh");
    let (storage, report) = root.open(AT);
    assert_eq!(
        report.migrated.iter().max().copied(),
        Some(hr_storage::migrate::latest_version()),
        "升到最新一版"
    );
    assert_eq!(report.backup, None, "空库第一次打开没有东西可备");
    assert!(report.pruned.is_empty());
    assert!(report.warnings.is_empty());
    assert_eq!(
        report.database_path,
        root.path().join(hr_storage::data_dir::DB_FILE)
    );
    assert_eq!(storage.path(), report.database_path);
    for table in [
        "unit",
        "department",
        "position",
        "job_grade",
        "dict_type",
        "dict_item",
        "app_parameter",
        "app_setting",
        "employee",
        "employment_contract",
        "education",
        "qualification",
        "employment_change",
        "departure",
        "annual_assessment",
        "early_retirement",
        "headcount_snapshot",
        "import_batch",
        "import_row",
        "audit_log",
        // 二期工资的十张表（迁移 004）
        "pay_item",
        "pay_rule",
        "salary_standard",
        "pay_period",
        "pay_member",
        "pay_entry",
        "pay_adjustment",
        "tax_deduction",
        "tax_opening",
        "pay_snapshot",
        // 社保公积金的三张表（迁移 005）
        "social_enrollment",
        "social_base",
        "social_arrears",
    ] {
        assert!(
            storage
                .table_names()
                .expect("表名")
                .contains(&table.to_string()),
            "缺表 {table}"
        );
    }
    assert!(storage.integrity_ok().expect("自检"));
}

#[test]
fn opening_again_needs_neither_a_backup_nor_a_migration() {
    let root = TempDir::new("reopen");
    let mut options = OpenOptions::new(root.path().to_path_buf(), "2026-12-19 08:00:00");
    options.backup_keep = 2;
    let (mut storage, _) = Storage::open(&options).expect("第一次打开");
    add_employee(&mut storage, "20260001", "测试甲", 1);
    drop(storage);
    for at in [
        "2026-12-19 09:00:00",
        "2026-12-19 10:00:00",
        "2026-12-19 11:00:00",
    ] {
        options.now = at.to_string();
        let (_, report) = Storage::open(&options).expect("再次打开");
        assert!(report.migrated.is_empty(), "结构已经是最新");
        // 使用者 2026-12-19 要求：不再每次启动都备份，改成退出时先问
        assert_eq!(report.backup, None, "结构不用升级时，启动不做备份");
        assert_eq!(report.warnings, Vec::<String>::new());
    }
    assert!(
        !root.path().join("backups").exists(),
        "启动三次也没有留下备份文件"
    );
    let options_now = OpenOptions::new(root.path().to_path_buf(), AT);
    let (storage, _) = Storage::open(&options_now).expect("打开");
    assert_eq!(
        storage.employee_count(&[]).expect("人数"),
        1,
        "数据一直都在"
    );
}

#[test]
fn an_exit_backup_rotates_with_the_configured_limit() {
    let root = TempDir::new("exit_backup");
    let mut options = OpenOptions::new(root.path().to_path_buf(), AT);
    options.backup_keep = 2;
    let (mut storage, _) = Storage::open(&options).expect("打开");
    add_employee(&mut storage, "20260001", "测试甲", 1);
    let dir = root.path().join("backups");
    for at in [
        "2026-12-19 09:00:00",
        "2026-12-19 10:00:00",
        "2026-12-19 11:00:00",
    ] {
        let made = storage
            .backup_rotating(&dir, backup::PREFIX_EXIT, at, options.backup_keep)
            .expect("退出时备份");
        assert!(made.is_file());
    }
    // 超过保留份数的旧备份被轮转掉，新的在前
    let left = backup::list(&dir).expect("备份列表");
    let names: Vec<&str> = left.iter().map(|file| file.name.as_str()).collect();
    assert_eq!(
        names,
        ["exit-20261219-110000.db", "exit-20261219-100000.db",],
        "{names:?}"
    );
    assert!(
        left.iter()
            .all(|file| file.kind == backup::BackupKind::System)
    );
    // 备份里能读到同样的数据
    let copy = rusqlite::Connection::open(&left[0].path).expect("打开备份");
    let count: i64 = copy
        .query_row("SELECT COUNT(*) FROM employee", [], |row| row.get(0))
        .expect("查备份");
    assert_eq!(count, 1);
}

#[test]
fn an_older_database_is_backed_up_before_it_is_migrated() {
    let root = TempDir::new("older");
    // 假装是旧版本程序留下的库：有一张自己的表，结构版本 0
    let db = root.path().join(hr_storage::data_dir::DB_FILE);
    std::fs::create_dir_all(root.path()).expect("建目录");
    let old = rusqlite::Connection::open(&db).expect("旧库");
    old.execute_batch(
        "CREATE TABLE legacy (id INTEGER PRIMARY KEY, note TEXT NOT NULL);
         INSERT INTO legacy (note) VALUES ('旧版本留下的一行');
         PRAGMA user_version = 0;",
    )
    .expect("建旧表");
    drop(old);

    let (mut storage, report) = root.open(AT);
    let made = report.backup.expect("迁移之前先备份");
    assert_eq!(
        made.file_name().unwrap().to_string_lossy(),
        "pre-migrate-20261219-080000.db"
    );
    assert!(made.is_file());
    assert_eq!(
        report.migrated.iter().max().copied(),
        Some(hr_storage::migrate::latest_version()),
        "升到最新一版"
    );
    // 迁移只往上加表，旧表和旧数据都还在
    let names = storage.table_names().expect("表名");
    assert!(names.contains(&"legacy".to_string()));
    assert!(names.contains(&"employee".to_string()));
    let note: String = storage
        .transaction()
        .expect("事务")
        .query_row("SELECT note FROM legacy", [], |row| row.get(0))
        .expect("旧数据");
    assert_eq!(note, "旧版本留下的一行");
    // 备份里是迁移之前的样子：有 legacy，没有 employee
    let copy = rusqlite::Connection::open(&made).expect("打开备份");
    let tables: i64 = copy
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'employee'",
            [],
            |row| row.get(0),
        )
        .expect("查备份");
    assert_eq!(tables, 0);
}

/// 建一个升级前（001 + 002）结构的库，`stored_transitions` 是库里存的流转表参数值。
fn version_2_database(root: &TempDir, stored_transitions: &str) -> PathBuf {
    let db = root.path().join(hr_storage::data_dir::DB_FILE);
    std::fs::create_dir_all(root.path()).expect("建目录");
    let old = rusqlite::Connection::open(&db).expect("旧库");
    old.execute_batch(hr_storage::migrate::MIGRATIONS[0].1)
        .expect("001");
    old.execute_batch(hr_storage::migrate::MIGRATIONS[1].1)
        .expect("002");
    old.execute_batch(&format!(
        "INSERT INTO employee (id, employee_no, name, id_number, employment_status,
                                 company_entry_date, voided, created_at, updated_at)
           VALUES (1, '20150001', '测试甲', '00000019800101001', 'left', '2015-04-01', 0, '{AT}', '{AT}'),
                  (2, '20150002', '测试乙', '00000019800101002', 'left', '2015-04-01', 0, '{AT}', '{AT}'),
                  (3, '20150003', '测试丙', '00000019800101003', 'on_duty', '2015-04-01', 0, '{AT}', '{AT}');
         INSERT INTO departure (id, employee_id, leave_date, reason, voided, created_at, updated_at)
           VALUES (1, 1, '2026-03-31', 'retire', 0, '{AT}', '{AT}'),
                  (2, 2, '2026-03-31', 'resign', 0, '{AT}', '{AT}');
         INSERT INTO app_parameter (key, value_text, updated_at)
           VALUES ('status_flow.transitions', '{stored_transitions}', '{AT}');
         INSERT INTO dict_type (code, name, usage, group_kind, created_at, updated_at)
           VALUES ('education_mode', '教育形式', '', 'business', '{AT}', '{AT}');
         INSERT INTO dict_item (type_code, code, name, sort_order, description, enabled, attrs, builtin,
                                 created_at, updated_at)
           VALUES ('education_mode', 'in_service', '在职', 1, '', 1, '{{}}', 0, '{AT}', '{AT}');
         PRAGMA user_version = 2;"
    ))
    .expect("升级前的数据");
    drop(old);
    db
}

#[test]
fn migration_003_gives_retired_people_their_own_status_and_refreshes_the_untouched_flow_table() {
    let root = TempDir::new("migration_003");
    version_2_database(&root, hr_domain::params::PREVIOUS_STATUS_FLOW_JSON);
    let (storage, report) = root.open(AT);
    assert!(report.backup.is_some(), "迁移之前先备份");
    assert_eq!(
        report.migrated,
        vec![3, 4, 5],
        "从 002 升上来先做 003 的数据转换（在备份之后执行），再由 004、005 只加表"
    );
    let conn = storage.connection();
    let status = |id: i64| -> String {
        conn.query_row(
            "SELECT employment_status FROM employee WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .expect("状态")
    };
    assert_eq!(
        status(1),
        codes::status::RETIRED,
        "按退休办理离职的人转成退休"
    );
    assert_eq!(status(2), codes::status::LEFT, "辞职的仍是离职");
    assert_eq!(status(3), codes::status::ON_DUTY, "在岗的不动");
    let reason: String = conn
        .query_row(
            "SELECT reason FROM departure WHERE employee_id = 1",
            [],
            |row| row.get(0),
        )
        .expect("离职记录");
    assert_eq!(
        reason,
        codes::departure_reason::RETIRE,
        "离职记录不动，花名册的解除合同原因仍是退休"
    );
    let first_entry: Option<String> = conn
        .query_row(
            "SELECT first_entry_date FROM employee WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .expect("初次入职日期");
    assert_eq!(
        first_entry.as_deref(),
        Some("2015-04-01"),
        "回填为原来的进入本公司日期"
    );
    let transitions: String = conn
        .query_row(
            "SELECT value_text FROM app_parameter WHERE key = 'status_flow.transitions'",
            [],
            |row| row.get(0),
        )
        .expect("流转表");
    assert_eq!(
        transitions,
        hr_domain::params::STATUS_FLOW_JSON,
        "库里存的还是旧默认值，换成新的"
    );
    let mode: String = conn
        .query_row(
            "SELECT name FROM dict_item WHERE type_code = 'education_mode' AND code = 'in_service'",
            [],
            |row| row.get(0),
        )
        .expect("教育形式");
    assert_eq!(mode, "非全日制", "预置值改名");
    drop(storage);

    // 再打开一次没有事情可做
    let (_, again) = root.open("2026-12-20 08:00:00");
    assert!(again.migrated.is_empty());
}

#[test]
fn migration_003_leaves_a_flow_table_the_user_changed_alone() {
    let root = TempDir::new("migration_003_custom");
    version_2_database(
        &root,
        r#"[{"from":"on_duty","to":"standby","change_types":["standby"]}]"#,
    );
    let (storage, _) = root.open(AT);
    let transitions: String = storage
        .connection()
        .query_row(
            "SELECT value_text FROM app_parameter WHERE key = 'status_flow.transitions'",
            [],
            |row| row.get(0),
        )
        .expect("流转表");
    assert_eq!(
        transitions, r#"[{"from":"on_duty","to":"standby","change_types":["standby"]}]"#,
        "使用者改过的流转表不动，要到系统参数里手工补退休、复职的流转"
    );
}

#[test]
fn a_newer_database_is_refused_and_left_alone() {
    let root = TempDir::new("newer");
    let db = root.path().join(hr_storage::data_dir::DB_FILE);
    std::fs::create_dir_all(root.path()).expect("建目录");
    let newer = rusqlite::Connection::open(&db).expect("库");
    newer
        .execute_batch("PRAGMA user_version = 99;")
        .expect("假装是更新版本建的");
    drop(newer);
    let options = OpenOptions::new(root.path().to_path_buf(), AT);
    let error = Storage::open(&options).expect_err("不能用旧程序打开新库");
    assert!(matches!(error, StorageError::NewerSchema(99)), "{error}");
    // 库没有被动过：既没有迁移，也没有留下备份
    let check = rusqlite::Connection::open(&db).expect("再打开");
    let version: i64 = check
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("版本");
    assert_eq!(version, 99);
    assert!(!root.path().join("backups").exists());
}

#[test]
fn a_migration_never_runs_without_its_backup() {
    let root = TempDir::new("no_backup");
    let db = root.path().join(hr_storage::data_dir::DB_FILE);
    std::fs::create_dir_all(root.path()).expect("建目录");
    let old = rusqlite::Connection::open(&db).expect("旧库");
    old.execute_batch("CREATE TABLE legacy (id INTEGER); PRAGMA user_version = 0;")
        .expect("建旧表");
    drop(old);
    // 备份目录被一个普通文件挡着，建不出来
    let blocked = root.path().join("blocked");
    std::fs::write(&blocked, b"not a directory").expect("占位文件");
    let mut options = OpenOptions::new(root.path().to_path_buf(), AT);
    options.backup_dir = Some(blocked.join("backups"));
    let error = Storage::open(&options).expect_err("有迁移却备份不成时不能继续");
    assert!(matches!(error, StorageError::Io { .. }));
    let check = rusqlite::Connection::open(&db).expect("再打开");
    let version: i64 = check
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("版本");
    assert_eq!(version, 0, "库没有被动过");
}

#[test]
fn a_normal_start_does_not_back_up_so_an_unwritable_backup_dir_does_not_matter() {
    let root = TempDir::new("warn_backup");
    let (storage, _) = root.open(AT);
    drop(storage);
    let blocked = root.path().join("blocked");
    std::fs::write(&blocked, b"not a directory").expect("占位文件");
    let mut options = OpenOptions::new(root.path().to_path_buf(), "2026-12-19 09:00:00");
    options.backup_dir = Some(blocked.join("backups"));
    // 没有迁移要执行，启动时根本不碰备份目录：照常打开，也没有要提醒的事
    let (_, report) = Storage::open(&options).expect("没有迁移，照常打开");
    assert_eq!(report.backup, None);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

// ---------- 组织与岗位 ----------

#[test]
fn organization_records_round_trip_and_the_database_rejects_dangling_parents() {
    let root = TempDir::new("org");
    let (mut storage, _) = root.open(AT);
    let ids = fixture(&mut storage);
    let units = storage.units().expect("单位");
    assert_eq!(units.len(), 1);
    assert_eq!(units[0].name, "示例公司");
    let mut renamed = units[0].clone();
    renamed.short_name = "示例".to_string();
    renamed.status = ItemStatus::Inactive;
    storage.update_unit(&renamed, AT, BY).expect("改单位");
    let fetched = storage.unit(ids.unit).expect("取单位").expect("有");
    assert_eq!(fetched.short_name, "示例");
    assert_eq!(fetched.status, ItemStatus::Inactive);

    let departments = storage.departments(None).expect("部门");
    assert_eq!(departments.len(), 2);
    assert_eq!(departments[0].parent_id, None);
    let mut team = department("FIN1", "核算组", ids.unit, Some(ids.finance));
    storage
        .insert_department(&mut team, AT, BY)
        .expect("子部门");
    assert_eq!(storage.departments(Some(ids.unit)).expect("部门").len(), 3);
    assert_eq!(
        storage
            .department(team.id)
            .expect("取部门")
            .unwrap()
            .parent_id,
        Some(ids.finance)
    );

    // 上级部门不存在：数据库直接拒绝，不让存进去
    let mut orphan = department(
        "ORPHAN",
        "没有上级的子部门",
        ids.unit,
        Some(hr_domain::model::DepartmentId(9999)),
    );
    let error = storage
        .insert_department(&mut orphan, AT, BY)
        .expect_err("外键");
    assert!(error.is_foreign_key_violation(), "{error}");
    // 编码重复也不行
    let mut duplicate = department("FIN", "重名的部门", ids.unit, None);
    let error = storage
        .insert_department(&mut duplicate, AT, BY)
        .expect_err("重复");
    assert!(error.is_unique_violation(), "{error}");

    let positions = storage.positions().expect("职务");
    let grades = storage.job_grades().expect("职级");
    assert_eq!(positions[0].name, "部门经理");
    assert_eq!(
        grades[0].track.as_deref(),
        Some(codes::job_track::MANAGEMENT)
    );
    let mut promoted = grades[0].clone();
    promoted.sort_order = 7;
    storage.update_job_grade(&promoted, AT, BY).expect("改职级");
    assert_eq!(storage.job_grades().expect("职级")[0].sort_order, 7);
    // 改一条不存在的记录
    promoted.id = JobGradeId(9999);
    assert!(matches!(
        storage.update_job_grade(&promoted, AT, BY),
        Err(StorageError::NotFound("职级"))
    ));
    // 部门、职务、职级都是真正存进去的
    assert!(ids.position.0 > 0 && ids.grade.0 > 0);
}

// ---------- 数据字典 ----------

#[test]
fn dictionary_items_know_how_often_they_are_used() {
    let root = TempDir::new("dict_counts");
    let (mut storage, _) = root.open(AT);
    fixture(&mut storage);
    let a = add_employee(&mut storage, "20260001", "测试甲", 1);
    let mut b = employee_input("20260002", "测试乙", 2);
    b.category_code = Some("worker".to_string());
    let mut employee_b = Employee::new(b);
    storage
        .insert_employee(&mut employee_b, AT, BY)
        .expect("登记");
    let items = storage
        .dict_items(codes::dict::PERSON_CATEGORY)
        .expect("取值");
    let count = |code: &str| {
        items
            .iter()
            .find(|item| item.code == code)
            .expect("取值存在")
            .reference_count
    };
    assert_eq!(count("staff"), 1);
    assert_eq!(count("worker"), 1);
    // 作废的员工不再算引用
    storage.void_employee(a.id, AT, BY).expect("作废");
    assert_eq!(
        storage
            .dict_items(codes::dict::PERSON_CATEGORY)
            .expect("取值")
            .iter()
            .find(|item| item.code == "staff")
            .unwrap()
            .reference_count,
        0
    );
    // 名字、说明可以改，编码不变
    let mut worker = storage
        .dict_items(codes::dict::PERSON_CATEGORY)
        .expect("取值")
        .into_iter()
        .find(|item| item.code == "worker")
        .unwrap();
    worker.name = "一线员工".to_string();
    worker.enabled = false;
    storage.update_dict_item(&worker, AT, BY).expect("改取值");
    let worker = storage
        .dict_items(codes::dict::PERSON_CATEGORY)
        .expect("取值")[1]
        .clone();
    assert_eq!(worker.name, "一线员工");
    assert!(!worker.enabled);
    assert_eq!(worker.reference_count, 1);
    assert!(!worker.builtin);
}

#[test]
fn merging_two_items_rewrites_references_and_retires_the_one_merged_away() {
    let root = TempDir::new("merge");
    let (mut storage, _) = root.open(AT);
    fixture(&mut storage);
    let _a = add_employee(&mut storage, "20260001", "测试甲", 1);
    let mut b = employee_input("20260002", "测试乙", 2);
    b.category_code = Some("worker".to_string());
    storage
        .insert_employee(&mut Employee::new(b), AT, BY)
        .expect("登记");
    let report = storage
        .merge_dict_item(codes::dict::PERSON_CATEGORY, "worker", "staff", AT, BY)
        .expect("合并");
    assert_eq!(report.rewritten, 1);
    let employees = storage.employees(&EmployeeQuery::default()).expect("员工");
    assert!(
        employees
            .iter()
            .all(|employee| employee.input.category_code.as_deref() == Some("staff"))
    );
    let items = storage
        .dict_items(codes::dict::PERSON_CATEGORY)
        .expect("取值");
    let merged = items.iter().find(|item| item.code == "worker").unwrap();
    assert!(!merged.enabled, "被合并的取值停用，但不删除");
    assert_eq!(merged.description, "已合并到「staff」");
    assert_eq!(merged.reference_count, 0);
    assert_eq!(
        items
            .iter()
            .find(|item| item.code == "staff")
            .unwrap()
            .reference_count,
        2
    );

    // 程序依赖的取值不能被合并掉
    storage
        .insert_dict_item(
            &mut dict_item(codes::dict::EMPLOYMENT_STATUS, "seconded", "借调"),
            AT,
            BY,
        )
        .expect("新取值");
    let error = storage
        .merge_dict_item(
            codes::dict::EMPLOYMENT_STATUS,
            codes::status::ON_DUTY,
            "seconded",
            AT,
            BY,
        )
        .expect_err("内置取值受保护");
    assert!(matches!(error, StorageError::Invalid(_)));
    // 合并到自己、合并到不存在的取值都不行；失败时什么都不改
    assert!(
        storage
            .merge_dict_item(codes::dict::PERSON_CATEGORY, "staff", "staff", AT, BY)
            .is_err()
    );
    assert!(matches!(
        storage.merge_dict_item(codes::dict::PERSON_CATEGORY, "staff", "no_such", AT, BY),
        Err(StorageError::NotFound("字典取值"))
    ));
    let still = storage.employees(&EmployeeQuery::default()).expect("员工");
    assert_eq!(still.len(), 2);
}

// ---------- 员工与从表 ----------

#[test]
fn employees_can_be_filtered_and_looked_up() {
    let root = TempDir::new("employees");
    let (mut storage, _) = root.open(AT);
    let ids = fixture(&mut storage);
    let mut a = add_employee(&mut storage, "20260001", "测试甲", 1);
    a.input.department_id = Some(ids.finance);
    a.input.name = "张测试".to_string();
    storage.update_employee(&a, AT, BY).expect("改员工");
    let mut b = add_employee(&mut storage, "20260002", "测试乙", 2);
    b.input.department_id = Some(ids.audit);
    b.input.employment_status = codes::status::STANDBY.to_string();
    storage.update_employee(&b, AT, BY).expect("改员工");
    let c = add_employee(&mut storage, "20260003", "测试丙", 3);
    let _ = c;

    let all = storage.employees(&EmployeeQuery::default()).expect("全部");
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].id, a.id, "按工号排列");
    assert_eq!(all[0].created_at, AT);
    assert_eq!(all[0].updated_by, BY);
    assert_eq!(all[0].input.work_start_date, YearMonth::new(2010, 5));
    assert_eq!(all[0].input.company_entry_date, Some(day(2022, 3, 15)));

    let standby = EmployeeQuery {
        statuses: vec![codes::status::STANDBY.to_string()],
        ..EmployeeQuery::default()
    };
    assert_eq!(storage.employees(&standby).expect("待岗").len(), 1);
    let in_audit = EmployeeQuery {
        department_ids: vec![ids.audit],
        ..EmployeeQuery::default()
    };
    let found = storage.employees(&in_audit).expect("按部门");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].input.name, "测试乙");

    // 关键字：姓名里的字、工号的一段；% 不是通配符
    let by_name = EmployeeQuery {
        keyword: Some("张测".to_string()),
        ..EmployeeQuery::default()
    };
    assert_eq!(storage.employees(&by_name).expect("关键字").len(), 1);
    let by_percent = EmployeeQuery {
        keyword: Some("%".to_string()),
        ..EmployeeQuery::default()
    };
    assert!(storage.employees(&by_percent).expect("关键字").is_empty());
    let by_id = EmployeeQuery {
        keyword: Some("00000019800101000".to_string()),
        ..EmployeeQuery::default()
    };
    assert_eq!(storage.employees(&by_id).expect("关键字").len(), 3);

    assert_eq!(
        storage
            .employee_by_no("20260002")
            .expect("按工号")
            .unwrap()
            .id,
        b.id
    );
    assert_eq!(
        storage
            .employee_by_id_number(&id_number(3))
            .expect("按身份证号")
            .unwrap()
            .id,
        c.id
    );
    assert_eq!(storage.employee_by_no("不存在").expect("按工号"), None);
    assert_eq!(storage.employee_count(&[]).expect("人数"), 3);
    assert_eq!(
        storage
            .employee_count(&[codes::status::STANDBY.to_string()])
            .expect("人数"),
        1
    );

    // 作废后不再出现在列表里，工号和身份证号可以给新人用
    storage.void_employee(b.id, AT, BY).expect("作废");
    assert_eq!(storage.employee_count(&[]).expect("人数"), 2);
    assert_eq!(storage.employee_by_no("20260002").expect("按工号"), None);
    assert!(
        matches!(
            storage.void_employee(b.id, AT, BY),
            Err(StorageError::NotFound("员工"))
        ),
        "不能重复作废"
    );
    let with_voided = EmployeeQuery {
        include_voided: true,
        ..EmployeeQuery::default()
    };
    assert_eq!(storage.employees(&with_voided).expect("含作废").len(), 3);
    let mut again = Employee::new(employee_input("20260002", "测试丁", 2));
    storage
        .insert_employee(&mut again, "2026-12-19 09:00:00", BY)
        .expect("重新用工号");
    assert!(
        again.id.0 > c.id.0,
        "作废的那条记录留着，新登记的是另一条记录"
    );
}

#[test]
fn employee_numbers_and_id_numbers_must_be_unique() {
    let root = TempDir::new("unique");
    let (mut storage, _) = root.open(AT);
    let _a = add_employee(&mut storage, "20260001", "测试甲", 1);
    let mut same_no = Employee::new(employee_input("20260001", "测试乙", 2));
    let error = storage
        .insert_employee(&mut same_no, AT, BY)
        .expect_err("工号重复");
    assert!(error.is_unique_violation(), "{error}");
    let mut same_id = Employee::new(employee_input("20260002", "测试丙", 1));
    let error = storage
        .insert_employee(&mut same_id, AT, BY)
        .expect_err("身份证号重复");
    assert!(error.is_unique_violation(), "{error}");
    assert_eq!(storage.employee_count(&[]).expect("人数"), 1);
    // 填了不存在的部门
    let mut dangling = Employee::new(employee_input("20260003", "测试丁", 3));
    dangling.input.department_id = Some(hr_domain::model::DepartmentId(9999));
    assert!(
        storage
            .insert_employee(&mut dangling, AT, BY)
            .expect_err("外键")
            .is_foreign_key_violation()
    );
}

#[test]
fn detail_records_round_trip() {
    let root = TempDir::new("records");
    let (mut storage, _) = root.open(AT);
    fixture(&mut storage);
    let employee = add_employee(&mut storage, "20260001", "测试甲", 1);
    let id = employee.id;
    assert!(storage.contracts(id, false).expect("合同").is_empty());

    let mut first = Contract {
        id: RecordId(0),
        employee_id: id,
        seq: 0,
        contract_type: codes::contract_type::FIXED.to_string(),
        start_date: day(2022, 3, 15),
        end_date: Some(day(2025, 3, 14)),
        voided: false,
    };
    storage.insert_contract(&mut first, AT, BY).expect("合同");
    assert_ne!(first.id, RecordId(0));
    let mut second = Contract {
        seq: 1,
        end_date: None,
        contract_type: codes::contract_type::OPEN_ENDED.to_string(),
        ..first.clone()
    };
    storage.insert_contract(&mut second, AT, BY).expect("合同");
    let contracts = storage.contracts(id, false).expect("合同");
    assert_eq!(contracts.len(), 2);
    assert_eq!(contracts[1].seq, 1);
    assert!(contracts[1].is_open_ended());
    // 从离职花名册导入的历史合同只登记了签订时间：固定期限却没有终止日，不算无固定期限
    let imported = Contract {
        contract_type: codes::contract_type::FIXED.to_string(),
        ..second.clone()
    };
    assert!(!imported.is_open_ended());
    // 同一个人同一次签订不能有两份
    let mut clash = Contract {
        seq: 1,
        ..first.clone()
    };
    assert!(
        storage
            .insert_contract(&mut clash, AT, BY)
            .expect_err("重复")
            .is_unique_violation()
    );
    second.end_date = Some(second.start_date);
    storage.update_contract(&second, AT, BY).expect("改合同");
    storage.void_contract(first.id, AT, BY).expect("作废合同");
    assert_eq!(storage.contracts(id, false).expect("合同").len(), 1);
    assert_eq!(storage.contracts(id, true).expect("含作废").len(), 2);
    assert!(
        storage
            .contracts(EmployeeId(9999), false)
            .expect("别人")
            .is_empty()
    );

    let mut school = Education {
        id: RecordId(0),
        employee_id: id,
        kind: codes::education_mode::FULL_TIME.to_string(),
        level: Some("bachelor".to_string()),
        degree: Some("bachelor".to_string()),
        school: "示例大学".to_string(),
        major: "金融学".to_string(),
        voided: false,
    };
    storage.insert_education(&mut school, AT, BY).expect("教育");
    school.major = "会计学".to_string();
    storage.update_education(&school, AT, BY).expect("改教育");
    assert_eq!(
        storage.educations(id, false).expect("教育")[0].major,
        "会计学"
    );
    storage.void_education(school.id, AT, BY).expect("作废教育");
    assert!(storage.educations(id, false).expect("教育").is_empty());

    let mut certificate = Qualification {
        id: RecordId(0),
        employee_id: id,
        kind: codes::qualification_kind::CERTIFICATE.to_string(),
        name: "注册会计师".to_string(),
        level: None,
        obtained_date: Some(day(2020, 9, 1)),
        expiry_date: None,
        voided: false,
    };
    storage
        .insert_qualification(&mut certificate, AT, BY)
        .expect("资格");
    certificate.expiry_date = Some(day(2026, 12, 31));
    storage
        .update_qualification(&certificate, AT, BY)
        .expect("改资格");
    let qualifications = storage.qualifications(id, false).expect("资格");
    assert_eq!(qualifications[0].expiry_date, Some(day(2026, 12, 31)));
    storage
        .void_qualification(certificate.id, AT, BY)
        .expect("作废资格");
    assert!(storage.qualifications(id, false).expect("资格").is_empty());

    let mut assessment = Assessment {
        id: RecordId(0),
        employee_id: id,
        year: 2025,
        grade_code: "qualified".to_string(),
        voided: false,
    };
    storage
        .insert_assessment(&mut assessment, AT, BY)
        .expect("考核");
    let mut twice = Assessment {
        id: RecordId(0),
        ..assessment.clone()
    };
    assert!(
        storage
            .insert_assessment(&mut twice, AT, BY)
            .expect_err("一年一条")
            .is_unique_violation()
    );
    assessment.grade_code = "excellent".to_string();
    storage
        .update_assessment(&assessment, AT, BY)
        .expect("改考核");
    assert_eq!(
        storage.assessments(id, false).expect("考核")[0].grade_code,
        "excellent"
    );
    storage
        .void_assessment(assessment.id, AT, BY)
        .expect("作废考核");
    assert!(storage.assessments(id, false).expect("考核").is_empty());

    assert_eq!(storage.departure(id, false).expect("离职"), None);
    let mut departure = Departure {
        id: RecordId(0),
        employee_id: id,
        leave_date: day(2026, 9, 30),
        reason: "resign".to_string(),
        severance_note: "按工作年限支付".to_string(),
        severance_amount_cents: Some(3_650_000),
        voided: false,
    };
    storage
        .insert_departure(&mut departure, AT, BY)
        .expect("离职");
    // 同一个人同一个离职日期只能有一条有效的
    let mut same_day = Departure {
        id: RecordId(0),
        ..departure.clone()
    };
    assert!(
        storage
            .insert_departure(&mut same_day, AT, BY)
            .expect_err("同一日期一条")
            .is_unique_violation()
    );
    // 复职后再次离职（日期不同）可以存第二条；现行的是日期最新的那条
    let mut second = Departure {
        id: RecordId(0),
        leave_date: day(2027, 3, 31),
        ..departure.clone()
    };
    storage
        .insert_departure(&mut second, AT, BY)
        .expect("第二段离职");
    assert_eq!(
        storage.departure(id, false).expect("离职").unwrap().id,
        second.id
    );
    assert_eq!(
        records::live_departures(storage.connection(), id)
            .expect("全部有效")
            .len(),
        2
    );
    assert_eq!(
        records::live_departure_on(storage.connection(), id, day(2026, 9, 30))
            .expect("按日期找")
            .unwrap()
            .id,
        departure.id
    );
    storage
        .void_departure(second.id, AT, BY)
        .expect("作废第二段");
    assert_eq!(
        storage.departure(id, false).expect("离职").unwrap().id,
        departure.id,
        "第二段作废后现行的是第一段"
    );
    departure.severance_amount_cents = None;
    storage
        .update_departure(&departure, AT, BY)
        .expect("改离职");
    assert_eq!(
        storage
            .departure(id, false)
            .expect("离职")
            .unwrap()
            .severance_amount_cents,
        None
    );
    storage
        .void_departure(departure.id, AT, BY)
        .expect("作废离职");
    assert_eq!(storage.departure(id, false).expect("离职"), None);
    assert_eq!(
        storage.departure(id, true).expect("看作废的").unwrap().id,
        second.id,
        "要看作废的时给最近登记的那条作废记录"
    );
    let mut again = Departure {
        id: RecordId(0),
        ..departure.clone()
    };
    again.voided = false;
    storage
        .insert_departure(&mut again, "2026-12-19 09:00:00", BY)
        .expect("作废后重新登记");

    let mut early = EarlyRetirement {
        id: RecordId(0),
        employee_id: id,
        start_date: day(2024, 5, 1),
        allowance_before_tax_cents: Some(420_000),
        allowance_after_tax_cents: None,
        voided: false,
    };
    storage
        .insert_early_retirement(&mut early, AT, BY)
        .expect("内退");
    early.allowance_after_tax_cents = Some(360_000);
    storage
        .update_early_retirement(&early, AT, BY)
        .expect("改内退");
    let stored = storage.early_retirement(id, false).expect("内退").unwrap();
    assert_eq!(stored.allowance_before_tax_cents, Some(420_000));
    assert_eq!(stored.allowance_after_tax_cents, Some(360_000));
    assert_eq!(
        records::live_early_retirement_on(storage.connection(), id, day(2024, 5, 1))
            .expect("按日期找")
            .unwrap()
            .id,
        stored.id
    );
    storage
        .void_early_retirement(stored.id, AT, BY)
        .expect("作废内退");
    assert_eq!(storage.early_retirement(id, false).expect("内退"), None);
}

#[test]
fn a_voided_employee_can_be_restored_with_everything_they_had() {
    let root = TempDir::new("unvoid");
    let (mut storage, _) = root.open(AT);
    fixture(&mut storage);
    let employee = add_employee(&mut storage, "20260001", "测试甲", 1);
    let id = employee.id;
    let mut contract = Contract {
        id: RecordId(0),
        employee_id: id,
        seq: 0,
        contract_type: codes::contract_type::FIXED.to_string(),
        start_date: day(2022, 3, 15),
        end_date: Some(day(2027, 3, 14)),
        voided: false,
    };
    storage
        .insert_contract(&mut contract, AT, BY)
        .expect("合同");
    storage.void_employee(id, AT, BY).expect("作废");
    assert_eq!(storage.employee_by_no("20260001").expect("按工号"), None);

    repo::employee::unvoid_employee(storage.connection(), id, "2026-12-20 08:00:00", BY)
        .expect("撤销作废");
    let back = repo::employee::employee(storage.connection(), id)
        .expect("按编号")
        .expect("记录一直在");
    assert!(!back.voided);
    assert_eq!(back.updated_at, "2026-12-20 08:00:00");
    assert_eq!(back.updated_by, BY);
    assert_eq!(
        storage
            .employee_by_no("20260001")
            .expect("按工号")
            .map(|found| found.id),
        Some(id),
        "工号要回来了"
    );
    assert_eq!(
        storage.contracts(id, false).expect("合同").len(),
        1,
        "名下的记录一直都在，不用另外恢复"
    );
    // 没作废的记录没有可撤销的
    assert!(
        matches!(
            repo::employee::unvoid_employee(storage.connection(), id, AT, BY),
            Err(StorageError::NotFound("员工"))
        ),
        "不能重复撤销"
    );
}

#[test]
fn change_history_round_trips_the_fields_before_and_after() {
    let root = TempDir::new("history");
    let (mut storage, _) = root.open(AT);
    let ids = fixture(&mut storage);
    let employee = add_employee(&mut storage, "20260001", "测试甲", 1);
    let before = ChangeFields {
        department: Some("财务部".to_string()),
        employment_status: Some("在岗".to_string()),
        ..ChangeFields::default()
    };
    let after = ChangeFields {
        department: Some("审计部".to_string()),
        ..before.clone()
    };
    let before_ref = ChangeRef {
        department_id: Some(ids.finance.0),
        employment_status: codes::status::ON_DUTY.to_string(),
        company_entry_date: Some("2022-03-15".to_string()),
        ..ChangeRef::default()
    };
    let after_ref = ChangeRef {
        department_id: Some(ids.audit.0),
        ..before_ref.clone()
    };
    let mut change = EmploymentChange {
        id: RecordId(0),
        employee_id: employee.id,
        change_type: codes::change_type::DEPARTMENT_CHANGE.to_string(),
        effective_date: day(2026, 6, 1),
        before: before.clone(),
        after: after.clone(),
        before_ref: Some(before_ref.clone()),
        after_ref: Some(after_ref.clone()),
        reason: "工作需要".to_string(),
        operator: BY.to_string(),
        created_at: String::new(),
        voided: false,
        voided_at: String::new(),
        voided_by: String::new(),
        void_reason: String::new(),
    };
    storage.insert_change(&mut change, AT).expect("履历");
    let history = storage.changes(employee.id).expect("履历");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].before, before);
    assert_eq!(history[0].after, after);
    assert_eq!(history[0].before_ref, Some(before_ref));
    assert_eq!(history[0].after_ref, Some(after_ref));
    assert_eq!(history[0].created_at, AT);
    assert!(!history[0].voided);

    // 撤销：只打标记，内容留着；不能重复撤销
    records::void_change(
        storage.connection(),
        history[0].id,
        "办错了",
        "2026-12-20 08:00:00",
        BY,
    )
    .expect("撤销");
    let undone = storage.changes(employee.id).expect("履历")[0].clone();
    assert!(undone.voided);
    assert_eq!(undone.void_reason, "办错了");
    assert_eq!(undone.voided_by, BY);
    assert_eq!(undone.voided_at, "2026-12-20 08:00:00");
    assert_eq!(undone.after, after, "内容不改写");
    assert_eq!(
        records::change(storage.connection(), undone.id)
            .expect("按编号")
            .map(|found| found.id),
        Some(undone.id)
    );
    assert!(
        matches!(
            records::void_change(storage.connection(), undone.id, "再撤", AT, BY),
            Err(StorageError::NotFound("变动履历"))
        ),
        "不能重复撤销"
    );

    // 没有快照的旧记录读回来是空
    let mut legacy = EmploymentChange {
        id: RecordId(0),
        employee_id: employee.id,
        change_type: codes::change_type::REHIRE.to_string(),
        effective_date: day(2026, 7, 1),
        before: before.clone(),
        after: after.clone(),
        before_ref: None,
        after_ref: None,
        reason: String::new(),
        operator: BY.to_string(),
        created_at: String::new(),
        voided: false,
        voided_at: String::new(),
        voided_by: String::new(),
        void_reason: String::new(),
    };
    storage
        .insert_change(&mut legacy, AT)
        .expect("旧格式的履历");
    let all = storage.changes(employee.id).expect("履历");
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].before_ref, None);
    // 复职的生效日期单独能查到（算月末人数用）；撤销之后就不算
    assert_eq!(
        records::rehire_dates(storage.connection(), employee.id).expect("复职日期"),
        vec![day(2026, 7, 1)]
    );
    records::void_change(storage.connection(), all[1].id, "撤回复职", AT, BY).expect("撤销");
    assert!(
        records::rehire_dates(storage.connection(), employee.id)
            .expect("复职日期")
            .is_empty()
    );
    let _ = ids.position;
}

// ---------- 事务 ----------

#[test]
fn several_writes_can_share_one_transaction_and_roll_back_together() {
    let root = TempDir::new("transaction");
    let (mut storage, _) = root.open(AT);
    let ids = fixture(&mut storage);
    let id = {
        let tx = storage.transaction().expect("事务");
        let mut employee = Employee::new(employee_input("20260001", "测试甲", 1));
        repo::employee::insert_employee(&tx, &mut employee, AT, BY).expect("事务里登记");
        let mut contract = Contract {
            id: RecordId(0),
            employee_id: employee.id,
            seq: 0,
            contract_type: codes::contract_type::FIXED.to_string(),
            start_date: day(2022, 3, 15),
            end_date: None,
            voided: false,
        };
        records::insert_contract(&tx, &mut contract, AT, BY).expect("事务里登记合同");
        // 中途出错：整个事务都不算
        let mut dangling = Department {
            id: hr_domain::model::DepartmentId(0),
            unit_id: ids.unit,
            parent_id: Some(hr_domain::model::DepartmentId(9999)),
            code: "ORPHAN".to_string(),
            name: "没有上级".to_string(),
            sort_order: 0,
            status: ItemStatus::Active,
        };
        assert!(repo::org::insert_department(&tx, &mut dangling, AT, BY).is_err());
        employee.id
    };
    // 事务没有提交就被丢掉：员工和合同都没有写进去
    assert_eq!(storage.employee_count(&[]).expect("人数"), 0);
    assert_eq!(storage.contracts(id, true).expect("合同").len(), 0);
}

#[test]
fn a_committed_transaction_keeps_every_write() {
    let root = TempDir::new("commit");
    let (mut storage, _) = root.open(AT);
    {
        let tx = storage.transaction().expect("事务");
        let mut employee = Employee::new(employee_input("20260001", "测试甲", 1));
        repo::employee::insert_employee(&tx, &mut employee, AT, BY).expect("登记");
        system::add_audit(
            &tx,
            &hr_domain::model::AuditEntry {
                id: 0,
                acted_at: AT.to_string(),
                actor: BY.to_string(),
                action: codes::audit::REGISTER.to_string(),
                entity_type: "employee".to_string(),
                entity_id: employee.id.to_string(),
                summary: "登记员工".to_string(),
                changed_fields: String::new(),
            },
        )
        .expect("日志");
        tx.commit().expect("提交");
    }
    assert_eq!(storage.employee_count(&[]).expect("人数"), 1);
    assert_eq!(storage.audit_log(None, 10).expect("日志").len(), 1);
}

// ---------- 参数、设置、日志、导入、快照 ----------

#[test]
fn parameters_and_settings_are_overwritten_not_duplicated() {
    let root = TempDir::new("settings");
    let (mut storage, _) = root.open(AT);
    assert!(storage.parameters().expect("参数").is_empty());
    assert_eq!(storage.parameter("company.name").expect("参数"), None);
    storage
        .set_parameter("company.name", "示例公司", None, "", AT, BY)
        .expect("保存");
    storage
        .set_parameter(
            "company.name",
            "示例投资有限公司",
            None,
            "全称",
            "2026-12-19 09:00:00",
            BY,
        )
        .expect("再保存");
    storage
        .set_parameter("backup.keep", "10", None, "", AT, BY)
        .expect("保存");
    let parameters = storage.parameters().expect("参数");
    assert_eq!(parameters.len(), 2);
    assert_eq!(parameters[0].key, "backup.keep");
    let company = storage.parameter("company.name").expect("参数").unwrap();
    assert_eq!(company.value, "示例投资有限公司");
    assert_eq!(company.note, "全称");

    assert_eq!(storage.setting("ui.theme").expect("设置"), None);
    for key in ["ui.theme", "ui.sidebar", "view.employees"] {
        storage.set_setting(key, "{}", AT).expect("保存设置");
    }
    storage
        .set_setting("ui.theme", r#"{"mode":"dark"}"#, AT)
        .expect("覆盖");
    assert_eq!(
        storage.setting("ui.theme").expect("设置").unwrap(),
        r#"{"mode":"dark"}"#
    );
    let ui = storage.settings_with_prefix("ui.").expect("前缀");
    assert_eq!(
        ui.into_iter().map(|(key, _)| key).collect::<Vec<_>>(),
        ["ui.sidebar", "ui.theme"]
    );
    // 前缀里的点和下划线按字面比较
    assert!(storage.settings_with_prefix("u_").expect("前缀").is_empty());
}

#[test]
fn the_audit_log_is_append_only_and_paged_newest_first() {
    let root = TempDir::new("audit");
    let (mut storage, _) = root.open(AT);
    for index in 1..=5 {
        let id = storage
            .add_audit(&hr_domain::model::AuditEntry {
                id: 0,
                acted_at: format!("2026-12-19 08:00:0{index}"),
                actor: BY.to_string(),
                action: codes::audit::MODIFY.to_string(),
                entity_type: "employee".to_string(),
                entity_id: index.to_string(),
                summary: format!("第 {index} 次修改"),
                changed_fields: String::new(),
            })
            .expect("记日志");
        assert_eq!(id, index);
    }
    let first_page = storage.audit_log(None, 2).expect("日志");
    assert_eq!(
        first_page.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        [5, 4]
    );
    let second_page = storage.audit_log(Some(4), 2).expect("日志");
    assert_eq!(
        second_page.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        [3, 2]
    );
    assert_eq!(second_page[0].summary, "第 3 次修改");
    assert!(storage.audit_log(Some(1), 2).expect("日志").is_empty());
}

#[test]
fn import_batches_keep_the_raw_rows_and_snapshots_are_not_duplicated() {
    let root = TempDir::new("imports");
    let (mut storage, _) = root.open(AT);
    let ids = fixture(&mut storage);
    let mut batch = ImportBatch {
        id: 0,
        file_name: "花名册.xlsx".to_string(),
        file_hash: "abc".to_string(),
        imported_at: AT.to_string(),
        operator: BY.to_string(),
    };
    storage.insert_import_batch(&mut batch).expect("批次");
    assert_eq!(batch.id, 1);
    for row_no in [3, 4] {
        storage
            .insert_import_row(&ImportRow {
                batch_id: batch.id,
                row_no,
                sheet: "在职".to_string(),
                raw_json: format!(r#"{{"姓名":"测试{row_no}"}}"#),
                status: "imported".to_string(),
                errors: String::new(),
            })
            .expect("原始行");
    }
    storage
        .insert_import_row(&ImportRow {
            batch_id: batch.id,
            row_no: 5,
            sheet: "在职".to_string(),
            raw_json: "{}".to_string(),
            status: "skipped".to_string(),
            errors: "身份证号不对".to_string(),
        })
        .expect("原始行");
    let batches = storage.import_batches().expect("批次");
    assert_eq!(batches[0].file_name, "花名册.xlsx");
    let rows = storage.import_rows(batch.id).expect("原始行");
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].row_no, 3);
    assert_eq!(rows[0].raw_json, r#"{"姓名":"测试3"}"#);
    assert_eq!(rows[2].status, "skipped");

    let period = YearMonth::new(2026, 11).unwrap();
    let rows = [
        HeadcountRow {
            period: period.display(),
            unit_id: None,
            department_id: None,
            category_code: None,
            employment_status: codes::status::ON_DUTY.to_string(),
            headcount: 40,
        },
        HeadcountRow {
            period: period.display(),
            unit_id: Some(ids.unit),
            department_id: Some(ids.finance),
            category_code: Some("staff".to_string()),
            employment_status: codes::status::ON_DUTY.to_string(),
            headcount: 12,
        },
    ];
    storage.save_headcount(&period, &rows, AT).expect("快照");
    let mut updated = rows.clone();
    updated[0].headcount = 41;
    storage
        .save_headcount(&period, &updated, AT)
        .expect("重算快照");
    let snapshot = storage.headcount(&period).expect("快照");
    assert_eq!(snapshot.len(), 2, "同一个月同一组只有一行");
    assert_eq!(snapshot[0].headcount, 41);
    assert_eq!(snapshot[1].unit_id, Some(ids.unit));
    assert_eq!(snapshot[1].department_id, Some(ids.finance));
    assert!(snapshot[0].category_code.is_none());
}

// ---------- 手动备份 ----------

#[test]
fn a_manual_backup_is_a_complete_copy_and_is_never_pruned() {
    let root = TempDir::new("manual_backup");
    let mut options = OpenOptions::new(root.path().to_path_buf(), "2026-12-19 08:00:00");
    options.backup_keep = 1;
    let (mut storage, _) = Storage::open(&options).expect("打开");
    let _employee = add_employee(&mut storage, "20260001", "测试甲", 1);
    let manual = storage
        .backup_to(&root.path().join("backups"), AT)
        .expect("手动备份");
    assert_eq!(
        manual.file_name().unwrap().to_string_lossy(),
        "manual-20261219-080000.db"
    );
    // 备份里能读到同样的数据
    let copy = rusqlite::Connection::open(&manual).expect("打开备份");
    let count: i64 = copy
        .query_row("SELECT COUNT(*) FROM employee", [], |row| row.get(0))
        .expect("查备份");
    assert_eq!(count, 1);
    drop(storage);
    // 再次启动不再自动备份，所以备份目录里只有这一份手动备份；轮转也不会碰它
    for at in ["2026-12-19 09:00:00", "2026-12-19 10:00:00"] {
        options.now = at.to_string();
        let (storage, _) = Storage::open(&options).expect("再次打开");
        let dir = root.path().join("backups");
        storage
            .backup_rotating(&dir, backup::PREFIX_EXIT, at, options.backup_keep)
            .expect("退出时备份");
    }
    let left = backup::list(&root.path().join("backups")).expect("备份列表");
    assert_eq!(
        left.iter()
            .filter(|file| file.kind == backup::BackupKind::Manual)
            .count(),
        1,
        "手动备份一份不少"
    );
    assert_eq!(
        left.iter()
            .filter(|file| file.name.starts_with(backup::PREFIX_EXIT))
            .count(),
        1,
        "退出时的备份按保留份数（1）轮转"
    );
}

// ---------- 二期工资：迁移 004 与十张表（WP2） ----------
// 下面的人、金额、编码都是编造的：姓名"测试甲/乙"，身份证号用不存在的地址码，金额是随手写的测试数。

const PAY_AT: &str = "2026-12-22 09:30:00";
const PAY_BY: &str = "工资测试员";
const PAY_AT_LATER: &str = "2026-12-22 10:45:00";
const PAY_BY_LATER: &str = "复核员";

/// 迁移 004 建的十张表。
const PAYROLL_TABLES: [&str; 10] = [
    "pay_item",
    "pay_rule",
    "salary_standard",
    "pay_period",
    "pay_member",
    "pay_entry",
    "pay_adjustment",
    "tax_deduction",
    "tax_opening",
    "pay_snapshot",
];

/// 迁移 005 建的三张社保表。
const SOCIAL_TABLES: [&str; 3] = ["social_enrollment", "social_base", "social_arrears"];

/// 迁移 004 建的十二个触发器。
const PAYROLL_TRIGGERS: [&str; 12] = [
    "pay_member_locked_insert",
    "pay_member_locked_update",
    "pay_member_locked_delete",
    "pay_entry_locked_insert",
    "pay_entry_locked_update",
    "pay_entry_locked_delete",
    "pay_adjustment_locked_insert",
    "pay_adjustment_locked_update",
    "pay_adjustment_locked_delete",
    "pay_snapshot_locked_insert",
    "pay_snapshot_locked_delete",
    "pay_period_locked_reopen",
];

/// 迁移 005 建的三个触发器（欠款台账的封账触发器）。
const SOCIAL_TRIGGERS: [&str; 3] = [
    "social_arrears_locked_insert",
    "social_arrears_locked_update",
    "social_arrears_locked_delete",
];

fn pay_month(year: i16, month: i8) -> PayMonth {
    PayMonth::new(year, month).expect("测试用的工资月份有效")
}

fn tax_period(year: i16, month: i8) -> TaxPeriod {
    TaxPeriod::new(year, month).expect("测试用的税款所属期有效")
}

fn year_month(year: i16, month: i8) -> YearMonth {
    YearMonth::new(year, month).expect("测试用的年月有效")
}

fn new_pay_item(code: &str, name: &str) -> PayItem {
    PayItem {
        id: PayItemId(0),
        code: code.to_string(),
        name: name.to_string(),
        kind: PayItemKind::Earning,
        source: PaySource::Manual,
        formula: None,
        in_gross: true,
        in_social_total: false,
        tax_attribute: TaxAttribute::Taxable,
        in_union_base: false,
        rounding: Rounding::Cent,
        export_column: String::new(),
        export_header: String::new(),
        sort_order: 0,
        status: ItemStatus::Active,
        builtin: false,
        note: String::new(),
    }
}

fn new_period(month: PayMonth, tax_period: TaxPeriod) -> PayPeriod {
    PayPeriod {
        id: PayPeriodId(0),
        month,
        // 次月 1 日发
        planned_pay_date: month.next().expect("下个月").first_day().expect("1 日"),
        actual_pay_date: None,
        tax_period,
        status: PeriodStatus::Open,
        void_reason: String::new(),
        voided_at: String::new(),
        voided_by: String::new(),
        calculated_at: None,
        calculated_by: String::new(),
        rule_versions_json: String::new(),
        closed_at: String::new(),
        closed_by: String::new(),
        close_note: String::new(),
    }
}

fn new_member(period_id: PayPeriodId, employee: EmployeeId, department: DepartmentId) -> PayMember {
    PayMember {
        id: PayMemberId(0),
        period_id,
        employee_id: employee,
        pay_method: PayMethod::Annual,
        included: true,
        off_reason: String::new(),
        off_note: String::new(),
        joined_by: JoinSource::Rule,
        active: true,
        department_id: Some(department),
        agent_tax_cents: None,
        agent_tax_at: String::new(),
        agent_tax_by: String::new(),
        agent_tax_source: String::new(),
        negative_note: String::new(),
    }
}

fn new_entry(member_id: PayMemberId, item_id: PayItemId, amount: i64) -> PayEntry {
    PayEntry {
        id: PayEntryId(0),
        member_id,
        item_id,
        amount_cents: Some(amount),
        system_cents: Some(amount),
        text_value: String::new(),
        origin: EntryOrigin::Manual,
    }
}

fn new_adjustment(period_id: PayPeriodId, employee: EmployeeId) -> PayAdjustment {
    PayAdjustment {
        id: PayAdjustmentId(0),
        period_id,
        employee_id: employee,
        kind: AdjustmentKind::OneOff,
        amount_cents: 5_000,
        tax_method: TaxMethod::Merged,
        category: None,
        in_gross: false,
        in_union_base: false,
        reason: "测试用的一次性发放".to_string(),
        origin_period_id: None,
        auto: false,
        voided: false,
    }
}

fn new_snapshot(period_id: PayPeriodId, employee: EmployeeId) -> PaySnapshot {
    PaySnapshot {
        id: SnapshotId(0),
        period_id,
        employee_id: employee,
        document_json: r#"{"format":1,"note":"编造的快照"}"#.to_string(),
        result_json: r#"{"net_cents":123}"#.to_string(),
        appendix_json: "[]".to_string(),
        taken_at: PAY_AT_LATER.to_string(),
        taken_by: PAY_BY_LATER.to_string(),
    }
}

/// 二期工资测试用的一套底子：两个员工、两个工资项目、三个工资月份（2027-01、02、03，税款所属期都是次月）。
struct Payroll {
    employee: EmployeeId,
    other: EmployeeId,
    department: DepartmentId,
    item: PayItemId,
    another_item: PayItemId,
    /// 2027-03，一直是编辑中。
    open: PayPeriodId,
    /// 2027-02，先建成编辑中，测试往里写完数据再封账。
    closed: PayPeriodId,
    /// 2027-01，先建成编辑中，测试往里写完数据再作废。
    voided: PayPeriodId,
}

fn payroll_fixture(storage: &mut Storage) -> Payroll {
    let ids = fixture(storage);
    let mut first = add_employee(storage, "20270101", "测试甲", 11);
    first.input.department_id = Some(ids.finance);
    storage.update_employee(&first, AT, BY).expect("部门");
    let mut second = add_employee(storage, "20270102", "测试乙", 12);
    second.input.department_id = Some(ids.finance);
    storage.update_employee(&second, AT, BY).expect("部门");
    let mut item = new_pay_item("custom_901", "测试补贴");
    storage
        .insert_pay_item(&mut item, PAY_AT, PAY_BY)
        .expect("工资项目");
    let mut another = new_pay_item("custom_902", "测试扣款");
    another.kind = PayItemKind::Deduction;
    another.in_gross = false;
    storage
        .insert_pay_item(&mut another, PAY_AT, PAY_BY)
        .expect("工资项目");
    let mut periods = Vec::new();
    for (month, tax) in [
        (pay_month(2027, 1), tax_period(2027, 2)),
        (pay_month(2027, 2), tax_period(2027, 3)),
        (pay_month(2027, 3), tax_period(2027, 4)),
    ] {
        let mut period = new_period(month, tax);
        storage
            .insert_pay_period(&mut period, PAY_AT, PAY_BY)
            .expect("工资月份");
        periods.push(period.id);
    }
    Payroll {
        employee: first.id,
        other: second.id,
        department: ids.finance,
        item: item.id,
        another_item: another.id,
        open: periods[2],
        closed: periods[1],
        voided: periods[0],
    }
}

/// 改一个工资月份的状态，连同封账、作废要填的时间、操作人、原因。
fn set_period_status(storage: &mut Storage, id: PayPeriodId, status: PeriodStatus) {
    let mut period = read_back(storage.pay_period(id));
    period.status = status;
    match status {
        PeriodStatus::Closed => {
            period.closed_at = PAY_AT_LATER.to_string();
            period.closed_by = PAY_BY_LATER.to_string();
        }
        PeriodStatus::Voided => {
            period.void_reason = "误建".to_string();
            period.voided_at = PAY_AT_LATER.to_string();
            period.voided_by = PAY_BY_LATER.to_string();
        }
        PeriodStatus::Open => {}
    }
    storage
        .update_pay_period(&period, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改状态");
}

fn read_back<T>(result: Result<Option<T>, StorageError>) -> T {
    result.expect("读出来").expect("有这一条")
}

fn all<T>(result: Result<Vec<T>, StorageError>) -> Vec<T> {
    result.expect("读出来")
}

fn texts(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

/// 仓储函数返回的错误是封账触发器拒绝的。
fn locked<T: std::fmt::Debug>(result: Result<T, StorageError>) {
    let error = result.expect_err("触发器拦住了");
    assert!(pay::is_locked_period(&error), "{error}");
    assert!(
        !error.is_unique_violation() && !error.is_foreign_key_violation(),
        "{error}"
    );
}

fn foreign_key<T: std::fmt::Debug>(result: Result<T, StorageError>) {
    let error = result.expect_err("引用了不存在的记录");
    assert!(error.is_foreign_key_violation(), "{error}");
}

fn unique<T: std::fmt::Debug>(result: Result<T, StorageError>) {
    let error = result.expect_err("已经有一条一样的");
    assert!(error.is_unique_violation(), "{error}");
}

/// 直接用 SQL 写库，断言被拒的原因是封账触发器那句话；返回 `pay::is_locked_period` 认不认得出来。
fn raw_write_is_locked(conn: &Connection, sql: &str, values: &[i64]) -> bool {
    let result = conn.execute(sql, rusqlite::params_from_iter(values.iter().copied()));
    let error = StorageError::from(result.expect_err("触发器拦住了"));
    assert!(
        error.to_string().contains(pay::PERIOD_LOCKED_MESSAGE),
        "{error}"
    );
    assert!(
        !error.is_unique_violation() && !error.is_foreign_key_violation(),
        "{error}"
    );
    pay::is_locked_period(&error)
}

/// 绕开仓储函数、直接用 SQL 往名单、工资表、补差记录写的十条语句（插入、修改、删除、UPSERT 各有）。
/// `rows` 是这个月份里已有的成员、格子、补差的编号。
fn raw_payroll_writes(
    f: &Payroll,
    period: PayPeriodId,
    rows: (PayMemberId, PayEntryId, PayAdjustmentId),
) -> Vec<(&'static str, Vec<i64>)> {
    let (member, entry, adjustment) = rows;
    vec![
        (
            "INSERT INTO pay_member (period_id, employee_id, pay_method, created_at, updated_at)
             VALUES (?1, ?2, 'annual', '2026-12-22 09:30:00', '2026-12-22 09:30:00')",
            vec![period.0, f.other.0],
        ),
        (
            "UPDATE pay_member SET negative_note = '欠扣' WHERE id = ?1",
            vec![member.0],
        ),
        ("DELETE FROM pay_member WHERE id = ?1", vec![member.0]),
        (
            "INSERT INTO pay_entry (member_id, item_id, amount_cents, created_at, updated_at)
             VALUES (?1, ?2, 1, '2026-12-22 09:30:00', '2026-12-22 09:30:00')",
            vec![member.0, f.another_item.0],
        ),
        (
            "UPDATE pay_entry SET amount_cents = 1 WHERE id = ?1",
            vec![entry.0],
        ),
        ("DELETE FROM pay_entry WHERE id = ?1", vec![entry.0]),
        (
            "INSERT INTO pay_entry (member_id, item_id, amount_cents, created_at, updated_at)
             VALUES (?1, ?2, 1, '2026-12-22 09:30:00', '2026-12-22 09:30:00')
             ON CONFLICT (member_id, item_id) DO UPDATE SET amount_cents = 1",
            vec![member.0, f.item.0],
        ),
        (
            "INSERT INTO pay_adjustment (period_id, employee_id, kind, amount_cents, tax_method, reason,
                                          created_at, updated_at)
             VALUES (?1, ?2, 'one_off', 100, 'merged', '测试', '2026-12-22 09:30:00', '2026-12-22 09:30:00')",
            vec![period.0, f.employee.0],
        ),
        (
            "UPDATE pay_adjustment SET voided = 1 WHERE id = ?1",
            vec![adjustment.0],
        ),
        (
            "DELETE FROM pay_adjustment WHERE id = ?1",
            vec![adjustment.0],
        ),
    ]
}

/// 名单、工资表、补差记录三张表的全量，用来确认被拒的语句一行都没有写进去。
fn payroll_rows(conn: &Connection) -> [Vec<Vec<rusqlite::types::Value>>; 3] {
    [
        dump_table(conn, "pay_member"),
        dump_table(conn, "pay_entry"),
        dump_table(conn, "pay_adjustment"),
    ]
}

/// 一张表的全量：每行每列的值，按 rowid 排。升级前后拿它逐字段比；表名、列名都来自测试自己的常量。
fn dump_table(conn: &Connection, table: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let mut stmt = conn
        .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
        .expect("准备查询");
    let columns = stmt.column_count();
    let rows = stmt
        .query_map([], |row| {
            (0..columns)
                .map(|index| row.get(index))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .expect("读表");
    rows.map(|row| row.expect("读一行")).collect()
}

/// 库里每一张表的全量，按表名排。
fn dump_database(conn: &Connection) -> Vec<(String, Vec<Vec<rusqlite::types::Value>>)> {
    schema_names(conn, "table")
        .into_iter()
        .map(|table| {
            let rows = dump_table(conn, &table);
            (table, rows)
        })
        .collect()
}

/// 库里某一类结构对象的名字（表、触发器……），按名字排；SQLite 自己的内部表不算。
fn schema_names(conn: &Connection, kind: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT name FROM sqlite_master
             WHERE type = '{kind}' AND name NOT LIKE 'sqlite_%' ORDER BY name"
        ))
        .expect("准备查询");
    let names = stmt.query_map([], |row| row.get(0)).expect("读结构");
    names.map(|name| name.expect("名字")).collect()
}

/// 一张表的列名，按建表的顺序。
fn column_names(conn: &Connection, table: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .expect("准备查询");
    let names = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .expect("读列");
    names.map(|name| name.expect("列名")).collect()
}

fn user_version(conn: &Connection) -> i64 {
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("结构版本")
}

/// 某一行里几列的文字（查创建、修改的时间和操作人用）。
fn texts_of(conn: &Connection, table: &str, id: i64, columns: &[&str]) -> Vec<String> {
    conn.query_row(
        &format!("SELECT {} FROM {table} WHERE id = ?1", columns.join(", ")),
        [id],
        |row| {
            columns
                .iter()
                .map(|column| row.get::<_, String>(*column))
                .collect::<rusqlite::Result<Vec<_>>>()
        },
    )
    .expect("读列")
}

/// 某种字典里一个取值被引用的次数。
fn dict_count(storage: &Storage, type_code: &str, code: &str) -> u32 {
    storage
        .dict_items(type_code)
        .expect("取值")
        .into_iter()
        .find(|item| item.code == code)
        .expect("取值存在")
        .reference_count
}

#[test]
fn the_lock_message_in_migration_004_matches_the_rust_constant() {
    // 服务层靠"错误里含有这句话"认出封账触发器，脚本和 Rust 常量必须一字不差
    let (version, sql) = hr_storage::migrate::MIGRATIONS[3];
    assert_eq!(version, 4);
    assert_eq!(
        sql.matches(pay::PERIOD_LOCKED_MESSAGE).count(),
        9,
        "名单、工资表、补差记录各三个触发器，每个一句"
    );
}

#[test]
fn migration_004_only_adds_tables_and_leaves_old_data_untouched() {
    let root = TempDir::new("migration_004");
    // 用升级前的三个脚本建一个一期的库（结构版本 3），往几张表里写几行一期的数据
    let db = root.path().join(hr_storage::data_dir::DB_FILE);
    std::fs::create_dir_all(root.path()).expect("建目录");
    let old = Connection::open(&db).expect("旧库");
    old.execute_batch("PRAGMA foreign_keys = ON;")
        .expect("外键");
    for (_, sql) in &hr_storage::migrate::MIGRATIONS[0..3] {
        old.execute_batch(sql).expect("升级前的脚本");
    }
    old.execute_batch(&format!(
        r#"
        INSERT INTO unit (id, code, name, short_name, created_at, updated_at)
            VALUES (1, 'HQ', '示例公司', '示例', '{AT}', '{AT}');
        INSERT INTO department (id, unit_id, code, name, created_at, updated_at)
            VALUES (1, 1, 'FIN', '财务部', '{AT}', '{AT}');
        INSERT INTO dict_type (code, name, usage, group_kind, created_at, updated_at)
            VALUES ('education_mode', '教育形式', '', 'business', '{AT}', '{AT}');
        INSERT INTO dict_item (type_code, code, name, sort_order, description, enabled, attrs, builtin,
                                created_at, updated_at, updated_by)
            VALUES ('education_mode', 'in_service', '非全日制', 1, '', 1, '{{}}', 0, '{AT}', '{AT}', '{BY}');
        INSERT INTO employee (id, employee_no, name, id_number, employment_status, department_id,
                               work_start_date, company_entry_date, first_entry_date, voided,
                               created_at, updated_at)
            VALUES (1, '20150001', '测试甲', '00000019800101001', 'left', 1, '2010-5', '2015-04-01',
                    '2015-04-01', 0, '{AT}', '{AT}'),
                   (2, '20150002', '测试乙', '00000019800101002', 'on_duty', 1, '2010-5', '2015-04-01',
                    '2015-04-01', 0, '{AT}', '{AT}');
        INSERT INTO employment_contract (id, employee_id, seq, contract_type, start_date, end_date, voided,
                                          created_at, updated_at, created_by, updated_by)
            VALUES (1, 2, 0, 'fixed', '2015-04-01', '2018-03-31', 0, '{AT}', '{AT}', '{BY}', '{BY}');
        INSERT INTO departure (id, employee_id, leave_date, reason, voided, created_at, updated_at)
            VALUES (1, 1, '2026-03-31', 'retire', 0, '{AT}', '{AT}');
        INSERT INTO employment_change (id, employee_id, change_type, effective_date, before_json, after_json,
                                        reason, operator, created_at, voided, voided_at, voided_by,
                                        void_reason, before_ref, after_ref)
            VALUES (1, 1, 'leave', '2026-03-31', '{{}}', '{{}}', '退休办理', '{BY}', '{AT}', 0, '', '', '', '', '');
        INSERT INTO app_parameter (key, value_text, updated_at)
            VALUES ('status_flow.transitions', '[{{"from":"on_duty","to":"left","change_types":["leave"]}}]', '{AT}');
        INSERT INTO app_setting (key, value_json, updated_at)
            VALUES ('ui.appearance', '"light"', '{AT}');
        INSERT INTO audit_log (id, acted_at, actor, action, entity_type, entity_id, summary)
            VALUES (1, '{AT}', '{BY}', 'insert', 'employee', '1', '登记员工');
        PRAGMA user_version = 3;"#
    ))
    .expect("升级前的数据");
    assert_eq!(user_version(&old), 3);
    let before = dump_database(&old);
    assert_eq!(before.len(), 21, "一期的库有 21 张表");
    assert_eq!(
        before.iter().filter(|(_, rows)| !rows.is_empty()).count(),
        11,
        "往 11 张表里写了数据，升级前后才比得出东西"
    );
    drop(old);

    let (storage, report) = root.open(AT);
    assert_eq!(
        report.migrated,
        vec![4, 5],
        "从 003 升上来只执行了 004 和 005（都是只加东西的脚本）"
    );
    let made = report.backup.expect("迁移之前先备份");
    assert!(
        made.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(backup::PREFIX_PRE_MIGRATE),
        "备份文件以 pre-migrate- 开头"
    );
    assert!(made.is_file());
    // 备份里是升级之前的样子：结构版本 3、没有工资表、每一行都和升级前相同
    let copy = Connection::open(&made).expect("打开备份");
    assert_eq!(user_version(&copy), 3);
    assert_eq!(dump_database(&copy), before);

    // 升级之后：旧表每一行逐字段相同，多出来的只有十三张空表和十五个触发器
    let conn = storage.connection();
    let phase2_tables: Vec<&str> = PAYROLL_TABLES
        .iter()
        .chain(SOCIAL_TABLES.iter())
        .copied()
        .collect();
    let (old_tables, new_tables): (Vec<_>, Vec<_>) = dump_database(conn)
        .into_iter()
        .partition(|(table, _)| !phase2_tables.contains(&table.as_str()));
    assert_eq!(old_tables, before, "旧表的每一行和升级前逐字段相同");
    assert_eq!(new_tables.len(), phase2_tables.len());
    for (table, rows) in &new_tables {
        assert!(rows.is_empty(), "{table} 应当是空表");
    }
    let mut expected_triggers: Vec<String> = PAYROLL_TRIGGERS
        .iter()
        .chain(SOCIAL_TRIGGERS.iter())
        .map(|name| name.to_string())
        .collect();
    expected_triggers.sort();
    assert_eq!(
        schema_names(conn, "trigger"),
        expected_triggers,
        "一期的库没有触发器，升级后只多这十五个"
    );
    let hosts: Vec<String> = conn
        .prepare(
            "SELECT DISTINCT tbl_name FROM sqlite_master WHERE type = 'trigger' ORDER BY tbl_name",
        )
        .expect("准备查询")
        .query_map([], |row| row.get(0))
        .expect("读触发器")
        .map(|name| name.expect("表名"))
        .collect();
    assert_eq!(
        hosts,
        [
            "pay_adjustment",
            "pay_entry",
            "pay_member",
            "pay_period",
            "pay_snapshot",
            "social_arrears"
        ],
        "触发器全部挂在新表上，一期的表一个都没碰"
    );
    assert_eq!(
        hr_storage::migrate::current_version(conn).expect("结构版本"),
        5,
        "库的结构版本升到 5"
    );
    assert!(storage.integrity_ok().expect("自检"));
    // pay_adjustment 多出来的 auto 列：默认值 0（已有的补差记录读出来都是"使用者手工登记的"）。
    // 预置工资项目在迁移里一个都不改——pay_item 是新表、是空的（上面的断言已覆盖），预置由 hr-app 的 seed 补
    let auto_default: String = conn
        .query_row(
            "SELECT dflt_value FROM pragma_table_info('pay_adjustment') WHERE name = 'auto'",
            [],
            |row| row.get(0),
        )
        .expect("pay_adjustment 的 auto 列存在");
    assert_eq!(auto_default, "0");
    drop(storage);

    // 再打开一次没有事情可做，也就不再备份
    let (_, again) = root.open("2026-12-23 08:00:00");
    assert!(again.migrated.is_empty());
    assert_eq!(again.backup, None);
}

#[test]
fn payroll_tables_round_trip_every_column() {
    let root = TempDir::new("payroll_round_trip");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);

    // ---- pay_item：每个字段都给非默认值 ----
    let mut item = PayItem {
        id: PayItemId(0),
        code: "custom_777".to_string(),
        name: "测试岗位津贴".to_string(),
        kind: PayItemKind::Deduction,
        source: PaySource::Formula,
        formula: Some(PayFormula::UnionFee),
        in_gross: false,
        in_social_total: true,
        tax_attribute: TaxAttribute::PreTaxInsurance,
        in_union_base: true,
        rounding: Rounding::TenYuan(RoundMethod::Ceil),
        export_column: "M".to_string(),
        export_header: "现行表里的表头".to_string(),
        sort_order: 37,
        status: ItemStatus::Inactive,
        builtin: true,
        note: "每个字段都不是默认值".to_string(),
    };
    storage
        .insert_pay_item(&mut item, PAY_AT, PAY_BY)
        .expect("写工资项目");
    assert!(item.id.0 > 0, "编号回填");
    assert_eq!(
        read_back(storage.pay_item(item.id)),
        item,
        "pay_item 每个字段写进去再读出来相等"
    );
    assert!(all(storage.pay_items()).contains(&item));
    // 创建、修改的时间和操作人由 at、by 填（结构体不带这几列）
    let stamps = ["created_at", "updated_at", "created_by", "updated_by"];
    assert_eq!(
        texts_of(storage.connection(), "pay_item", item.id.0, &stamps),
        texts(&[PAY_AT, PAY_AT, PAY_BY, PAY_BY])
    );
    let mut changed = item.clone();
    changed.name = "改名后的津贴".to_string();
    changed.formula = None;
    changed.rounding = Rounding::Yuan(RoundMethod::Floor);
    changed.export_header = "改过的表头".to_string();
    changed.status = ItemStatus::Active;
    changed.tax_attribute = TaxAttribute::OtherDeduction;
    changed.in_union_base = false;
    storage
        .update_pay_item(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改工资项目");
    assert_eq!(
        read_back(storage.pay_item(item.id)),
        changed,
        "修改写了哪些字段就读回哪些"
    );
    assert_eq!(
        texts_of(storage.connection(), "pay_item", item.id.0, &stamps),
        texts(&[PAY_AT, PAY_AT_LATER, PAY_BY, PAY_BY_LATER]),
        "创建的不动，修改的更新"
    );
    // 改一条不存在的记录
    let mut missing = changed.clone();
    missing.id = PayItemId(9999);
    assert!(matches!(
        storage.update_pay_item(&missing, PAY_AT, PAY_BY),
        Err(StorageError::NotFound("工资项目"))
    ));
    // 只填必填列时其余各列是契约里的默认值；export_header 默认是空串
    storage
        .connection()
        .execute(
            "INSERT INTO pay_item (code, name, kind, source, created_at, updated_at)
             VALUES ('raw_item', '只填必填的', 'text', 'manual', ?1, ?1)",
            [PAY_AT],
        )
        .expect("只填必填列");
    let raw = all(storage.pay_items())
        .into_iter()
        .find(|candidate| candidate.code == "raw_item")
        .expect("刚写进去的");
    assert_eq!(
        (raw.in_gross, raw.in_social_total, raw.in_union_base),
        (false, false, false)
    );
    assert_eq!(raw.tax_attribute, TaxAttribute::None);
    assert_eq!(raw.rounding, Rounding::Cent);
    assert_eq!(
        (
            raw.export_column.as_str(),
            raw.export_header.as_str(),
            raw.note.as_str()
        ),
        ("", "", "")
    );
    assert_eq!(
        (raw.sort_order, raw.status, raw.builtin, raw.formula),
        (0, ItemStatus::Active, false, None)
    );
    // 公式槽：空串、NULL、认不出的文字都读成"没有"
    let conn = storage.connection();
    for stored in ["''", "NULL", "'no_such_formula'"] {
        conn.execute(
            &format!("UPDATE pay_item SET formula = {stored} WHERE id = ?1"),
            [raw.id.0],
        )
        .expect("改公式槽");
        assert_eq!(
            read_back(storage.pay_item(raw.id)).formula,
            None,
            "公式槽存成 {stored}"
        );
    }

    // ---- pay_rule ----
    let mut rule = PayRule {
        id: PayRuleId(0),
        rule_key: "pay.test_ratio".to_string(),
        effective_from: year_month(2026, 1),
        value_text: "0.40".to_string(),
        note: "测试用的版本".to_string(),
        voided: false,
    };
    storage
        .insert_pay_rule(&mut rule, PAY_AT, PAY_BY)
        .expect("写规则参数");
    assert_eq!(read_back(storage.pay_rule(rule.id)), rule);
    // 年月写成 2026-01（月份补足两位），不是给人看的 2026-1
    let stored: String = storage
        .connection()
        .query_row(
            "SELECT effective_from FROM pay_rule WHERE id = ?1",
            [rule.id.0],
            |row| row.get(0),
        )
        .expect("生效月份");
    assert_eq!(stored, "2026-01");
    let mut changed = rule.clone();
    changed.effective_from = year_month(2026, 2);
    changed.value_text = "0.45".to_string();
    changed.note = "改过的版本".to_string();
    storage
        .update_pay_rule(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改规则参数");
    assert_eq!(read_back(storage.pay_rule(rule.id)), changed);
    storage
        .void_pay_rule(rule.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废一版");
    changed.voided = true;
    assert_eq!(
        read_back(storage.pay_rule(rule.id)),
        changed,
        "作废是打标记，行还在"
    );
    assert!(matches!(
        storage.void_pay_rule(rule.id, PAY_AT_LATER, PAY_BY_LATER),
        Err(StorageError::NotFound("规则参数"))
    ));
    let mut later = PayRule {
        id: PayRuleId(0),
        rule_key: "pay.test_ratio".to_string(),
        effective_from: year_month(2027, 11),
        value_text: "0.50".to_string(),
        note: String::new(),
        voided: false,
    };
    storage
        .insert_pay_rule(&mut later, PAY_AT, PAY_BY)
        .expect("第二版");
    assert_eq!(read_back(storage.pay_rule(later.id)), later);
    // 作废一版之后，同键同月份可以再写一版
    let mut again = PayRule {
        id: PayRuleId(0),
        rule_key: "pay.test_ratio".to_string(),
        effective_from: year_month(2026, 1),
        value_text: "0.41".to_string(),
        note: String::new(),
        voided: false,
    };
    storage
        .insert_pay_rule(&mut again, PAY_AT, PAY_BY)
        .expect("重写一版");
    assert_eq!(read_back(storage.pay_rule(again.id)), again);
    let versions: Vec<(YearMonth, String, bool)> = all(storage.pay_rules())
        .into_iter()
        .map(|version| {
            (
                version.effective_from,
                version.value_text.clone(),
                version.voided,
            )
        })
        .collect();
    assert_eq!(
        versions,
        [
            (year_month(2026, 1), "0.41".to_string(), false),
            (year_month(2026, 2), "0.45".to_string(), true),
            (year_month(2027, 11), "0.50".to_string(), false),
        ],
        "按键、生效月份排列，作废的也在"
    );

    // ---- salary_standard ----
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: f.employee,
        method: PayMethod::Monthly,
        effective_from: year_month(2026, 1),
        effective_to: Some(year_month(2026, 12)),
        amount_cents: 12_345_600,
        source: StandardSource::EarlyRetirement,
        note: "办内退时生成".to_string(),
        voided: false,
    };
    storage
        .insert_salary_standard(&mut standard, PAY_AT, PAY_BY)
        .expect("写薪酬标准");
    assert_eq!(
        read_back(storage.salary_standard(standard.id)),
        standard,
        "salary_standard 每个字段"
    );
    let mut changed = standard.clone();
    changed.method = PayMethod::Annual;
    changed.effective_from = year_month(2027, 1);
    changed.effective_to = None;
    changed.amount_cents = 36_000_000;
    changed.source = StandardSource::Manual;
    storage
        .update_salary_standard(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改薪酬标准");
    assert_eq!(
        read_back(storage.salary_standard(standard.id)),
        changed,
        "截止月份清空后读回来是没有"
    );
    let mut other = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: f.other,
        method: PayMethod::Annual,
        effective_from: year_month(2026, 1),
        effective_to: None,
        amount_cents: 20_000_000,
        source: StandardSource::Manual,
        note: String::new(),
        voided: false,
    };
    storage
        .insert_salary_standard(&mut other, PAY_AT, PAY_BY)
        .expect("第二个人的");
    assert_eq!(
        read_back(storage.salary_standard(other.id)),
        other,
        "截止月份没填，读回来是没有"
    );
    assert_eq!(
        all(storage.salary_standards(Some(f.employee), false)),
        [changed.clone()]
    );
    assert_eq!(
        all(storage.salary_standards(None, false)),
        [changed.clone(), other.clone()],
        "按员工、生效月份排列"
    );
    storage
        .void_salary_standard(other.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废一段");
    assert!(all(storage.salary_standards(Some(f.other), false)).is_empty());
    other.voided = true;
    assert_eq!(
        all(storage.salary_standards(Some(f.other), true)),
        [other.clone()],
        "要作废的得明说"
    );
    assert!(matches!(
        storage.void_salary_standard(other.id, PAY_AT_LATER, PAY_BY_LATER),
        Err(StorageError::NotFound("薪酬标准"))
    ));

    // ---- pay_period ----
    let mut period = new_period(pay_month(2026, 12), tax_period(2027, 1));
    period.actual_pay_date = Some(day(2027, 1, 9));
    period.calculated_at = Some("2026-12-28 16:00:00".to_string());
    period.calculated_by = PAY_BY.to_string();
    period.rule_versions_json = r#"{"pay.test_ratio":["2026-01","0.40"]}"#.to_string();
    storage
        .insert_pay_period(&mut period, PAY_AT, PAY_BY)
        .expect("写工资月份");
    assert_eq!(read_back(storage.pay_period(period.id)), period);
    period.status = PeriodStatus::Closed;
    period.planned_pay_date = day(2027, 1, 10);
    period.closed_at = "2027-01-05 17:20:00".to_string();
    period.closed_by = "封账人".to_string();
    period.close_note = "封账说明".to_string();
    storage
        .update_pay_period(&period, PAY_AT_LATER, PAY_BY_LATER)
        .expect("封账");
    assert_eq!(
        read_back(storage.pay_period(period.id)),
        period,
        "封账信息、更正的发放日期都写了"
    );
    assert_eq!(
        read_back(storage.pay_period_by_month(pay_month(2026, 12))).id,
        period.id
    );
    assert!(
        storage
            .pay_period_by_month(pay_month(1999, 1))
            .expect("按月份取")
            .is_none()
    );
    let mut voided = new_period(pay_month(2026, 11), tax_period(2026, 12));
    storage
        .insert_pay_period(&mut voided, PAY_AT, PAY_BY)
        .expect("写工资月份");
    voided.status = PeriodStatus::Voided;
    voided.void_reason = "误建".to_string();
    voided.voided_at = PAY_AT_LATER.to_string();
    voided.voided_by = PAY_BY_LATER.to_string();
    storage
        .update_pay_period(&voided, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废");
    assert_eq!(read_back(storage.pay_period(voided.id)), voided);
    // 查询：新的在前；按税款所属期取时工资月份从小到大
    let months: Vec<PayMonth> = all(storage.pay_periods())
        .into_iter()
        .map(|candidate| candidate.month)
        .collect();
    assert_eq!(
        months,
        [
            pay_month(2027, 3),
            pay_month(2027, 2),
            pay_month(2027, 1),
            pay_month(2026, 12),
            pay_month(2026, 11),
        ]
    );
    assert_eq!(read_back(storage.last_pay_period()).id, f.open);
    for month in [pay_month(2027, 4), pay_month(2027, 5)] {
        let mut extra = new_period(month, tax_period(2027, 5));
        storage
            .insert_pay_period(&mut extra, PAY_AT, PAY_BY)
            .expect("写工资月份");
    }
    let in_tax: Vec<PayMonth> = all(storage.pay_periods_in_tax_period(tax_period(2027, 5)))
        .into_iter()
        .map(|candidate| candidate.month)
        .collect();
    assert_eq!(in_tax, [pay_month(2027, 4), pay_month(2027, 5)]);
    assert!(all(storage.pay_periods_in_tax_period(tax_period(2030, 1))).is_empty());

    // ---- pay_member ----
    let mut member = new_member(f.open, f.employee, f.department);
    member.pay_method = PayMethod::Monthly;
    member.included = false;
    member.off_reason = "long_sick".to_string();
    member.off_note = "住院两个月".to_string();
    member.joined_by = JoinSource::Manual;
    member.active = false;
    member.agent_tax_cents = Some(34_567);
    member.agent_tax_at = "2027-03-02 10:00:00".to_string();
    member.agent_tax_by = PAY_BY.to_string();
    member.agent_tax_source = "typed".to_string();
    member.negative_note = "欠扣，下月补".to_string();
    storage
        .insert_pay_member(&mut member, PAY_AT, PAY_BY)
        .expect("写名单");
    assert_eq!(
        read_back(storage.pay_member(member.id)),
        member,
        "pay_member 每个字段"
    );
    assert_eq!(read_back(storage.pay_member_of(f.open, f.employee)), member);
    assert_eq!(
        texts_of(
            storage.connection(),
            "pay_member",
            member.id.0,
            &["created_at", "updated_at", "updated_by"]
        ),
        texts(&[PAY_AT, PAY_AT, PAY_BY]),
        "名单只有修改人，没有创建人"
    );
    assert!(!column_names(storage.connection(), "pay_member").contains(&"created_by".to_string()));
    let mut changed = member.clone();
    changed.pay_method = PayMethod::Annual;
    changed.included = true;
    changed.off_reason.clear();
    changed.off_note.clear();
    changed.joined_by = JoinSource::Rule;
    changed.active = true;
    changed.department_id = None;
    changed.agent_tax_cents = None;
    changed.agent_tax_at.clear();
    changed.agent_tax_by.clear();
    changed.agent_tax_source.clear();
    changed.negative_note.clear();
    storage
        .update_pay_member(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改名单");
    assert_eq!(
        read_back(storage.pay_member(member.id)),
        changed,
        "部门、扣缴端税额清空后读回来是没有"
    );
    let mut other_member = new_member(f.open, f.other, f.department);
    other_member.department_id = None;
    storage
        .insert_pay_member(&mut other_member, PAY_AT, PAY_BY)
        .expect("写名单");
    assert_eq!(
        read_back(storage.pay_member_of(f.open, f.other)),
        other_member
    );
    assert_eq!(all(storage.pay_members(f.open)).len(), 2);
    assert!(all(storage.pay_members(f.closed)).is_empty());

    // ---- pay_entry ----
    let mut entry = new_entry(member.id, f.item, 0);
    entry.amount_cents = Some(-123_456);
    entry.system_cents = Some(98_765);
    entry.text_value = "补扣上月多发的".to_string();
    entry.origin = EntryOrigin::Override;
    storage
        .insert_pay_entry(&mut entry, PAY_AT, PAY_BY)
        .expect("写格子");
    assert_eq!(all(storage.pay_entries_of(member.id)), [entry.clone()]);
    let mut changed = entry.clone();
    changed.amount_cents = None;
    changed.system_cents = None;
    changed.text_value = "文字项".to_string();
    changed.origin = EntryOrigin::Manual;
    storage
        .update_pay_entry(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改格子");
    // 文字项：金额为空
    let mut text = new_entry(member.id, f.another_item, 0);
    text.amount_cents = None;
    text.system_cents = None;
    text.text_value = "备注".to_string();
    storage
        .insert_pay_entry(&mut text, PAY_AT, PAY_BY)
        .expect("写文字项");
    assert_eq!(
        all(storage.pay_entries_of(member.id)),
        [changed.clone(), text.clone()],
        "按项目编号排列"
    );

    // ---- pay_adjustment ----
    let mut adjustment = new_adjustment(f.open, f.employee);
    adjustment.kind = AdjustmentKind::TaxDifference;
    adjustment.amount_cents = -3_500;
    adjustment.tax_method = TaxMethod::None;
    adjustment.category = Some(NoTaxCategory::CollectTax);
    adjustment.in_gross = true;
    adjustment.in_union_base = true;
    adjustment.reason = "封账后发现的税额差异".to_string();
    adjustment.origin_period_id = Some(f.closed);
    storage
        .insert_pay_adjustment(&mut adjustment, PAY_AT, PAY_BY)
        .expect("写补差记录");
    assert_eq!(
        read_back(storage.pay_adjustment(adjustment.id)),
        adjustment,
        "pay_adjustment 每个字段"
    );
    let mut changed = adjustment.clone();
    changed.kind = AdjustmentKind::OneOff;
    changed.amount_cents = 6_000;
    changed.tax_method = TaxMethod::Merged;
    changed.category = None;
    changed.in_gross = false;
    changed.in_union_base = false;
    changed.reason = "节日慰问".to_string();
    changed.origin_period_id = None;
    storage
        .update_pay_adjustment(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改补差记录");
    assert_eq!(
        read_back(storage.pay_adjustment(adjustment.id)),
        changed,
        "名目、原月份清空后读回来是没有"
    );
    // 名目列按契约是 NOT NULL、默认空串：空串、认不出的文字都读成"没有"，NULL 写不进去
    let conn = storage.connection();
    for stored in ["''", "'no_such_category'"] {
        conn.execute(
            &format!("UPDATE pay_adjustment SET category = {stored} WHERE id = ?1"),
            [changed.id.0],
        )
        .expect("改名目");
        assert_eq!(
            read_back(storage.pay_adjustment(changed.id)).category,
            None,
            "名目存成 {stored}"
        );
    }
    assert!(
        conn.execute(
            "UPDATE pay_adjustment SET category = NULL WHERE id = ?1",
            [changed.id.0],
        )
        .is_err(),
        "名目不能用 NULL 表示没有"
    );
    let mut second = new_adjustment(f.open, f.other);
    storage
        .insert_pay_adjustment(&mut second, PAY_AT, PAY_BY)
        .expect("写补差记录");
    let mut third = new_adjustment(f.closed, f.employee);
    storage
        .insert_pay_adjustment(&mut third, PAY_AT, PAY_BY)
        .expect("写补差记录");
    assert_eq!(
        all(storage.pay_adjustments(Some(f.open), Some(f.employee), false)),
        [changed.clone()]
    );
    assert_eq!(
        all(storage.pay_adjustments(Some(f.open), None, false)),
        [changed.clone(), second.clone()],
        "按登记先后"
    );
    assert_eq!(
        all(storage.pay_adjustments(None, Some(f.employee), false)),
        [changed.clone(), third.clone()]
    );
    assert_eq!(all(storage.pay_adjustments(None, None, true)).len(), 3);
    storage
        .void_pay_adjustment(second.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废一笔");
    second.voided = true;
    assert_eq!(
        all(storage.pay_adjustments(Some(f.open), None, false)),
        [changed.clone()],
        "默认不含作废的"
    );
    assert_eq!(
        all(storage.pay_adjustments(Some(f.open), None, true)),
        [changed.clone(), second.clone()]
    );
    assert_eq!(
        read_back(storage.pay_adjustment(second.id)),
        second.clone(),
        "作废是打标记，按编号仍取得到"
    );
    assert!(matches!(
        storage.void_pay_adjustment(second.id, PAY_AT_LATER, PAY_BY_LATER),
        Err(StorageError::NotFound("补差记录"))
    ));

    // ---- tax_deduction ----
    let mut deduction = TaxDeduction {
        id: TaxDeductionId(0),
        employee_id: f.employee,
        kind: "housing_loan".to_string(),
        amount_cents: 13_300,
        start_month: tax_period(2026, 1),
        end_month: Some(tax_period(2027, 12)),
        note: "房贷利息".to_string(),
        voided: false,
    };
    storage
        .insert_tax_deduction(&mut deduction, PAY_AT, PAY_BY)
        .expect("写扣除记录");
    assert_eq!(
        read_back(storage.tax_deduction(deduction.id)),
        deduction,
        "tax_deduction 每个字段"
    );
    let mut changed = deduction.clone();
    changed.kind = "housing_rent".to_string();
    changed.amount_cents = 15_000_000;
    changed.end_month = None;
    changed.note.clear();
    storage
        .update_tax_deduction(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改扣除记录");
    assert_eq!(
        read_back(storage.tax_deduction(deduction.id)),
        changed,
        "结束月份清空后读回来是没有"
    );
    let mut second = TaxDeduction {
        id: TaxDeductionId(0),
        employee_id: f.other,
        kind: "elderly_support".to_string(),
        amount_cents: 3_000_000,
        start_month: tax_period(2026, 1),
        end_month: None,
        note: String::new(),
        voided: false,
    };
    storage
        .insert_tax_deduction(&mut second, PAY_AT, PAY_BY)
        .expect("写扣除记录");
    assert_eq!(
        read_back(storage.tax_deduction(second.id)),
        second,
        "结束月份没填，读回来是没有"
    );
    assert_eq!(
        all(storage.tax_deductions(Some(f.employee), false)),
        [changed.clone()]
    );
    assert_eq!(
        all(storage.tax_deductions(None, false)),
        [changed.clone(), second.clone()]
    );
    storage
        .void_tax_deduction(second.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废一条");
    second.voided = true;
    assert_eq!(all(storage.tax_deductions(None, false)), [changed.clone()]);
    assert_eq!(
        all(storage.tax_deductions(None, true)),
        [changed.clone(), second.clone()]
    );
    assert!(matches!(
        storage.void_tax_deduction(second.id, PAY_AT_LATER, PAY_BY_LATER),
        Err(StorageError::NotFound("扣除记录"))
    ));

    // ---- tax_opening ----
    let mut opening = TaxOpening {
        id: TaxOpeningId(0),
        employee_id: f.employee,
        tax_year: 2026,
        as_of_month: tax_period(2026, 11),
        cumulative_income_cents: 1_200_000_000,
        cumulative_special_deduction_cents: 60_000_000,
        cumulative_extra_deduction_cents: 24_000_000,
        cumulative_tax_cents: 36_000_000,
        months_employed: 11,
        source: "typed".to_string(),
        note: "启用时录入".to_string(),
    };
    storage
        .insert_tax_opening(&mut opening, PAY_AT, PAY_BY)
        .expect("写期初累计数");
    assert_eq!(
        read_back(storage.tax_opening(f.employee, 2026)),
        opening,
        "tax_opening 每个字段"
    );
    assert!(
        storage
            .tax_opening(f.employee, 2025)
            .expect("按年度取")
            .is_none()
    );
    let mut changed = opening.clone();
    changed.as_of_month = tax_period(2026, 12);
    changed.cumulative_income_cents = 1_300_000_000;
    changed.cumulative_special_deduction_cents = 65_000_000;
    changed.cumulative_extra_deduction_cents = 26_000_000;
    changed.cumulative_tax_cents = 39_000_000;
    changed.months_employed = 12;
    changed.source = "imported".to_string();
    changed.note.clear();
    storage
        .update_tax_opening(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改期初累计数");
    assert_eq!(
        read_back(storage.tax_opening(f.employee, 2026)),
        changed,
        "录错了直接改这一条"
    );
    let mut second = TaxOpening {
        id: TaxOpeningId(0),
        employee_id: f.other,
        tax_year: 2026,
        as_of_month: tax_period(2026, 11),
        cumulative_income_cents: 800_000_000,
        cumulative_special_deduction_cents: 40_000_000,
        cumulative_extra_deduction_cents: 0,
        cumulative_tax_cents: 20_000_000,
        months_employed: 11,
        source: "typed".to_string(),
        note: String::new(),
    };
    storage
        .insert_tax_opening(&mut second, PAY_AT, PAY_BY)
        .expect("写期初累计数");
    assert_eq!(
        all(storage.tax_openings(2026)),
        [changed.clone(), second.clone()],
        "按员工编号排列"
    );
    assert!(all(storage.tax_openings(2025)).is_empty());

    // ---- pay_snapshot ----
    let mut snapshot = new_snapshot(f.open, f.employee);
    snapshot.appendix_json = r#"[{"kind":"pay_date_correction"}]"#.to_string();
    storage.insert_pay_snapshot(&mut snapshot).expect("写快照");
    assert_eq!(
        read_back(storage.pay_snapshot(f.open, f.employee)),
        snapshot,
        "pay_snapshot 每个字段"
    );
    assert_eq!(all(storage.pay_snapshots(f.open)), [snapshot.clone()]);
    assert_eq!(
        texts_of(
            storage.connection(),
            "pay_snapshot",
            snapshot.id.0,
            &["taken_at", "taken_by"]
        ),
        texts(&[PAY_AT_LATER, PAY_BY_LATER]),
        "时间和操作人取自 taken_at、taken_by"
    );
    let snapshot_columns = column_names(storage.connection(), "pay_snapshot");
    assert!(
        !snapshot_columns.contains(&"created_at".to_string())
            && !snapshot_columns.contains(&"updated_at".to_string()),
        "快照没有创建、修改时间：{snapshot_columns:?}"
    );
    let appendix = r#"[{"kind":"pay_date_correction"},{"kind":"note"}]"#;
    storage
        .update_snapshot_appendix(snapshot.id, appendix)
        .expect("追加附录");
    let mut appended = snapshot.clone();
    appended.appendix_json = appendix.to_string();
    assert_eq!(
        read_back(storage.pay_snapshot(f.open, f.employee)),
        appended,
        "只动了附录，输入和结果原样"
    );
    assert!(matches!(
        storage.update_snapshot_appendix(SnapshotId(9999), "[]"),
        Err(StorageError::NotFound("快照"))
    ));
    let mut other_snapshot = new_snapshot(f.open, f.other);
    storage
        .insert_pay_snapshot(&mut other_snapshot)
        .expect("写快照");
    assert_eq!(
        read_back(storage.pay_snapshot(f.open, f.other)),
        other_snapshot,
        "附录默认是空数组"
    );
}

#[test]
fn payroll_unique_constraints_only_count_unvoided_rows() {
    let root = TempDir::new("payroll_unique");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);

    // pay_item：编码永远唯一
    let mut duplicate = new_pay_item("custom_901", "重名的项目");
    unique(storage.insert_pay_item(&mut duplicate, PAY_AT, PAY_BY));
    assert_eq!(duplicate.id, PayItemId(0), "写失败了，编号不回填");
    // 同一个公式在启用的项目里只能有一个
    let mut gross = new_pay_item("custom_a", "应发甲");
    gross.source = PaySource::Formula;
    gross.formula = Some(PayFormula::Gross);
    storage
        .insert_pay_item(&mut gross, PAY_AT, PAY_BY)
        .expect("带公式的项目");
    let mut another_gross = new_pay_item("custom_b", "应发乙");
    another_gross.formula = Some(PayFormula::Gross);
    unique(storage.insert_pay_item(&mut another_gross, PAY_AT, PAY_BY));
    another_gross.formula = Some(PayFormula::NetPay);
    storage
        .insert_pay_item(&mut another_gross, PAY_AT, PAY_BY)
        .expect("别的公式可以");
    let mut retired = gross;
    retired.status = ItemStatus::Inactive;
    storage
        .update_pay_item(&retired, PAY_AT_LATER, PAY_BY_LATER)
        .expect("停用");
    let mut third_gross = new_pay_item("custom_c", "应发丙");
    third_gross.formula = Some(PayFormula::Gross);
    storage
        .insert_pay_item(&mut third_gross, PAY_AT, PAY_BY)
        .expect("停用一个之后，同一个公式可以再有一个启用的项目");
    let mut inactive_gross = new_pay_item("custom_d", "应发丁");
    inactive_gross.formula = Some(PayFormula::Gross);
    inactive_gross.status = ItemStatus::Inactive;
    storage
        .insert_pay_item(&mut inactive_gross, PAY_AT, PAY_BY)
        .expect("停用的项目之间公式可以重复");

    // pay_rule：同一个键、同一个生效月份只能有一版没作废的
    let mut first = PayRule {
        id: PayRuleId(0),
        rule_key: "pay.test_ratio".to_string(),
        effective_from: year_month(2027, 1),
        value_text: "0.40".to_string(),
        note: String::new(),
        voided: false,
    };
    storage
        .insert_pay_rule(&mut first, PAY_AT, PAY_BY)
        .expect("第一版");
    let mut same = first.clone();
    same.id = PayRuleId(0);
    same.value_text = "0.45".to_string();
    unique(storage.insert_pay_rule(&mut same, PAY_AT, PAY_BY));
    let mut same_key_other_month = PayRule {
        effective_from: year_month(2027, 2),
        ..first.clone()
    };
    same_key_other_month.id = PayRuleId(0);
    storage
        .insert_pay_rule(&mut same_key_other_month, PAY_AT, PAY_BY)
        .expect("同键不同月份可以");
    let mut other_key_same_month = PayRule {
        rule_key: "pay.test_other".to_string(),
        ..first.clone()
    };
    other_key_same_month.id = PayRuleId(0);
    storage
        .insert_pay_rule(&mut other_key_same_month, PAY_AT, PAY_BY)
        .expect("同月份不同键可以");
    storage
        .void_pay_rule(first.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废第一版");
    storage
        .insert_pay_rule(&mut same, PAY_AT, PAY_BY)
        .expect("作废一条之后，同键同月份可以再写");

    // salary_standard：同一个人同一个月只能有一段没作废的
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: f.employee,
        method: PayMethod::Annual,
        effective_from: year_month(2027, 1),
        effective_to: None,
        amount_cents: 10_000_000,
        source: StandardSource::Manual,
        note: String::new(),
        voided: false,
    };
    storage
        .insert_salary_standard(&mut standard, PAY_AT, PAY_BY)
        .expect("第一段");
    let mut same_month = SalaryStandard {
        id: SalaryStandardId(0),
        ..standard.clone()
    };
    same_month.amount_cents = 12_000_000;
    unique(storage.insert_salary_standard(&mut same_month, PAY_AT, PAY_BY));
    storage
        .void_salary_standard(standard.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废第一段");
    storage
        .insert_salary_standard(&mut same_month, PAY_AT, PAY_BY)
        .expect("作废一段之后，同月可以再写");
    let mut same_month_other = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: f.other,
        ..standard.clone()
    };
    storage
        .insert_salary_standard(&mut same_month_other, PAY_AT, PAY_BY)
        .expect("另一个人同一个月可以");

    // tax_deduction：同一个人同一种扣除同一个月只能有一条没作废的
    let mut deduction = TaxDeduction {
        id: TaxDeductionId(0),
        employee_id: f.employee,
        kind: "housing_loan".to_string(),
        amount_cents: 10_000,
        start_month: tax_period(2027, 1),
        end_month: None,
        note: String::new(),
        voided: false,
    };
    storage
        .insert_tax_deduction(&mut deduction, PAY_AT, PAY_BY)
        .expect("第一条");
    let mut same_start = TaxDeduction {
        id: TaxDeductionId(0),
        ..deduction.clone()
    };
    unique(storage.insert_tax_deduction(&mut same_start, PAY_AT, PAY_BY));
    let mut other_kind = TaxDeduction {
        kind: "housing_rent".to_string(),
        ..deduction.clone()
    };
    other_kind.id = TaxDeductionId(0);
    storage
        .insert_tax_deduction(&mut other_kind, PAY_AT, PAY_BY)
        .expect("同月另一种扣除可以");
    storage
        .void_tax_deduction(deduction.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废第一条");
    storage
        .insert_tax_deduction(&mut same_start, PAY_AT, PAY_BY)
        .expect("作废一条之后，同月同种可以再写");

    // tax_opening：同一个人一个纳税年度只能有一条（它没有作废，所以永远唯一）
    let mut opening = TaxOpening {
        id: TaxOpeningId(0),
        employee_id: f.employee,
        tax_year: 2026,
        as_of_month: tax_period(2026, 11),
        cumulative_income_cents: 0,
        cumulative_special_deduction_cents: 0,
        cumulative_extra_deduction_cents: 0,
        cumulative_tax_cents: 0,
        months_employed: 0,
        source: "typed".to_string(),
        note: String::new(),
    };
    storage
        .insert_tax_opening(&mut opening, PAY_AT, PAY_BY)
        .expect("第一条");
    let mut same_year = TaxOpening {
        id: TaxOpeningId(0),
        ..opening.clone()
    };
    unique(storage.insert_tax_opening(&mut same_year, PAY_AT, PAY_BY));
    let mut other_year = TaxOpening {
        tax_year: 2025,
        ..opening.clone()
    };
    other_year.id = TaxOpeningId(0);
    storage
        .insert_tax_opening(&mut other_year, PAY_AT, PAY_BY)
        .expect("另一年可以");

    // pay_period：同一个月只能建一次
    let mut same_month = new_period(pay_month(2027, 1), tax_period(2027, 2));
    unique(storage.insert_pay_period(&mut same_month, PAY_AT, PAY_BY));
    // 已作废的月份也占着这个月
    set_period_status(&mut storage, f.voided, PeriodStatus::Voided);
    unique(storage.insert_pay_period(&mut same_month, PAY_AT, PAY_BY));

    // pay_member：一个月里一个人一行；pay_entry：一个人一个项目一格
    let mut member = new_member(f.open, f.employee, f.department);
    storage
        .insert_pay_member(&mut member, PAY_AT, PAY_BY)
        .expect("写名单");
    let mut again = new_member(f.open, f.employee, f.department);
    unique(storage.insert_pay_member(&mut again, PAY_AT, PAY_BY));
    let mut entry = new_entry(member.id, f.item, 1);
    storage
        .insert_pay_entry(&mut entry, PAY_AT, PAY_BY)
        .expect("写格子");
    let mut same_cell = new_entry(member.id, f.item, 2);
    unique(storage.insert_pay_entry(&mut same_cell, PAY_AT, PAY_BY));

    // pay_snapshot：一个月里一个人一行
    let mut snapshot = new_snapshot(f.open, f.employee);
    storage.insert_pay_snapshot(&mut snapshot).expect("写快照");
    let mut again = new_snapshot(f.open, f.employee);
    unique(storage.insert_pay_snapshot(&mut again));

    // 唯一约束错误不是封账触发器那句话
    let mut stranger = new_member(f.open, f.other, f.department);
    let error = storage
        .insert_pay_member(&mut member, PAY_AT, PAY_BY)
        .expect_err("同一个人重复");
    assert!(!pay::is_locked_period(&error), "{error}");
    storage
        .insert_pay_member(&mut stranger, PAY_AT, PAY_BY)
        .expect("另一个人可以");
}

#[test]
fn payroll_foreign_keys_reject_dangling_references() {
    let root = TempDir::new("payroll_foreign_keys");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    // 打开库时外键检查是开着的
    let on: i64 = storage
        .connection()
        .pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .expect("外键开关");
    assert_eq!(on, 1);

    let ghost = EmployeeId(9999);
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: ghost,
        method: PayMethod::Annual,
        effective_from: year_month(2027, 1),
        effective_to: None,
        amount_cents: 1,
        source: StandardSource::Manual,
        note: String::new(),
        voided: false,
    };
    foreign_key(storage.insert_salary_standard(&mut standard, PAY_AT, PAY_BY));

    let mut member = new_member(f.open, ghost, f.department);
    foreign_key(storage.insert_pay_member(&mut member, PAY_AT, PAY_BY));
    let mut member = new_member(PayPeriodId(9999), f.employee, f.department);
    foreign_key(storage.insert_pay_member(&mut member, PAY_AT, PAY_BY));
    let mut member = new_member(f.open, f.employee, DepartmentId(9999));
    foreign_key(storage.insert_pay_member(&mut member, PAY_AT, PAY_BY));
    let mut member = new_member(f.open, f.employee, f.department);
    storage
        .insert_pay_member(&mut member, PAY_AT, PAY_BY)
        .expect("引用都存在的名单行");

    let mut entry = new_entry(PayMemberId(9999), f.item, 1);
    foreign_key(storage.insert_pay_entry(&mut entry, PAY_AT, PAY_BY));
    let mut entry = new_entry(member.id, PayItemId(9999), 1);
    foreign_key(storage.insert_pay_entry(&mut entry, PAY_AT, PAY_BY));

    let mut adjustment = new_adjustment(PayPeriodId(9999), f.employee);
    foreign_key(storage.insert_pay_adjustment(&mut adjustment, PAY_AT, PAY_BY));
    let mut adjustment = new_adjustment(f.open, ghost);
    foreign_key(storage.insert_pay_adjustment(&mut adjustment, PAY_AT, PAY_BY));
    let mut adjustment = new_adjustment(f.open, f.employee);
    adjustment.origin_period_id = Some(PayPeriodId(9999));
    foreign_key(storage.insert_pay_adjustment(&mut adjustment, PAY_AT, PAY_BY));
    assert_eq!(adjustment.id, PayAdjustmentId(0), "写失败了，编号不回填");

    let mut deduction = TaxDeduction {
        id: TaxDeductionId(0),
        employee_id: ghost,
        kind: "housing_loan".to_string(),
        amount_cents: 1,
        start_month: tax_period(2027, 1),
        end_month: None,
        note: String::new(),
        voided: false,
    };
    foreign_key(storage.insert_tax_deduction(&mut deduction, PAY_AT, PAY_BY));

    let mut opening = TaxOpening {
        id: TaxOpeningId(0),
        employee_id: ghost,
        tax_year: 2026,
        as_of_month: tax_period(2026, 11),
        cumulative_income_cents: 0,
        cumulative_special_deduction_cents: 0,
        cumulative_extra_deduction_cents: 0,
        cumulative_tax_cents: 0,
        months_employed: 0,
        source: "typed".to_string(),
        note: String::new(),
    };
    foreign_key(storage.insert_tax_opening(&mut opening, PAY_AT, PAY_BY));

    let mut snapshot = new_snapshot(PayPeriodId(9999), f.employee);
    let error = storage
        .insert_pay_snapshot(&mut snapshot)
        .expect_err("月份不存在");
    assert!(error.is_foreign_key_violation(), "{error}");
    let mut snapshot = new_snapshot(f.open, ghost);
    let error = storage
        .insert_pay_snapshot(&mut snapshot)
        .expect_err("员工不存在");
    assert!(error.is_foreign_key_violation(), "{error}");

    // pay_rule 没有外键：键合不合法由领域层校验，存储层照存
    let mut rule = PayRule {
        id: PayRuleId(0),
        rule_key: "no_such_key".to_string(),
        effective_from: year_month(2027, 1),
        value_text: "0.40".to_string(),
        note: String::new(),
        voided: false,
    };
    storage
        .insert_pay_rule(&mut rule, PAY_AT, PAY_BY)
        .expect("规则参数没有外键");
    assert_eq!(read_back(storage.pay_rule(rule.id)), rule);
}

#[test]
fn negative_amounts_are_refused_by_the_database() {
    let root = TempDir::new("negative_amounts");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);

    // 契约里写明"不能为负"的两张表，库也拦一道（CHECK 约束，不是唯一、外键或封账触发器）
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: f.employee,
        method: PayMethod::Annual,
        effective_from: year_month(2027, 1),
        effective_to: None,
        amount_cents: -1,
        source: StandardSource::Manual,
        note: String::new(),
        voided: false,
    };
    let error = storage
        .insert_salary_standard(&mut standard, PAY_AT, PAY_BY)
        .expect_err("年度薪酬不能为负");
    assert!(
        matches!(
            &error,
            StorageError::Sqlite(rusqlite::Error::SqliteFailure(failure, _))
                if failure.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_CHECK
        ),
        "{error}"
    );
    assert!(!pay::is_locked_period(&error));
    standard.amount_cents = 0;
    storage
        .insert_salary_standard(&mut standard, PAY_AT, PAY_BY)
        .expect("零可以");
    standard.amount_cents = -100;
    assert!(
        storage
            .update_salary_standard(&standard, PAY_AT_LATER, PAY_BY_LATER)
            .is_err()
    );

    let mut deduction = TaxDeduction {
        id: TaxDeductionId(0),
        employee_id: f.employee,
        kind: "housing_loan".to_string(),
        amount_cents: -1,
        start_month: tax_period(2027, 1),
        end_month: None,
        note: String::new(),
        voided: false,
    };
    assert!(
        storage
            .insert_tax_deduction(&mut deduction, PAY_AT, PAY_BY)
            .is_err()
    );
    deduction.amount_cents = 0;
    storage
        .insert_tax_deduction(&mut deduction, PAY_AT, PAY_BY)
        .expect("零可以");

    // 带符号的几处（补发补扣、格子里的金额）负数照存：补扣就是负数
    let mut member = new_member(f.open, f.employee, f.department);
    storage
        .insert_pay_member(&mut member, PAY_AT, PAY_BY)
        .expect("写名单");
    let mut back_deduct = new_adjustment(f.open, f.employee);
    back_deduct.kind = AdjustmentKind::BackDeduct;
    back_deduct.amount_cents = -3_500;
    storage
        .insert_pay_adjustment(&mut back_deduct, PAY_AT, PAY_BY)
        .expect("补扣是负数");
    let mut negative = new_entry(member.id, f.item, 0);
    negative.amount_cents = Some(-12_345);
    storage
        .insert_pay_entry(&mut negative, PAY_AT, PAY_BY)
        .expect("格子里的金额可以是负数");
    assert_eq!(
        read_back(storage.pay_adjustment(back_deduct.id)).amount_cents,
        -3_500
    );
}

#[test]
fn a_closed_period_rejects_every_write_to_members_entries_and_adjustments() {
    let root = TempDir::new("closed_period");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    // 两个月份各写进一名成员、一格金额、一笔补差，然后封掉一个
    let mut written = Vec::new();
    for period in [f.closed, f.open] {
        let mut member = new_member(period, f.employee, f.department);
        storage
            .insert_pay_member(&mut member, PAY_AT, PAY_BY)
            .expect("写名单");
        let mut entry = new_entry(member.id, f.item, 10_000);
        storage
            .insert_pay_entry(&mut entry, PAY_AT, PAY_BY)
            .expect("写格子");
        let mut adjustment = new_adjustment(period, f.employee);
        storage
            .insert_pay_adjustment(&mut adjustment, PAY_AT, PAY_BY)
            .expect("写补差");
        written.push((member, entry, adjustment));
    }
    let (closed_member, closed_entry, closed_adjustment) = &written[0];
    let (open_member, open_entry, open_adjustment) = &written[1];
    set_period_status(&mut storage, f.closed, PeriodStatus::Closed);
    let before = payroll_rows(storage.connection());

    // ---- 经仓储函数写：插入、修改、作废、重算用的批量写入都被拒 ----
    let mut stranger = new_member(f.closed, f.other, f.department);
    locked(storage.insert_pay_member(&mut stranger, PAY_AT, PAY_BY));
    assert_eq!(stranger.id, PayMemberId(0), "写失败了，编号不回填");
    let mut changed = closed_member.clone();
    changed.negative_note = "欠扣".to_string();
    locked(storage.update_pay_member(&changed, PAY_AT, PAY_BY));
    let mut extra = new_entry(closed_member.id, f.another_item, 20_000);
    locked(storage.insert_pay_entry(&mut extra, PAY_AT, PAY_BY));
    let mut changed = closed_entry.clone();
    changed.amount_cents = Some(99_900);
    locked(storage.update_pay_entry(&changed, PAY_AT, PAY_BY));
    // 重算用的批量写入：已有的那一格冲突时走更新触发器，新的一格走插入触发器
    let mut same_cell = closed_entry.clone();
    same_cell.amount_cents = Some(30_000);
    locked(storage.upsert_pay_entries(&[same_cell], PAY_AT, PAY_BY));
    let new_cell = new_entry(closed_member.id, f.another_item, 30_000);
    locked(storage.upsert_pay_entries(&[new_cell], PAY_AT, PAY_BY));
    let mut late = new_adjustment(f.closed, f.employee);
    locked(storage.insert_pay_adjustment(&mut late, PAY_AT, PAY_BY));
    assert_eq!(late.id, PayAdjustmentId(0), "写失败了，编号不回填");
    let mut changed = closed_adjustment.clone();
    changed.reason = "改原因".to_string();
    locked(storage.update_pay_adjustment(&changed, PAY_AT, PAY_BY));
    locked(storage.void_pay_adjustment(closed_adjustment.id, PAY_AT, PAY_BY));

    // ---- 绕开仓储函数、直接用 SQL 写：插入、修改、删除、UPSERT 都被拒 ----
    let rows = (closed_member.id, closed_entry.id, closed_adjustment.id);
    let statements = raw_payroll_writes(&f, f.closed, rows);
    let conn = storage.connection();
    for (sql, values) in &statements {
        assert!(raw_write_is_locked(conn, sql, values), "{sql}");
    }
    // 被拒的语句一行都没有写进去
    assert_eq!(payroll_rows(storage.connection()), before);

    // ---- 编辑中的月份：同样的写入都不受影响 ----
    let mut stranger = new_member(f.open, f.other, f.department);
    storage
        .insert_pay_member(&mut stranger, PAY_AT, PAY_BY)
        .expect("编辑中的月份可以加人");
    let mut changed = open_member.clone();
    changed.negative_note = "欠扣".to_string();
    storage
        .update_pay_member(&changed, PAY_AT, PAY_BY)
        .expect("编辑中的月份可以改名单");
    let mut extra = new_entry(open_member.id, f.another_item, 20_000);
    storage
        .insert_pay_entry(&mut extra, PAY_AT, PAY_BY)
        .expect("编辑中的月份可以加格子");
    let mut changed = open_entry.clone();
    changed.amount_cents = Some(99_900);
    storage
        .update_pay_entry(&changed, PAY_AT, PAY_BY)
        .expect("编辑中的月份可以改格子");
    let mut same_cell = open_entry.clone();
    same_cell.amount_cents = Some(30_000);
    same_cell.system_cents = Some(30_000);
    let new_cell = new_entry(stranger.id, f.item, 40_000);
    storage
        .upsert_pay_entries(&[same_cell.clone(), new_cell], PAY_AT, PAY_BY)
        .expect("编辑中的月份可以批量写入");
    let amounts: Vec<Option<i64>> = all(storage.pay_entries(f.open))
        .into_iter()
        .map(|entry| entry.amount_cents)
        .collect();
    assert_eq!(amounts, [Some(30_000), Some(20_000), Some(40_000)]);
    let mut changed = open_adjustment.clone();
    changed.reason = "改原因".to_string();
    storage
        .update_pay_adjustment(&changed, PAY_AT, PAY_BY)
        .expect("编辑中的月份可以改补差");
    let mut late = new_adjustment(f.open, f.employee);
    storage
        .insert_pay_adjustment(&mut late, PAY_AT, PAY_BY)
        .expect("编辑中的月份可以登记补差");
    storage
        .void_pay_adjustment(late.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("编辑中的月份可以作废补差");
    // 直接用 SQL 写也不拦。删除那几条只是验证触发器的范围：程序里没有删除函数（红线 2）
    let conn = storage.connection();
    conn.execute(
        "UPDATE pay_member SET negative_note = '直接改' WHERE id = ?1",
        [stranger.id.0],
    )
    .expect("更新放行");
    conn.execute(
        "INSERT INTO pay_entry (member_id, item_id, amount_cents, created_at, updated_at)
         VALUES (?1, ?2, 7, '2026-12-22 09:30:00', '2026-12-22 09:30:00')
         ON CONFLICT (member_id, item_id) DO UPDATE SET amount_cents = 7",
        [open_member.id.0, f.item.0],
    )
    .expect("UPSERT 放行，冲突时更新已有的那一格");
    assert_eq!(
        all(storage.pay_entries_of(open_member.id))[0].amount_cents,
        Some(7)
    );
    conn.execute(
        "DELETE FROM pay_entry WHERE member_id = ?1",
        [stranger.id.0],
    )
    .expect("删除放行");
    conn.execute("DELETE FROM pay_member WHERE id = ?1", [stranger.id.0])
        .expect("删除放行");
    conn.execute("DELETE FROM pay_adjustment WHERE id = ?1", [late.id.0])
        .expect("删除放行");
    assert_eq!(all(storage.pay_members(f.open)).len(), 1);
    let left: Vec<PayAdjustmentId> = all(storage.pay_adjustments(Some(f.open), None, true))
        .into_iter()
        .map(|adjustment| adjustment.id)
        .collect();
    assert_eq!(
        left,
        [open_adjustment.id],
        "删掉的是后来登记的那一笔，原先那笔还在"
    );
}

#[test]
fn a_voided_period_is_locked_as_well() {
    let root = TempDir::new("voided_period");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    // 误建的月份留着名单、手工项，但不能再改
    let mut member = new_member(f.voided, f.employee, f.department);
    storage
        .insert_pay_member(&mut member, PAY_AT, PAY_BY)
        .expect("写名单");
    let mut entry = new_entry(member.id, f.item, 10_000);
    storage
        .insert_pay_entry(&mut entry, PAY_AT, PAY_BY)
        .expect("写格子");
    let mut adjustment = new_adjustment(f.voided, f.employee);
    storage
        .insert_pay_adjustment(&mut adjustment, PAY_AT, PAY_BY)
        .expect("写补差");
    set_period_status(&mut storage, f.voided, PeriodStatus::Voided);
    let before = payroll_rows(storage.connection());

    let mut stranger = new_member(f.voided, f.other, f.department);
    locked(storage.insert_pay_member(&mut stranger, PAY_AT, PAY_BY));
    let mut changed = member.clone();
    changed.off_note = "改说明".to_string();
    locked(storage.update_pay_member(&changed, PAY_AT, PAY_BY));
    let mut extra = new_entry(member.id, f.another_item, 1);
    locked(storage.insert_pay_entry(&mut extra, PAY_AT, PAY_BY));
    let mut changed = entry.clone();
    changed.amount_cents = Some(2);
    locked(storage.update_pay_entry(&changed, PAY_AT, PAY_BY));
    locked(storage.upsert_pay_entries(&[changed], PAY_AT, PAY_BY));
    let mut late = new_adjustment(f.voided, f.employee);
    locked(storage.insert_pay_adjustment(&mut late, PAY_AT, PAY_BY));
    let mut changed = adjustment.clone();
    changed.reason = "改原因".to_string();
    locked(storage.update_pay_adjustment(&changed, PAY_AT, PAY_BY));
    locked(storage.void_pay_adjustment(adjustment.id, PAY_AT, PAY_BY));
    let rows = (member.id, entry.id, adjustment.id);
    let statements = raw_payroll_writes(&f, f.voided, rows);
    let conn = storage.connection();
    for (sql, values) in &statements {
        assert!(raw_write_is_locked(conn, sql, values), "{sql}");
    }
    assert_eq!(payroll_rows(storage.connection()), before);
    // 作废月份自己的那一行还在，读得出来
    assert_eq!(
        read_back(storage.pay_member_of(f.voided, f.employee)),
        member
    );
}

#[test]
fn payroll_writes_roll_back_together_in_one_transaction() {
    let root = TempDir::new("payroll_transaction");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    set_period_status(&mut storage, f.closed, PeriodStatus::Closed);
    {
        // 仓储函数是接受连接的自由函数，事务对象能直接传进去
        let tx = storage.transaction().expect("事务");
        let mut member = new_member(f.open, f.employee, f.department);
        pay::insert_pay_member(&tx, &mut member, PAY_AT, PAY_BY).expect("事务里写名单");
        let mut entry = new_entry(member.id, f.item, 10_000);
        pay::insert_pay_entry(&tx, &mut entry, PAY_AT, PAY_BY).expect("事务里写格子");
        // 往已封账的月份写，被触发器拒绝；调用方不提交，事务丢下时整体撤销
        let mut stranger = new_member(f.closed, f.other, f.department);
        locked(pay::insert_pay_member(&tx, &mut stranger, PAY_AT, PAY_BY));
    }
    assert!(
        all(storage.pay_members(f.open)).is_empty(),
        "前面写进事务的两行一起撤销了"
    );
    assert!(all(storage.pay_entries(f.open)).is_empty());
}

#[test]
fn snapshots_can_neither_be_added_to_a_closed_period_nor_deleted() {
    let root = TempDir::new("snapshots");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    // 封账的顺序是"写结果 → 写快照 → 改状态"，所以封账前写快照不会被拦
    let mut snapshot = new_snapshot(f.closed, f.employee);
    storage
        .insert_pay_snapshot(&mut snapshot)
        .expect("封账前写快照");
    // 删除永远被拒（红线 2）
    let error = storage
        .connection()
        .execute("DELETE FROM pay_snapshot WHERE id = ?1", [snapshot.id.0])
        .expect_err("快照不能删除");
    assert!(
        StorageError::from(error)
            .to_string()
            .contains("快照不能删除")
    );
    // 封账之后修改仍放行：要往附录里追加
    set_period_status(&mut storage, f.closed, PeriodStatus::Closed);
    storage
        .update_snapshot_appendix(snapshot.id, r#"[{"kind":"pay_date_correction"}]"#)
        .expect("封账后追加附录");
    let mut appended = snapshot.clone();
    appended.appendix_json = r#"[{"kind":"pay_date_correction"}]"#.to_string();
    assert_eq!(
        read_back(storage.pay_snapshot(f.closed, f.employee)),
        appended
    );
    // 但不能再往已封账的月份追加行
    let mut another = new_snapshot(f.closed, f.other);
    let error = storage
        .insert_pay_snapshot(&mut another)
        .expect_err("已封账月份的快照不能追加");
    assert!(
        error.to_string().contains("已封账月份的快照不能追加"),
        "{error}"
    );
    assert_eq!(another.id, SnapshotId(0), "写失败了，编号不回填");
    assert_eq!(all(storage.pay_snapshots(f.closed)).len(), 1);
    // 编辑中的月份照常追加
    let mut open_snapshot = new_snapshot(f.open, f.employee);
    storage
        .insert_pay_snapshot(&mut open_snapshot)
        .expect("编辑中的月份写快照");
    storage
        .update_snapshot_appendix(open_snapshot.id, r#"[{"kind":"note"}]"#)
        .expect("编辑中的月份追加附录");
}

#[test]
fn an_adjustment_can_point_at_a_closed_origin_period() {
    let root = TempDir::new("closed_origin");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    set_period_status(&mut storage, f.closed, PeriodStatus::Closed);
    // 补差挂在后面编辑中的月份上，关联的原月份已经封账：触发器只看补差自己所在的月份
    let mut back_pay = new_adjustment(f.open, f.employee);
    back_pay.kind = AdjustmentKind::BackPay;
    back_pay.amount_cents = 8_000;
    back_pay.origin_period_id = Some(f.closed);
    storage
        .insert_pay_adjustment(&mut back_pay, PAY_AT, PAY_BY)
        .expect("原月份已封账的补发挂在编辑中的月份上");
    assert_eq!(read_back(storage.pay_adjustment(back_pay.id)), back_pay);
    let mut changed = back_pay.clone();
    changed.amount_cents = 9_000;
    storage
        .update_pay_adjustment(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改它也不受原月份影响");
    storage
        .void_pay_adjustment(back_pay.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废它也不受原月份影响");
    // 反过来：挂在已封账月份上的补差，哪怕原月份是编辑中，也写不进去
    let mut wrong = new_adjustment(f.closed, f.employee);
    wrong.kind = AdjustmentKind::BackPay;
    wrong.origin_period_id = Some(f.open);
    locked(storage.insert_pay_adjustment(&mut wrong, PAY_AT, PAY_BY));
}

#[test]
fn a_closed_period_cannot_be_reopened() {
    // 标签不能和一期测试的 "reopen" 重名：同一个进程里的测试并行跑，目录同名会互相删库
    let root = TempDir::new("period_reopen");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    let mut period = read_back(storage.pay_period(f.open));
    // 编辑中改成已封账：放行（封账本身）
    period.status = PeriodStatus::Closed;
    period.closed_at = PAY_AT_LATER.to_string();
    period.closed_by = PAY_BY_LATER.to_string();
    storage
        .update_pay_period(&period, PAY_AT_LATER, PAY_BY_LATER)
        .expect("封账");
    let reopen_message = "已封账的工资月份不能改回编辑中";
    // 已封账改回编辑中、改成已作废：直接用 SQL 写都被拒
    let conn = storage.connection();
    for status in ["open", "voided"] {
        let error = conn
            .execute(
                "UPDATE pay_period SET status = ?2 WHERE id = ?1",
                params![period.id.0, status],
            )
            .expect_err("已封账的月份改不回别的状态");
        assert!(
            StorageError::from(error)
                .to_string()
                .contains(reopen_message),
            "改成 {status}"
        );
    }
    // 经仓储函数也一样
    let mut reopened = period.clone();
    reopened.status = PeriodStatus::Open;
    let error = storage
        .update_pay_period(&reopened, PAY_AT_LATER, PAY_BY_LATER)
        .expect_err("没有解除封账这条路");
    assert!(error.to_string().contains(reopen_message), "{error}");
    assert!(
        !pay::is_locked_period(&error),
        "这是另一个触发器，不是那九个"
    );
    assert_eq!(
        read_back(storage.pay_period(f.open)).status,
        PeriodStatus::Closed
    );
    // 封账之后改别的列不拦：更正实际发放日期、补封账说明，状态仍是已封账
    let mut corrected = period.clone();
    corrected.actual_pay_date = Some(day(2027, 4, 12));
    corrected.close_note = "补写的说明".to_string();
    storage
        .update_pay_period(&corrected, PAY_AT_LATER, PAY_BY_LATER)
        .expect("更正发放日期");
    assert_eq!(read_back(storage.pay_period(f.open)), corrected);
}

#[test]
fn merging_off_reasons_rewrites_only_open_periods() {
    let root = TempDir::new("merge_off_reason");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    storage
        .insert_dict_type(
            &dict_type(codes::dict::PAY_OFF_REASON, DictionaryGroup::Business),
            AT,
        )
        .expect("字典类型");
    for (code, name) in [("long_sick", "长期病假"), ("other", "其他")] {
        storage
            .insert_dict_item(
                &mut dict_item(codes::dict::PAY_OFF_REASON, code, name),
                AT,
                BY,
            )
            .expect("取值");
    }
    // 编辑中的月份：两个人不计发，原因都是"长期病假"，其中一个已经移出名单
    let mut sick = new_member(f.open, f.employee, f.department);
    sick.included = false;
    sick.off_reason = "long_sick".to_string();
    storage
        .insert_pay_member(&mut sick, PAY_AT, PAY_BY)
        .expect("写名单");
    let mut moved_out = new_member(f.open, f.other, f.department);
    moved_out.included = false;
    moved_out.off_reason = "long_sick".to_string();
    moved_out.active = false;
    storage
        .insert_pay_member(&mut moved_out, PAY_AT, PAY_BY)
        .expect("写名单");
    // 已封账的月份：一个人原因也是"长期病假"
    let mut closed_sick = new_member(f.closed, f.employee, f.department);
    closed_sick.included = false;
    closed_sick.off_reason = "long_sick".to_string();
    storage
        .insert_pay_member(&mut closed_sick, PAY_AT, PAY_BY)
        .expect("写名单");
    set_period_status(&mut storage, f.closed, PeriodStatus::Closed);
    // 引用数只数编辑中月份的行（移出名单的也算：他留着原来的原因），和合并时会改写的行数一致
    assert_eq!(
        dict_count(&storage, codes::dict::PAY_OFF_REASON, "long_sick"),
        2
    );
    assert_eq!(
        dict_count(&storage, codes::dict::PAY_OFF_REASON, "other"),
        0
    );
    // 合并：编辑中月份的两行改写了，已封账月份的那行没动，合并不报错
    let report = storage
        .merge_dict_item(codes::dict::PAY_OFF_REASON, "long_sick", "other", AT, BY)
        .expect("合并不被封账触发器拦住");
    assert_eq!(report.rewritten, 2);
    let reasons: Vec<String> = all(storage.pay_members(f.open))
        .into_iter()
        .map(|member| member.off_reason)
        .collect();
    assert_eq!(reasons, ["other", "other"]);
    assert_eq!(
        read_back(storage.pay_member_of(f.closed, f.employee)).off_reason,
        "long_sick",
        "已封账月份的名单行留着原编码"
    );
    // 被合并掉的取值停用、不删除，名称照样翻译得出来
    let merged = all(storage.dict_items(codes::dict::PAY_OFF_REASON))
        .into_iter()
        .find(|item| item.code == "long_sick")
        .expect("取值还在");
    assert!(!merged.enabled);
    assert_eq!(merged.description, "已合并到「其他」");
    assert_eq!(
        dict_count(&storage, codes::dict::PAY_OFF_REASON, "long_sick"),
        0
    );
    assert_eq!(
        dict_count(&storage, codes::dict::PAY_OFF_REASON, "other"),
        2
    );
}

#[test]
fn merging_deduction_kinds_rewrites_tax_deductions() {
    let root = TempDir::new("merge_deduction_kind");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    storage
        .insert_dict_type(
            &dict_type(codes::dict::DEDUCTION_KIND, DictionaryGroup::Business),
            AT,
        )
        .expect("字典类型");
    for (code, name) in [
        ("housing_loan", "住房贷款利息"),
        ("housing_rent", "住房租金"),
    ] {
        storage
            .insert_dict_item(
                &mut dict_item(codes::dict::DEDUCTION_KIND, code, name),
                AT,
                BY,
            )
            .expect("取值");
    }
    let mut rent = TaxDeduction {
        id: TaxDeductionId(0),
        employee_id: f.employee,
        kind: "housing_rent".to_string(),
        amount_cents: 15_000_000,
        start_month: tax_period(2026, 1),
        end_month: None,
        note: String::new(),
        voided: false,
    };
    storage
        .insert_tax_deduction(&mut rent, PAY_AT, PAY_BY)
        .expect("写扣除记录");
    let mut voided_rent = TaxDeduction {
        id: TaxDeductionId(0),
        employee_id: f.other,
        ..rent.clone()
    };
    storage
        .insert_tax_deduction(&mut voided_rent, PAY_AT, PAY_BY)
        .expect("写扣除记录");
    storage
        .void_tax_deduction(voided_rent.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废一条");
    // 同一个人另一种扣除从另一个月起。同一个起始月份的话，合并后两条记录会重复，见下一个测试
    let mut loan = TaxDeduction {
        id: TaxDeductionId(0),
        kind: "housing_loan".to_string(),
        start_month: tax_period(2026, 3),
        ..rent.clone()
    };
    storage
        .insert_tax_deduction(&mut loan, PAY_AT, PAY_BY)
        .expect("写扣除记录");
    // 引用数：没作废的才算
    assert_eq!(
        dict_count(&storage, codes::dict::DEDUCTION_KIND, "housing_rent"),
        1
    );
    assert_eq!(
        dict_count(&storage, codes::dict::DEDUCTION_KIND, "housing_loan"),
        1
    );
    let report = storage
        .merge_dict_item(
            codes::dict::DEDUCTION_KIND,
            "housing_rent",
            "housing_loan",
            AT,
            BY,
        )
        .expect("合并");
    // 作废的记录也一并改写，同一期各表的做法
    assert_eq!(report.rewritten, 2);
    let kinds: Vec<(bool, String)> = all(storage.tax_deductions(None, true))
        .into_iter()
        .map(|record| (record.voided, record.kind.clone()))
        .collect();
    assert_eq!(
        kinds,
        [
            (false, "housing_loan".to_string()),
            (false, "housing_loan".to_string()),
            (true, "housing_loan".to_string()),
        ],
        "按员工、起始月份排列"
    );
    assert_eq!(
        dict_count(&storage, codes::dict::DEDUCTION_KIND, "housing_rent"),
        0
    );
    assert_eq!(
        dict_count(&storage, codes::dict::DEDUCTION_KIND, "housing_loan"),
        2
    );
}

#[test]
fn merging_deduction_kinds_that_would_collide_is_refused_and_changes_nothing() {
    // 一个人同一个月既有"住房租金"又有"住房贷款利息"两条没作废的记录：把租金并到贷款上，两条记录就成了
    // 同一个人、同一种扣除、同一个起始月份，撞上"未作废的里面唯一"。合并被拒、整个事务回滚，什么都不变。
    // 「扣除项目」的编码在唯一键里，一期加进合并清单的各张表都没有这种情况；存储层不替使用者决定留哪一条，
    // 服务层按 is_unique_violation 转成提示。
    let root = TempDir::new("merge_deduction_collision");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    storage
        .insert_dict_type(
            &dict_type(codes::dict::DEDUCTION_KIND, DictionaryGroup::Business),
            AT,
        )
        .expect("字典类型");
    for (code, name) in [
        ("housing_loan", "住房贷款利息"),
        ("housing_rent", "住房租金"),
    ] {
        storage
            .insert_dict_item(
                &mut dict_item(codes::dict::DEDUCTION_KIND, code, name),
                AT,
                BY,
            )
            .expect("取值");
    }
    let template = TaxDeduction {
        id: TaxDeductionId(0),
        employee_id: f.employee,
        kind: "housing_rent".to_string(),
        amount_cents: 15_000_000,
        start_month: tax_period(2026, 1),
        end_month: None,
        note: String::new(),
        voided: false,
    };
    let mut rent = template.clone();
    storage
        .insert_tax_deduction(&mut rent, PAY_AT, PAY_BY)
        .expect("写扣除记录");
    let mut loan = TaxDeduction {
        kind: "housing_loan".to_string(),
        ..template
    };
    storage
        .insert_tax_deduction(&mut loan, PAY_AT, PAY_BY)
        .expect("写扣除记录");
    let before = dump_table(storage.connection(), "tax_deduction");
    let error = storage
        .merge_dict_item(
            codes::dict::DEDUCTION_KIND,
            "housing_rent",
            "housing_loan",
            AT,
            BY,
        )
        .expect_err("合并后两条记录会重复");
    assert!(error.is_unique_violation(), "{error}");
    assert_eq!(
        dump_table(storage.connection(), "tax_deduction"),
        before,
        "整个合并事务回滚，记录一条都没改"
    );
    let rent_item = all(storage.dict_items(codes::dict::DEDUCTION_KIND))
        .into_iter()
        .find(|item| item.code == "housing_rent")
        .expect("取值还在");
    assert!(rent_item.enabled, "取值也没被停用");
    assert_eq!(rent_item.description, "");
}

#[test]
fn pay_entries_of_a_period_come_in_one_query() {
    let root = TempDir::new("pay_entries");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    let mut first = new_member(f.open, f.employee, f.department);
    storage
        .insert_pay_member(&mut first, PAY_AT, PAY_BY)
        .expect("写名单");
    let mut second = new_member(f.open, f.other, f.department);
    storage
        .insert_pay_member(&mut second, PAY_AT, PAY_BY)
        .expect("写名单");
    let mut elsewhere = new_member(f.closed, f.employee, f.department);
    storage
        .insert_pay_member(&mut elsewhere, PAY_AT, PAY_BY)
        .expect("写名单");
    let mut a1 = new_entry(first.id, f.item, 1);
    storage
        .insert_pay_entry(&mut a1, PAY_AT, PAY_BY)
        .expect("写格子");
    let mut a2 = new_entry(first.id, f.another_item, 2);
    storage
        .insert_pay_entry(&mut a2, PAY_AT, PAY_BY)
        .expect("写格子");
    let mut b1 = new_entry(second.id, f.item, 3);
    storage
        .insert_pay_entry(&mut b1, PAY_AT, PAY_BY)
        .expect("写格子");
    let mut c1 = new_entry(elsewhere.id, f.item, 4);
    storage
        .insert_pay_entry(&mut c1, PAY_AT, PAY_BY)
        .expect("写格子");
    // 一次取出整个月份：只含这个月份的，按名单编号、项目编号排
    fn ids(storage: &Storage, period: PayPeriodId) -> Vec<PayEntryId> {
        all(storage.pay_entries(period))
            .into_iter()
            .map(|entry| entry.id)
            .collect()
    }
    assert_eq!(ids(&storage, f.open), [a1.id, a2.id, b1.id]);
    assert_eq!(ids(&storage, f.closed), [c1.id]);
    assert!(ids(&storage, f.voided).is_empty());
    let own: Vec<PayEntryId> = all(storage.pay_entries_of(first.id))
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(own, [a1.id, a2.id]);

    // 批量写入：同一格有就改（编号不变），没有就加；空清单什么都不做
    let mut changed = a1.clone();
    changed.amount_cents = Some(11);
    changed.system_cents = Some(11);
    let added = new_entry(second.id, f.another_item, 5);
    storage
        .upsert_pay_entries(
            &[changed.clone(), added.clone()],
            PAY_AT_LATER,
            PAY_BY_LATER,
        )
        .expect("批量写入");
    assert_eq!(ids(&storage, f.open).len(), 4);
    assert_eq!(
        all(storage.pay_entries_of(first.id))[0],
        changed,
        "已有的那一格改了值，编号不变"
    );
    assert_eq!(
        texts_of(
            storage.connection(),
            "pay_entry",
            a1.id.0,
            &["created_at", "updated_at", "created_by", "updated_by"]
        ),
        texts(&[PAY_AT, PAY_AT_LATER, PAY_BY, PAY_BY_LATER]),
        "批量写入只改修改时间和修改人"
    );
    let stored = all(storage.pay_entries_of(second.id))
        .into_iter()
        .find(|entry| entry.item_id == f.another_item)
        .expect("新加的那一格");
    assert_eq!(
        (stored.member_id, stored.amount_cents),
        (second.id, Some(5))
    );
    storage
        .upsert_pay_entries(&[], PAY_AT_LATER, PAY_BY_LATER)
        .expect("空清单");
    assert_eq!(ids(&storage, f.open).len(), 4);
}

#[test]
fn tax_differences_are_picked_by_origin_month_without_voided_ones() {
    let root = TempDir::new("tax_differences");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    // 再建一个月份并封账，当第二个原月份
    let mut second_origin = new_period(pay_month(2027, 4), tax_period(2027, 5));
    storage
        .insert_pay_period(&mut second_origin, PAY_AT, PAY_BY)
        .expect("写工资月份");
    set_period_status(&mut storage, f.closed, PeriodStatus::Closed);
    set_period_status(&mut storage, second_origin.id, PeriodStatus::Closed);

    // 要的：挂在编辑中月份、关联已封账原月份的税款差额
    let mut kept = new_adjustment(f.open, f.employee);
    kept.kind = AdjustmentKind::TaxDifference;
    kept.amount_cents = -3_500;
    kept.origin_period_id = Some(f.closed);
    storage
        .insert_pay_adjustment(&mut kept, PAY_AT, PAY_BY)
        .expect("写补差记录");
    // 不要的：补发（关联的也是那个原月份）
    let mut back_pay = new_adjustment(f.open, f.employee);
    back_pay.kind = AdjustmentKind::BackPay;
    back_pay.amount_cents = 8_000;
    back_pay.origin_period_id = Some(f.closed);
    storage
        .insert_pay_adjustment(&mut back_pay, PAY_AT, PAY_BY)
        .expect("写补差记录");
    // 不要的：作废的那笔税款差额
    let mut voided_one = new_adjustment(f.open, f.other);
    voided_one.kind = AdjustmentKind::TaxDifference;
    voided_one.amount_cents = 2_000;
    voided_one.origin_period_id = Some(f.closed);
    storage
        .insert_pay_adjustment(&mut voided_one, PAY_AT, PAY_BY)
        .expect("写补差记录");
    storage
        .void_pay_adjustment(voided_one.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废一笔");
    // 不要的：挂在已作废月份里的税款差额（先趁月份编辑中写进去，再作废月份）
    let mut in_voided_period = new_adjustment(f.voided, f.employee);
    in_voided_period.kind = AdjustmentKind::TaxDifference;
    in_voided_period.origin_period_id = Some(f.closed);
    storage
        .insert_pay_adjustment(&mut in_voided_period, PAY_AT, PAY_BY)
        .expect("写补差记录");
    set_period_status(&mut storage, f.voided, PeriodStatus::Voided);
    // 各归各的：关联另一个原月份的
    let mut second = new_adjustment(f.open, f.employee);
    second.kind = AdjustmentKind::TaxDifference;
    second.amount_cents = 1_200;
    second.origin_period_id = Some(second_origin.id);
    storage
        .insert_pay_adjustment(&mut second, PAY_AT, PAY_BY)
        .expect("写补差记录");
    // 不要的：没关联原月份的
    let mut no_origin = new_adjustment(f.open, f.employee);
    no_origin.kind = AdjustmentKind::TaxDifference;
    storage
        .insert_pay_adjustment(&mut no_origin, PAY_AT, PAY_BY)
        .expect("写补差记录");

    let ids = |origins: &[PayPeriodId]| -> Vec<PayAdjustmentId> {
        all(storage.tax_differences_for_origins(origins))
            .into_iter()
            .map(|adjustment| adjustment.id)
            .collect()
    };
    assert_eq!(ids(&[]), Vec::<PayAdjustmentId>::new());
    assert_eq!(ids(&[f.closed]), [kept.id]);
    assert_eq!(ids(&[second_origin.id]), [second.id]);
    assert_eq!(ids(&[f.closed, second_origin.id]), [kept.id, second.id]);
    assert!(ids(&[f.voided]).is_empty());
    assert!(ids(&[f.open]).is_empty());
}

// ---------- 二期第 2 步：迁移 005 与三张社保表（S2） ----------
// 下面的人、金额、编码都是编造的；险种、状态、来源用 pay_model 里的存库文字。

/// 一段参保信息：本单位缴，从 2026-09 起一直有效。
fn new_enrollment(employee: EmployeeId, kind: SocialKind) -> SocialEnrollment {
    SocialEnrollment {
        id: SocialEnrollmentId(0),
        employee_id: employee,
        kind,
        status: EnrollStatus::Own,
        start_month: year_month(2026, 9),
        end_month: None,
        note: String::new(),
        voided: false,
    }
}

/// 一段缴费基数。
fn new_base(employee: EmployeeId, kind: SocialKind, base_cents: i64) -> SocialBase {
    SocialBase {
        id: SocialBaseId(0),
        employee_id: employee,
        kind,
        base_cents,
        start_month: year_month(2026, 9),
        end_month: None,
        note: String::new(),
        voided: false,
    }
}

/// 一笔欠款：自动记。
fn new_arrears(period_id: PayPeriodId, employee: EmployeeId) -> SocialArrears {
    SocialArrears {
        id: SocialArrearsId(0),
        employee_id: employee,
        period_id,
        amount_cents: 67_451,
        source: ArrearsSource::Auto,
        reason: "2027-03 社保个人部分工资不够扣".to_string(),
        voided: false,
        void_reason: String::new(),
    }
}

/// 从 004 升上来的库：预置项目（六个社保项目还是手工项）、已封账月份、手工登记的补差记录
/// 在升级之后一个字都不动；多出来的只有三张空表、auto 列和欠款的三个触发器。
#[test]
fn a_v4_library_upgrades_with_its_pay_data_untouched() {
    let root = TempDir::new("v4_upgrade");
    let db = root.path().join(hr_storage::data_dir::DB_FILE);
    std::fs::create_dir_all(root.path()).expect("建目录");
    let old = Connection::open(&db).expect("旧库");
    old.execute_batch("PRAGMA foreign_keys = ON;")
        .expect("外键");
    for (_, sql) in &hr_storage::migrate::MIGRATIONS[0..4] {
        old.execute_batch(sql).expect("升级前的脚本");
    }
    old.execute_batch(&format!(
        r#"
        INSERT INTO employee (id, employee_no, name, id_number, employment_status, work_start_date,
                              voided, created_at, updated_at)
            VALUES (1, '20150001', '测试甲', '00000019800101001', 'on_duty', '2010-5', 0, '{AT}', '{AT}');
        -- 六个社保项目：预置时都是手工项（六项代扣还没有切到"按基数和比例算"）
        INSERT INTO pay_item (id, code, name, kind, source, in_social_total, tax_attribute, sort_order,
                              builtin, created_at, updated_at)
            VALUES (11, 'social_pension', '代扣养老', 'deduction', 'manual', 1, 'pre_tax_insurance', 11, 1, '{AT}', '{AT}'),
                   (12, 'social_pension_other', '代扣其他单位养老', 'deduction', 'manual', 1, 'none', 12, 1, '{AT}', '{AT}'),
                   (13, 'social_unemployment', '代扣失业', 'deduction', 'manual', 1, 'pre_tax_insurance', 13, 1, '{AT}', '{AT}'),
                   (14, 'social_unemployment_other', '代扣其他单位失业', 'deduction', 'manual', 1, 'none', 14, 1, '{AT}', '{AT}'),
                   (15, 'social_medical', '代扣医疗基本险', 'deduction', 'manual', 1, 'pre_tax_insurance', 15, 1, '{AT}', '{AT}'),
                   (16, 'social_critical_illness', '大病医疗（固定金额）', 'deduction', 'manual', 1, 'pre_tax_insurance', 16, 1, '{AT}', '{AT}'),
                   (17, 'social_hpf', '代缴公积金', 'deduction', 'manual', 1, 'pre_tax_insurance', 17, 1, '{AT}', '{AT}');
        INSERT INTO pay_period (id, month, planned_pay_date, tax_period, status, closed_at, closed_by,
                                created_at, updated_at)
            VALUES (1, '2027-02', '2027-03-15', '2027-03', 'open', '{AT}', '{AT}', '{AT}', '{AT}');
        INSERT INTO pay_adjustment (id, period_id, employee_id, kind, amount_cents, tax_method, reason,
                                    created_at, updated_at)
            VALUES (1, 1, 1, 'one_off', 5000, 'merged', '手工登记的一次性发放', '{AT}', '{AT}');
        -- 编辑中改成已封账（封账要填时间和操作人；UPDATE 只改状态相关的列，触发器拦的是往回改）
        UPDATE pay_period SET status = 'closed', closed_at = '{PAY_AT_LATER}', closed_by = '{PAY_BY_LATER}'
            WHERE id = 1;
        PRAGMA user_version = 4;"#
    ))
    .expect("升级前的数据");
    let before_items = dump_table(&old, "pay_item");
    let before_periods = dump_table(&old, "pay_period");
    let before_adjustments = dump_table(&old, "pay_adjustment");
    drop(old);

    let (storage, report) = root.open(AT);
    assert_eq!(report.migrated, vec![5], "从 004 升上来只执行了 005");
    assert!(report.backup.is_some(), "迁移之前先备份");
    let conn = storage.connection();
    // 七个社保项目一行都没动（source 还是 manual、公式还是空）：切换是使用者点"启用自动计算"的事
    assert_eq!(dump_table(conn, "pay_item"), before_items);
    assert_eq!(
        dump_table(conn, "pay_period"),
        before_periods,
        "已封账月份照旧"
    );
    // pay_adjustment 多了 auto 列：已有那行的其他列不动，auto 按默认值 0 读出来
    let after = dump_table(conn, "pay_adjustment");
    assert_eq!(
        after[0].len(),
        before_adjustments[0].len() + 1,
        "只多了一列"
    );
    for (column, before_value) in before_adjustments[0].iter().enumerate() {
        assert_eq!(
            after[0][column], *before_value,
            "第 {column} 列升级前后相同"
        );
    }
    assert_eq!(
        after[0].last().expect("auto 列"),
        &rusqlite::types::Value::Integer(0)
    );
    // 三张社保表是空的
    for table in SOCIAL_TABLES {
        assert!(dump_table(conn, table).is_empty(), "{table} 升级之后是空表");
    }
    assert!(storage.integrity_ok().expect("自检"));
    let (source, formula): (String, Option<String>) = conn
        .query_row(
            "SELECT source, formula FROM pay_item WHERE code = 'social_pension'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("社保项目");
    assert_eq!(
        (source.as_str(), formula),
        ("manual", None),
        "没启用的库里还是手工项"
    );
}

/// 参保信息和缴费基数：整列往返、作废、唯一约束；日期段可以追溯到已封账月份（没有封账触发器），
/// 按缴费月份取现行一段。
#[test]
fn enrollment_and_base_round_trip_and_trace_back_into_closed_months() {
    let root = TempDir::new("social_segments");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    set_period_status(&mut storage, f.closed, PeriodStatus::Closed);

    // 参保信息：起始月比已封账月份（2027-02）还早——主数据的日期段不受封账限制
    let mut enrollment = new_enrollment(f.employee, SocialKind::Pension);
    enrollment.status = EnrollStatus::OtherUnit;
    enrollment.start_month = year_month(2027, 1);
    enrollment.end_month = Some(year_month(2027, 6));
    enrollment.note = "上半年在其他单位缴".to_string();
    storage
        .insert_social_enrollment(&mut enrollment, PAY_AT, PAY_BY)
        .expect("写参保信息");
    assert_ne!(enrollment.id, SocialEnrollmentId(0), "编号回填");
    assert_eq!(
        read_back(storage.social_enrollment(enrollment.id)),
        enrollment,
        "social_enrollment 每个字段"
    );
    let stamps = ["created_at", "updated_at", "created_by", "updated_by"];
    assert_eq!(
        texts_of(
            storage.connection(),
            "social_enrollment",
            enrollment.id.0,
            &stamps
        ),
        texts(&[PAY_AT, PAY_AT, PAY_BY, PAY_BY])
    );
    // 一段截止明确的和一段一直有效的
    let mut open_ended = new_enrollment(f.employee, SocialKind::Hpf);
    storage
        .insert_social_enrollment(&mut open_ended, PAY_AT, PAY_BY)
        .expect("写参保信息");
    assert_eq!(
        read_back(storage.social_enrollment(open_ended.id)).end_month,
        None,
        "截止月份没填，读回来是没有"
    );
    let mut others = new_enrollment(f.other, SocialKind::Medical);
    storage
        .insert_social_enrollment(&mut others, PAY_AT, PAY_BY)
        .expect("写参保信息");
    assert_eq!(
        all(storage.social_enrollments(Some(f.employee), false)),
        [open_ended.clone(), enrollment.clone()],
        "按员工、险种、起始月份排列（险种按存库文字的字母序：hpf 在 pension 前）"
    );
    assert_eq!(all(storage.social_enrollments(None, false)).len(), 3);
    // 按缴费月份取现行一段：起始月当月、截止月当月都算现行；窗口之外取不到
    assert_eq!(
        repo::social::social_enrollment_in(
            storage.connection(),
            f.employee,
            SocialKind::Pension,
            year_month(2027, 1)
        )
        .expect("取现行一段")
        .map(|row| row.id),
        Some(enrollment.id),
        "起始月 ≤ 缴费月份就整月算"
    );
    assert_eq!(
        repo::social::social_enrollment_in(
            storage.connection(),
            f.employee,
            SocialKind::Pension,
            year_month(2027, 6)
        )
        .expect("取现行一段")
        .map(|row| row.id),
        Some(enrollment.id),
        "截止月（含）也现行"
    );
    assert!(
        repo::social::social_enrollment_in(
            storage.connection(),
            f.employee,
            SocialKind::Pension,
            year_month(2027, 7)
        )
        .expect("取现行一段")
        .is_none(),
        "截止之后不现行"
    );
    assert!(
        repo::social::social_enrollment_in(
            storage.connection(),
            f.other,
            SocialKind::Pension,
            year_month(2027, 3)
        )
        .expect("取现行一段")
        .is_none(),
        "别的险种、别人的段不相干"
    );
    // 修改与作废：改的是状态、起止和说明；作废之后列表里没有了、按编号还在
    let mut changed = enrollment.clone();
    changed.status = EnrollStatus::Own;
    changed.end_month = Some(year_month(2027, 12));
    changed.note.clear();
    storage
        .update_social_enrollment(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改参保信息");
    assert_eq!(
        texts_of(
            storage.connection(),
            "social_enrollment",
            enrollment.id.0,
            &stamps
        ),
        texts(&[PAY_AT, PAY_AT_LATER, PAY_BY, PAY_BY_LATER]),
        "创建的不动，修改的更新"
    );
    storage
        .void_social_enrollment(open_ended.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废一段");
    assert!(all(storage.social_enrollments(Some(f.employee), false)).len() == 1);
    assert_eq!(
        all(storage.social_enrollments(Some(f.employee), true)).len(),
        2,
        "要看作废的得明说"
    );
    assert!(
        matches!(
            storage.void_social_enrollment(open_ended.id, PAY_AT_LATER, PAY_BY_LATER),
            Err(StorageError::NotFound("参保信息"))
        ),
        "不能重复作废"
    );
    // 同一个人同一险种同一起始月份只能有一段没作废的（前面那段改成了自 2027-01 起）；作废之后可以再写
    let mut same_start = new_enrollment(f.employee, SocialKind::Pension);
    same_start.start_month = year_month(2027, 1);
    unique(storage.insert_social_enrollment(&mut same_start, PAY_AT, PAY_BY));
    assert_eq!(same_start.id, SocialEnrollmentId(0), "写失败了，编号不回填");
    let mut other_start = new_enrollment(f.employee, SocialKind::Pension);
    other_start.start_month = year_month(2027, 7);
    storage
        .insert_social_enrollment(&mut other_start, PAY_AT, PAY_BY)
        .expect("不同起始月份可以");
    // 引用了不存在的员工被外键拦住
    let mut dangling = new_enrollment(EmployeeId(9999), SocialKind::Pension);
    foreign_key(storage.insert_social_enrollment(&mut dangling, PAY_AT, PAY_BY));

    // 缴费基数：同构的整列往返、按缴费月份取现行、负数被 CHECK 拦
    let mut base = new_base(f.employee, SocialKind::Pension, 440_300);
    base.end_month = Some(year_month(2027, 8));
    base.note = "按上年度月平均核定".to_string();
    storage
        .insert_social_base(&mut base, PAY_AT, PAY_BY)
        .expect("写缴费基数");
    assert_eq!(read_back(storage.social_base(base.id)), base);
    let mut second = new_base(f.other, SocialKind::Medical, 500_000);
    storage
        .insert_social_base(&mut second, PAY_AT, PAY_BY)
        .expect("写缴费基数");
    assert_eq!(
        all(storage.social_bases(Some(f.other), false)),
        [second.clone()]
    );
    assert_eq!(
        repo::social::social_base_in(
            storage.connection(),
            f.employee,
            SocialKind::Pension,
            year_month(2027, 2)
        )
        .expect("取现行一段")
        .map(|row| row.base_cents),
        Some(440_300),
        "已封账月份也能取到基数（封账只锁结果，不锁主数据）"
    );
    let mut changed = base.clone();
    changed.base_cents = 500_000;
    changed.end_month = None;
    storage
        .update_social_base(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改缴费基数");
    assert_eq!(read_back(storage.social_base(base.id)), changed);
    let mut negative = new_base(f.employee, SocialKind::Hpf, -1);
    assert!(
        storage
            .insert_social_base(&mut negative, PAY_AT, PAY_BY)
            .is_err(),
        "基数不能是负数"
    );
    let mut duplicate = new_base(f.employee, SocialKind::Pension, 1);
    unique(storage.insert_social_base(&mut duplicate, PAY_AT, PAY_BY));
    storage
        .void_social_base(second.id, PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废一段");
    assert!(all(storage.social_bases(Some(f.other), false)).is_empty());
    assert!(matches!(
        storage.void_social_base(second.id, PAY_AT_LATER, PAY_BY_LATER),
        Err(StorageError::NotFound("缴费基数"))
    ));
}

/// 欠款台账：编辑中的月份可写可改可作废（作废要原因）；已封账 / 已作废的月份被触发器拦住；
/// 金额为 0 被 CHECK 拦（负数的手工收回能存）；按月份按人查询。
#[test]
fn arrears_round_trip_and_are_locked_in_closed_periods() {
    let root = TempDir::new("social_arrears");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    let mut arrears = new_arrears(f.open, f.employee);
    arrears.source = ArrearsSource::Manual;
    arrears.reason = "本人交现金收回一笔".to_string();
    storage
        .insert_social_arrears(&mut arrears, PAY_AT, PAY_BY)
        .expect("写欠款");
    assert_ne!(arrears.id, SocialArrearsId(0));
    assert_eq!(read_back(storage.social_arrears(arrears.id)), arrears);
    // 2027-02 先写一笔再封账（像"封账时欠款定稿"那样）
    let mut in_closed = new_arrears(f.closed, f.other);
    storage
        .insert_social_arrears(&mut in_closed, PAY_AT, PAY_BY)
        .expect("封账之前写欠款");
    let mut auto = new_arrears(f.open, f.other);
    storage
        .insert_social_arrears(&mut auto, PAY_AT, PAY_BY)
        .expect("写欠款");
    assert_eq!(
        read_back(storage.social_arrears(auto.id)).source,
        ArrearsSource::Auto
    );
    assert_eq!(
        all(storage.social_arrears_list(Some(f.open), None, false)).len(),
        2
    );
    assert_eq!(
        all(storage.social_arrears_list(None, Some(f.other), false)),
        [in_closed.clone(), auto.clone()]
    );
    assert_eq!(
        all(repo::social::social_arrears_of(
            storage.connection(),
            f.open,
            f.employee
        )),
        [arrears.clone()],
        "按月份按人取（重算时先清本月的 auto 行再重写，用得到）"
    );
    let mut changed = arrears.clone();
    changed.amount_cents = 70_000;
    storage
        .update_social_arrears(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改欠款");
    assert_eq!(read_back(storage.social_arrears(arrears.id)), changed);
    // 金额不能为 0（正数是产生，负数是手工收回——两个方向都能存）
    let mut zero = new_arrears(f.open, f.employee);
    zero.amount_cents = 0;
    assert!(
        storage
            .insert_social_arrears(&mut zero, PAY_AT, PAY_BY)
            .is_err()
    );
    let mut recovery = new_arrears(f.open, f.employee);
    recovery.amount_cents = -30_000;
    recovery.source = ArrearsSource::Manual;
    recovery.reason = "本人交现金收回一笔".to_string();
    storage
        .insert_social_arrears(&mut recovery, PAY_AT, PAY_BY)
        .expect("负数的手工收回能存");
    assert_eq!(read_back(storage.social_arrears(recovery.id)), recovery);
    // 作废要原因
    storage
        .void_social_arrears(auto.id, "登记错了", PAY_AT_LATER, PAY_BY_LATER)
        .expect("作废一笔");
    let voided = read_back(storage.social_arrears(auto.id));
    assert!(voided.voided && voided.void_reason == "登记错了");
    assert!(
        all(storage.social_arrears_list(Some(f.open), None, false)).len() == 2,
        "作废的 auto 不算，活着的是那一笔和手工收回的负数行"
    );
    assert!(matches!(
        storage.void_social_arrears(auto.id, "再作废", PAY_AT_LATER, PAY_BY_LATER),
        Err(StorageError::NotFound("欠款记录"))
    ));

    // 已封账的月份：插入、修改、作废都被触发器拦住（修改、作废拦的是封账月份里的那一行）；
    // 直接用 SQL 的三种写法也一样
    set_period_status(&mut storage, f.closed, PeriodStatus::Closed);
    let mut late = new_arrears(f.closed, f.employee);
    locked(storage.insert_social_arrears(&mut late, PAY_AT, PAY_BY));
    assert_eq!(late.id, SocialArrearsId(0), "写失败了，编号不回填");
    locked(storage.update_social_arrears(&in_closed, PAY_AT, PAY_BY));
    locked(storage.void_social_arrears(in_closed.id, "更正", PAY_AT, PAY_BY));
    let conn = storage.connection();
    for (sql, values) in [
        (
            "INSERT INTO social_arrears (employee_id, period_id, amount_cents, reason, created_at, updated_at)
             VALUES (?1, ?2, 100, '测试', '2026-12-22 09:30:00', '2026-12-22 09:30:00')",
            vec![f.employee.0, f.closed.0],
        ),
        (
            "UPDATE social_arrears SET amount_cents = 1 WHERE id = ?1",
            vec![in_closed.id.0],
        ),
        (
            "DELETE FROM social_arrears WHERE id = ?1",
            vec![in_closed.id.0],
        ),
    ] {
        assert!(raw_write_is_locked(conn, sql, &values), "{sql}");
    }
    // 已作废的月份同样拦
    set_period_status(&mut storage, f.voided, PeriodStatus::Voided);
    let mut late = new_arrears(f.voided, f.employee);
    locked(storage.insert_social_arrears(&mut late, PAY_AT, PAY_BY));
    // 引用了不存在的月份、员工被外键拦住（不是封账触发器那句话）
    let mut dangling = new_arrears(PayPeriodId(9999), f.employee);
    foreign_key(storage.insert_social_arrears(&mut dangling, PAY_AT, PAY_BY));
    let mut dangling = new_arrears(f.open, EmployeeId(9999));
    foreign_key(storage.insert_social_arrears(&mut dangling, PAY_AT, PAY_BY));
    // 编辑中的月份不受影响：还能再写一笔；封账月份里的那行冻结着、原样读得到
    let mut extra = new_arrears(f.open, f.employee);
    extra.amount_cents = 1_000;
    storage
        .insert_social_arrears(&mut extra, PAY_AT, PAY_BY)
        .expect("编辑中的月份可以再写");
    assert_eq!(
        all(storage.social_arrears_list(Some(f.open), None, false)).len(),
        3,
        "又多了一笔：那一笔、手工收回的负数行、刚补写的一笔"
    );
    assert_eq!(
        read_back(storage.social_arrears(in_closed.id)),
        in_closed,
        "封账月份里的欠款行冻结，原样读得到"
    );
}

/// `pay_adjustment.auto` 的读写：手工登记的永远是 0，自动生成的补扣标 1；改回去读回来也是。
#[test]
fn adjustment_auto_round_trips() {
    let root = TempDir::new("adjustment_auto");
    let (mut storage, _) = root.open(AT);
    let f = payroll_fixture(&mut storage);
    let mut manual = new_adjustment(f.open, f.employee);
    storage
        .insert_pay_adjustment(&mut manual, PAY_AT, PAY_BY)
        .expect("写补差");
    assert!(!manual.auto, "手工登记的补差默认不是自动生成");
    assert!(!read_back(storage.pay_adjustment(manual.id)).auto);
    let mut automatic = new_adjustment(f.open, f.other);
    automatic.kind = AdjustmentKind::BackDeduct;
    automatic.amount_cents = -67_451;
    automatic.category = Some(NoTaxCategory::Arrears);
    automatic.origin_period_id = None;
    automatic.auto = true;
    automatic.reason = "补扣社保欠款（自 2027-03 起）".to_string();
    storage
        .insert_pay_adjustment(&mut automatic, PAY_AT, PAY_BY)
        .expect("写补差");
    assert_eq!(
        read_back(storage.pay_adjustment(automatic.id)),
        automatic,
        "auto 标记跟着记录走"
    );
    let mut changed = automatic.clone();
    changed.auto = false;
    storage
        .update_pay_adjustment(&changed, PAY_AT_LATER, PAY_BY_LATER)
        .expect("改补差");
    assert!(
        !read_back(storage.pay_adjustment(automatic.id)).auto,
        "改回去读回来也是"
    );
}
