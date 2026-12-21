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
use hr_storage::repo::{self, employee::EmployeeQuery, records, system};
use hr_storage::{OpenOptions, OpenReport, Storage, StorageError, backup};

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
        vec![3],
        "从 002 升到 003（数据转换在备份之后执行）"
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
