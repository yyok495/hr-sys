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
use hr_domain::pay_rule;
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

/// 按档案里的日期看某人某一天在不在职（月末人数快照的口径）：最初入职、各段离职、各次复职。
fn employed_at(service: &HrService, row: &hr_app::EmployeeRow, when: &str) -> bool {
    let detail = service
        .employee_detail(row.id)
        .expect("详情")
        .expect("没作废的档案");
    let first = detail
        .first_joined_company_on
        .clone()
        .unwrap_or_else(|| row.joined_company_on.clone());
    let leaves = detail
        .past_departures
        .iter()
        .chain(detail.departure.iter())
        .map(|record| day(&record.leave_on))
        .collect::<Vec<_>>();
    let rehires = detail
        .changes
        .iter()
        .filter(|change| !change.voided && change.title == "复职")
        .map(|change| day(&change.date))
        .collect::<Vec<_>>();
    hr_domain::employment::employed_on(day(when), Some(day(&first)), &leaves, &rehires)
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
        23,
        "预置 23 种字典（一期 20 种 + 二期 3 种）"
    );
    assert_eq!(
        service
            .dictionary_items(codes::dict::EMPLOYMENT_STATUS)
            .expect("在岗状态")
            .len(),
        6,
        "在岗、待岗、内退、未正式入职、离职、退休"
    );
    // 二期的三种字典（二期开发方案 3.8）
    assert_eq!(
        service
            .dictionary_items(codes::dict::PAY_ITEM_CATEGORY)
            .expect("工资项目类别")
            .len(),
        5,
        "输入、发放项、扣款项、小计、文字"
    );
    assert_eq!(
        service
            .dictionary_items(codes::dict::DEDUCTION_KIND)
            .expect("扣除项目")
            .len(),
        7
    );
    assert_eq!(
        service
            .dictionary_items(codes::dict::PAY_OFF_REASON)
            .expect("不计发原因")
            .len(),
        5
    );
    // 二期的五种操作类型（操作日志页的名称下拉和"操作"列都从这里取名称）
    let audit = service
        .dictionary_items(codes::dict::AUDIT_ACTION)
        .expect("操作类型");
    assert_eq!(audit.len(), 19, "一期 14 种 + 二期 5 种");
    for (code, name) in [
        (codes::audit::CALCULATE, "计算工资"),
        (codes::audit::CLOSE_PERIOD, "封账"),
        (codes::audit::TAX_CHECK, "税额核对"),
        (codes::audit::ADJUST, "一次性发放与补差"),
        (codes::audit::REPLAY, "复算核对"),
    ] {
        assert!(
            audit
                .iter()
                .any(|item| item.code == code && item.name == name),
            "操作类型 {code} 要预置成「{name}」"
        );
    }
    let names = service.action_names().expect("操作类型名称");
    for (code, name) in [
        (codes::audit::CALCULATE, "计算工资"),
        (codes::audit::CLOSE_PERIOD, "封账"),
        (codes::audit::TAX_CHECK, "税额核对"),
        (codes::audit::ADJUST, "一次性发放与补差"),
        (codes::audit::REPLAY, "复算核对"),
    ] {
        assert!(
            names.contains(&(code.to_string(), name.to_string())),
            "操作日志页要能把 {code} 显示成「{name}」"
        );
    }
    let parameters = service.parameters().expect("系统参数");
    assert_eq!(parameters.len(), hr_domain::params::PARAMS.len());
    assert!(parameters.iter().all(|parameter| !parameter.customized));
    assert!(employees(&service).is_empty(), "正式打开不写示例数据");

    // 再打开一次：库里已经有数据，预置不再重复；结构不用升级，启动时不做备份
    // （使用者 2026-12-19 要求改成退出时先问、同意再备份）
    drop(service);
    let (again, report) = HrService::open(dir.path(), "测试用户").expect("再次打开");
    assert_eq!(report.backup, None, "结构不用升级时，启动不做备份");
    assert!(!dir.path().join("backups").exists(), "启动没有留下备份文件");
    assert_eq!(
        again.dictionary_types().expect("字典类型").len(),
        23,
        "预置只做一次，不会重复"
    );
}

/// 二期开发方案 3.4 的预置工资项目：新库第一次启动就有 25 个；已有的库按编码补齐缺的，
/// 改过名、调过顺序、改过属性的项目一律不动（WP4）。
///
/// 服务层还没有工资项目的维护用例（归 WP14），这里直接开 `hr-storage` 读表、用 SQL 模拟
/// 使用者改过的数据和"以后版本才新增的预置项目"。
#[test]
fn preset_pay_items_are_seeded_and_topped_up_without_overwriting() {
    use hr_domain::pay_model::{RoundMethod, Rounding, TaxAttribute};

    // 直接开数据文件读预置结果；读之前先放掉服务，不和服务里的连接抢同一个文件
    fn pay_items_in(dir: &TempDir) -> Vec<hr_domain::pay_model::PayItem> {
        let (storage, _) = hr_storage::Storage::open(&hr_storage::OpenOptions::new(
            dir.path(),
            "2026-12-19 09:00:00",
        ))
        .expect("直接打开数据文件读工资项目");
        hr_storage::repo::pay::pay_items(storage.connection()).expect("读工资项目")
    }

    let (service, dir) = open_empty("pay_seed");
    // 新库第一次启动就有 25 个预置项目，顺序与方案的清单一致
    let items = pay_items_in(&dir);
    assert_eq!(items.len(), 25, "二期开发方案 3.4 的 25 个预置工资项目");
    let codes_in_order: Vec<&str> = items.iter().map(|item| item.code.as_str()).collect();
    assert_eq!(
        codes_in_order,
        hr_domain::pay_model::codes::pay_item::PRESET.to_vec(),
        "预置顺序就是 sort_order，和 codes::pay_item::PRESET 一致"
    );
    // 抽查几条入库后的属性（枚举写进库、读回来不失真）
    let hpf = items
        .iter()
        .find(|item| item.code == "social_hpf")
        .expect("有代缴公积金");
    assert_eq!(
        hpf.rounding,
        Rounding::Yuan(RoundMethod::HalfUp),
        "公积金到元、四舍五入"
    );
    assert_eq!(hpf.tax_attribute, TaxAttribute::PreTaxInsurance);
    assert!(hpf.builtin, "预置项目都是 builtin");
    let critical = items
        .iter()
        .find(|item| item.code == "social_critical_illness")
        .expect("有大病医疗");
    assert_eq!(critical.export_column, "O", "和医疗基本险并成 O 一列");
    assert!(
        items.iter().all(|item| item.export_header.is_empty()),
        "导出表头预置时一律留空"
    );
    drop(service);

    // 模拟"已有的库"：使用者改过名、调过顺序、去掉过一个属性；删掉两条，当作以后版本才新增的预置项目
    {
        let (mut storage, _) = hr_storage::Storage::open(&hr_storage::OpenOptions::new(
            dir.path(),
            "2026-12-19 09:00:00",
        ))
        .expect("直接打开数据文件改预置数据");
        let tx = storage.transaction().expect("事务");
        tx.execute(
            "UPDATE pay_item SET name = '固定工资（改过）', sort_order = 999, in_gross = 0
             WHERE code = 'fixed_wage'",
            [],
        )
        .expect("模拟使用者改过名、调过顺序、改过属性");
        tx.execute(
            "DELETE FROM pay_item WHERE code IN ('village_allowance', 'net_pay')",
            [],
        )
        .expect("模拟升级前还没有这两条预置项目");
        tx.commit().expect("提交");
    }

    // 重新打开服务：缺的按编码补上，改过的一律不动
    let (again, dir) = {
        let (service, report) = HrService::open(dir.path(), "测试用户").expect("再次打开");
        assert_eq!(report.backup, None, "结构不升级时，启动不做备份");
        (service, dir)
    };
    let items = pay_items_in(&dir);
    assert_eq!(items.len(), 25, "缺的两条补齐，还是 25 条");
    let fixed_wage = items
        .iter()
        .find(|item| item.code == "fixed_wage")
        .expect("有固定工资");
    assert_eq!(fixed_wage.name, "固定工资（改过）", "改过名的项目不被覆盖");
    assert_eq!(fixed_wage.sort_order, 999, "调过顺序的项目不被覆盖");
    assert!(!fixed_wage.in_gross, "改过的属性不被覆盖");
    // 补进来的排在已有项目的最后（不打乱使用者调过的先后）
    let village = items
        .iter()
        .find(|item| item.code == "village_allowance")
        .expect("补进了驻村补贴");
    let net_pay = items
        .iter()
        .find(|item| item.code == "net_pay")
        .expect("补进了实发工资");
    assert!(village.sort_order > fixed_wage.sort_order, "补进的排在最后");
    assert_eq!(
        village.in_gross,
        items
            .iter()
            .find(|item| item.code == "attendance_deduction")
            .expect("有考勤扣款")
            .in_gross,
        "补进来的按预置属性（发放项、计入应发）"
    );
    assert_eq!(village.export_column, "I");
    assert!(net_pay.sort_order > village.sort_order, "两条按清单先后补");
    assert_eq!(net_pay.kind, hr_domain::pay_model::PayItemKind::Subtotal);
    drop(again);

    // 再打开一次：没有缺的了，什么也不再补
    let (last, dir) = {
        let (service, _) = HrService::open(dir.path(), "测试用户").expect("第三次打开");
        (service, dir)
    };
    let items = pay_items_in(&dir);
    assert_eq!(items.len(), 25, "补过就不再补");
    assert_eq!(
        items
            .iter()
            .find(|item| item.code == "fixed_wage")
            .expect("有固定工资")
            .name,
        "固定工资（改过）",
        "第二次补齐同样不覆盖"
    );
    drop(last);
}

#[test]
fn an_exit_backup_is_rotated_and_logged() {
    let (service, dir) = open_empty("exit_backup");
    service
        .set_parameter("backup.keep", "2", None, "测试")
        .expect("改保留份数");

    // 退出时做的备份：放在备份目录，文件名带 exit- 前缀，是程序自己做的（会轮转）
    let made = service.backup_on_exit().expect("退出时备份");
    assert!(made.is_file());
    assert!(
        made.starts_with(dir.path().join("backups")),
        "{}",
        made.display()
    );
    let first = service
        .backups()
        .expect("备份列表")
        .into_iter()
        .next()
        .expect("列表里有这一份");
    assert!(first.name.starts_with(hr_storage::backup::PREFIX_EXIT));
    assert!(!first.manual, "退出时的备份参与轮转");
    // 记一条操作日志
    let logs = service.audit_log(None, 100).expect("日志");
    assert!(
        logs.iter()
            .any(|entry| entry.action == codes::audit::BACKUP
                && entry.summary.contains("退出时备份")),
        "{logs:?}"
    );

    // 按"备份保留份数"轮转：连做四次，只留最近的两份
    for _ in 0..3 {
        service.backup_on_exit().expect("退出时备份");
    }
    let left = service.backups().expect("备份列表");
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.iter().all(|backup| !backup.manual));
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

    // 工号保存之后不能改（使用者 2026-12-21 定）：改了报"工号"这一项的错误，库里还是原来的
    let mut stored = service.employee(employee.id).expect("档案").expect("在");
    let original_no = stored.input.employee_no.clone();
    stored.input.employee_no = "20260002".to_string();
    let error = service.save_employee(&mut stored).expect_err("工号不能改");
    let AppError::Issues(issues) = &error else {
        panic!("改工号应该是字段问题，实际是 {error:?}");
    };
    let problem = issues
        .errors
        .iter()
        .find(|error| error.field == Some("employee_no"))
        .expect("应该报出工号的问题");
    assert!(problem.message.contains("不能修改"), "{}", problem.message);
    assert_eq!(
        find(&service, "测试甲").employee_no,
        original_no,
        "库里的工号没动"
    );

    // 作废要填原因；作废后默认不列出来，记录还在库里（不物理删除）
    assert!(service.void_employee(employee.id, "  ").is_err());
    service
        .void_employee(employee.id, "重复登记了")
        .expect("作废");
    let voided = service
        .employee_detail(employee.id)
        .expect("详情")
        .expect("作废的档案还能打开，用来撤销作废");
    assert!(voided.row.voided);
    assert!(service.employee(employee.id).expect("档案").is_none());
    assert!(employees(&service).iter().all(|row| row.name != "测试甲"));
    assert!(
        service.audit_log(None, 10).expect("日志")[0]
            .summary
            .contains("重复登记了")
    );
    // 勾选"显示已作废的档案"才列出来，并且带着已作废的标记
    let shown = service
        .employees(&EmployeeFilter {
            include_voided: true,
            ..EmployeeFilter::default()
        })
        .expect("列表");
    let row = shown
        .iter()
        .find(|row| row.name == "测试甲")
        .expect("勾选之后列出来");
    assert!(row.voided);
    // 作废之后身份证号不再被占着：同一个号码再登记，不再报身份证号重复
    let error = service
        .check_employee(&again)
        .expect_err("别的必填项还没填");
    let AppError::Issues(issues) = &error else {
        panic!("应该是字段问题，实际是 {error:?}");
    };
    assert!(
        !issues
            .errors
            .iter()
            .any(|error| error.field == Some("id_number")),
        "{issues:?}"
    );

    // 撤销作废要填原因；撤销之后一切都回来，工号不变
    assert!(service.unvoid_employee(employee.id, " ").is_err());
    service
        .unvoid_employee(employee.id, "作废错了")
        .expect("撤销作废");
    assert!(
        !service
            .employee_detail(employee.id)
            .expect("详情")
            .expect("撤销之后又查得到")
            .row
            .voided
    );
    assert_eq!(find(&service, "测试甲").employee_no, original_no);
    let audit = service.audit_log(None, 10).expect("日志");
    assert!(audit[0].action == codes::audit::UNVOID);
    assert!(audit[0].summary.contains("作废错了"));
    assert!(
        service.check_employee(&again).is_err(),
        "恢复之后身份证号又被占着"
    );
    assert!(
        service.unvoid_employee(employee.id, "再撤销一次").is_err(),
        "没作废的档案不能撤销"
    );

    // 工号在作废之后已经给了别人：这份档案不能撤销作废（工号不能改）
    service
        .void_employee(employee.id, "再作废一次")
        .expect("作废");
    let mut other = service.new_employee().expect("空白档案");
    other.input.name = "测试丙".to_string();
    other.input.employee_no = original_no.clone();
    other.input.id_number = sample_id_number("1991-06-15", "male", 5);
    other.input.category_code = Some("staff".to_string());
    other.input.department_id = service
        .departments()
        .expect("部门")
        .into_iter()
        .find(|department| department.name == "财务部")
        .map(|department| department.id);
    other.input.company_entry_date = Some(day("2026-12-01"));
    service.save_employee(&mut other).expect("工号给了别人");
    let error = service
        .unvoid_employee(employee.id, "想恢复")
        .expect_err("工号已经被占用");
    assert!(error.to_string().contains("已经登记给"), "{error}");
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
        ["early_retired", "standby", "left", "retired"]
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
    let original = find(&service, "李四方");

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
    // 只有最新的一条能撤销
    assert!(detail.changes[0].can_undo, "{:?}", detail.changes[0]);
    assert!(
        detail.changes[1..].iter().all(|change| !change.can_undo),
        "更早的 要先撤销后面的"
    );

    // 已离职的人不能改档案；状态变动里只剩"复职"
    let mut stored = service.employee(id).expect("档案").expect("在");
    stored.input.address = "改不了".to_string();
    assert!(service.save_employee(&mut stored).is_err());
    let targets = service.status_targets("left").expect("去向");
    assert_eq!(
        targets
            .iter()
            .map(|target| target.to.as_str())
            .collect::<Vec<_>>(),
        ["on_duty"]
    );
    assert_eq!(targets[0].change_types[0].0, codes::change_type::REHIRE);

    // 复职：本次入职日期不能早于上次离职的日期
    let error = service
        .apply_status_change(
            id,
            "on_duty",
            None,
            day("2026-12-09"),
            "办错了日期",
            StatusExtra::Rehire {
                fields: FieldChange::default(),
            },
        )
        .expect_err("复职日期早于离职日期");
    assert!(
        matches!(&error, AppError::Issues(issues)
            if issues.errors.iter().any(|error| error.field == Some("effective_date"))),
        "{error}"
    );
    service
        .apply_status_change(
            id,
            "on_duty",
            None,
            day("2026-12-20"),
            "回来上班",
            StatusExtra::Rehire {
                fields: FieldChange::default(),
            },
        )
        .expect("复职");
    let back = find(&service, "李四方");
    assert_eq!(back.status, "在岗");
    assert_eq!(back.employee_no, original.employee_no, "沿用原工号");
    assert_eq!(
        back.joined_company_on, "2026-12-20",
        "进入本公司时间从这次算起，本公司工龄不连续"
    );
    let detail = service.employee_detail(id).expect("详情").expect("在");
    assert_eq!(
        detail.first_joined_company_on.as_deref(),
        Some(original.joined_company_on.as_str()),
        "最初那次进入本公司的日期单独留着"
    );
    assert_eq!(detail.departure, None, "复职之后没有现行一段的离职信息");
    assert_eq!(detail.past_departures.len(), 1, "上次离职成了历史");
    assert_eq!(detail.changes[0].title, "复职");
    assert_eq!(detail.changes[0].reason, "回来上班");
    assert!(detail.changes[0].can_undo);
    assert!(
        !detail.changes[1].can_undo,
        "复职之后的离职记录不能直接撤销"
    );

    // 撤销复职要填原因；撤销之后回到离职，上次离职的信息又是现行的
    let rehire = detail.changes[0].id;
    let leave = detail.changes[1].id;
    assert!(service.undo_change(rehire, "  ").is_err());
    let undone = service.undo_change(rehire, "办错了").expect("撤销复职");
    assert!(undone.voided);
    let detail = service.employee_detail(id).expect("详情").expect("在");
    assert_eq!(detail.row.status, "离职");
    assert_eq!(
        detail.row.joined_company_on, original.joined_company_on,
        "进入本公司时间恢复为变动前"
    );
    assert!(detail.changes[0].voided);
    assert_eq!(detail.changes[0].void_reason, "办错了");
    assert!(!detail.changes[0].can_undo);
    assert_eq!(detail.departure.expect("离职信息").reason, "辞职");
    assert!(detail.past_departures.is_empty());
    assert!(
        service.undo_change(rehire, "再撤销").is_err(),
        "撤销过的不用再撤销"
    );
    assert!(service.audit_log(None, 10).expect("日志")[0].action == codes::audit::UNDO_CHANGE);

    // 离职成了最新的一条，现在可以撤销它：回到在岗，随离职登记的信息作废
    assert!(detail.changes[1].can_undo);
    service.undo_change(leave, "人没走").expect("撤销离职");
    let detail = service.employee_detail(id).expect("详情").expect("在");
    assert_eq!(detail.row.status, "在岗");
    assert!(detail.departure.is_none(), "随离职登记的信息作废了");
    assert!(detail.changes[2].can_undo, "复岗成了最新的一条，可以撤销它");
    assert!(
        detail
            .changes
            .iter()
            .enumerate()
            .all(|(index, change)| index == 2 || !change.can_undo)
    );
    // 撤销之后这个人又能改组织信息了
    let mut stored = service.employee(id).expect("档案").expect("在");
    stored.input.address = "改得了".to_string();
    service
        .save_employee(&mut stored)
        .expect("在岗的人可以改档案");
}

/// 某个状态能办到的去向（编码），按顺序。
fn targets_of(service: &HrService, from: &str) -> Vec<String> {
    service
        .status_targets(from)
        .expect("去向")
        .into_iter()
        .map(|target| target.to)
        .collect()
}

/// 离职人员花名册或在职名册里有没有这个人。
fn roster_has(roster: &hr_app::Roster, name: &str) -> bool {
    let column = roster
        .columns
        .iter()
        .position(|column| column.key == "name")
        .expect("名册应该有「name」这一列");
    roster
        .rows
        .iter()
        .any(|row| matches!(&row[column], Cell::Text(text) if text == name))
}

#[test]
fn retiring_is_its_own_status_and_still_goes_on_the_left_roster() {
    let (service, _dir) = open_sample("retire");
    let id = find(&service, "李四方").id;

    // 待岗、内退的人也可以办退休；内退的人还可以直接办离职
    assert_eq!(
        targets_of(&service, "standby"),
        ["on_duty", "left", "retired"]
    );
    assert_eq!(targets_of(&service, "early_retired"), ["left", "retired"]);
    assert_eq!(targets_of(&service, "not_joined"), ["on_duty"]);
    assert!(targets_of(&service, "retired") == ["on_duty"]);

    // 在岗 → 退休：不用选离职原因；离职信息照常登记，原因固定是"退休"
    let count = service.employee_history_count(id).expect("名下记录数");
    assert!(count.changes > 0 && count.has_history(), "{count:?}");
    service
        .apply_status_change(
            id,
            "retired",
            None,
            day("2026-12-15"),
            "到龄",
            StatusExtra::None,
        )
        .expect("办退休");
    assert_eq!(find(&service, "李四方").status, "退休");
    let detail = service.employee_detail(id).expect("详情").expect("在");
    assert_eq!(detail.changes[0].title, "退休");
    assert_eq!(detail.changes[0].reason, "到龄");
    let departure = detail.departure.expect("退休照常登记离职信息");
    assert_eq!(departure.reason, "退休");
    assert_eq!(departure.leave_on, "2026-12-15");

    // 退休的人不能再改档案，状态变动里只有复职
    let mut stored = service.employee(id).expect("档案").expect("在");
    stored.input.address = "改不了".to_string();
    assert!(service.save_employee(&mut stored).is_err());
    assert_eq!(targets_of(&service, "retired"), ["on_duty"]);

    // 上报的离职人员花名册里有这个人，在职名册里没有
    let cutoff = day("2026-12-31");
    let left = service.roster(Kind::Left, cutoff, true).expect("离职名册");
    assert!(roster_has(&left, "李四方"));
    let active = service
        .roster(Kind::Active, cutoff, false)
        .expect("在职名册");
    assert!(!roster_has(&active, "李四方"));

    // 撤销退休：回到在岗，随退休登记的离职信息作废
    service
        .undo_change(detail.changes[0].id, "年龄看错了")
        .expect("撤销退休");
    let detail = service.employee_detail(id).expect("详情").expect("在");
    assert_eq!(detail.row.status, "在岗");
    assert!(detail.departure.is_none());
    assert!(detail.changes[0].voided);
    let active = service
        .roster(Kind::Active, cutoff, false)
        .expect("在职名册");
    assert!(roster_has(&active, "李四方"));
}

#[test]
fn someone_who_leaves_again_after_coming_back_gets_a_second_departure_record() {
    // 示例里的沈七七 2023-06-30 离职、2025-09-01 复职：再办一次离职是另一段，上次那条留着
    let (service, _dir) = open_sample("segments");
    let id = find(&service, "沈七七").id;
    let detail = service.employee_detail(id).expect("详情").expect("在");
    assert!(detail.departure.is_none());
    assert_eq!(detail.past_departures.len(), 1);
    assert_eq!(detail.past_departures[0].leave_on, "2023-06-30");

    service
        .apply_status_change(
            id,
            "left",
            Some(codes::change_type::LEAVE),
            day("2026-12-10"),
            "合同到期",
            StatusExtra::Leave {
                reason: "resign".to_string(),
                severance_note: String::new(),
                severance_amount_cents: None,
            },
        )
        .expect("第二次离职");
    let detail = service.employee_detail(id).expect("详情").expect("在");
    let current = detail.departure.expect("第二段的离职信息");
    assert_eq!(current.leave_on, "2026-12-10");
    assert_eq!(detail.past_departures.len(), 1, "第一段的离职记录还在");
    assert_eq!(detail.past_departures[0].leave_on, "2023-06-30");
    assert_eq!(detail.row.joined_company_on, "2025-09-01");

    // 撤销第二次离职：回到第二段的在岗，第一段不受影响
    service
        .undo_change(detail.changes[0].id, "办错了")
        .expect("撤销离职");
    let detail = service.employee_detail(id).expect("详情").expect("在");
    assert_eq!(detail.row.status, "在岗");
    assert!(detail.departure.is_none());
    assert_eq!(detail.past_departures.len(), 1);
    assert_eq!(detail.row.joined_company_on, "2025-09-01");

    // 再离职、再复职：本次入职日期不能早于上次离职，复职后有两段历史
    service
        .apply_status_change(
            id,
            "left",
            Some(codes::change_type::LEAVE),
            day("2026-12-10"),
            "合同到期",
            StatusExtra::Leave {
                reason: "resign".to_string(),
                severance_note: String::new(),
                severance_amount_cents: None,
            },
        )
        .expect("第二次离职");
    service
        .apply_status_change(
            id,
            "on_duty",
            None,
            day("2027-01-04"),
            "又回来了",
            StatusExtra::Rehire {
                fields: FieldChange::default(),
            },
        )
        .expect("第二次复职");
    let detail = service.employee_detail(id).expect("详情").expect("在");
    assert_eq!(detail.row.joined_company_on, "2027-01-04");
    assert_eq!(detail.past_departures.len(), 2);
    let dates: Vec<&str> = detail
        .past_departures
        .iter()
        .map(|record| record.leave_on.as_str())
        .collect();
    assert_eq!(dates, ["2026-12-10", "2023-06-30"], "日期新的在前");
    assert_eq!(detail.changes[0].title, "复职");
}

#[test]
fn the_keyword_finds_people_by_id_number_too() {
    let (service, _dir) = open_sample("keyword");
    let target = find(&service, "李四方");
    // 列表里只有掩码，按完整号码也要能搜到；不区分大小写
    let full = service.reveal_id_number(target.id).expect("查看完整号码");
    let search = |keyword: &str| {
        service
            .employees(&EmployeeFilter {
                keyword: keyword.to_string(),
                ..EmployeeFilter::default()
            })
            .expect("列表")
    };
    for keyword in [full.clone(), full.to_uppercase()] {
        let found = search(&keyword);
        assert_eq!(found.len(), 1, "关键字 {keyword:?}：{found:?}");
        assert_eq!(found[0].name, "李四方");
    }
    // 号码中间的一段（出生日期）也算命中：别的示例员工可能同一天出生，只要求把李四方搜出来
    let found = search(&full[6..14]);
    assert!(found.iter().any(|row| row.name == "李四方"), "{found:?}");
    assert!(found.len() < employees(&service).len(), "不是谁都命中");
    // 找不到的给空列表，不报错
    let found = service
        .employees(&EmployeeFilter {
            keyword: "没有这个人的关键字".to_string(),
            ..EmployeeFilter::default()
        })
        .expect("列表");
    assert!(found.is_empty());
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
    // 名册按部门、工号排，张三丰不一定在第一行（示例里同部门有工号更靠前的人），按姓名找他那一行
    let zhang = picked
        .iter()
        .find(|row| row.first().is_some_and(|cell| cell == "张三丰"))
        .expect("导出的列里有张三丰");
    assert_eq!(zhang, &["张三丰", "总经办"]);

    // 内退名册是两层表头；示例里有两个办了内退的人（陶二十六、姜二十七），各一行
    let early = dir.path().join("内退");
    service
        .export_roster(Kind::EarlyRetired, cutoff, &early, false, true, &[])
        .expect("导出内退名册");
    let sheet = read_xlsx(&early.with_extension("xlsx"), "内退人员花名册");
    assert_eq!(sheet.len(), 5, "标题、两层表头，加两个内退的人");
    assert_eq!(sheet[1][7], "内退月生活费");
    assert_eq!(sheet[2][7], "税前金额");
    assert_eq!(sheet[1][0], "序号");
    let exported: Vec<&str> = sheet[3..]
        .iter()
        .filter_map(|row| {
            row.iter()
                .find(|cell| cell.starts_with("陶") || cell.starts_with("姜"))
        })
        .map(String::as_str)
        .collect();
    assert_eq!(exported, ["陶二十六", "姜二十七"]);
}

#[test]
fn reminders_follow_the_configured_days() {
    let (service, _dir) = open_sample("reminders");
    // 算在职的人里登记了固定期限合同的（离职、退休的人不再提醒合同到期）
    let with_fixed_contract = employees(&service)
        .iter()
        .filter(|row| {
            matches!(row.contract, ContractExpiry::Fixed { .. })
                && !matches!(row.status_code.as_str(), "left" | "retired")
        })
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

    // 退休提醒按计划退休日期算，单独的用例在后面；这里只看提前天数留空时还没到日期的退休提醒没有了
    // （已过日期还没办的照旧提醒，和合同到期一样；示例数据里的华二十三就是这样的）
    assert!(
        service
            .reminders()
            .expect("提醒")
            .iter()
            .any(|reminder| reminder.kind_code == "retirement")
    );
    service
        .set_parameter("reminder.retirement_days", "", None, "")
        .expect("留空");
    let upcoming: Vec<_> = service
        .reminders()
        .expect("提醒")
        .into_iter()
        .filter(|reminder| reminder.kind_code == "retirement" && reminder.days_left >= 0)
        .collect();
    assert!(upcoming.is_empty());
}

/// 某人临近退休的那条提醒。
fn retirement_reminder(service: &HrService, name: &str) -> Option<hr_app::Reminder> {
    let id = find(service, name).id;
    service
        .reminders()
        .expect("提醒")
        .into_iter()
        .find(|reminder| reminder.employee == id && reminder.kind_code == "retirement")
}

/// 某人详情里的退休信息。
fn retirement_of(service: &HrService, name: &str) -> hr_app::RetirementView {
    service
        .employee_detail(find(service, name).id)
        .expect("详情")
        .expect("没作废的档案")
        .retirement
}

/// 最近一条某种操作的日志。
fn latest_log(service: &HrService, action: &str) -> hr_domain::model::AuditEntry {
    service
        .audit_log(None, 50)
        .expect("日志")
        .into_iter()
        .find(|entry| entry.action == action)
        .unwrap_or_else(|| panic!("日志里应该有{action}"))
}

#[test]
fn retirement_reminders_follow_the_planned_date() {
    let (service, _dir) = open_sample("retire_planned");
    // 示例数据里办了弹性提前的人：类别明确设置为男职工，计划退休日期是改革前的法定退休日期
    let view = retirement_of(&service, "罗九九");
    assert!(view.category_set && !view.estimated);
    assert_eq!(
        view.current.as_ref().map(|option| option.key.as_str()),
        Some("male")
    );
    assert_eq!(
        view.current.as_ref().map(|option| option.statutory_on),
        Some(day("2027-10-15"))
    );
    assert_eq!(view.plan_kind, "弹性提前");
    assert_eq!(view.planned_on, Some(day("2027-03-15")));
    assert_eq!(view.confirmed_on, Some(day("2026-12-10")));
    assert_eq!(view.note, "本人提出弹性提前，已和本人确认");

    // 计划日期没到：按计划退休日期提醒，内容写明是弹性提前和法定退休日期（提醒用的日期在列表的"到期日"一列，内容里不重复）。
    // 示例数据的日期是写死的，按今天处在哪个阶段断言
    let today = hr_domain::clock::today();
    let reminder = retirement_reminder(&service, "罗九九");
    if today <= day("2027-03-15") {
        let reminder = reminder.expect("计划日期没到：有提醒");
        assert_eq!(reminder.due_on, day("2027-03-15"));
        assert_eq!(reminder.subject, "弹性提前退休；法定退休日期 2027-10-15");
    } else if today <= day("2027-10-15") {
        // 计划日期过了、人还在职：改按现行法定退休日期提醒，提醒里写明计划日期已过
        let reminder = reminder.expect("法定退休日期没到：有提醒");
        assert_eq!(reminder.due_on, day("2027-10-15"));
        assert_eq!(reminder.subject, "计划退休日期已过，按法定退休年龄");
    } else {
        // 法定退休日期也过了、人还在职：按"已过期"提醒，办了退休才出列
        let reminder = reminder.expect("过了法定退休日期还没办：仍然提醒");
        assert_eq!(reminder.due_on, day("2027-10-15"));
        assert_eq!(reminder.subject, "已过法定退休日期，还没办理退休");
        assert_eq!(reminder.level, hr_domain::contract::ReminderLevel::Expired);
    }

    // 已经办了退休的人不再提醒
    assert!(retirement_reminder(&service, "邓五五").is_none());
    // 年龄表清空后算不出退休日期：不提醒
    service
        .set_parameter("retirement.age_table", "", None, "")
        .expect("清空年龄表");
    assert!(retirement_reminder(&service, "罗九九").is_none());
    let view = retirement_of(&service, "罗九九");
    assert!(view.current.is_none() && view.options.is_empty() && view.due_on.is_none());
    // 计划本身还在档案上
    assert_eq!(view.planned_on, Some(day("2027-03-15")));
}

#[test]
fn a_retirement_plan_is_checked_against_the_range_and_logged() {
    let (service, _dir) = open_sample("retire_range");
    // 1985 年 9 月出生的男职工：改革前 60 岁是 2045-09-11，现行 63 岁是 2048-09-11，最晚 2051-09-11
    let zhang = find(&service, "张三丰").id;
    let view = retirement_of(&service, "张三丰");
    // 男职工在表里只有一行：不算估算，类别也没明确设置
    assert!(!view.category_set && !view.estimated);
    let current = view.current.expect("算得出来");
    assert_eq!(current.original_on, day("2045-09-11"));
    assert_eq!(current.statutory_on, day("2048-09-11"));
    assert_eq!(current.earliest_on, day("2045-09-11"));
    assert_eq!(current.latest_on, day("2051-09-11"));
    assert_eq!(view.options.len(), 1);
    assert!(view.planned_on.is_none());
    assert_eq!(view.due_on, Some(day("2048-09-11")));

    let plan = |planned: Option<&str>, note: &str| hr_app::RetirementPlan {
        category_key: Some("male".to_string()),
        planned_on: planned.map(day),
        confirmed_on: planned.map(|_| day("2026-12-01")),
        note: note.to_string(),
    };
    // 早于改革前的法定退休日期：拒绝
    let error = service
        .set_retirement_plan(zhang, &plan(Some("2045-09-10"), ""))
        .expect_err("太早");
    assert_eq!(
        error.to_string(),
        "计划退休日期不能早于 2045-09-11：弹性提前最多 3 年，而且不能低于改革前的法定退休年龄"
    );
    // 晚于现行法定退休日期往后 3 年：拒绝
    let error = service
        .set_retirement_plan(zhang, &plan(Some("2051-09-12"), ""))
        .expect_err("太晚");
    assert_eq!(
        error.to_string(),
        "计划退休日期不能晚于 2051-09-11：弹性延迟最多 3 年"
    );
    assert_eq!(
        retirement_of(&service, "张三丰").planned_on,
        None,
        "被拒绝的计划没有存进去"
    );

    // 恰好在最早的那一天：弹性提前。备注两头的空白去掉
    service
        .set_retirement_plan(zhang, &plan(Some("2045-09-11"), " 本人提出弹性提前 "))
        .expect("弹性提前");
    let view = retirement_of(&service, "张三丰");
    assert!(view.category_set);
    assert_eq!(view.plan_kind, "弹性提前");
    assert_eq!(view.note, "本人提出弹性提前");
    // 提醒按计划日期，不再等到法定日期
    service
        .set_parameter("reminder.retirement_days", "36500", None, "")
        .expect("提前天数");
    let reminder = retirement_reminder(&service, "张三丰").expect("有提醒");
    assert_eq!(reminder.due_on, day("2045-09-11"));
    assert_eq!(reminder.subject, "弹性提前退休；法定退休日期 2048-09-11");
    // 日志记着改成了什么（改参数也记日志，按操作类型找那一条）
    let log = latest_log(&service, codes::audit::RETIRE_PLAN);
    assert_eq!(log.summary, "设置退休计划 张三丰（E2018001）");
    assert_eq!(
        log.changed_fields,
        "退休年龄类别：男职工；计划退休日期：2045-09-11（弹性提前）；现行法定退休日期：2048-09-11；备注：本人提出弹性提前"
    );

    // 法定当天：按法定；最晚那一天：弹性延迟
    service
        .set_retirement_plan(zhang, &plan(Some("2048-09-11"), ""))
        .expect("按法定");
    assert_eq!(retirement_of(&service, "张三丰").plan_kind, "按法定");
    service
        .set_retirement_plan(zhang, &plan(Some("2051-09-11"), ""))
        .expect("弹性延迟");
    let view = retirement_of(&service, "张三丰");
    assert_eq!(view.plan_kind, "弹性延迟");
    assert_eq!(view.due_on, Some(day("2051-09-11")));

    // 整个清除：回到按法定日期提醒
    service
        .set_retirement_plan(zhang, &hr_app::RetirementPlan::default())
        .expect("清除");
    let view = retirement_of(&service, "张三丰");
    assert!(view.planned_on.is_none() && view.confirmed_on.is_none() && view.note.is_empty());
    assert!(!view.category_set);
    assert_eq!(view.due_on, Some(day("2048-09-11")));
    let reminder = retirement_reminder(&service, "张三丰").expect("有提醒");
    assert_eq!(reminder.subject, "到达法定退休年龄");
    let log = latest_log(&service, codes::audit::RETIRE_PLAN);
    assert_eq!(log.summary, "清除退休计划 张三丰（E2018001）");
    assert_eq!(log.changed_fields, "清除退休计划");
}

#[test]
fn a_womans_retirement_category_is_an_estimate_until_it_is_set() {
    let (service, _dir) = open_sample("retire_category");
    // 1991 年 3 月出生的女职工：表里有原 55 岁、原 50 岁两行，没设置类别时按退休最早的那一行估算
    let view = retirement_of(&service, "沈七七");
    assert!(!view.category_set && view.estimated);
    let keys: Vec<&str> = view
        .options
        .iter()
        .map(|option| option.key.as_str())
        .collect();
    assert_eq!(keys, ["female_55", "female_50"]);
    assert_eq!(
        view.current.as_ref().map(|option| option.key.as_str()),
        Some("female_50")
    );
    assert_eq!(
        view.current.as_ref().map(|option| option.statutory_on),
        Some(day("2046-03-25"))
    );
    service
        .set_parameter("reminder.retirement_days", "36500", None, "")
        .expect("提前天数");
    let reminder = retirement_reminder(&service, "沈七七").expect("有提醒");
    assert_eq!(
        reminder.subject,
        "到达法定退休年龄（类别未设置，按最早一类估算，请核对）"
    );

    // 明确设置成原 55 岁那一类（只设类别、不定计划日期）
    service
        .set_retirement_plan(
            find(&service, "沈七七").id,
            &hr_app::RetirementPlan {
                category_key: Some("female_55".to_string()),
                ..hr_app::RetirementPlan::default()
            },
        )
        .expect("只设类别");
    let view = retirement_of(&service, "沈七七");
    assert!(view.category_set && !view.estimated);
    assert_eq!(
        view.current.as_ref().map(|option| option.label.as_str()),
        Some("女职工（原法定 55 岁）")
    );
    assert_eq!(
        view.current.as_ref().map(|option| option.statutory_on),
        Some(day("2049-03-25"))
    );
    let reminder = retirement_reminder(&service, "沈七七").expect("有提醒");
    assert_eq!(reminder.subject, "到达法定退休年龄");
    let log = latest_log(&service, codes::audit::RETIRE_PLAN);
    assert_eq!(log.changed_fields, "退休年龄类别：女职工（原法定 55 岁）");

    // 两类的改革前法定退休日期都是 55 岁（2046-03-25）：早于它对原 55 岁那类太早，按设置好的类别校验
    let error = service
        .set_retirement_plan(
            find(&service, "沈七七").id,
            &hr_app::RetirementPlan {
                category_key: Some("female_55".to_string()),
                planned_on: Some(day("2046-03-24")),
                ..hr_app::RetirementPlan::default()
            },
        )
        .expect_err("对这一类太早");
    assert_eq!(
        error.to_string(),
        "计划退休日期不能早于 2046-03-25：弹性提前最多 3 年，而且不能低于改革前的法定退休年龄"
    );
}

#[test]
fn a_lapsed_plan_falls_back_to_the_statutory_date() {
    let (service, _dir) = open_sample("retire_lapsed");
    // 临时换一张表：男职工的改革前年龄正好是张三丰去年的周岁（改革前的法定退休日期在 12 到 23 个月前），
    // 政策从 2000 年起施行、每 1 个月出生延迟 1 个月、最多 36 个月，现行法定退休日期在 13 到 25 个月之后
    let zhang = find(&service, "张三丰");
    let birth = day("1985-09-11");
    let today = hr_domain::clock::today();
    let years = hr_domain::tenure::age_at(birth, today).expect("年龄") as i32 - 1;
    service
        .set_parameter(
            "retirement.age_table",
            &hr_domain::params::retirement_rules_json(&[hr_domain::roster::RetirementRule {
                code: "test".to_string(),
                gender: "male".to_string(),
                years,
                delay_step: 1,
                max_delay: 36,
                ..Default::default()
            }]),
            None,
            "测试",
        )
        .expect("年龄表");
    service
        .set_parameter("retirement.policy_start", "2000-01", None, "测试")
        .expect("政策起始年月");
    let view = retirement_of(&service, "张三丰");
    let current = view.current.expect("算得出来");
    assert!(current.original_on < today);
    assert!(current.statutory_on > today);
    assert_eq!(
        hr_domain::retirement::add_months(current.original_on, 36),
        Some(current.statutory_on)
    );
    service
        .set_parameter("reminder.retirement_days", "36500", None, "")
        .expect("提前天数");

    // 计划日期（改革前的法定退休日期）已经过了、人还在职：按现行法定退休日期提醒，提醒里写明计划日期已过
    service
        .set_retirement_plan(
            zhang.id,
            &hr_app::RetirementPlan {
                category_key: Some("test".to_string()),
                planned_on: Some(current.original_on),
                ..hr_app::RetirementPlan::default()
            },
        )
        .expect("计划日期在范围内");
    let view = retirement_of(&service, "张三丰");
    assert_eq!(view.plan_kind, "弹性提前");
    assert_eq!(view.planned_on, Some(current.original_on));
    assert_eq!(view.due_on, Some(current.statutory_on));
    let reminder = retirement_reminder(&service, "张三丰").expect("有提醒");
    assert_eq!(reminder.due_on, current.statutory_on);
    assert_eq!(reminder.subject, "计划退休日期已过，按法定退休年龄");
}

#[test]
fn retirement_plans_are_refused_where_they_make_no_sense() {
    let (service, _dir) = open_sample("retire_rules");
    let zhang = find(&service, "张三丰").id;
    let plan = |category: &str, planned: Option<&str>, confirmed: Option<&str>, note: &str| {
        hr_app::RetirementPlan {
            category_key: Some(category.to_string()),
            planned_on: planned.map(day),
            confirmed_on: confirmed.map(day),
            note: note.to_string(),
        }
    };
    // 已退休的人不办理
    let error = service
        .set_retirement_plan(
            find(&service, "邓五五").id,
            &plan("male", Some("2025-01-01"), None, ""),
        )
        .expect_err("已退休");
    assert_eq!(
        error.to_string(),
        "已离职、退休或未正式入职的人员不办理退休计划"
    );
    // 已作废的档案
    let voided = service
        .employees(&EmployeeFilter {
            include_voided: true,
            ..EmployeeFilter::default()
        })
        .expect("列表")
        .into_iter()
        .find(|row| row.name == "何二二二")
        .expect("已作废的示例")
        .id;
    let error = service
        .set_retirement_plan(voided, &plan("male", None, None, ""))
        .expect_err("已作废");
    assert_eq!(
        error.to_string(),
        "这份档案已经作废，不能修改；要继续用请先撤销作废"
    );
    // 不存在的人
    let error = service
        .set_retirement_plan(hr_app::EmployeeId(999_999), &plan("male", None, None, ""))
        .expect_err("不存在");
    assert_eq!(error.to_string(), "这名员工不存在");
    // 类别不在年龄表里
    let error = service
        .set_retirement_plan(zhang, &plan("no_such", None, None, ""))
        .expect_err("类别不存在");
    assert_eq!(
        error.to_string(),
        "退休年龄类别不在年龄表里，请重新选择；年龄表在「系统管理 › 系统参数」里维护"
    );
    // 确认日期晚于今天
    let error = service
        .set_retirement_plan(
            zhang,
            &plan("male", Some("2045-09-11"), Some("2099-01-01"), ""),
        )
        .expect_err("确认日期在未来");
    assert_eq!(
        error.to_string(),
        format!(
            "确认日期不能晚于今天（{}）",
            hr_domain::dates::format_day(hr_domain::clock::today())
        )
    );
    // 只填确认日期
    let error = service
        .set_retirement_plan(zhang, &plan("male", None, Some("2026-12-01"), ""))
        .expect_err("没有计划日期");
    assert_eq!(error.to_string(), "填了确认日期，就要先填计划退休日期");
    // 备注太长
    let error = service
        .set_retirement_plan(zhang, &plan("male", None, None, &"字".repeat(201)))
        .expect_err("备注太长");
    assert_eq!(error.to_string(), "备注最多写 200 个字");
    // 年龄表为空：算不出范围，定不了计划日期
    service
        .set_parameter("retirement.age_table", "", None, "测试")
        .expect("清空年龄表");
    let error = service
        .set_retirement_plan(zhang, &plan("", Some("2045-09-11"), None, ""))
        .expect_err("没有年龄表");
    assert_eq!(
        error.to_string(),
        "年龄表里没有这个人适用的退休年龄，请先到「系统管理 › 系统参数」填好退休年龄表"
    );
    assert_eq!(retirement_of(&service, "张三丰").planned_on, None);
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
    // （示例里 2026-03-31 离职的和 2025-12-20 退休的不算；2025-09-01 复职的算）
    let last_month = hr_domain::dates::YearMonth::of(hr_domain::clock::today())
        .previous()
        .expect("上个月");
    service.snapshot_headcount(last_month).expect("快照");
    let rows = service.headcount_snapshot(last_month).expect("快照");
    assert!(!rows.is_empty());
    let total: i64 = rows.iter().map(|row| row.headcount).sum();
    let employed_now = employees(&service)
        .iter()
        .filter(|row| !matches!(row.status_code.as_str(), "left" | "retired"))
        .count();
    assert_eq!(total as usize, employed_now);

    // 更早的月份：那个月末之后才离开的人照算（2025-12 退休、2026-03 离职的两个人都在），
    // 复职的人复职之前不算（2025-09-01 复职的沈七七不在），之后才入职的人也不在
    let rehired = find(&service, "沈七七");
    assert!(
        !employed_at(&service, &rehired, "2025-08-31"),
        "复职之前不算"
    );
    assert!(employed_at(&service, &rehired, "2025-09-30"), "复职之后算");
    let before_comeback = hr_domain::dates::YearMonth::new(2025, 8).expect("月份");
    service.snapshot_headcount(before_comeback).expect("快照");
    let rows = service.headcount_snapshot(before_comeback).expect("快照");
    let total: i64 = rows.iter().map(|row| row.headcount).sum();
    let employed_then = employees(&service)
        .iter()
        .filter(|row| employed_at(&service, row, "2025-08-31"))
        .count();
    assert_eq!(total as usize, employed_then);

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
    // 按类别的数量：界面上表格上面只写一行"部门 x、职务 y……"，整份清单收起来。
    // 每一类的数量都要和清单里对得上的项数相同，类别名用日常用语
    let counts = &preview.new_item_counts;
    assert_eq!(
        counts.iter().map(|(_, count)| count).sum::<usize>(),
        preview.new_items.len(),
        "按类别的数量之和应等于清单的项数：{counts:?}"
    );
    for (kind, count) in counts {
        let listed = preview
            .new_items
            .iter()
            .filter(|item| {
                item.starts_with(&format!("{kind}「"))
                    || item.starts_with(&format!("{kind}的取值「"))
            })
            .count();
        assert_eq!(
            listed, *count,
            "「{kind}」这一类的数量应和清单对得上：{new_items}"
        );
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
    assert_eq!(third.education.len(), 2, "全日制和非全日制各一条");
    assert!(
        third
            .education
            .iter()
            .any(|record| record.form == "非全日制" && record.education == "大学本科"),
        "花名册里写的\"在职\"，记到预置的\"非全日制\"上：{:?}",
        third.education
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
    // 花名册上离职原因是"退休"的：状态是"退休"（和离职分开），离职信息照常登记，
    // 上报时仍归离职人员花名册
    let retired = by_name("测试戊");
    assert_eq!(retired.row.status, "退休");
    assert_eq!(retired.row.status_code, codes::status::RETIRED);
    assert_eq!(
        retired.departure.expect("退休照常登记离职信息").reason,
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
    assert_eq!(
        rows.len(),
        hr_app::sample::listed_count(),
        "没作废的每个人一行"
    );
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

/// 画一张纯色测试图（编造内容），返回 PNG 字节。
fn png_bytes(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
    let mut image = image::RgbImage::new(width, height);
    for (_, _, pixel) in image.enumerate_pixels_mut() {
        *pixel = image::Rgb(color);
    }
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("编码 PNG");
    bytes
}

/// 员工照片：选图入库（压缩成两张 JPEG）、换新直接覆盖、清除、日志、列表小图一次取齐。
#[test]
fn employee_photos_are_compressed_stored_and_replaced() {
    let (service, _dir) = open_sample("photo");
    let employee = find(&service, "张三丰");

    // 大图入库：压成最长边 800 的原图 + 160 的缩略图，都是 JPEG
    let big = png_bytes(2400, 1200, [120, 80, 40]);
    service
        .set_employee_photo(employee.id, &big)
        .expect("设置照片");
    let stored = service
        .employee_photo(employee.id)
        .expect("读回")
        .expect("有了照片");
    let photo = image::load_from_memory(&stored.photo).expect("原图是有效图片");
    assert!(
        photo.width().max(photo.height()) <= hr_app::photo::PHOTO_MAX_EDGE,
        "原图压缩到 {} 以内：{}x{}",
        hr_app::photo::PHOTO_MAX_EDGE,
        photo.width(),
        photo.height()
    );
    let thumb = image::load_from_memory(&stored.thumb).expect("缩略图是有效图片");
    assert_eq!(
        thumb.width().max(thumb.height()),
        160,
        "小图最长边是 160：{}x{}",
        thumb.width(),
        thumb.height()
    );

    // 换新：直接覆盖，还是只有一条现行照片
    let second = png_bytes(400, 400, [10, 200, 30]);
    service
        .set_employee_photo(employee.id, &second)
        .expect("换照片");
    let replaced = service
        .employee_photo(employee.id)
        .expect("读回")
        .expect("还有照片");
    assert!(replaced.photo != stored.photo, "换新之后照片内容变了");

    // 列表小图一次取齐
    let rows = employees(&service);
    let ids: Vec<_> = rows.iter().map(|row| row.id).collect();
    let thumbs = service.employee_thumbs(&ids).expect("批量小图");
    assert_eq!(thumbs.len(), 1, "只有一个人有照片：{thumbs:?}");
    assert_eq!(thumbs[0].0, employee.id);

    // 操作日志记了两次设置
    let log = service.audit_log(None, 50).expect("日志");
    assert_eq!(
        log.iter()
            .filter(|entry| entry.summary.contains("照片"))
            .count(),
        2,
        "设置和换新各记一条：{log:?}"
    );

    // 清除：照片没有了
    service.clear_employee_photo(employee.id).expect("清除");
    assert!(service.employee_photo(employee.id).expect("读回").is_none());
    assert!(service.employee_thumbs(&ids).expect("批量小图").is_empty());

    // 不是图片的字节要被拒掉，并给出说得通的提示
    let error = service
        .set_employee_photo(employee.id, b"not an image at all")
        .expect_err("乱字节不是图片");
    assert!(error.to_string().contains("图片"), "{}", error);
}

/// HEIC 是 iPhone 常见格式，库不支持：明确告诉人怎么转，而不是报"图片损坏"。
#[test]
fn a_heic_photo_is_named_as_such() {
    let mut heic = Vec::new();
    heic.extend_from_slice(b"\0\0\0 ftypheic");
    heic.extend_from_slice(&[0u8; 64]);
    let error = hr_app::photo::decode(&heic).expect_err("HEIC 读不了");
    assert!(error.to_string().contains("HEIC"), "{}", error);
}

/// 可打印的入职信息表：能生成、结构核对（标签都在、身份证 18 格、人事区在最后）。
#[test]
fn the_onboarding_form_is_printable_and_layout_stable() {
    let dir = TempDir::new("onboarding");
    std::fs::create_dir_all(dir.path()).expect("建临时目录");
    let path = dir.path().join("入职信息表.xlsx");
    hr_app::onboarding::write_onboarding_form(&path).expect("生成");
    let scanned = hr_app::HrService::scan_workbook(&path).expect("读回");
    assert_eq!(scanned.sheets.len(), 1, "只有一个工作表");
    let sheet = &scanned.sheets[0];
    assert_eq!(sheet.name, hr_app::onboarding::SHEET_NAME);
    // 不是名册：标题行没有"名册"字样，导入向导会把认成"不导入"，这是有意的（这张表走照片识别）
    assert!(!sheet.title.contains("名册"), "{}", sheet.title);
    // 用 calamine 直接核对版式：标签与格数
    let mut book = calamine::open_workbook_auto(&path).expect("打开");
    let range = book.worksheet_range(&sheet.name).expect("读工作表");
    let cell_text = |row: u32, col: u32| -> String {
        range
            .get_value((row, col))
            .map(|value| match value {
                Data::String(text) => text.to_string(),
                other => other.to_string(),
            })
            .unwrap_or_default()
    };
    assert_eq!(cell_text(0, 0), "员工入职信息表", "第 0 行是标题");
    let width = range.width();
    let height = range.height();
    // 身份证那一行：前 6 列是标签，后面 18 个格子一位一格（每个格子写了一个空格占住位置，
    // 否则整行空白会被读表的库截掉）
    let mut id_cells = 0u32;
    let mut on_id_row = false;
    for row in 0..height {
        if cell_text(row as u32, 0) == "居民身份证号" {
            on_id_row = true;
            let mut column = 6usize;
            while column < width && cell_text(row as u32, column as u32) == " " {
                id_cells += 1;
                column += 1;
            }
        }
    }
    assert!(on_id_row, "版式里应有身份证一行");
    assert_eq!(
        width,
        usize::from(hr_app::onboarding::COLUMNS),
        "整张表 24 列等宽、正好铺满 A4；列数变了总宽就变了"
    );
    assert_eq!(id_cells, 18, "身份证号一位一格，共 18 格：{id_cells}");
    let all = (0..height)
        .map(|r| {
            (0..width)
                .map(|c| cell_text(r as u32, c as u32))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(
            "
",
        );
    for wanted in [
        "姓    名",
        "政治面貌",
        "现居住地址",
        "人员类别",
        "以下由人事填写",
    ] {
        assert!(all.contains(wanted), "版式里应有「{wanted}」：\n{all}");
    }
}

/// 示例数据里 1970–1980 年出生的人（使用者 2026-12-21 要求补的，全部编造）覆盖了退休功能的几种情况：
/// 三类退休年龄、三种计划、内退、已过法定退休日期还在岗、没设类别的估算。日期按现行政策逐个核对。
#[test]
fn sample_people_born_in_the_seventies_cover_the_retirement_cases() {
    let (service, _dir) = open_sample("retire_cases");
    let statutory = |name: &str| {
        retirement_of(&service, name)
            .current
            .map(|option| option.statutory_on)
            .unwrap_or_else(|| panic!("{name} 应该算得出退休日期"))
    };
    // 男职工：从 1965 年 1 月出生的起，每 4 个月出生的延迟 1 个月，最多 36 个月
    assert_eq!(statutory("冯十一"), day("2031-05-08"));
    assert_eq!(statutory("褚十二"), day("2032-10-19"));
    assert_eq!(statutory("卫十三"), day("2034-09-26"));
    assert_eq!(statutory("蒋十四"), day("2037-04-05"));
    assert_eq!(statutory("韩十五"), day("2039-07-30"));
    assert_eq!(
        statutory("杨十六"),
        day("2043-02-14"),
        "1980 年出生的男职工延迟到封顶的 63 周岁"
    );
    // 原 55 岁退休的女职工：从 1970 年 1 月出生的起，每 4 个月延迟 1 个月，最多 36 个月
    assert_eq!(statutory("朱十七"), day("2027-04-14"));
    assert_eq!(statutory("秦十八"), day("2027-11-22"));
    assert_eq!(statutory("尤十九"), day("2029-07-01"));
    assert_eq!(statutory("施二十"), day("2035-07-23"));
    // 原 50 岁退休的女职工：从 1975 年 1 月出生的起，每 2 个月延迟 1 个月，最多 60 个月
    assert_eq!(statutory("孔二十一"), day("2027-05-09"));
    assert_eq!(statutory("严二十二"), day("2027-12-18"));
    assert_eq!(
        statutory("华二十三"),
        day("2026-11-21"),
        "到了法定退休日期还没办的人"
    );
    assert_eq!(statutory("金二十四"), day("2033-09-08"));

    // 类别是明确设置的：不算估算；没设置的（魏二十五）按退休最早的一类估算并提醒核对
    let set = retirement_of(&service, "朱十七");
    assert!(set.category_set && !set.estimated);
    assert_eq!(
        set.current.map(|option| option.key),
        Some("female_55".to_string())
    );
    let estimated = retirement_of(&service, "魏二十五");
    assert!(!estimated.category_set && estimated.estimated);
    // 按"原 50 岁"那一类算最早：1979 年 2 月出生是 52 岁 1 个月
    assert_eq!(
        estimated.current.as_ref().map(|option| option.key.clone()),
        Some("female_50".to_string())
    );
    assert_eq!(
        estimated.current.map(|option| option.statutory_on),
        Some(day("2031-03-06"))
    );

    // 三种计划：弹性延迟、按法定、弹性提前
    let plan_of = |name: &str| {
        let view = retirement_of(&service, name);
        (view.plan_kind, view.planned_on)
    };
    assert_eq!(
        plan_of("褚十二"),
        ("弹性延迟".to_string(), Some(day("2033-10-19")))
    );
    assert_eq!(
        plan_of("卫十三"),
        ("按法定".to_string(), Some(day("2034-09-26")))
    );
    assert_eq!(
        plan_of("尤十九"),
        ("弹性提前".to_string(), Some(day("2028-08-01")))
    );

    // 办了内退的两个人：状态是内退，有内退记录，进内退人员花名册
    let early_roster = service
        .roster(Kind::EarlyRetired, hr_domain::clock::today(), false)
        .expect("内退名册");
    for (name, since) in [("陶二十六", "2024-06-01"), ("姜二十七", "2025-07-01")] {
        let row = find(&service, name);
        assert_eq!(row.status_code, "early_retired", "{name}");
        let detail = service.employee_detail(row.id).expect("详情").expect("在");
        assert_eq!(
            detail.early_retirement.map(|record| record.start_on),
            Some(since.to_string())
        );
        assert!(
            early_roster.people.contains(&row.id),
            "{name} 应在内退名册里"
        );
    }
    // 内退的女职工类别明确设成原 50 岁一类
    assert_eq!(statutory("姜二十七"), day("2028-09-11"));

    // 到了法定退休日期还没办的（华二十三，2026-11-21）：按"已过期"提醒；提前天数清空了也提醒，
    // 这时还没到日期的人（孔二十一）不再提醒
    let overdue = retirement_reminder(&service, "华二十三").expect("过了日期还没办的人要提醒");
    assert_eq!(overdue.due_on, day("2026-11-21"));
    assert!(overdue.days_left < 0);
    assert_eq!(overdue.subject, "已过法定退休日期，还没办理退休");
    assert_eq!(overdue.level, hr_domain::contract::ReminderLevel::Expired);
    service
        .set_parameter("reminder.retirement_days", "", None, "")
        .expect("留空");
    assert!(
        retirement_reminder(&service, "孔二十一").is_none(),
        "还没到日期的不提醒"
    );
    assert!(
        retirement_reminder(&service, "华二十三").is_some(),
        "过了日期没办的仍然提醒"
    );
}

/// 给已有的库补示例数据：先备份；只加工号不在库里的示例员工（空库连组织结构一起建），
/// 示例要用的退休参数只在还没设置时填上；再补一次什么都不加，使用者自己登记的人、清空的参数都不动；记一笔日志。
#[test]
fn sample_people_can_be_topped_up_into_an_existing_database() {
    let (service, _dir) = open_empty("top_up");
    let (first, backup) = service.top_up_sample().expect("补示例数据");
    assert_eq!(
        first.added.len(),
        hr_app::sample::listed_count() + 1,
        "全部示例员工，含已作废的那一个"
    );
    // WP39 之后示例数据还填工资规则的演示参数（交付分册 3.6）：退休两项在前，登记清单的全部键跟着——
    // 二期第 2 步起清单里还有社保的九个键（参考值就是示例要填的昆明数），demo_rules 一并填上
    assert!(
        first
            .filled_parameters
            .starts_with(&["retirement.age_table", "reminder.retirement_days"]),
        "{:?}",
        first.filled_parameters
    );
    assert_eq!(
        first.filled_parameters.len(),
        2 + pay_rule::RULES.len(),
        "登记清单里的全部键（含社保的十个）都填上了：{:?}",
        first.filled_parameters
    );
    assert_eq!(employees(&service).len(), hr_app::sample::listed_count());
    assert!(backup.exists(), "补之前做了备份：{}", backup.display());
    assert!(
        backup
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("before-import-")),
        "{}",
        backup.display()
    );
    // 补进去的人和新建示例库里的一样：算得出退休日期、有退休计划
    let kong = retirement_of(&service, "孔二十一");
    assert_eq!(
        kong.current.map(|option| option.statutory_on),
        Some(day("2027-05-09"))
    );
    assert_eq!(
        retirement_of(&service, "尤十九").planned_on,
        Some(day("2028-08-01"))
    );
    let entry = latest_log(&service, "import");
    assert!(entry.summary.contains("补入示例员工"), "{}", entry.summary);

    // 使用者自己的东西：登记一个人、把退休提醒的提前天数清空
    let mut kept = service.new_employee().expect("空白档案");
    kept.input.name = "测试丙".to_string();
    kept.input.employee_no = "E2026999".to_string();
    kept.input.gender = Some("male".to_string());
    kept.input.birth_date = Some(day("1984-02-29"));
    kept.input.id_type = Some(codes::ID_TYPE_RESIDENT.to_string());
    kept.input.id_number = sample_id_number("1984-02-29", "male", 7);
    kept.input.category_code = Some("staff".to_string());
    kept.input.department_id = service
        .departments()
        .expect("部门")
        .into_iter()
        .find(|department| department.name == "财务部")
        .map(|department| department.id);
    kept.input.company_entry_date = Some(day("2020-01-06"));
    kept.input.address = "某市某区示例路 7 号".to_string();
    kept.input.emergency_contact_name = "赵某某".to_string();
    kept.input.emergency_contact_phone = "13900002222".to_string();
    service.save_employee(&mut kept).expect("登记");
    service
        .set_parameter("reminder.retirement_days", "", None, "")
        .expect("清空");
    let entries = service.audit_log(None, 200).expect("日志").len();

    // 再补一次：什么都不加，清空的参数不填回去，自己登记的人还在，也不再记日志
    let (second, _) = service.top_up_sample().expect("再补一次");
    assert!(second.added.is_empty(), "{:?}", second.added);
    assert!(second.filled_parameters.is_empty());
    assert!(employees(&service).iter().any(|row| row.name == "测试丙"));
    let retirement_days = || {
        service
            .parameters()
            .expect("参数")
            .into_iter()
            .find(|parameter| parameter.key == "reminder.retirement_days")
            .expect("有这一项")
            .value
    };
    assert_eq!(retirement_days(), "", "使用者清空的参数不被填回去");
    assert_eq!(service.audit_log(None, 200).expect("日志").len(), entries);
}
