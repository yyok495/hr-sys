//! WP37 的验收：导出工资表（两张表）的用例（`hr_app::pay::export`）——`export_payroll`、`export_file_names`
//! （二期开发方案 WP37；存储与服务分册 4.10、7.2；交付分册 1.8）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例：月份、名单、手工项、计算、封账都走服务层；员工档案、部门、
//! 薪酬标准、参数用 `hr-storage` 的仓储函数直接写进同一个数据文件（编造的数据）。导出的工作簿用 `calamine` 读回，
//! 逐格和 `payroll(month)`（页面的数据）比：读回来的是浮点数，按"四舍五入到分"比较，不比较浮点本身
//! （交付分册 1.8 第 3 条）。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，期望值写成
//! `yuan("…")` 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。每个测试用自己的
//! 临时目录（系统临时目录下带进程号的本项目专属目录），测完清理；导出的文件也写在这个临时目录里。要在 Excel 里
//! 人工看导出的样子时，设环境变量 `HR_SYS_PAY_EXPORT_KEEP=1` 再跑：临时目录测完不删（路径打印出来）。

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use calamine::{Data, Reader, open_workbook_auto};
use hr_app::pay::tax_check::AgentTaxSource;
use hr_app::pay::view::{EntryChange, EntrySource, PayLineView, PayrollView};
use hr_app::{AppError, HrService};
use hr_domain::model::codes;
use hr_domain::model::{
    AuditEntry, Department, DepartmentId, Employee, EmployeeId, EmployeeInput, ItemStatus, Unit,
    UnitId,
};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    PayMethod, PayMonth, PayPeriod, PeriodStatus, SalaryStandard, SalaryStandardId, StandardSource,
};
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 测试里的工资月份；计划发放日期在次月 10 日，税款所属期是 2027-02。
const MONTH: &str = "2027-01";
const PAY_DATE: &str = "2027-02-10";
/// 「不计发原因」里"借调"的编码（预置的取值）。
const OFF_SECONDMENT: &str = "secondment";
/// 两张工作表的名字。
const SHEET_PAYROLL: &str = "工资表";
const SHEET_MONTHLY: &str = "内退（待岗）人员发放表";
/// 工作表 1 的 23 列表头：预置文字（现行表的原文未核实，对账时由使用者逐字核对）；O 列预置时是"代扣医疗基本险"。
const PAYROLL_HEADERS: [&str; 23] = [
    "序号",
    "姓名",
    "部门名称",
    "身份证号",
    "年度薪酬",
    "固定工资",
    "预发绩效",
    "考勤扣款",
    "驻村补贴",
    "应发工资",
    "代扣养老",
    "代扣其他单位养老",
    "代扣失业",
    "代扣其他单位失业",
    "代扣医疗基本险",
    "代缴公积金",
    "代扣代缴社保公积金合计",
    "代扣个人所得税",
    "扣款合计",
    "税后工资",
    "代扣工会经费",
    "实发工资",
    "备注",
];
/// 工作表 2 的 15 列表头：交付分册 1.3 的 18 列去掉三个加粗的建议列（类别、社保合计、扣款合计，等使用者看样子再定）。
const MONTHLY_HEADERS: [&str; 15] = [
    "序号",
    "工号",
    "姓名",
    "部门名称",
    "生活费",
    "代扣养老",
    "代扣其他单位养老",
    "代扣失业",
    "代扣其他单位失业",
    "代扣医疗基本险",
    "代缴公积金",
    "代扣个人所得税",
    "代扣工会经费",
    "实发工资",
    "备注",
];
/// 导出完整值时日志摘要后面带的一句（同一期名册导出）。
const REVEALED_NOTE: &str = "，含敏感信息的完整值";

// ---------- 小件 ----------

/// 以元为单位的金额换成整数"分"（`6,000.00` → 600000）。
fn yuan(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

fn pay(text: &str) -> PayMonth {
    PayMonth::parse(text).expect("测试工资月份有效")
}

fn day(text: &str) -> hr_domain::civil::Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

/// 用例被拒时给使用者看的那句话：服务层自己给的一句（`Message`），或者领域层那句原样带出来的（`Domain`）。
fn message_of(error: AppError) -> String {
    match error {
        AppError::Message(text) => text,
        AppError::Domain(error) => error.message,
        other => panic!("应当是给使用者看的一句话，实际是 {other:?}"),
    }
}

/// 读回的一格。
#[derive(Debug, PartialEq)]
enum Value {
    Empty,
    Text(String),
    Number(f64),
}

/// 读回的一张工作表：第 0 行就是 Excel 的第 1 行。
#[derive(Debug, PartialEq)]
struct Sheet {
    name: String,
    rows: Vec<Vec<Value>>,
}

impl Sheet {
    /// 某一格（行、列都从 0 起）；表里没有这一格当作空格子。
    fn cell(&self, row: usize, column: usize) -> &Value {
        static EMPTY: Value = Value::Empty;
        self.rows
            .get(row)
            .and_then(|row| row.get(column))
            .unwrap_or(&EMPTY)
    }

    /// 第 1 行的文字，按列。
    fn header(&self) -> Vec<String> {
        self.rows[0]
            .iter()
            .map(|cell| match cell {
                Value::Text(text) => text.clone(),
                Value::Empty => String::new(),
                other => panic!("表头里出现了不是文字的格：{other:?}"),
            })
            .collect()
    }

    /// 第 2 行起某一列（从 0 起）的文字，按行。
    fn texts_of(&self, column: usize) -> Vec<String> {
        self.rows[1..]
            .iter()
            .map(|row| match &row[column] {
                Value::Text(text) => text.clone(),
                other => panic!("第 {column} 列里出现了不是文字的格：{other:?}"),
            })
            .collect()
    }
}

/// 读回一格：导出的工作簿里只该有空格子、文字和数值。
fn value_of(data: &Data) -> Value {
    match data {
        Data::Empty => Value::Empty,
        Data::String(text) => Value::Text(text.clone()),
        Data::Float(number) => Value::Number(*number),
        Data::Int(number) => Value::Number(*number as f64),
        other => panic!("导出的工作簿里不该有这种格：{other:?}"),
    }
}

/// 用 `calamine` 读回导出的工作簿，按工作表的顺序。
fn read(path: &Path) -> Vec<Sheet> {
    let mut book = open_workbook_auto(path).expect("打开导出的工作簿");
    book.sheet_names()
        .into_iter()
        .map(|name| {
            let range = book.worksheet_range(&name).expect("读工作表");
            Sheet {
                name,
                rows: range
                    .rows()
                    .map(|row| row.iter().map(value_of).collect())
                    .collect(),
            }
        })
        .collect()
}

/// 一格金额读回来是多少"分"：浮点按"四舍五入到分"取整（交付分册 1.8 第 3 条）。
fn cents_of(value: &Value) -> i64 {
    let Value::Number(number) = value else {
        panic!("应当是数值格，实际是 {value:?}")
    };
    (number * 100.0).round() as i64
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉（设了 `HR_SYS_PAY_EXPORT_KEEP` 时留着，给人工在 Excel 里看）。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_export_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if std::env::var_os("HR_SYS_PAY_EXPORT_KEEP").is_some() {
            eprintln!("测试数据目录留着没删：{}", self.0.display());
        } else {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// 一个打开着的服务和它的数据目录。测试数据直接写进同一个数据文件，用例走服务层。
// 字段按这个顺序声明：Rust 按声明顺序释放字段，服务（连同它打开的连接）先关掉，临时目录才删得掉（Windows 上文件被占用着删不了）。
struct Fixture {
    service: Arc<HrService>,
    /// 编造身份证号的流水号：同一个夹具里从 1 起。
    id_sequence: Cell<u32>,
    _dir: TempDir,
}

impl Fixture {
    /// 用服务打开（第一次打开会预置字典、工资项目），操作人是 [`BY`]。
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let (service, _) = HrService::open(dir.path(), BY).expect("打开数据文件");
        Self {
            service,
            id_sequence: Cell::new(1),
            _dir: dir,
        }
    }

    /// 另开一个到同一个数据文件的连接，交给仓储函数写测试数据或读库核对；用完就关掉。
    fn raw<T>(&self, work: impl FnOnce(&Connection) -> T) -> T {
        let conn = Connection::open(self.service.database_path()).expect("直接打开数据文件");
        conn.pragma_update(None, "foreign_keys", "ON")
            .expect("打开外键检查");
        work(&conn)
    }

    /// 导出的文件放在临时目录里。
    fn out(&self, file_name: &str) -> PathBuf {
        self._dir.path().join(file_name)
    }

    /// 两个部门（同一个测试单位）："乙部"排在"甲部"前面。返回（甲部编号，乙部编号）。
    fn departments(&self) -> (DepartmentId, DepartmentId) {
        self.raw(|conn| {
            let mut unit = Unit {
                id: UnitId(0),
                code: "TST".to_string(),
                name: "测试单位（编造）".to_string(),
                short_name: "测试".to_string(),
                sort_order: 1,
                status: ItemStatus::Active,
            };
            repo::org::insert_unit(conn, &mut unit, AT, BY).expect("写单位");
            let make = |code: &str, name: &str, sort_order| Department {
                id: DepartmentId(0),
                unit_id: unit.id,
                parent_id: None,
                code: code.to_string(),
                name: name.to_string(),
                sort_order,
                status: ItemStatus::Active,
            };
            let mut second = make("B", "测试乙部", 1);
            repo::org::insert_department(conn, &mut second, AT, BY).expect("写部门");
            let mut first = make("A", "测试甲部", 2);
            repo::org::insert_department(conn, &mut first, AT, BY).expect("写部门");
            (first.id, second.id)
        })
    }

    /// 登记一个人：2015-07-01 入职（也是最初入职日期），状态是 `status`，在 `department`；身份证号由调用方给（编造）。
    fn employee_in(
        &self,
        employee_no: &str,
        name: &str,
        status: &str,
        department: DepartmentId,
        id_number: &str,
    ) -> EmployeeId {
        self.raw(|conn| {
            let entry = day("2015-07-01");
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: id_number.to_string(),
                company_entry_date: Some(entry),
                first_entry_date: Some(entry),
                employment_status: status.to_string(),
                department_id: Some(department),
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
    }

    /// 这个人档案上的身份证号（完整值）。
    fn full_id_number(&self, employee: EmployeeId) -> String {
        self.raw(|conn| {
            repo::employee::employee(conn, employee)
                .expect("读员工")
                .expect("有这个人")
                .input
                .id_number
        })
    }

    /// 登记一个在岗的人，身份证号是不存在的地址码开头的 18 位编造号。
    fn on_duty_in(&self, employee_no: &str, name: &str, department: DepartmentId) -> EmployeeId {
        let sequence = self.id_sequence.get();
        self.id_sequence.set(sequence + 1);
        self.employee_in(
            employee_no,
            name,
            codes::status::ON_DUTY,
            department,
            &format!("00000020150701{sequence:04}"),
        )
    }

    /// 登记一个按固定月金额发的人（内退或待岗），身份证号是另一种生日的编造号。
    fn monthly_in(
        &self,
        employee_no: &str,
        name: &str,
        status: &str,
        department: DepartmentId,
    ) -> EmployeeId {
        let sequence = self.id_sequence.get();
        self.id_sequence.set(sequence + 1);
        self.employee_in(
            employee_no,
            name,
            status,
            department,
            &format!("00000019800101{sequence:04}"),
        )
    }

    /// 登记一段薪酬标准，从 2026-01 起一直有效；金额以元为单位给。
    fn standard(&self, employee: EmployeeId, method: PayMethod, amount: &str) -> SalaryStandardId {
        self.raw(|conn| {
            let mut standard = SalaryStandard {
                id: SalaryStandardId(0),
                employee_id: employee,
                method,
                effective_from: hr_domain::dates::YearMonth::parse("2026-01")
                    .expect("测试年月有效"),
                effective_to: None,
                amount_cents: yuan(amount),
                source: StandardSource::Manual,
                note: String::new(),
                voided: false,
            };
            repo::pay::insert_salary_standard(conn, &mut standard, AT, BY).expect("写薪酬标准");
            standard.id
        })
    }

    /// 把计算要用的参数按参考值各登一版（没有参考值的不登）。
    fn seed_rules(&self) {
        self.raw(|conn| {
            for spec in hr_domain::pay_rule::RULES {
                if let Some(value) = hr_domain::pay_rule::default_value(spec.key)
                    && !value.is_empty()
                {
                    let mut rule = hr_domain::pay_model::PayRule {
                        id: hr_domain::pay_model::PayRuleId(0),
                        rule_key: spec.key.to_string(),
                        effective_from: hr_domain::dates::YearMonth::parse("2026-01")
                            .expect("测试年月有效"),
                        value_text: value.to_string(),
                        note: String::new(),
                        voided: false,
                    };
                    repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写参数");
                }
            }
        })
    }

    /// 新建 [`MONTH`] 这个月份，名单按规则带出；税款所属期由服务层按计划发放日期带出。
    fn create(&self) -> PayPeriod {
        self.service
            .create_period(pay(MONTH), day(PAY_DATE), None)
            .expect("新建工资月份")
    }

    /// 改一格手工项（金额以元给）；保存后服务层自动重算。
    fn manual(&self, employee: EmployeeId, code: &str, amount: &str) {
        self.service
            .set_entries(
                pay(MONTH),
                &[EntryChange {
                    employee,
                    item_code: code.to_string(),
                    amount_text: Some(amount.to_string()),
                    text: None,
                }],
                EntrySource::Single,
            )
            .expect("改手工项");
    }

    /// 改一格备注；保存后服务层自动重算。
    fn note(&self, employee: EmployeeId, text: &str) {
        self.service
            .set_entries(
                pay(MONTH),
                &[EntryChange {
                    employee,
                    item_code: pay_item::REMARK.to_string(),
                    amount_text: None,
                    text: Some(text.to_string()),
                }],
                EntrySource::Single,
            )
            .expect("改备注");
    }

    /// 把某个工资项目的导出表头改掉（工资项目维护的用例在 WP14）。
    fn set_export_header(&self, code: &str, header: &str) {
        let mut item = self.item(code);
        item.export_header = header.to_string();
        self.service.save_pay_item(&mut item).expect("改导出表头");
    }

    /// 某个工资项目。
    fn item(&self, code: &str) -> hr_domain::pay_model::PayItem {
        self.service
            .pay_items()
            .expect("读工资项目")
            .into_iter()
            .find(|item| item.code == code)
            .unwrap_or_else(|| panic!("没有工资项目 {code}"))
    }

    /// 改掩码规则里身份证号保留的头尾位数。
    fn set_id_mask(&self, head: usize, tail: usize) {
        self.service
            .set_parameter(
                "mask.rules",
                &format!(
                    r#"{{"id_head":{head},"id_tail":{tail},"phone_tail":4,"address_head":6,"card_tail":4}}"#
                ),
                None,
                "测试：改掩码规则",
            )
            .expect("改掩码规则");
    }

    /// 操作日志里某种操作、某类对象的记录，新的在前。
    fn audit(&self, action: &str, entity_type: &str) -> Vec<AuditEntry> {
        self.raw(|conn| {
            repo::system::audit_log(conn, None, 1000)
                .expect("读操作日志")
                .into_iter()
                .filter(|entry| entry.action == action && entry.entity_type == entity_type)
                .collect()
        })
    }

    /// 导出工资表的操作日志，新的在前。
    fn export_logs(&self) -> Vec<AuditEntry> {
        self.audit("export", "pay_period")
    }

    /// 操作日志的总条数。
    fn audit_count(&self) -> usize {
        self.raw(|conn| {
            repo::system::audit_log(conn, None, 100_000)
                .expect("读操作日志")
                .len()
        })
    }

    /// 以掩码导出一次到临时目录，读回工作簿；顺带核对返回的路径补上了 `.xlsx`。
    fn export(&self, file_name: &str, reveal_sensitive: bool) -> Vec<Sheet> {
        let path = self.out(file_name);
        let result = self
            .service
            .export_payroll(pay(MONTH), &path, reveal_sensitive)
            .expect("导出工资表");
        assert_eq!(result.path, self.out(&format!("{file_name}.xlsx")));
        assert_eq!(result.reveal_sensitive, reveal_sensitive);
        assert!(result.path.is_file(), "文件真的写出来了");
        read(&result.path)
    }

    /// 页面数据。
    fn view(&self) -> PayrollView {
        self.service.payroll(pay(MONTH)).expect("取页面数据")
    }
}

/// [`scenario`] 建好之后测试还要用到的几个人和部门（其余的人按工号、姓名在导出的表里找）。
struct People {
    jia: EmployeeId,
    yi: EmployeeId,
    /// 甲部的编号。
    first: DepartmentId,
}

/// 一个月的测试数据（全部编造）。甲、乙、丙在岗、年薪制——甲在乙部，乙、丙在甲部（乙部排在前面）；丙不计发（借调）。
/// `with_monthly` 时丁（内退，乙部）、戊（待岗，甲部）按固定月金额发。手工项：甲填了考勤扣款、驻村补贴、养老、医疗、
/// 大病、公积金（1,234.56 按项目的取整方式存成 1,235.00）和备注；乙什么都没填；丁填了养老；戊填了失业和备注。
/// 建月份之后点过"计算"。
fn scenario(f: &Fixture, with_monthly: bool) -> People {
    let (first, second) = f.departments();
    f.seed_rules();
    let jia = f.on_duty_in("T0001", "测试甲", second);
    let yi = f.on_duty_in("T0002", "测试乙", first);
    let bing = f.on_duty_in("T0003", "测试丙", first);
    for (employee, amount) in [
        (jia, "180,000.00"),
        (yi, "240,000.00"),
        (bing, "120,000.00"),
    ] {
        f.standard(employee, PayMethod::Annual, amount);
    }
    let ding =
        with_monthly.then(|| f.monthly_in("T0004", "测试丁", codes::status::EARLY_RETIRED, second));
    let wu = with_monthly.then(|| f.monthly_in("T0005", "测试戊", codes::status::STANDBY, first));
    for employee in [ding, wu].into_iter().flatten() {
        f.standard(employee, PayMethod::Monthly, "3,000.00");
    }

    f.create();
    for (code, amount) in [
        (pay_item::ATTENDANCE_DEDUCTION, "100.00"),
        (pay_item::VILLAGE_ALLOWANCE, "300.00"),
        (pay_item::SOCIAL_PENSION, "800.00"),
        (pay_item::SOCIAL_MEDICAL, "200.00"),
        (pay_item::SOCIAL_CRITICAL_ILLNESS, "1.00"),
        (pay_item::SOCIAL_HPF, "1,234.56"),
    ] {
        f.manual(jia, code, amount);
    }
    f.note(jia, "测试备注甲");
    if let Some(ding) = ding {
        f.manual(ding, pay_item::SOCIAL_PENSION, "100.00");
    }
    if let Some(wu) = wu {
        f.manual(wu, pay_item::SOCIAL_UNEMPLOYMENT, "20.50");
        f.note(wu, "测试备注戊");
    }
    f.service
        .set_included(pay(MONTH), bing, false, OFF_SECONDMENT, "")
        .expect("关掉丙的计发");
    f.service.calculate_payroll(pay(MONTH)).expect("计算工资");
    People { jia, yi, first }
}

/// 页面数据里计发的、按 `method` 发的人，按页面上的行序（部门的顺序，再按工号）。
fn paid_lines(view: &PayrollView, method: PayMethod) -> Vec<&PayLineView> {
    view.lines
        .iter()
        .filter(|line| line.included && line.pay_method == method)
        .collect()
}

// ---------- 逐格核对 ----------

/// 一格里应当是什么。
#[derive(Debug, PartialEq)]
enum Expected {
    Empty,
    Text(String),
    /// 金额，单位"分"。
    Cents(i64),
    /// 序号。
    Index(u32),
}

impl Expected {
    fn text(text: &str) -> Self {
        if text.is_empty() {
            Self::Empty
        } else {
            Self::Text(text.to_string())
        }
    }

    fn money(line: &PayLineView, code: &str) -> Self {
        line.amounts
            .get(code)
            .copied()
            .flatten()
            .map_or(Self::Empty, Self::Cents)
    }
}

/// 并成一列的医疗两项之和；两项都没填才是空格子。
fn merged(line: &PayLineView) -> Expected {
    let cents = |code: &str| line.amounts.get(code).copied().flatten();
    match (
        cents(pay_item::SOCIAL_MEDICAL),
        cents(pay_item::SOCIAL_CRITICAL_ILLNESS),
    ) {
        (None, None) => Expected::Empty,
        (medical, critical) => Expected::Cents(medical.unwrap_or(0) + critical.unwrap_or(0)),
    }
}

/// 工作表 1 的某一列应当是什么：按表头文字逐列写死，不借导出那边的算法；数据来自页面（`payroll(month)`）。
fn expected_payroll_cell(line: &PayLineView, id_number: &str, header: &str) -> Expected {
    match header {
        "序号" => Expected::Empty,
        "姓名" => Expected::text(&line.name),
        "部门名称" => Expected::text(&line.department),
        "身份证号" => Expected::text(id_number),
        "备注" => Expected::text(line.texts.get(pay_item::REMARK).map_or("", String::as_str)),
        "年度薪酬" => Expected::money(line, pay_item::ANNUAL_SALARY),
        "固定工资" => Expected::money(line, pay_item::FIXED_WAGE),
        "预发绩效" => Expected::money(line, pay_item::ADVANCE_PERFORMANCE),
        "考勤扣款" => Expected::money(line, pay_item::ATTENDANCE_DEDUCTION),
        "驻村补贴" => Expected::money(line, pay_item::VILLAGE_ALLOWANCE),
        "应发工资" => Expected::money(line, pay_item::GROSS_PAY),
        "代扣养老" => Expected::money(line, pay_item::SOCIAL_PENSION),
        "代扣其他单位养老" => Expected::money(line, pay_item::SOCIAL_PENSION_OTHER),
        "代扣失业" => Expected::money(line, pay_item::SOCIAL_UNEMPLOYMENT),
        "代扣其他单位失业" => Expected::money(line, pay_item::SOCIAL_UNEMPLOYMENT_OTHER),
        // O 列：大病并入医疗，两项之和
        "代扣医疗基本险" => merged(line),
        "代缴公积金" => Expected::money(line, pay_item::SOCIAL_HPF),
        "代扣代缴社保公积金合计" => Expected::money(line, pay_item::SOCIAL_TOTAL),
        "代扣个人所得税" => Expected::money(line, pay_item::INCOME_TAX),
        "扣款合计" => Expected::money(line, pay_item::DEDUCTION_TOTAL),
        "税后工资" => Expected::money(line, pay_item::AFTER_TAX),
        "代扣工会经费" => Expected::money(line, pay_item::UNION_FEE),
        "实发工资" => Expected::money(line, pay_item::NET_PAY),
        other => panic!("工作表 1 没有这一列的期望：{other}"),
    }
}

/// 工作表 2 的某一列应当是什么（这张表没有身份证号列）。
fn expected_monthly_cell(line: &PayLineView, _id_number: &str, header: &str) -> Expected {
    match header {
        "序号" => Expected::Empty,
        "工号" => Expected::text(&line.employee_no),
        "姓名" => Expected::text(&line.name),
        "部门名称" => Expected::text(&line.department),
        // 生活费就是这些人的"固定发放额"
        "生活费" => Expected::money(line, pay_item::FIXED_AMOUNT),
        "代扣养老" => Expected::money(line, pay_item::SOCIAL_PENSION),
        "代扣其他单位养老" => Expected::money(line, pay_item::SOCIAL_PENSION_OTHER),
        "代扣失业" => Expected::money(line, pay_item::SOCIAL_UNEMPLOYMENT),
        "代扣其他单位失业" => Expected::money(line, pay_item::SOCIAL_UNEMPLOYMENT_OTHER),
        "代扣医疗基本险" => merged(line),
        "代缴公积金" => Expected::money(line, pay_item::SOCIAL_HPF),
        "代扣个人所得税" => Expected::money(line, pay_item::INCOME_TAX),
        "代扣工会经费" => Expected::money(line, pay_item::UNION_FEE),
        "实发工资" => Expected::money(line, pay_item::NET_PAY),
        "备注" => Expected::text(line.texts.get(pay_item::REMARK).map_or("", String::as_str)),
        other => panic!("工作表 2 没有这一列的期望：{other}"),
    }
}

fn assert_cell(context: String, cell: &Value, expected: Expected) {
    match (cell, expected) {
        (Value::Empty, Expected::Empty) => {}
        (Value::Text(text), Expected::Text(want)) => assert_eq!(*text, want, "{context}"),
        (Value::Number(number), Expected::Cents(cents)) => assert_eq!(
            (number * 100.0).round() as i64,
            cents,
            "{context}：读回来的是 {number}"
        ),
        (Value::Number(number), Expected::Index(want)) => {
            assert_eq!(*number, f64::from(want), "{context}");
        }
        (cell, expected) => panic!("{context}：格子里是 {cell:?}，应当是 {expected:?}"),
    }
}

/// 逐格核对一张表：名字、表头、行数、每一行的序号和各列的格（和页面上的那几个人一一对应）。
fn assert_sheet(
    sheet: &Sheet,
    name: &str,
    headers: &[&str],
    lines: &[&PayLineView],
    id_of: impl Fn(&PayLineView) -> String,
    expected: fn(&PayLineView, &str, &str) -> Expected,
) {
    assert_eq!(sheet.name, name);
    let header_text: Vec<String> = headers.iter().map(|header| header.to_string()).collect();
    assert_eq!(sheet.header(), header_text, "{name} 的表头");
    assert_eq!(
        sheet.rows.len(),
        lines.len() + 1,
        "{name}：表头一行加 {} 行",
        lines.len()
    );
    for (index, line) in lines.iter().enumerate() {
        let row = index + 1;
        let id_number = id_of(line);
        for (column, header) in headers.iter().enumerate() {
            // 序号按行生成 1、2、3……
            let wanted = if *header == "序号" {
                Expected::Index(index as u32 + 1)
            } else {
                expected(line, &id_number, header)
            };
            assert_cell(
                format!(
                    "{name} 第 {} 行「{}」（{}，第 {} 列）",
                    row + 1,
                    line.employee_no,
                    header,
                    column + 1
                ),
                sheet.cell(row, column),
                wanted,
            );
        }
    }
}

// ---------- 表头、版式 ----------

/// 第 1 行就是表头、23 列、顺序和预置的文字一致（没有标题行）；两张工作表的名字；O 列的表头取 `export_header`、
/// 空着用项目的名称（把排在前的"代扣医疗基本险"的导出表头填成一句编造的原文再导一次，O1 跟着变；并成一列时
/// 大病自己的导出表头不起作用；改项目的名称，表头跟着变）。
#[test]
fn the_workbook_has_the_23_columns_in_order_with_the_header_on_row_1() {
    let f = Fixture::new("header");
    scenario(&f, true);

    let sheets = f.export("工资表", false);
    assert_eq!(
        sheets
            .iter()
            .map(|sheet| sheet.name.as_str())
            .collect::<Vec<_>>(),
        [SHEET_PAYROLL, SHEET_MONTHLY],
        "两张工作表的名字和顺序"
    );
    let headers: Vec<String> = PAYROLL_HEADERS
        .iter()
        .map(|header| header.to_string())
        .collect();
    let monthly: Vec<String> = MONTHLY_HEADERS
        .iter()
        .map(|header| header.to_string())
        .collect();
    let payroll = &sheets[0];
    assert_eq!(payroll.header(), headers, "23 列，A1 是序号");
    assert_eq!(payroll.header().len(), 23);
    // 没有标题行：第 2 行就是第一个人
    assert_eq!(payroll.rows.len(), 3, "表头一行、在岗的两个人");
    assert_eq!(payroll.cell(1, 0), &Value::Number(1.0));
    assert_eq!(payroll.cell(1, 1), &Value::Text("测试甲".to_string()));
    assert_eq!(payroll.cell(2, 1), &Value::Text("测试乙".to_string()));
    assert_eq!(sheets[1].header(), monthly, "第二张表的栏目");

    // O 列的表头取排在前的 social_medical 的 export_header
    let original = "代扣医疗基本险（含大病·测试原文）";
    f.set_export_header(pay_item::SOCIAL_MEDICAL, original);
    let sheets = f.export("工资表2", false);
    let mut expected = headers.clone();
    expected[14] = original.to_string();
    assert_eq!(sheets[0].header(), expected, "O1 跟着 export_header 变");
    let mut expected_monthly = monthly.clone();
    expected_monthly[9] = original.to_string();
    assert_eq!(
        sheets[1].header(),
        expected_monthly,
        "第二张表的同一列也跟着变"
    );

    // 并成一列时表头由排在前的项目提供：大病自己的导出表头不出现
    f.set_export_header(pay_item::SOCIAL_CRITICAL_ILLNESS, "大病医疗·不该出现在表头");
    let sheets = f.export("工资表3", false);
    assert_eq!(sheets[0].header(), expected);
    assert!(
        !sheets[0]
            .header()
            .iter()
            .any(|header| header.contains("不该出现")),
        "表里没有单独的大病列"
    );

    // 表头是数据不是代码：改项目的名称，表头跟着变
    let mut name = f.item(pay_item::NAME);
    name.name = "名字（测试改名）".to_string();
    f.service.save_pay_item(&mut name).expect("改名");
    let sheets = f.export("工资表4", false);
    expected[1] = "名字（测试改名）".to_string();
    assert_eq!(sheets[0].header(), expected, "B1 取项目的名称");
}

/// 列字母不分大小写、首尾空白不算：大病的导出列写成小写带空格，照样并进 O 列——还是 23 列，O 列是两项之和。
#[test]
fn a_column_letter_in_lower_case_still_merges_into_the_same_column() {
    let f = Fixture::new("lower_case");
    scenario(&f, false);
    let mut illness = f.item(pay_item::SOCIAL_CRITICAL_ILLNESS);
    illness.export_column = " o ".to_string();
    f.service.save_pay_item(&mut illness).expect("改导出列");

    let view = f.view();
    let sheets = f.export("工资表", false);
    assert_sheet(
        &sheets[0],
        SHEET_PAYROLL,
        &PAYROLL_HEADERS,
        &paid_lines(&view, PayMethod::Annual),
        |line| line.id_number_masked.clone(),
        expected_payroll_cell,
    );
    assert_eq!(
        cents_of(sheets[0].cell(1, 14)),
        yuan("201.00"),
        "O 列 = 医疗 200.00 + 大病 1.00"
    );
}

/// 每一格的数值和 `payroll(month)` 一致：两个表的所有人、所有列逐格比；大病并入医疗那一列；没填的手工项是空格子
/// 不是 0；序号从 1 连续编到人数；行的顺序是部门的顺序再按工号；按扣缴端的数改过的 R 写改过的数。
#[test]
fn every_cell_equals_the_payroll_view_and_the_critical_illness_is_merged() {
    let f = Fixture::new("cells");
    let people = scenario(&f, true);
    // 甲的个税按扣缴端的数改过：页面和导出写的都是改过的数
    f.service
        .set_agent_tax(
            pay(MONTH),
            &[(people.jia, yuan("45.00"))],
            AgentTaxSource::Typed,
        )
        .expect("录入扣缴端税额");
    f.service
        .apply_agent_tax(pay(MONTH), &[people.jia])
        .expect("按扣缴端的数改 R");

    let view = f.view();
    let on_duty = paid_lines(&view, PayMethod::Annual);
    let monthly = paid_lines(&view, PayMethod::Monthly);
    assert_eq!(
        on_duty
            .iter()
            .map(|line| line.employee_no.as_str())
            .collect::<Vec<_>>(),
        ["T0001", "T0002"],
        "乙部的甲排在甲部的乙前面"
    );
    assert_eq!(
        monthly
            .iter()
            .map(|line| line.employee_no.as_str())
            .collect::<Vec<_>>(),
        ["T0004", "T0005"]
    );

    let sheets = f.export("工资表", false);
    assert_sheet(
        &sheets[0],
        SHEET_PAYROLL,
        &PAYROLL_HEADERS,
        &on_duty,
        |line| line.id_number_masked.clone(),
        expected_payroll_cell,
    );
    assert_sheet(
        &sheets[1],
        SHEET_MONTHLY,
        &MONTHLY_HEADERS,
        &monthly,
        |_| String::new(),
        expected_monthly_cell,
    );

    // 几个手算的数，确认上面比的是对的东西
    let payroll = &sheets[0];
    assert_eq!(
        cents_of(payroll.cell(1, 14)),
        yuan("201.00"),
        "O 列 = 医疗 200.00 + 大病 1.00"
    );
    assert_eq!(cents_of(payroll.cell(1, 10)), yuan("800.00"), "养老在 K 列");
    assert_eq!(
        cents_of(payroll.cell(1, 15)),
        yuan("1,235.00"),
        "公积金是按项目的取整方式存下的数"
    );
    assert_eq!(
        cents_of(payroll.cell(1, 17)),
        yuan("45.00"),
        "R 写按扣缴端的数改过的数"
    );
    assert_eq!(payroll.cell(1, 22), &Value::Text("测试备注甲".to_string()));
    // 乙什么都没填：手工项和备注是空格子，不是 0
    for column in [7, 8, 10, 11, 12, 13, 14, 15, 22] {
        assert_eq!(
            payroll.cell(2, column),
            &Value::Empty,
            "乙的第 {} 列",
            column + 1
        );
    }
    // 序号从 1 连续编到人数
    for (index, _) in on_duty.iter().enumerate() {
        let wanted = Value::Number((index + 1) as f64);
        assert_eq!(payroll.cell(index + 1, 0), &wanted, "工资表的序号");
        assert_eq!(sheets[1].cell(index + 1, 0), &wanted, "发放表的序号");
    }
    // 第二张表：丁的生活费、养老、工会经费；戊的失业、工会经费和备注。
    // 工会经费一定要导出：实发工资 = 税后工资 − 工会经费，少了这一列表上就对不上账
    // （丁：3,000 − 100 = 2,900，取整到十元 × 0.5% = 14.50 → 到元 15.00；戊：3,000 − 20.50 = 2,979.50 → 2,980 × 0.5% → 15.00）
    let second = &sheets[1];
    assert_eq!(cents_of(second.cell(1, 4)), yuan("3,000.00"), "丁的生活费");
    assert_eq!(cents_of(second.cell(1, 5)), yuan("100.00"), "丁的养老");
    assert_eq!(cents_of(second.cell(1, 12)), yuan("15.00"), "丁的工会经费");
    assert_eq!(cents_of(second.cell(2, 7)), yuan("20.50"), "戊的失业");
    assert_eq!(cents_of(second.cell(2, 12)), yuan("15.00"), "戊的工会经费");
    assert_eq!(
        second.cell(2, 14),
        &Value::Text("测试备注戊".to_string()),
        "戊填的备注导出来了"
    );
    assert_eq!(second.cell(1, 14), &Value::Empty, "丁没填备注：空格子");
    // 表上的数自己能对上：生活费 − 各项代扣 − 个税 − 工会经费 = 实发工资（没填的格按 0）
    for (row, who) in [(1, "丁"), (2, "戊")] {
        let money_of = |column: usize| match second.cell(row, column) {
            Value::Empty => 0,
            cell => cents_of(cell),
        };
        let deducted: i64 = (5..=12).map(money_of).sum();
        assert_eq!(
            money_of(4) - deducted,
            money_of(13),
            "{who}：生活费减去各项扣款应当等于实发工资"
        );
    }
}

// ---------- 谁进哪张表、身份证号 ----------

/// 不计发的人不在表里；固定月金额的人不在工作表 1 里；身份证号默认是掩码（文本格，按掩码规则参数走），
/// 勾了完整值才写档案上的号；没有号码的人留空；第二张表没有身份证号列；导出完整值时日志摘要带"含敏感信息的完整值"。
#[test]
fn people_not_paid_are_absent_and_id_numbers_are_masked() {
    let f = Fixture::new("mask");
    let people = scenario(&f, true);
    // 一个没填身份证号的人，手工加进名单（在岗、年薪制）
    let ji = f.employee_in("T0006", "测试己", codes::status::ON_DUTY, people.first, "");
    f.standard(ji, PayMethod::Annual, "90,000.00");
    f.service.add_member(pay(MONTH), ji).expect("手工加入名单");
    let view = f.view();
    assert_eq!(view.lines.len(), 6, "名单里六个人");

    let sheets = f.export("默认", false);
    assert_eq!(
        sheets[0].texts_of(1),
        ["测试甲", "测试乙", "测试己"],
        "不计发的丙不在；丁、戊不在这张表"
    );
    assert_eq!(
        sheets[1].texts_of(2),
        ["测试丁", "测试戊"],
        "固定月金额的两个人在第二张表"
    );
    assert!(
        !sheets[1].header().iter().any(|header| header == "身份证号"),
        "第二张表没有身份证号列"
    );
    for (index, line) in paid_lines(&view, PayMethod::Annual).iter().enumerate() {
        let cell = sheets[0].cell(index + 1, 3);
        if line.id_number_masked.is_empty() {
            assert_eq!(
                cell,
                &Value::Empty,
                "{} 没有号码：留空，不打掩码",
                line.employee_no
            );
            continue;
        }
        assert_eq!(
            cell,
            &Value::Text(line.id_number_masked.clone()),
            "和页面上的掩码一样"
        );
        let Value::Text(masked) = cell else {
            panic!("身份证号必须是文本格：{cell:?}")
        };
        assert!(masked.contains('*'), "默认是掩码");
        assert_ne!(*masked, f.full_id_number(line.employee_id), "没有完整值");
    }

    // 掩码跟着系统参数走：改成前 4 后 4
    f.set_id_mask(4, 4);
    let sheets = f.export("前4后4", false);
    let jia_id = f.full_id_number(people.jia);
    assert_eq!(jia_id.len(), 18);
    let wanted = format!("{}{}{}", &jia_id[..4], "*".repeat(10), &jia_id[14..]);
    assert_eq!(sheets[0].cell(1, 3), &Value::Text(wanted));

    // 勾了完整值：写档案上的号，还是文本格
    let sheets = f.export("完整值", true);
    assert_eq!(sheets[0].cell(1, 3), &Value::Text(jia_id));
    assert_eq!(
        sheets[0].cell(2, 3),
        &Value::Text(f.full_id_number(people.yi))
    );

    let logs = f.export_logs();
    assert_eq!(logs.len(), 3, "三次导出三条日志");
    assert!(
        logs[0].summary.ends_with(REVEALED_NOTE),
        "{}",
        logs[0].summary
    );
    assert!(!logs[1].summary.contains("完整值"), "{}", logs[1].summary);
    assert!(!logs[2].summary.contains("完整值"), "{}", logs[2].summary);
}

/// 没有固定月金额的计发人员时工作簿只有一张表，`monthly` 是 0。
#[test]
fn without_monthly_people_there_is_only_one_sheet() {
    let f = Fixture::new("one_sheet");
    scenario(&f, false);

    let sheets = f.export("工资表", false);
    assert_eq!(sheets.len(), 1, "只有一张表");
    assert_eq!(sheets[0].name, SHEET_PAYROLL);
    let result = f
        .service
        .export_payroll(pay(MONTH), f.out("再来一次"), false)
        .expect("导出工资表");
    assert_eq!((result.on_duty, result.monthly), (2, 0));
}

/// 按名单口径分表、不按在岗状态分：在岗却按固定月金额发的人落在第二张表里，工作表 1 里没有他。
#[test]
fn an_on_duty_person_paid_a_monthly_amount_lands_in_the_second_sheet() {
    let f = Fixture::new("on_duty_monthly");
    let (first, second) = f.departments();
    f.seed_rules();
    let jia = f.on_duty_in("T0001", "测试甲", second);
    let yi = f.on_duty_in("T0002", "测试乙", first);
    f.standard(jia, PayMethod::Annual, "180,000.00");
    // 乙在岗，薪酬标准却是固定月金额
    f.standard(yi, PayMethod::Monthly, "2,500.00");
    f.create();
    f.service.calculate_payroll(pay(MONTH)).expect("计算工资");

    let view = f.view();
    let monthly = paid_lines(&view, PayMethod::Monthly);
    assert_eq!(monthly.len(), 1);
    let sheets = f.export("工资表", false);
    assert_eq!(sheets.len(), 2);
    assert_eq!(sheets[0].texts_of(1), ["测试甲"]);
    assert_eq!(sheets[1].texts_of(2), ["测试乙"]);
    assert_sheet(
        &sheets[1],
        SHEET_MONTHLY,
        &MONTHLY_HEADERS,
        &monthly,
        |_| String::new(),
        expected_monthly_cell,
    );
    assert_eq!(
        cents_of(sheets[1].cell(1, 4)),
        yuan("2,500.00"),
        "乙按固定月金额发"
    );
}

// ---------- 日志、报错、文件名、已封账 ----------

/// 导出记一条 `export` / `pay_period` 的日志，摘要写月份、两张表各几人，不写金额；没勾完整值时不带"含敏感信息的完整值"；
/// 写文件失败不记日志也不留文件；没算过、已作废的月份不能导出，也不记日志；路径没带扩展名时补上 `.xlsx`。
#[test]
fn exporting_is_logged() {
    let f = Fixture::new("log");
    scenario(&f, true);

    let result = f
        .service
        .export_payroll(pay(MONTH), f.out("没有扩展名"), false)
        .expect("导出工资表");
    assert_eq!(result.path, f.out("没有扩展名.xlsx"), "补上 .xlsx");
    assert!(result.path.is_file());
    assert_eq!((result.on_duty, result.monthly), (2, 2));

    let logs = f.export_logs();
    assert_eq!(logs.len(), 1);
    let log = &logs[0];
    assert_eq!(log.actor, BY);
    assert_eq!(log.entity_id, MONTH, "对象编号是月份");
    assert_eq!(
        log.summary,
        "导出 2027-01 工资表：在岗 2 人、内退（待岗）2 人"
    );
    assert!(!log.summary.contains("完整值"));
    assert!(
        !log.summary.contains('.'),
        "摘要里不写金额（没有带小数点的数）：{}",
        log.summary
    );

    // 写不出文件：报错、不记日志、不留文件
    let impossible = f.out("没有这个目录").join("工资表.xlsx");
    let error = f
        .service
        .export_payroll(pay(MONTH), &impossible, false)
        .expect_err("目录不存在，写不出文件");
    let text = message_of(error);
    assert!(text.starts_with("保存导出文件失败"), "{text}");
    assert!(!impossible.exists());
    assert_eq!(f.export_logs().len(), 1, "写失败不记日志");

    // 没算过的月份不能导出
    let later = f
        .service
        .create_period(pay("2027-02"), day("2027-03-10"), None)
        .expect("再建一个月份");
    assert!(later.calculated_at.is_none());
    let error = f
        .service
        .export_payroll(pay("2027-02"), f.out("没算过"), false)
        .expect_err("没算过就不能导出");
    let text = message_of(error);
    assert!(text.contains("还没计算过"), "{text}");
    assert!(!f.out("没算过.xlsx").exists());
    assert_eq!(f.export_logs().len(), 1);

    // 已作废的月份不能导出
    f.service
        .void_period(pay("2027-02"), "测试：作废月份")
        .expect("作废月份");
    let error = f
        .service
        .export_payroll(pay("2027-02"), f.out("已作废"), false)
        .expect_err("作废了就不能导出");
    let text = message_of(error);
    assert!(text.contains("已作废"), "{text}");
    assert_eq!(f.export_logs().len(), 1);
}

/// 建议文件名形如"公司简称工资表YYYYMM""公司简称工资条YYYYMM"，不含扩展名；公司简称没设置时留空；
/// 简称里文件名不许的字符换成下划线；取不到月份报"还没有建立"；只读，不记日志。
#[test]
fn file_names_carry_the_company_short_name_and_the_wage_month() {
    let f = Fixture::new("names");
    scenario(&f, false);

    // 没设置公司简称
    let names = f
        .service
        .export_file_names(pay(MONTH))
        .expect("取建议文件名");
    assert_eq!(names.payroll, "工资表202701");
    assert_eq!(names.pay_slips, "工资条202701");

    // 设置了公司简称
    f.service
        .set_parameter("company.short_name", "示例", None, "测试：公司简称")
        .expect("设置公司简称");
    let names = f
        .service
        .export_file_names(pay(MONTH))
        .expect("取建议文件名");
    assert_eq!(names.payroll, "示例工资表202701");
    assert_eq!(names.pay_slips, "示例工资条202701");

    // 简称里有文件名不许的字符
    f.service
        .set_parameter(
            "company.short_name",
            "示例/公司:测试",
            None,
            "测试：公司简称",
        )
        .expect("设置公司简称");
    let names = f
        .service
        .export_file_names(pay(MONTH))
        .expect("取建议文件名");
    assert_eq!(names.payroll, "示例_公司_测试工资表202701");

    // 只读：成功一次、取不到一次，日志都不多一条（改参数自己记的那两条不算在内）
    let before = f.audit_count();
    f.service
        .export_file_names(pay(MONTH))
        .expect("取建议文件名");
    let error = f
        .service
        .export_file_names(pay("2027-03"))
        .expect_err("还没有建立这个月份");
    assert_eq!(message_of(error), "还没有建立 2027-03 的工资表");
    assert_eq!(f.audit_count(), before, "只读，不记日志");
}

/// 已封账的月份照样能导出，数值和封账前导出的一样（也就是封账时存的格）。
#[test]
fn a_closed_month_exports_the_stored_figures() {
    let f = Fixture::new("closed");
    scenario(&f, true);
    let before = f.export("封账前", false);

    f.service
        .close_period(pay(MONTH), day(PAY_DATE), "测试封账说明")
        .expect("封账");
    assert_eq!(f.view().period.status, PeriodStatus::Closed);

    let result = f
        .service
        .export_payroll(pay(MONTH), f.out("封账后"), false)
        .expect("已封账的月份照样能导出");
    assert_eq!((result.on_duty, result.monthly), (2, 2));
    let after = read(&result.path);
    assert_eq!(after.len(), 2);
    assert_eq!(after[0].rows, before[0].rows, "工资表和封账前一样");
    assert_eq!(after[1].rows, before[1].rows, "发放表和封账前一样");
}
