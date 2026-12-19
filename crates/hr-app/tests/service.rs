//! 服务层的集成测试：真的开一个数据文件，把各个用例从头走一遍。
//!
//! 测试数据全部是编造的（示例模块里的姓名、工号、身份证号，以及这里现编的"测试甲"等人）。
//! 每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属目录），测完清理。

use std::path::{Path, PathBuf};

use calamine::{Data, Reader, open_workbook_auto};
use hr_app::sample::sample_id_number;
use hr_app::{
    AppError, ContractExpiry, EmployeeFilter, FieldChange, HrService, ImportPlan, OnExisting,
    RosterView, SheetPlan, StatusExtra,
};
use hr_domain::model::RosterKind as Kind;
use hr_domain::model::codes;
use hr_domain::roster::RosterCell as Cell;

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("hr_sys_app_{}_{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open_empty(tag: &str) -> (std::sync::Arc<HrService>, TempDir) {
    let dir = TempDir::new(tag);
    let (service, report) = HrService::open(dir.path(), "测试用户").expect("打开数据文件");
    assert!(report.backup.is_none(), "第一次打开是空库，没有东西可备份");
    (service, dir)
}

fn open_sample(tag: &str) -> (std::sync::Arc<HrService>, TempDir) {
    let dir = TempDir::new(tag);
    let (service, _) = HrService::with_sample(dir.path(), "测试用户").expect("带示例数据打开");
    (service, dir)
}

fn day(text: &str) -> hr_domain::civil::Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

fn employees(service: &HrService) -> Vec<hr_app::EmployeeRow> {
    service
        .employees(&EmployeeFilter::default())
        .expect("员工列表")
}

fn find(service: &HrService, name: &str) -> hr_app::EmployeeRow {
    employees(service)
        .into_iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("列表里应该有{name}"))
}

fn column_of(roster: &hr_app::Roster, key: &str) -> usize {
    roster
        .columns
        .iter()
        .position(|column| column.key == key)
        .unwrap_or_else(|| panic!("名册应该有「{key}」这一列"))
}

fn text_at(roster: &hr_app::Roster, row: usize, key: &str) -> String {
    match &roster.rows[row][column_of(roster, key)] {
        Cell::Text(text) => text.clone(),
        Cell::Integer(number) => number.to_string(),
        Cell::Cents(cents) => hr_domain::money::format_cents(*cents),
    }
}

/// 读回一个导出的 Excel：每一行的每一格转成文字。
fn read_xlsx(path: &Path, sheet: &str) -> Vec<Vec<String>> {
    let mut book = open_workbook_auto(path).expect("打开导出的文件");
    let range = book.worksheet_range(sheet).expect("找到工作表");
    range
        .rows()
        .map(|row| row.iter().map(cell).collect())
        .collect()
}

/// 把一个对的身份证号的校验位改错（`X` 改成 `0`，数字加一）。
fn with_wrong_check_digit(number: &str) -> String {
    let (body, check) = number.split_at(17);
    let wrong = match check {
        "X" => '0',
        other => (b'0' + (other.as_bytes()[0] + 1 - b'0') % 10) as char,
    };
    format!("{body}{wrong}")
}

fn cell(data: &Data) -> String {
    match data {
        Data::Empty => String::new(),
        Data::String(text) => text.trim().to_string(),
        Data::Int(number) => number.to_string(),
        Data::Float(number) if number.fract() == 0.0 => format!("{}", *number as i64),
        Data::Float(number) => number.to_string(),
        Data::DateTime(date) if date.is_datetime() => {
            let (y, m, d, ..) = date.to_ymd_hms_milli();
            format!("{y}-{m:02}-{d:02}")
        }
        other => other.to_string(),
    }
}

#[test]
fn a_fresh_folder_gets_the_dictionaries_and_the_defaults() {
    let (service, dir) = open_empty("fresh");
    assert_eq!(
        service.dictionary_types().expect("字典类型").len(),
        20,
        "预置 20 种字典"
    );
    assert_eq!(
        service
            .dictionary_items(codes::dict::EMPLOYMENT_STATUS)
            .expect("在岗状态")
            .len(),
        5
    );
    let parameters = service.parameters().expect("系统参数");
    assert_eq!(parameters.len(), hr_domain::params::PARAMS.len());
    assert!(parameters.iter().all(|parameter| !parameter.customized));
    assert!(employees(&service).is_empty(), "正式打开不写示例数据");

    // 再打开一次：库里已经有数据，先自动备份
    drop(service);
    let (again, report) = HrService::open(dir.path(), "测试用户").expect("再次打开");
    assert!(report.backup.is_some(), "再次打开时先备份");
    assert_eq!(
        again.dictionary_types().expect("字典类型").len(),
        20,
        "预置只做一次，不会重复"
    );
}

#[test]
fn parameters_are_validated_and_can_go_back_to_the_default() {
    let (service, _dir) = open_empty("params");
    let before = service.audit_log(None, 100).expect("日志").len();
    let error = service
        .set_parameter("reminder.contract_days", "abc", None, "")
        .expect_err("不是整数");
    assert!(error.to_string().contains("整数"), "{error}");
    assert!(service.set_parameter("no.such.key", "1", None, "").is_err());

    service
        .set_parameter("reminder.contract_days", "90,60", None, "按新规定")
        .expect("修改");
    service
        .set_parameter("company.name", "示例公司", None, "")
        .expect("修改");
    let view = |key: &str| {
        service
            .parameters()
            .expect("系统参数")
            .into_iter()
            .find(|parameter| parameter.key == key)
            .expect("登记过的参数")
    };
    let changed = view("reminder.contract_days");
    assert!(changed.customized);
    assert_eq!(changed.value, "90,60");
    assert_eq!(changed.note, "按新规定");
    assert_eq!(view("tenure.cutoff").default, "previous_month_end");
    assert!(!view("tenure.cutoff").customized);

    service
        .reset_parameter("reminder.contract_days")
        .expect("恢复默认");
    let restored = view("reminder.contract_days");
    assert!(!restored.customized);
    assert_eq!(restored.value, "60,30");

    // 改两次、恢复一次：日志三条；日志里不记参数的值
    let log = service.audit_log(None, 100).expect("日志");
    assert_eq!(log.len() - before, 3);
    assert!(log.iter().all(|entry| !entry.summary.contains("90,60")));
}

#[test]
fn dictionary_items_can_be_added_and_merged_with_a_backup_first() {
    let (service, _dir) = open_sample("dict");
    let item = service
        .add_dict_item(codes::dict::PERSON_CATEGORY, "顾问")
        .expect("新增取值");
    assert_eq!(
        service
            .dict_reference_count(codes::dict::PERSON_CATEGORY, &item.code)
            .expect("引用数"),
        0
    );

    // 类别不能在档案里直接改，走"状态变动"；改完这个取值被引用了一次
    let id = find(&service, "张三丰").id;
    service
        .apply_field_change(
            id,
            codes::change_type::CATEGORY_CHANGE,
            day("2026-12-01"),
            "测试",
            &FieldChange {
                category_code: Some(item.code.clone()),
                ..FieldChange::default()
            },
        )
        .expect("调整类别");
    assert_eq!(
        service
            .dict_reference_count(codes::dict::PERSON_CATEGORY, &item.code)
            .expect("引用数"),
        1
    );

    // 改名称可以；系统内置的字典只读
    let mut renamed = item.clone();
    renamed.name = "外部顾问".to_string();
    assert!(!service.save_dict_item(&mut renamed).expect("改名"));
    assert!(
        service
            .dictionary_items(codes::dict::ASSESSMENT_GRADE)
            .expect("考核等次")
            .iter()
            .all(|found| found.name != "顾问")
    );
    let mut builtin = service
        .dictionary_items(codes::dict::ROSTER_TYPE)
        .expect("名册类型")
        .remove(0);
    builtin.name = "改不掉".to_string();
    assert!(
        service.save_dict_item(&mut builtin).is_err(),
        "系统内置的字典只读"
    );

    // 合并到「员工」：先自动备份，再改写引用，被合并的取值停用
    let staff = "staff";
    let backups_before = service.backups().expect("备份列表").len();
    let rewritten = service
        .merge_dict_item(codes::dict::PERSON_CATEGORY, &item.code, staff)
        .expect("合并");
    assert_eq!(rewritten, 1);
    assert!(
        service.backups().expect("备份列表").len() > backups_before,
        "合并之前自动备份"
    );
    assert_eq!(
        service
            .dict_reference_count(codes::dict::PERSON_CATEGORY, &item.code)
            .expect("引用数"),
        0
    );
    let merged = service
        .dictionary_items(codes::dict::PERSON_CATEGORY)
        .expect("人员类别")
        .into_iter()
        .find(|found| found.code == item.code)
        .expect("被合并的取值还在，只是停用");
    assert!(!merged.enabled);
    assert_eq!(find(&service, "张三丰").category, "员工");
    assert!(
        service.audit_log(None, 10).expect("日志")[0]
            .summary
            .contains("合并")
    );

    // 程序依赖的取值不能被合并掉
    assert!(
        service
            .merge_dict_item(codes::dict::EMPLOYMENT_STATUS, "on_duty", "standby")
            .is_err()
    );
}

#[test]
fn an_employee_is_registered_with_field_messages_and_masked_details() {
    let (service, _dir) = open_sample("employee");
    let mut employee = service.new_employee().expect("空白档案");
    let error = service.check_employee(&employee).expect_err("必填项没填");
    let AppError::Issues(issues) = &error else {
        panic!("没填必填项应该是字段问题，实际是 {error:?}");
    };
    for field in ["name", "id_number", "category"] {
        assert!(
            issues.errors.iter().any(|error| error.field == Some(field)),
            "应该报出 {field}"
        );
    }

    // 身份证号故意填错一位：报的是具体的原因（这里只看身份证号那一项，别的不填）
    employee.input.name = "测试甲".to_string();
    employee.input.employee_no = "20260099".to_string();
    employee.input.id_number = with_wrong_check_digit(&sample_id_number("1990-05-20", "female", 3));
    let error = service.check_employee(&employee).expect_err("校验位不对");
    let AppError::Issues(issues) = &error else {
        panic!("应该是字段问题，实际是 {error:?}");
    };
    let id_problem = issues
        .errors
        .iter()
        .find(|error| error.field == Some("id_number"))
        .expect("应该报出身份证号的问题");
    assert!(
        id_problem.message.contains("校验位"),
        "{}",
        id_problem.message
    );

    employee.input.id_number = sample_id_number("1990-05-20", "female", 3);
    employee.input.employee_no.clear();
    employee.input.category_code = Some("staff".to_string());
    employee.input.department_id = service
        .departments()
        .expect("部门")
        .into_iter()
        .find(|department| department.name == "财务部")
        .map(|department| department.id);
    employee.input.company_entry_date = Some(day("2026-12-01"));
    employee.input.address = "某市某区示例路 5 号".to_string();
    employee.input.emergency_contact_name = "王某某".to_string();
    employee.input.emergency_contact_phone = "13900001111".to_string();
    service.save_employee(&mut employee).expect("登记");
    assert_ne!(employee.id.0, 0, "登记后有了编号");
    assert_eq!(
        employee.input.employee_no, "20260001",
        "工号按进入年份自动生成"
    );

    let detail = service
        .employee_detail(employee.id)
        .expect("详情")
        .expect("刚登记的人");
    assert_eq!(detail.row.name, "测试甲");
    assert_eq!(detail.row.gender, "女", "性别从身份证号里补出来");
    assert_eq!(
        detail.birth_date, "1990-05-20",
        "出生日期从身份证号里补出来"
    );
    assert!(detail.id_number_masked.contains('*'), "身份证号默认掩码");
    assert!(detail.emergency_contact_phone.ends_with("1111"));
    assert!(
        !detail.emergency_contact_phone.contains("1390000"),
        "电话默认掩码"
    );
    assert!(detail.address.contains('*'), "地址默认掩码");
    assert_eq!(find(&service, "测试甲").status, "在岗");

    // 看完整身份证号：每次都记日志
    let full = service.reveal_id_number(employee.id).expect("查看");
    assert_eq!(full, employee.input.id_number);
    assert!(
        service
            .audit_log(None, 10)
            .expect("日志")
            .iter()
            .any(|entry| entry.action == codes::audit::VIEW_SENSITIVE)
    );

    // 同一个身份证号不能再登记一次；改部门要到状态变动里办
    let mut again = service.new_employee().expect("空白档案");
    again.input.name = "测试乙".to_string();
    again.input.id_number = employee.input.id_number.clone();
    assert!(service.check_employee(&again).is_err());
    let mut stored = service.employee(employee.id).expect("档案").expect("在");
    stored.input.department_id = service
        .departments()
        .expect("部门")
        .into_iter()
        .find(|department| department.name == "投资部")
        .map(|department| department.id);
    let error = service
        .save_employee(&mut stored)
        .expect_err("不能直接改部门");
    assert!(error.to_string().contains("状态变动"), "{error}");

    // 作废要填原因；作废后查不到，但记录还在库里（不物理删除）
    assert!(service.void_employee(employee.id, "  ").is_err());
    service
        .void_employee(employee.id, "重复登记了")
        .expect("作废");
    assert!(
        service
            .employee_detail(employee.id)
            .expect("详情")
            .is_none()
    );
    assert!(employees(&service).iter().all(|row| row.name != "测试甲"));
    assert!(
        service.audit_log(None, 10).expect("日志")[0]
            .summary
            .contains("重复登记了")
    );
}

#[test]
fn status_changes_follow_the_transition_table_and_leave_a_history() {
    let (service, _dir) = open_sample("status");
    let id = find(&service, "李四方").id;
    let targets = service.status_targets("on_duty").expect("可以办的去向");
    assert_eq!(
        targets
            .iter()
            .map(|target| target.to.as_str())
            .collect::<Vec<_>>(),
        ["early_retired", "standby", "left"]
    );

    let today = day("2026-12-10");
    let before = service
        .employee_detail(id)
        .expect("详情")
        .expect("在")
        .changes
        .len();
    service
        .apply_status_change(id, "standby", None, today, "轮岗", StatusExtra::None)
        .expect("在岗到待岗");
    assert_eq!(find(&service, "李四方").status, "待岗");
    service
        .apply_status_change(id, "on_duty", None, today, "复岗", StatusExtra::None)
        .expect("待岗回到在岗");
    assert_eq!(find(&service, "李四方").status, "在岗");

    // 办离职必须选离职原因
    let error = service
        .apply_status_change(id, "left", None, today, "个人原因", StatusExtra::None)
        .expect_err("缺离职原因");
    assert!(error.to_string().contains("离职原因"), "{error}");
    service
        .apply_status_change(
            id,
            "left",
            Some(codes::change_type::LEAVE),
            today,
            "个人原因",
            StatusExtra::Leave {
                reason: "resign".to_string(),
                severance_note: String::new(),
                severance_amount_cents: None,
            },
        )
        .expect("办离职");
    assert_eq!(find(&service, "李四方").status, "离职");
    let detail = service.employee_detail(id).expect("详情").expect("在");
    assert_eq!(detail.departure.expect("离职信息").reason, "辞职");
    assert_eq!(detail.changes.len(), before + 3, "三次变动都有履历");
    assert_eq!(detail.changes[0].date, "2026-12-10");

    // 已经离职的人不能再变动，也不能改档案
    assert!(
        service
            .apply_status_change(id, "on_duty", None, today, "反悔", StatusExtra::None)
            .is_err()
    );
    assert!(service.status_targets("left").expect("没有去向").is_empty());
    let mut stored = service.employee(id).expect("档案").expect("在");
    stored.input.address = "改不了".to_string();
    assert!(service.save_employee(&mut stored).is_err());
}

#[test]
fn rosters_are_built_from_the_rules_and_exported_to_excel() {
    let (service, dir) = open_sample("roster");
    let cutoff = day("2026-11-30");
    let active = service.on_duty_count().expect("在职人数");
    let roster = service
        .roster(Kind::Active, cutoff, false)
        .expect("在职名册");
    assert_eq!(roster.rows.len(), active);
    assert_eq!(roster.columns.len(), 32);
    assert!(roster.title.contains("在职人员名册"), "{}", roster.title);
    assert!(roster.title.contains("2026年11月30日"), "{}", roster.title);
    let id_column = column_of(&roster, "id_number");
    assert!(
        roster
            .rows
            .iter()
            .all(|row| matches!(&row[id_column], Cell::Text(text) if text.contains('*')))
    );

    // 部门顺序：总经办排在最前
    assert_eq!(text_at(&roster, 0, "department"), "总经办");
    assert_eq!(text_at(&roster, 0, "seq"), "1");

    let path = dir.path().join("在职名册");
    service
        .export_roster(Kind::Active, cutoff, &path, false, false, &[])
        .expect("导出");
    let file = path.with_extension("xlsx");
    assert!(file.is_file(), "没写扩展名时补上 .xlsx");
    let sheet = read_xlsx(&file, "在职人员名册");
    assert_eq!(sheet[0][0], roster.title);
    let headers: Vec<&str> = roster
        .columns
        .iter()
        .map(|column| column.header.as_str())
        .collect();
    assert_eq!(sheet[1], headers);
    assert_eq!(sheet.len(), active + 2);
    assert!(
        sheet[2][column_of(&roster, "id_number")].contains('*'),
        "导出也默认掩码"
    );

    // 导出完整值要单独勾选，并记日志
    service
        .export_roster(
            Kind::Active,
            cutoff,
            dir.path().join("完整"),
            true,
            false,
            &[],
        )
        .expect("导出完整值");
    assert!(
        service.audit_log(None, 10).expect("日志")[0]
            .summary
            .contains("含敏感信息的完整值")
    );

    // 只导出选中的列、按给出的顺序
    service
        .export_roster(
            Kind::Active,
            cutoff,
            dir.path().join("选列"),
            false,
            false,
            &[column_of(&roster, "name"), column_of(&roster, "department")],
        )
        .expect("导出选列");
    let picked = read_xlsx(&dir.path().join("选列.xlsx"), "在职人员名册");
    assert_eq!(picked[1], ["姓名", "部门"]);
    assert_eq!(picked[2], ["张三丰", "总经办"]);

    // 内退名册是两层表头；没有内退的人时只有标题和表头
    let early = dir.path().join("内退");
    service
        .export_roster(Kind::EarlyRetired, cutoff, &early, false, true, &[])
        .expect("导出内退名册");
    let sheet = read_xlsx(&early.with_extension("xlsx"), "内退人员花名册");
    assert_eq!(sheet.len(), 3, "标题、两层表头；没有内退的人就没有数据行");
    assert_eq!(sheet[1][7], "内退月生活费");
    assert_eq!(sheet[2][7], "税前金额");
    assert_eq!(sheet[1][0], "序号");
}

#[test]
fn reminders_follow_the_configured_days() {
    let (service, _dir) = open_sample("reminders");
    let with_fixed_contract = employees(&service)
        .iter()
        .filter(|row| matches!(row.contract, ContractExpiry::Fixed { .. }))
        .count();
    assert!(with_fixed_contract > 0);

    // 提前天数设得很大：有固定期限合同的人都在提醒里
    service
        .set_parameter("reminder.contract_days", "36500", None, "")
        .expect("修改");
    let reminders = service.reminders().expect("提醒");
    let contracts: Vec<_> = reminders
        .iter()
        .filter(|reminder| reminder.kind_code == "contract")
        .collect();
    assert_eq!(contracts.len(), with_fixed_contract);
    // 已过期的排在最前，同一种缓急里剩余天数少的在前
    let ranks: Vec<i64> = reminders
        .iter()
        .map(|reminder| match reminder.level {
            hr_domain::contract::ReminderLevel::Expired => 0,
            hr_domain::contract::ReminderLevel::Urgent => 1,
            hr_domain::contract::ReminderLevel::Upcoming => 2,
        })
        .collect();
    let mut sorted = ranks.clone();
    sorted.sort_unstable();
    assert_eq!(ranks, sorted);

    // 提前天数留空：没到期的都不提醒
    service
        .set_parameter("reminder.contract_days", "", None, "")
        .expect("留空");
    let left: Vec<_> = service
        .reminders()
        .expect("提醒")
        .into_iter()
        .filter(|reminder| reminder.kind_code == "contract" && reminder.days_left >= 0)
        .collect();
    assert!(left.is_empty());

    // 退休提醒要先把退休年龄表录进去
    assert!(
        service
            .reminders()
            .expect("提醒")
            .iter()
            .all(|reminder| reminder.kind_code != "retirement")
    );
    service
        .set_parameter(
            "retirement.age_table",
            r#"[{"gender":"female","years":55,"months":0},{"gender":"male","years":60,"months":0}]"#,
            None,
            "",
        )
        .expect("退休年龄表");
    service
        .set_parameter("reminder.retirement_days", "36500", None, "")
        .expect("提前天数");
    assert!(
        service
            .reminders()
            .expect("提醒")
            .iter()
            .any(|reminder| reminder.kind_code == "retirement")
    );
}

#[test]
fn restoring_a_backup_brings_the_data_back() {
    let (service, _dir) = open_sample("restore");
    let before = employees(&service).len();
    let backup = service.backup_now(None).expect("手动备份");
    assert!(backup.is_file());

    let mut extra = service.new_employee().expect("空白档案");
    extra.input.name = "测试己".to_string();
    extra.input.id_number = sample_id_number("1992-02-02", "male", 6);
    extra.input.category_code = Some("staff".to_string());
    extra.input.department_id = service
        .departments()
        .expect("部门")
        .first()
        .map(|department| department.id);
    service.save_employee(&mut extra).expect("登记");
    assert_eq!(employees(&service).len(), before + 1);

    // 恢复之前先给现在的数据做一份备份
    let safety = service.restore_backup(&backup).expect("恢复");
    assert!(safety.is_file());
    assert_eq!(employees(&service).len(), before, "恢复后回到备份时的样子");
    assert!(service.audit_log(None, 10).expect("日志")[0].action == codes::audit::RESTORE);

    // 恢复前的那份备份里有后来登记的人
    let other = TempDir::new("restore-copy");
    std::fs::create_dir_all(other.path()).expect("建目录");
    std::fs::copy(&safety, other.path().join("hr_data.db")).expect("复制");
    let (recovered, _) = HrService::open(other.path(), "测试用户").expect("打开恢复前的备份");
    assert_eq!(employees(&recovered).len(), before + 1);
    drop(recovered);

    // 手动备份不会被程序自动删掉
    assert!(
        service
            .backups()
            .expect("备份列表")
            .iter()
            .any(|found| found.manual && found.path == backup)
    );
    drop(service);
}

#[test]
fn views_and_snapshots_are_kept_with_the_database() {
    let (service, dir) = open_sample("views");
    let view = RosterView {
        columns: ["seq", "name", "department"].map(str::to_string).to_vec(),
        widths: [("name".to_string(), 120.0)].into_iter().collect(),
    };
    assert!(service.roster_view(Kind::Active).expect("视图").is_none());
    service
        .save_roster_view(Kind::Active, &view)
        .expect("保存视图");
    assert_eq!(
        service.roster_view(Kind::Active).expect("视图"),
        Some(view.clone())
    );

    // 月末人数快照：上个月的月末和现在人数一样时，每一行加起来等于在职的人
    let last_month = hr_domain::dates::YearMonth::of(hr_domain::clock::today())
        .previous()
        .expect("上个月");
    service.snapshot_headcount(last_month).expect("快照");
    let rows = service.headcount_snapshot(last_month).expect("快照");
    assert!(!rows.is_empty());
    let total: i64 = rows.iter().map(|row| row.headcount).sum();
    assert_eq!(total as usize, employees(&service).len());

    drop(service);
    let (again, _) = HrService::open(dir.path(), "测试用户").expect("再次打开");
    assert_eq!(again.roster_view(Kind::Active).expect("视图"), Some(view));
    assert!(
        !again
            .headcount_snapshot(last_month)
            .expect("快照")
            .is_empty()
    );
}

// ---- 导入 -----------------------------------------------------------------

fn import_plan(
    service: &HrService,
    file: &Path,
    add_missing: bool,
    on_existing: OnExisting,
) -> ImportPlan {
    let scanned = HrService::scan_workbook(file).expect("扫描文件");
    assert_eq!(
        scanned.sheets.len(),
        4,
        "隐藏和无关的表都列出来，由使用者决定"
    );
    let sheets: Vec<SheetPlan> = scanned
        .sheets
        .iter()
        .filter_map(|sheet| {
            let kind = sheet.suggested?;
            Some(service.plan_sheet(kind, sheet).expect("默认安排"))
        })
        .collect();
    assert_eq!(sheets.len(), 3, "说明表猜不出名册类型，不导入");
    ImportPlan {
        path: file.to_path_buf(),
        sheets,
        add_missing,
        on_existing,
    }
}

#[test]
fn importing_the_rosters_works_end_to_end() {
    let (service, dir) = open_empty("import");
    service
        .set_parameter("company.name", "示例公司", None, "")
        .expect("公司名称：库里一个单位都没有时，拿它建单位");
    let file = hr_app::sample::write_roster_workbook(&dir.path().join("花名册.xlsx"), false);

    // 第一步：认出每张表是哪张名册
    let scanned = HrService::scan_workbook(&file).expect("扫描");
    let kinds: Vec<Option<Kind>> = scanned.sheets.iter().map(|sheet| sheet.suggested).collect();
    assert_eq!(
        kinds,
        [
            Some(Kind::Active),
            Some(Kind::Left),
            Some(Kind::EarlyRetired),
            None
        ]
    );
    assert_eq!(scanned.sheets[0].row_count, 3);
    assert!(scanned.sheets[0].title.contains("在职人员名册"));
    assert!(scanned.sheets[0].header.contains(&"身份证号".to_string()));

    // 第二步：自动对应。两列"毕业院校和专业"按左边的学历列区分
    let plan = import_plan(&service, &file, true, OnExisting::Reject);
    let active = &plan.sheets[0];
    let key_of = |header: &str| {
        active.columns[active
            .header
            .iter()
            .position(|found| *found == header)
            .expect("有这一列")]
        .clone()
    };
    assert_eq!(
        key_of("首次签订劳动合同起止时间").as_deref(),
        Some("contract_0")
    );
    assert_eq!(key_of("进入上级体系时间").as_deref(), Some("group_entry"));
    assert_eq!(
        key_of("年龄").as_deref(),
        Some("age"),
        "算出来的列也对上，导入时丢弃"
    );
    let schools: Vec<Option<String>> = active
        .columns
        .iter()
        .zip(&active.header)
        .filter(|(_, header)| *header == "毕业院校和专业")
        .map(|(key, _)| key.clone())
        .collect();
    assert_eq!(
        schools,
        [
            Some("full_time_school".to_string()),
            Some("in_service_school".to_string())
        ]
    );
    service.save_import_template(active).expect("保存模板");
    assert!(
        service
            .import_template(Kind::Active)
            .expect("模板")
            .is_some()
    );

    // 第三、四步：预览。没有错误，但有几条提醒
    let preview = service.import_preview(&plan).expect("预览");
    assert_eq!(
        preview.error_rows,
        0,
        "{:?}",
        preview
            .rows
            .iter()
            .map(|row| &row.errors)
            .collect::<Vec<_>>()
    );
    assert_eq!(preview.will_insert, 6);
    let warnings = |name: &str| -> Vec<String> {
        preview
            .rows
            .iter()
            .find(|row| row.name == name)
            .expect("预览里有这个人")
            .warnings
            .iter()
            .map(|(_, message)| message.clone())
            .collect()
    };
    assert!(
        warnings("测试甲")
            .iter()
            .any(|message| message.contains("关系")),
        "紧急联系人没有填关系是提醒"
    );
    assert!(
        warnings("测试乙")
            .iter()
            .any(|message| message.contains("只登记了一次合同"))
    );
    assert!(
        warnings("测试丙")
            .iter()
            .any(|message| message.contains("在岗状态")),
        "没写在岗状态按在岗处理"
    );
    let new_items = preview.new_items.join(" ");
    for wanted in [
        "部门「财务部」",
        "部门「投资部」",
        "部门「行政部」",
        "职务「部门经理」",
        "职级「R7」",
        "职级「P3」",
        "人员类别的取值「技术骨干」",
    ] {
        assert!(new_items.contains(wanted), "{new_items} 里应该有 {wanted}");
    }

    // 第五步：写入。先自动备份，再写库
    let result = service.import_apply(&plan).expect("导入");
    assert!(result.backup.is_file(), "导入前自动备份");
    assert!(
        result
            .backup
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("before-import-")
    );
    assert_eq!((result.inserted, result.updated, result.skipped), (6, 0, 0));

    let all = employees(&service);
    assert_eq!(all.len(), 6);
    let by_name = |name: &str| {
        service
            .employee_detail(find(&service, name).id)
            .expect("详情")
            .expect("在")
    };
    let first = by_name("测试甲");
    assert_eq!(first.row.status, "在岗");
    assert_eq!(first.row.department, "财务部");
    assert_eq!(
        first.row.level, "R7（管理）",
        "括号里的「管理」成了职级的通道"
    );
    assert_eq!(first.row.category, "中层");
    assert_eq!(first.contracts.len(), 2);
    assert!(first.contracts[1].contract_type_code == codes::contract_type::OPEN_ENDED);
    assert_eq!(first.contracts[0].start_on, "2019-07-15");
    assert_eq!(first.contracts[0].end_on.as_deref(), Some("2022-07-14"));
    assert_eq!(first.education.len(), 1);
    assert_eq!(first.education[0].education, "大学本科");
    assert_eq!(first.education[0].degree, "学士");
    assert_eq!(first.education[0].school, "示例大学");
    assert_eq!(first.education[0].major, "金融学");
    assert_eq!(first.qualifications.len(), 4, "职称两条、职业资格两条");
    assert_eq!(first.emergency_contact_name, "李某某");
    assert!(first.emergency_contact_phone.ends_with("2222"));
    assert_eq!(first.work_start_on, "2010-05", "2010.05 认成年月");
    assert_eq!(first.system_start_on, "2014-09", "2014年9月认成年月");
    assert_eq!(first.row.joined_company_on, "2019-07-15");

    let second = by_name("测试乙");
    assert_eq!(second.row.status, "待岗");
    assert_eq!(second.row.gender, "男");
    assert_eq!(second.education[0].education, "硕士研究生");
    assert_eq!(second.education[0].school, "示例理工大学");
    assert_eq!(second.education[0].major, "会计学", "括号里的专业也拆出来");
    assert_eq!(
        second.row.joined_company_on, "2021-03-01",
        "真正的日期单元格"
    );

    let third = by_name("测试丙");
    assert_eq!(third.row.status, "在岗");
    assert_eq!(third.education.len(), 2, "全日制和在职各一条");
    assert!(
        third
            .education
            .iter()
            .any(|record| record.form == "在职" && record.education == "大学本科")
    );

    // 离职的人：没有身份证号也能导入，首次签订合同的时间只有起始日
    let left = by_name("测试丁");
    assert_eq!(left.row.status, "离职");
    let departure = left.departure.expect("离职信息");
    assert_eq!(departure.reason, "辞职");
    assert_eq!(departure.leave_on, "2026-03-31");
    assert_eq!(departure.severance_amount_cents, Some(1_500_000));
    let mut grades: Vec<(i16, String)> = left
        .assessments
        .iter()
        .map(|record| (record.year, record.grade.clone()))
        .collect();
    grades.sort();
    assert_eq!(
        grades,
        [(2024, "合格".to_string()), (2025, "优秀".to_string())]
    );
    assert!(
        matches!(left.row.contract, ContractExpiry::EndUnknown),
        "只有签订时间，不当成无固定期限"
    );
    assert!(
        left.row.employee_no.starts_with("2015"),
        "没有进入公司的时间，工号按首次签订合同的年份"
    );
    assert_eq!(
        by_name("测试戊").departure.expect("离职信息").reason,
        "退休"
    );

    let early = by_name("测试己");
    assert_eq!(early.row.status, "内退");
    let record = early.early_retirement.expect("内退信息");
    assert_eq!(record.allowance_before_tax_cents, Some(320_050));
    assert_eq!(record.allowance_after_tax_cents, Some(280_000));

    // 每一行的原始值都留着，日后可以回查
    let batches = service.import_batches().expect("批次");
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].file_name, "花名册.xlsx");
    let rows = service.import_rows(batches[0].id).expect("原始行");
    assert_eq!(rows.len(), 6);
    assert!(rows[0].raw_json.contains("测试甲"));
    assert_eq!(rows[0].status, "inserted");
    assert!(service.audit_log(None, 10).expect("日志")[0].action == codes::audit::IMPORT);

    // 导入后再导出：在职 3 人、离职 2 人、内退 1 人
    let cutoff = day("2026-11-30");
    assert_eq!(
        service
            .roster(Kind::Active, cutoff, false)
            .expect("在职名册")
            .rows
            .len(),
        3
    );
    let left_roster = service.roster(Kind::Left, cutoff, true).expect("离职名册");
    assert_eq!(left_roster.rows.len(), 2);
    assert_eq!(
        text_at(&left_roster, 0, "assessments"),
        "2025年优秀",
        "离职花名册只写离职当年和上一年度的考核"
    );
    assert!(matches!(
        left_roster.rows[0][column_of(&left_roster, "severance_amount")],
        Cell::Cents(1_500_000)
    ));
    assert_eq!(
        service
            .roster(Kind::EarlyRetired, cutoff, false)
            .expect("内退名册")
            .rows
            .len(),
        1
    );

    // 同一个文件再导一次：默认报错，什么都不动；选"更新"或"跳过"才继续
    let again = import_plan(&service, &file, true, OnExisting::Reject);
    let preview = service.import_preview(&again).expect("预览");
    assert_eq!(preview.error_rows, 6);
    let error = service.import_apply(&again).expect_err("不能重复导入");
    assert!(error.to_string().contains("6 行"), "{error}");
    assert_eq!(employees(&service).len(), 6);
    assert_eq!(
        service.import_batches().expect("批次").len(),
        1,
        "没有成功就没有批次"
    );

    let update = import_plan(&service, &file, true, OnExisting::Update);
    assert_eq!(
        service.import_preview(&update).expect("预览").will_update,
        6
    );
    let result = service.import_apply(&update).expect("更新");
    assert_eq!((result.inserted, result.updated), (0, 6));
    assert_eq!(employees(&service).len(), 6, "更新不会多出人来");
    assert_eq!(by_name("测试甲").contracts.len(), 2, "合同不会重复追加");
    assert_eq!(by_name("测试丁").assessments.len(), 2, "考核不会重复追加");

    let skip = import_plan(&service, &file, true, OnExisting::Skip);
    assert_eq!(service.import_apply(&skip).expect("跳过").skipped, 6);
}

#[test]
fn rows_with_errors_block_the_whole_import_and_nothing_is_backed_up() {
    let (service, dir) = open_empty("import-errors");
    service
        .set_parameter("company.name", "示例公司", None, "")
        .expect("公司名称");
    let file = hr_app::sample::write_roster_workbook(&dir.path().join("花名册.xlsx"), true);

    // 不自动新增：库里没有的部门、职务、职级都是错误
    let strict = import_plan(&service, &file, false, OnExisting::Reject);
    let preview = service.import_preview(&strict).expect("预览");
    assert!(preview.error_rows >= 3);
    assert!(preview.new_items.is_empty());
    let messages = |name: &str| -> String {
        preview
            .rows
            .iter()
            .find(|row| row.name == name)
            .expect("有这一行")
            .errors
            .iter()
            .map(|(_, message)| message.clone())
            .collect::<Vec<_>>()
            .join(" | ")
    };
    assert!(
        messages("测试甲").contains("部门「财务部」不存在"),
        "{}",
        messages("测试甲")
    );
    assert!(messages("测试甲").contains("职级「R7」不存在"));
    assert!(
        messages("测试丁").contains("部门「行政部」不存在"),
        "{}",
        messages("测试丁")
    );

    // 自动新增时只剩身份证号校验位的错误
    let lenient = import_plan(&service, &file, true, OnExisting::Reject);
    let preview = service.import_preview(&lenient).expect("预览");
    assert_eq!(preview.error_rows, 1);
    assert!(
        messages_of(&preview, "测试丙").contains("校验"),
        "{}",
        messages_of(&preview, "测试丙")
    );
    let error = service.import_apply(&lenient).expect_err("有错误不能导入");
    assert!(error.to_string().contains("1 行"), "{error}");
    assert!(employees(&service).is_empty(), "一行都没写进去");
    assert!(
        service.departments().expect("部门").is_empty(),
        "自动新增也没有做"
    );
    assert!(
        service.backups().expect("备份列表").is_empty(),
        "有错误时不做备份"
    );
}

fn messages_of(preview: &hr_app::ImportPreview, name: &str) -> String {
    preview
        .rows
        .iter()
        .find(|row| row.name == name)
        .expect("有这一行")
        .errors
        .iter()
        .map(|(_, message)| message.clone())
        .collect::<Vec<_>>()
        .join(" | ")
}

#[test]
fn employee_input_round_trips_through_the_history_tables() {
    let (service, _dir) = open_sample("records");
    let id = find(&service, "王小五").id;
    let mut contract = hr_domain::model::Contract {
        id: hr_domain::model::RecordId(0),
        employee_id: id,
        seq: 0,
        contract_type: codes::contract_type::FIXED.to_string(),
        start_date: day("2027-02-01"),
        end_date: Some(day("2030-01-31")),
        voided: false,
    };
    service.save_contract(&mut contract).expect("续签");
    assert_eq!(contract.seq, 1, "接在已有的合同后面");
    let detail = service.employee_detail(id).expect("详情").expect("在");
    assert_eq!(detail.contracts.len(), 2);
    assert_eq!(detail.contracts[1].start_on, "2027-02-01");
    assert!(
        detail.contracts[0].is_current,
        "还没开始的合同不算现行合同，现行的是已有的那一份"
    );
    assert!(!detail.contracts[1].is_current);

    // 结束早于开始被拦下
    contract.end_date = Some(day("2026-01-01"));
    let error = service.save_contract(&mut contract).expect_err("日期不对");
    assert!(error.to_string().contains("结束"), "{error}");
    service.void_contract(contract.id, "录错了").expect("作废");
    assert_eq!(
        service
            .employee_detail(id)
            .expect("详情")
            .expect("在")
            .contracts
            .len(),
        1
    );

    let mut education = hr_domain::model::Education {
        id: hr_domain::model::RecordId(0),
        employee_id: id,
        kind: codes::education_mode::IN_SERVICE.to_string(),
        level: Some("master".to_string()),
        degree: Some("master".to_string()),
        school: "示例开放大学".to_string(),
        major: "工商管理".to_string(),
        voided: false,
    };
    service.save_education(&mut education).expect("教育背景");
    let mut qualification = hr_domain::model::Qualification {
        id: hr_domain::model::RecordId(0),
        employee_id: id,
        kind: codes::qualification_kind::CERTIFICATE.to_string(),
        name: "注册会计师".to_string(),
        level: None,
        obtained_date: Some(day("2020-09-01")),
        expiry_date: None,
        voided: false,
    };
    service
        .save_qualification(&mut qualification)
        .expect("资格");
    // 示例数据里 2021 到 2025 年每年都有一条考核，这里登记 2026 年的
    let mut assessment = hr_domain::model::Assessment {
        id: hr_domain::model::RecordId(0),
        employee_id: id,
        year: 2026,
        grade_code: "qualified".to_string(),
        voided: false,
    };
    let before = service
        .employee_detail(id)
        .expect("详情")
        .expect("在")
        .assessments
        .len();
    service.save_assessment(&mut assessment).expect("考核");
    // 一人一年只能有一条
    let mut clash = assessment.clone();
    clash.id = hr_domain::model::RecordId(0);
    let error = service.save_assessment(&mut clash).expect_err("重复");
    assert!(error.to_string().contains("重复"), "{error}");
    // 作废后可以重新登记
    service
        .void_assessment(assessment.id, "年度填错了")
        .expect("作废");
    assessment.id = hr_domain::model::RecordId(0);
    service.save_assessment(&mut assessment).expect("重新登记");

    let detail = service.employee_detail(id).expect("详情").expect("在");
    assert_eq!(detail.education.len(), 2);
    assert_eq!(detail.qualifications.len(), 2);
    assert_eq!(detail.assessments.len(), before + 1);
    assert_eq!(detail.assessments[0].year, 2026, "新的在前");
    // 字典里没有的取值进不来
    let mut bad = hr_domain::model::Education {
        id: hr_domain::model::RecordId(0),
        employee_id: id,
        kind: "不知道".to_string(),
        level: None,
        degree: None,
        school: String::new(),
        major: String::new(),
        voided: false,
    };
    assert!(matches!(
        service.save_education(&mut bad),
        Err(AppError::Issues(_))
    ));
}

/// `.xls` 老格式（Excel 97-2003）是现有花名册的实际格式。夹具 `tests/fixtures/roster.xls` 是用 Excel
/// 把 `write_roster_workbook` 生成的编造文件另存出来的；这里验证读出来的内容和 `.xlsx` 一模一样。
#[test]
fn the_old_xls_format_is_read_the_same_way_as_xlsx() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/roster.xls");
    assert!(fixture.is_file(), "缺少 .xls 夹具：{}", fixture.display());
    let (service, dir) = open_empty("xls");
    service
        .set_parameter("company.name", "示例公司", None, "")
        .expect("公司名称");
    let xlsx = hr_app::sample::write_roster_workbook(&dir.path().join("roster.xlsx"), false);

    let old = HrService::scan_workbook(&fixture).expect("扫描 .xls");
    let new = HrService::scan_workbook(&xlsx).expect("扫描 .xlsx");
    assert_eq!(old.file_name, "roster.xls");
    assert_eq!(old.sheets.len(), new.sheets.len());
    for (old, new) in old.sheets.iter().zip(&new.sheets) {
        assert_eq!(old.name, new.name);
        assert_eq!(old.title, new.title, "标题 {}", old.name);
        assert_eq!(old.header, new.header, "表头 {}", old.name);
        assert_eq!(old.row_count, new.row_count, "行数 {}", old.name);
        assert_eq!(old.suggested, new.suggested, "名册类型 {}", old.name);
    }

    // 从 .xls 导入的结果和 .xlsx 一样：六个人、没有错误、日期单元格认得出
    let plan = import_plan(&service, &fixture, true, OnExisting::Reject);
    let preview = service.import_preview(&plan).expect("预览");
    assert_eq!(
        preview.error_rows,
        0,
        "{:?}",
        preview
            .rows
            .iter()
            .map(|row| &row.errors)
            .collect::<Vec<_>>()
    );
    assert_eq!(preview.will_insert, 6);
    let result = service.import_apply(&plan).expect("导入 .xls");
    assert_eq!(result.inserted, 6);
    let second = service
        .employee_detail(find(&service, "测试乙").id)
        .expect("详情")
        .expect("在");
    assert_eq!(
        second.row.joined_company_on, "2021-03-01",
        "真正的日期单元格"
    );
    assert_eq!(second.birth_date, "1990-05-20");
    assert_eq!(
        service
            .roster(Kind::Active, day("2026-11-30"), false)
            .expect("在职名册")
            .rows
            .len(),
        3
    );
}

#[test]
fn contract_rows_put_the_most_urgent_first_and_match_the_reminders() {
    use hr_domain::contract::ReminderLevel;
    let (service, _dir) = open_sample("contract_rows");
    service
        .set_parameter("reminder.contract_days", "36500", None, "")
        .expect("修改");

    let rows = service.contract_rows().expect("合同清单");
    assert_eq!(rows.len(), hr_app::sample::employee_count(), "每个人一行");
    // 缓急只升不降：已到期的在最前，不在提醒范围里的在最后
    let ranks: Vec<u8> = rows
        .iter()
        .map(|row| match row.reminder {
            Some(ReminderLevel::Expired) => 0,
            Some(ReminderLevel::Urgent) => 1,
            Some(ReminderLevel::Upcoming) => 2,
            None => 3,
        })
        .collect();
    let mut sorted = ranks.clone();
    sorted.sort_unstable();
    assert_eq!(ranks, sorted, "{rows:?}");
    // 和到期提醒对得上
    for reminder in service
        .reminders()
        .expect("提醒")
        .iter()
        .filter(|reminder| reminder.kind_code == "contract")
    {
        let row = rows
            .iter()
            .find(|row| row.id == reminder.employee)
            .expect("提醒里的人在清单里");
        assert_eq!(row.reminder, Some(reminder.level), "{row:?}");
    }
    for row in &rows {
        match &row.current {
            None => assert_eq!(row.total, 0, "没登记合同的人一份都没有：{row:?}"),
            Some(current) => {
                assert!(current.is_current, "{row:?}");
                assert!(!current.contract_type.is_empty(), "{row:?}");
                assert!(row.total >= 1, "{row:?}");
            }
        }
    }
    let on_duty = rows
        .iter()
        .find(|row| row.status_code == codes::status::ON_DUTY)
        .expect("示例里有在岗的人");
    assert!(on_duty.active);
}
