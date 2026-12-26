//! WP38 的验收：导出工资条的用例（`hr_app::pay::slips` 的 `export_pay_slips`）——二期开发方案 WP38、
//! 交付分册 1.4～1.8（第 12、13 条里的工资条部分）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例：上个月建好封账（给补发补扣当"原月份"），本月建好、
//! 录手工项、登记一次性发放和补发补扣、把一个人关掉计发、再计算；员工档案、部门、薪酬标准、参数用
//! `hr-storage` 的仓储函数直接写进同一个数据文件（编造的数据）。导出的工作簿用 `calamine` 读回，把每一段
//! 拆成"左名目｜左金额｜右名目｜右金额"的行，逐格和 `payroll(month)`（页面的数据）比：读回来的是浮点数，
//! 按"四舍五入到分"比较，不比较浮点本身（交付分册 1.8 第 3 条）。
//!
//! 人名、工号、身份证号、金额全部编造（"测试甲"……、不存在的地址码 `000000` 开头的号、说明用的数）。
//! 每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属目录），测完清理；导出的文件也写在临时目录里。
//! 要在 Excel 里人工看工资条的样子时，设环境变量 `HR_SYS_PAY_SLIPS_KEEP=1` 再跑：临时目录测完不删（路径打印出来）。

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use calamine::{Data, Reader, open_workbook_auto};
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
    AdjustmentKind, PayAdjustment, PayAdjustmentId, PayItem, PayItemId, PayItemKind, PayMethod,
    PayMonth, PayPeriod, PaySource, PeriodStatus, Rounding, TaxAttribute, TaxMethod,
};
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 测试里的工资月份；计划发放日期在次月 10 日。
const MONTH: &str = "2027-01";
const PAY_DATE: &str = "2027-02-10";
/// 上一个月：先建、算、封账，给补发补扣当关联的原月份。
const PRIOR_MONTH: &str = "2026-12";
const PRIOR_PAY_DATE: &str = "2027-01-10";
/// 「不计发原因」里"借调"的编码（预置的取值）。
const OFF_SECONDMENT: &str = "secondment";
/// 工作表的名字。
const SHEET_NAME: &str = "工资条";

// ---------- 小件 ----------

/// 以元为单位的金额换成整数"分"（`1,234.56` → 123456）。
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

// ---------- 读回 ----------

/// 读回的一格。
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Empty,
    Text(String),
    Number(f64),
}

/// 读回一格：工资条里只该有空格子、文字和数值。
fn value_of(data: &Data) -> Value {
    match data {
        Data::Empty => Value::Empty,
        Data::String(text) => Value::Text(text.clone()),
        Data::Float(number) => Value::Number(*number),
        Data::Int(number) => Value::Number(*number as f64),
        other => panic!("工资条里不该有这种格：{other:?}"),
    }
}

/// 读回的工作表。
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
}

/// 用 `calamine` 读回导出的工作簿（工资条只有一张工作表）。
fn read(path: &Path) -> Sheet {
    let mut book = open_workbook_auto(path).expect("打开导出的工作簿");
    let names = book.sheet_names();
    assert_eq!(names.len(), 1, "工资条只有一张工作表");
    let name = names[0].clone();
    let range = book.worksheet_range(&name).expect("读工作表");
    Sheet {
        name,
        rows: range
            .rows()
            .map(|row| row.iter().map(value_of).collect())
            .collect(),
    }
}

/// 一段文字里的最长连续数字位数：工资条不放证件号、银行卡号，长的数字串一个都不该有。
fn longest_digit_run(text: &str) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

/// 解析出来的一段（一个人）。
#[derive(Debug)]
struct Section {
    /// 段头一行左边的标题（公司简称和月份）。
    title: String,
    /// 段头一行右边认人的文字（工号：…　姓名：…　部门：…）。
    people: String,
    /// 明细行：左名目、左金额、右名目、右金额。
    rows: Vec<[Value; 4]>,
}

/// 把工作表拆成一段一段：段头一行是"标题｜｜认人文字｜"，明细行跟在后面，到"签字："那行为止。
fn parse_sections(sheet: &Sheet) -> Vec<Section> {
    let text_of = |row: usize, column: usize| match sheet.cell(row, column) {
        Value::Text(text) => Some(text.clone()),
        _ => None,
    };
    let mut sections = Vec::new();
    let mut index = 0;
    while index < sheet.rows.len() {
        let starts = match (text_of(index, 0), text_of(index, 2)) {
            (Some(title), Some(people)) => title.contains("工资条") && people.contains("工号："),
            _ => false,
        };
        if !starts {
            index += 1;
            continue;
        }
        let title = text_of(index, 0).expect("段头标题");
        let people = text_of(index, 2).expect("段头认人文字");
        index += 1;
        let mut rows = Vec::new();
        while index < sheet.rows.len() {
            // 段尾的签字行之后是本段的结束
            if text_of(index, 2).is_some_and(|text| text.starts_with("签字：")) {
                index += 1;
                break;
            }
            rows.push([
                sheet.cell(index, 0).clone(),
                sheet.cell(index, 1).clone(),
                sheet.cell(index, 2).clone(),
                sheet.cell(index, 3).clone(),
            ]);
            index += 1;
        }
        sections.push(Section {
            title,
            people,
            rows,
        });
    }
    sections
}

/// 按工号找一段；找不到就失败。
fn find_section<'a>(sections: &'a [Section], employee_no: &str) -> &'a Section {
    sections
        .iter()
        .find(|section| section.people.contains(&format!("工号：{employee_no}　")))
        .unwrap_or_else(|| panic!("没有 {employee_no} 的工资条段"))
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉（设了 `HR_SYS_PAY_SLIPS_KEEP` 时留着，给人工在 Excel 里看）。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("hr_sys_app_pay_slips_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if std::env::var_os("HR_SYS_PAY_SLIPS_KEEP").is_some() {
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

    /// 登记一个内退的人（按固定月金额发），身份证号是另一种生日的编造号。
    fn retired_in(&self, employee_no: &str, name: &str, department: DepartmentId) -> EmployeeId {
        let sequence = self.id_sequence.get();
        self.id_sequence.set(sequence + 1);
        self.employee_in(
            employee_no,
            name,
            codes::status::EARLY_RETIRED,
            department,
            &format!("00000019800101{sequence:04}"),
        )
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

    /// 登记一段薪酬标准，从 2026-01 起一直有效；金额以元为单位给。
    fn standard(&self, employee: EmployeeId, method: PayMethod, amount: &str) {
        self.raw(|conn| {
            let mut standard = hr_domain::pay_model::SalaryStandard {
                id: hr_domain::pay_model::SalaryStandardId(0),
                employee_id: employee,
                method,
                effective_from: hr_domain::dates::YearMonth::parse("2026-01")
                    .expect("测试年月有效"),
                effective_to: None,
                amount_cents: yuan(amount),
                source: hr_domain::pay_model::StandardSource::Manual,
                note: String::new(),
                voided: false,
            };
            repo::pay::insert_salary_standard(conn, &mut standard, AT, BY).expect("写薪酬标准");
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

    /// 新建一个月份，名单按规则带出；返回这个月份（补发补扣要它的编号当"原月份"）。
    fn create_month(&self, month: &str, pay_date: &str) -> PayPeriod {
        self.service
            .create_period(pay(month), day(pay_date), None)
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

    /// 把某人关掉计发（带原因编码）。
    fn exclude(&self, employee: EmployeeId, reason: &str) {
        self.service
            .set_included(pay(MONTH), employee, false, reason, "")
            .expect("关掉计发");
    }

    /// 登记一笔调整款项；返回登记后的记录（编号已回填）。
    fn adjust(&self, record: &mut PayAdjustment) {
        self.service.save_adjustment(record).expect("登记调整款项");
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

    /// 导出工资条的操作日志，新的在前。
    fn export_logs(&self) -> Vec<AuditEntry> {
        self.audit("export", "pay_period")
    }

    /// 导出工资条到临时目录（默认文件名），读回工作簿，返回（工作簿，段数）。
    fn export(&self, file_name: &str) -> (Sheet, usize) {
        let exported = self
            .service
            .export_pay_slips(pay(MONTH), self.out(file_name))
            .expect("导出工资条");
        let path = self.out(&format!("{file_name}.xlsx"));
        assert!(path.is_file(), "文件真的写出来了：{}", path.display());
        (read(&path), exported.people)
    }

    /// 走服务层新增一个自定义的手工金额项目（计不发、不计社保、与计税无关），名称、种类和两个属性
    /// 由调用方给；返回它的编码。
    fn custom_item_with(
        &self,
        name: &str,
        kind: PayItemKind,
        in_gross: bool,
        in_social_total: bool,
    ) -> String {
        let mut item = PayItem {
            id: PayItemId(0),
            code: String::new(),
            name: name.to_string(),
            kind,
            source: PaySource::Manual,
            formula: None,
            in_gross,
            in_social_total,
            tax_attribute: TaxAttribute::None,
            in_union_base: false,
            rounding: Rounding::Cent,
            export_column: String::new(),
            export_header: String::new(),
            sort_order: 0,
            status: ItemStatus::Active,
            builtin: false,
            note: String::new(),
        };
        self.service
            .save_pay_item(&mut item)
            .expect("新增自定义项目");
        item.code
    }

    /// 按编码读一个工资项目（停用的也读得到）。
    fn item(&self, code: &str) -> PayItem {
        self.service
            .pay_items()
            .expect("读工资项目")
            .into_iter()
            .find(|item| item.code == code)
            .unwrap_or_else(|| panic!("没有工资项目 {code}"))
    }

    /// 停用一个自定义项目（走服务层的"修改"，同 `pay_rules.rs` 的先例）。
    fn deactivate(&self, code: &str) {
        let mut item = self.item(code);
        item.status = ItemStatus::Inactive;
        self.service.save_pay_item(&mut item).expect("停用项目");
    }

    /// 改一格自定义的文字项目；保存后服务层自动重算。
    fn manual_text(&self, employee: EmployeeId, code: &str, text: &str) {
        self.service
            .set_entries(
                pay(MONTH),
                &[EntryChange {
                    employee,
                    item_code: code.to_string(),
                    amount_text: None,
                    text: Some(text.to_string()),
                }],
                EntrySource::Single,
            )
            .expect("改自定义文字项");
    }

    /// 页面数据。
    fn view(&self) -> PayrollView {
        self.service.payroll(pay(MONTH)).expect("取页面数据")
    }
}

// ---------- 场景 ----------

/// 登记过的一笔调整款项（工资条上应有对应的一行）。
#[derive(Debug, Clone)]
struct SlipRecord {
    /// 种类的名称（来自数据字典的叫法，`AdjustmentKind::label()`）。
    kind_label: String,
    /// 登记的原因。
    reason: String,
    /// 关联的原月份；一次性发放没有。
    origin_month: Option<PayMonth>,
    /// 带符号，单位"分"。
    cents: i64,
}

/// 场景里的人（按工号在导出的段里找）。
struct People {
    jia: EmployeeId,
    yi: EmployeeId,
    bing: EmployeeId,
    ding: EmployeeId,
}

/// 一个月的测试数据（全部编造）。
///
/// 甲（T0001，乙部）、乙（T0002，甲部）、丙（T0003，甲部）在岗、年薪制；丙被关掉计发（借调），工资条里不该有他。
/// 丁（T0004，乙部）内退、按固定月金额发。上个月（[`PRIOR_MONTH`]）建好、算过、封账，给补发补扣当原月份；
/// 本月（[`MONTH`]）甲填了考勤扣款、驻村补贴、养老、医疗、大病、公积金（1,234.56 按项目的取整方式存成 1,235.00）
/// 和备注，乙只填了 0.00 的考勤扣款（"填了 0.00 的照列"），丁填了养老；甲名下登记一笔一次性发放、一笔补发、
/// 一笔补扣。段序按页面行序（部门的顺序再按工号）：甲、丁、乙。
fn scenario(f: &Fixture) -> (People, Vec<SlipRecord>) {
    let (first, second) = f.departments();
    f.seed_rules();
    let jia = f.on_duty_in("T0001", "测试甲", second);
    let yi = f.on_duty_in("T0002", "测试乙", first);
    let bing = f.on_duty_in("T0003", "测试丙", first);
    let ding = f.retired_in("T0004", "测试丁", second);
    f.standard(jia, PayMethod::Annual, "180,000.00");
    f.standard(yi, PayMethod::Annual, "240,000.00");
    f.standard(bing, PayMethod::Annual, "120,000.00");
    f.standard(ding, PayMethod::Monthly, "3,000.00");

    // 上个月：建、算、封账（说明非空，"没录扣缴端税额"那一关让行），给补发补扣当原月份
    let prior = f.create_month(PRIOR_MONTH, PRIOR_PAY_DATE);
    f.service
        .calculate_payroll(pay(PRIOR_MONTH))
        .expect("计算上个月");
    f.service
        .close_period(
            pay(PRIOR_MONTH),
            day(PRIOR_PAY_DATE),
            "测试：上月封账（编造）",
        )
        .expect("封账上个月");

    let period = f.create_month(MONTH, PAY_DATE);
    f.exclude(bing, OFF_SECONDMENT);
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
    // 乙填了 0.00：这一行要照列
    f.manual(yi, pay_item::ATTENDANCE_DEDUCTION, "0.00");
    f.manual(ding, pay_item::SOCIAL_PENSION, "100.00");

    // 甲名下的三笔：一次性发放（无原月份）、补发、补扣（关联已封账的上个月），登记先后就是段里的行序
    let records: Vec<PayAdjustment> = [
        (
            AdjustmentKind::OneOff,
            yuan("500.00"),
            None,
            "一次性奖励（编造）",
        ),
        (
            AdjustmentKind::BackPay,
            yuan("300.00"),
            Some(prior.id),
            "补发加班费（编造）",
        ),
        (
            AdjustmentKind::BackDeduct,
            -yuan("50.00"),
            Some(prior.id),
            "补扣多发款项（编造）",
        ),
    ]
    .into_iter()
    .map(
        |(kind, amount_cents, origin_period_id, reason)| PayAdjustment {
            id: PayAdjustmentId(0),
            period_id: period.id,
            employee_id: jia,
            kind,
            amount_cents,
            tax_method: TaxMethod::Merged,
            category: None,
            in_gross: false,
            in_union_base: false,
            reason: reason.to_string(),
            origin_period_id,
            auto: false,
            voided: false,
        },
    )
    .collect();
    let mut saved = Vec::new();
    for mut record in records {
        f.adjust(&mut record);
        saved.push(SlipRecord {
            kind_label: record.kind.label().to_string(),
            reason: record.reason.clone(),
            origin_month: record.origin_period_id.map(|_| pay(PRIOR_MONTH)),
            cents: record.amount_cents,
        });
    }
    f.service.calculate_payroll(pay(MONTH)).expect("计算工资");
    (
        People {
            jia,
            yi,
            bing,
            ding,
        },
        saved,
    )
}

// ---------- 期望：一段应当长什么样 ----------

/// 期望的名目：项目的名称（来自页面数据），或调整款项名目应包含的片段。
#[derive(Debug, Clone)]
enum ExpectedLabel {
    Name(String),
    Contains(Vec<String>),
}

/// 期望的一格。
#[derive(Debug, Clone, PartialEq)]
enum ExpectedValue {
    /// 金额，单位"分"（来自页面数据或登记的调整款项）。
    Cents(i64),
    /// 备注（文字）。
    Text(String),
    /// 空格子（小计还没算出来）。
    Empty,
}

/// 期望的一行明细。
#[derive(Debug, Clone)]
struct ExpectedRow {
    label: ExpectedLabel,
    value: ExpectedValue,
}

/// 左栏的项目编码（交付分册 1.4 建议的左栏）。测试里独立写一份，不借实现那边的清单。
const LEFT_SET: &[&str] = &[
    pay_item::FIXED_AMOUNT,
    pay_item::FIXED_WAGE,
    pay_item::ADVANCE_PERFORMANCE,
    pay_item::ATTENDANCE_DEDUCTION,
    pay_item::VILLAGE_ALLOWANCE,
    pay_item::GROSS_PAY,
    pay_item::SOCIAL_PENSION,
    pay_item::SOCIAL_PENSION_OTHER,
    pay_item::SOCIAL_UNEMPLOYMENT,
    pay_item::SOCIAL_UNEMPLOYMENT_OTHER,
    pay_item::SOCIAL_MEDICAL,
    pay_item::SOCIAL_CRITICAL_ILLNESS,
    pay_item::SOCIAL_HPF,
    pay_item::SOCIAL_TOTAL,
];
/// 右栏的项目编码。
const RIGHT_SET: &[&str] = &[
    pay_item::INCOME_TAX,
    pay_item::DEDUCTION_TOTAL,
    pay_item::AFTER_TAX,
    pay_item::UNION_FEE,
    pay_item::NET_PAY,
    pay_item::REMARK,
];

/// 自己加的项目在期望里的去处（桶的下标）：和实现那边的 [`hr_app::pay::slips`] 一套规矩，这里独立写一份。
/// 0 左栏应发前、1 左栏社保合计前、2 右栏扣款合计前、3 右栏实发前（调整款项之前）、4 右栏备注前。
const BEFORE_GROSS: usize = 0;
const BEFORE_SOCIAL_TOTAL: usize = 1;
const BEFORE_DEDUCTION_TOTAL: usize = 2;
const BEFORE_NET: usize = 3;
const BEFORE_REMARK: usize = 4;
/// 桶的个数。
const ANCHOR_SLOTS: usize = 5;

/// 把桶里的期望行插到锚点行前面：0、1 进左栏，其余进右栏。
fn flush_anchored(
    which: usize,
    anchored: &mut [Vec<ExpectedRow>; ANCHOR_SLOTS],
    left: &mut Vec<ExpectedRow>,
    right: &mut Vec<ExpectedRow>,
) {
    let rows = std::mem::take(&mut anchored[which]);
    if which <= BEFORE_SOCIAL_TOTAL {
        left.extend(rows);
    } else {
        right.extend(rows);
    }
}

/// 从页面数据推出一段的期望明细（交付分册 1.4 的规则）：项目按当时的显示顺序；金额为空的项目不列，
/// 填了 0.00 的照列，小计一定列；大病医疗并成一行（名目取排在前的一项）；调整款项一行一笔，插在实发之前；
/// 备注没填不列。自己加的项目按属性归栏（同实现：应发区、社保区、扣款合计前、实发区、备注前）；
/// 停用的项目编辑中不列、已封账照列（`status`）。
fn expected_rows(
    line: &PayLineView,
    items: &[PayItem],
    records: &[SlipRecord],
    status: PeriodStatus,
) -> (Vec<ExpectedRow>, Vec<ExpectedRow>) {
    let cents_of = |code: &str| line.amounts.get(code).copied().flatten();
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut anchored: [Vec<ExpectedRow>; ANCHOR_SLOTS] = Default::default();
    let mut medical_merged = false;
    for item in items {
        let code = item.code.as_str();
        // 停用的项目编辑中的月份不列，已封账的照列（同工资表导出的先例）
        if item.status != ItemStatus::Active && status != PeriodStatus::Closed {
            continue;
        }
        if !LEFT_SET.contains(&code) && !RIGHT_SET.contains(&code) {
            if item.builtin {
                // 工号、姓名这类档案栏、年度薪酬那种输入项不进工资条
                continue;
            }
            // 自己加的项目按属性收进对应的桶
            let which = match item.kind {
                PayItemKind::Input => match item.source {
                    PaySource::Employee | PaySource::Standard => continue,
                    _ => BEFORE_NET,
                },
                PayItemKind::Text => BEFORE_REMARK,
                PayItemKind::Subtotal => BEFORE_GROSS,
                PayItemKind::Earning | PayItemKind::Deduction => {
                    if item.in_gross {
                        BEFORE_GROSS
                    } else if item.kind == PayItemKind::Deduction && item.in_social_total {
                        BEFORE_SOCIAL_TOTAL
                    } else if item.kind == PayItemKind::Deduction {
                        BEFORE_DEDUCTION_TOTAL
                    } else {
                        BEFORE_NET
                    }
                }
            };
            let value = if item.kind == PayItemKind::Text {
                match line.texts.get(code) {
                    Some(text) if !text.is_empty() => ExpectedValue::Text(text.clone()),
                    _ => continue,
                }
            } else {
                match cents_of(code) {
                    Some(cents) => ExpectedValue::Cents(cents),
                    None if item.kind == PayItemKind::Subtotal => ExpectedValue::Empty,
                    None => continue,
                }
            };
            anchored[which].push(ExpectedRow {
                label: ExpectedLabel::Name(item.name.clone()),
                value,
            });
            continue;
        }
        // 走到锚点行，把收着的自定义项目插到它前面
        match code {
            pay_item::GROSS_PAY => {
                flush_anchored(BEFORE_GROSS, &mut anchored, &mut left, &mut right)
            }
            pay_item::SOCIAL_TOTAL => {
                flush_anchored(BEFORE_SOCIAL_TOTAL, &mut anchored, &mut left, &mut right)
            }
            pay_item::DEDUCTION_TOTAL => {
                flush_anchored(BEFORE_DEDUCTION_TOTAL, &mut anchored, &mut left, &mut right)
            }
            pay_item::REMARK => flush_anchored(BEFORE_REMARK, &mut anchored, &mut left, &mut right),
            _ => {}
        }
        let is_medical =
            code == pay_item::SOCIAL_MEDICAL || code == pay_item::SOCIAL_CRITICAL_ILLNESS;
        if is_medical {
            if medical_merged {
                continue;
            }
            medical_merged = true;
        }
        let subtotal = item.kind == PayItemKind::Subtotal;
        let value = if item.kind == PayItemKind::Text {
            match line.texts.get(code) {
                Some(text) if !text.is_empty() => ExpectedValue::Text(text.clone()),
                _ => continue,
            }
        } else if is_medical {
            let medical = cents_of(pay_item::SOCIAL_MEDICAL);
            let critical = cents_of(pay_item::SOCIAL_CRITICAL_ILLNESS);
            match (medical, critical) {
                (None, None) => continue,
                (medical, critical) => {
                    ExpectedValue::Cents(medical.unwrap_or(0) + critical.unwrap_or(0))
                }
            }
        } else {
            match cents_of(code) {
                Some(cents) => ExpectedValue::Cents(cents),
                None if subtotal => ExpectedValue::Empty,
                None => continue,
            }
        };
        let expected = ExpectedRow {
            label: ExpectedLabel::Name(item.name.clone()),
            value,
        };
        // 调整款项一行一笔，插在实发工资之前；直接进出实发的自定义项目还要排在它们之前
        if code == pay_item::NET_PAY {
            flush_anchored(BEFORE_NET, &mut anchored, &mut left, &mut right);
            for record in records {
                let mut parts = vec![record.kind_label.clone()];
                if let Some(month) = record.origin_month {
                    parts.push(format!("{} 年", month.0.year));
                    parts.push(format!("{} 月", month.0.month));
                }
                parts.push(record.reason.clone());
                right.push(ExpectedRow {
                    label: ExpectedLabel::Contains(parts),
                    value: ExpectedValue::Cents(record.cents),
                });
            }
        }
        if LEFT_SET.contains(&code) {
            left.push(expected);
        } else {
            right.push(expected);
        }
    }
    // 备注没填时把文字项插到右栏末尾（备注列了的话上面已经冲过，桶已空，无害）
    flush_anchored(BEFORE_REMARK, &mut anchored, &mut left, &mut right);
    (left, right)
}

/// 核对一格的名目。
fn assert_label(context: &str, cell: &Value, expected: &ExpectedLabel) {
    let Value::Text(text) = cell else {
        panic!("{context}：名目应当是文字格，实际是 {cell:?}")
    };
    match expected {
        ExpectedLabel::Name(name) => assert_eq!(text, name, "{context}"),
        ExpectedLabel::Contains(parts) => {
            for part in parts {
                assert!(
                    text.contains(part.as_str()),
                    "{context}：「{text}」里应当有「{part}」"
                );
            }
        }
    }
}

/// 核对一格的值：金额按"四舍五入到分"比，不比较浮点本身。
fn assert_value(context: &str, cell: &Value, expected: &ExpectedValue) {
    match (cell, expected) {
        (Value::Empty, ExpectedValue::Empty) => {}
        (Value::Text(text), ExpectedValue::Text(want)) => assert_eq!(text, want, "{context}"),
        (Value::Number(number), ExpectedValue::Cents(cents)) => assert_eq!(
            (number * 100.0).round() as i64,
            *cents,
            "{context}：读回来的是 {number}"
        ),
        (cell, expected) => panic!("{context}：格子里是 {cell:?}，应当是 {expected:?}"),
    }
}

/// 核对一段：明细行数等于两栏里较高的那一栏，每一行两栏的名目和金额都和期望一致。
fn assert_section(
    section: &Section,
    line: &PayLineView,
    items: &[PayItem],
    records: &[SlipRecord],
    status: PeriodStatus,
) {
    let (left, right) = expected_rows(line, items, records, status);
    assert_eq!(
        section.rows.len(),
        left.len().max(right.len()),
        "{} 的段：明细行数",
        line.employee_no
    );
    for (index, row) in section.rows.iter().enumerate() {
        let who = format!("{} 第 {} 行", line.employee_no, index + 1);
        for (column, expected, label_cell, value_cell) in [
            ("左", left.get(index), &row[0], &row[1]),
            ("右", right.get(index), &row[2], &row[3]),
        ] {
            let Some(expected) = expected else {
                assert_eq!(
                    label_cell,
                    &Value::Empty,
                    "{who}：{column}栏已经列完，不该再有行"
                );
                continue;
            };
            assert_label(
                &format!("{who} {column}栏名目"),
                label_cell,
                &expected.label,
            );
            assert_value(
                &format!("{who} {column}栏金额"),
                value_cell,
                &expected.value,
            );
        }
    }
}

/// 按工号取页面数据里的一行。
fn line_of<'a>(view: &'a PayrollView, employee_no: &str) -> &'a PayLineView {
    view.lines
        .iter()
        .find(|line| line.employee_no == employee_no)
        .unwrap_or_else(|| panic!("名单里没有 {employee_no}"))
}

// ---------- 用例 ----------

/// 人数等于计发的人数（不计发的丙没有段）；段序和页面行序一致（部门的顺序再按工号：甲、丁、乙）；
/// 段头一行左边是"{公司简称} ×年×月工资条"、右边是工号、姓名、部门。
#[test]
fn sections_cover_exactly_the_paid_people() {
    let f = Fixture::new("people");
    scenario(&f);

    let (sheet, count) = f.export("工资条");
    assert_eq!(sheet.name, SHEET_NAME);
    let view = f.view();
    let paid = view.lines.iter().filter(|line| line.included).count();
    assert_eq!(count, paid, "返回的人数 = 计发的人数");
    assert_eq!(count, 3, "甲、丁、乙计发，丙不计发");

    let sections = parse_sections(&sheet);
    assert_eq!(
        sections
            .iter()
            .map(|section| {
                ["T0001", "T0004", "T0002"]
                    .iter()
                    .find(|no| section.people.contains(&format!("工号：{no}　")))
                    .copied()
                    .unwrap_or("?")
            })
            .collect::<Vec<_>>(),
        ["T0001", "T0004", "T0002"],
        "段序 = 部门的顺序再按工号（乙部在前）"
    );

    // 不计发的丙：整份工作簿里找不到他的名字和工号
    let all_text: String = sheet
        .rows
        .iter()
        .flat_map(|row| row.iter())
        .map(|cell| match cell {
            Value::Text(text) => text.clone(),
            _ => String::new(),
        })
        .collect();
    assert!(!all_text.contains("测试丙"), "丙的名字不在工资条里");
    assert!(!all_text.contains("T0003"), "丙的工号不在工资条里");

    // 段头一行：左边标题、右边认人文字
    let jia = find_section(&sections, "T0001");
    assert_eq!(jia.title, "2027 年 1 月工资条", "公司简称没设置时只有月份");
    assert!(jia.people.contains("工号：T0001"), "{}", jia.people);
    assert!(jia.people.contains("姓名：测试甲"), "{}", jia.people);
    assert!(jia.people.contains("部门：测试乙部"), "{}", jia.people);

    // 公司简称设置后接在标题前面
    f.service
        .set_parameter("company.short_name", "示例", None, "测试：公司简称")
        .expect("设置公司简称");
    let (sheet, _) = f.export("有简称");
    let sections = parse_sections(&sheet);
    assert_eq!(
        sections[0].title, "示例 2027 年 1 月工资条",
        "标题是「公司简称 ×年×月工资条」"
    );
}

/// 每一段的每个金额和 `payroll(month)` 逐项一致（读回按四舍五入到分比）；内退的丁第一项是"固定发放额"；
/// 金额为空的手工项不列、填了 0.00 的照列；小计一定列；大病并进医疗那一行；备注只在填了的人段里出现。
#[test]
fn every_amount_matches_the_payroll_view() {
    let f = Fixture::new("amounts");
    let (_, records) = scenario(&f);

    let (sheet, _) = f.export("工资条");
    let view = f.view();
    let sections = parse_sections(&sheet);

    // 内退的丁：第一项是"固定发放额"（固定月金额），3,000.00；他的段里没有"固定工资"
    let ding = find_section(&sections, "T0004");
    assert_eq!(
        ding.rows[0][0],
        Value::Text("固定发放额".to_string()),
        "丁的第一项是固定发放额"
    );
    assert_value(
        "丁的固定发放额",
        &ding.rows[0][1],
        &ExpectedValue::Cents(yuan("3,000.00")),
    );
    assert!(
        !ding
            .rows
            .iter()
            .any(|row| row[0] == Value::Text("固定工资".to_string())),
        "内退的人没有固定工资这一项"
    );
    // 丁的养老是手工填的
    assert!(
        ding.rows
            .iter()
            .any(|row| row[0] == Value::Text("代扣养老".to_string())
                && row[1] == Value::Number(100.0)),
        "丁的养老 100.00 在段里"
    );

    // 甲：医疗和大病并成一行 201.00；公积金是按项目的取整方式存下的 1,235.00
    let jia = find_section(&sections, "T0001");
    let medical_row = jia
        .rows
        .iter()
        .find(|row| row[0] == Value::Text("代扣医疗基本险".to_string()))
        .expect("甲的医疗那一行");
    assert_value(
        "甲的医疗（含大病）",
        &medical_row[1],
        &ExpectedValue::Cents(yuan("201.00")),
    );
    assert!(
        !jia.rows
            .iter()
            .any(|row| row[0] == Value::Text("大病医疗（固定金额）".to_string())),
        "大病不单独成行"
    );

    // 乙：只填了 0.00 的考勤扣款——这一行照列；其他没填的手工项（养老、驻村补贴……）不列；小计照列
    let yi = find_section(&sections, "T0002");
    let yi_left_labels: Vec<&Value> = yi.rows.iter().map(|row| &row[0]).collect();
    assert!(
        yi_left_labels.contains(&&Value::Text("考勤扣款".to_string())),
        "填了 0.00 的考勤扣款照列：{yi_left_labels:?}"
    );
    assert!(
        !yi_left_labels.contains(&&Value::Text("驻村补贴".to_string())),
        "没填的驻村补贴不列"
    );
    assert!(
        !yi_left_labels.contains(&&Value::Text("代扣养老".to_string())),
        "没填的养老不列"
    );
    assert!(
        yi_left_labels.contains(&&Value::Text("应发工资".to_string())),
        "应发小计一定列"
    );
    assert!(
        yi_left_labels.contains(&&Value::Text("代扣代缴社保公积金合计".to_string())),
        "社保合计小计一定列"
    );

    // 三段逐格和页面数据比（行序、名目、金额、备注）
    for (employee_no, records) in [
        ("T0001", records.as_slice()),
        ("T0004", &[][..]),
        ("T0002", &[][..]),
    ] {
        let section = find_section(&sections, employee_no);
        let line = line_of(&view, employee_no);
        assert_section(section, line, &view.items, records, view.period.status);
    }

    // 备注只有甲有
    assert!(
        jia.rows
            .iter()
            .any(|row| row[2] == Value::Text("备注".to_string())
                && row[3] == Value::Text("测试备注甲".to_string())),
        "甲的备注在右栏最后一行"
    );
    assert!(
        !yi.rows
            .iter()
            .any(|row| row[2] == Value::Text("备注".to_string())),
        "乙没填备注，不列备注行"
    );
}

/// 每段都满足"实发 ＝ 税后 − 工会经费 ＋ 调整"：甲有 三笔调整款项，丁、乙没有——三段都核一遍；
/// 调整款项一行一笔，名目来自登记的数据（种类、原月份、原因），金额带符号。
#[test]
fn net_pay_equals_after_tax_minus_union_fee_plus_adjustments() {
    let f = Fixture::new("net");
    let (_, records) = scenario(&f);

    let (sheet, _) = f.export("工资条");
    let view = f.view();
    let sections = parse_sections(&sheet);

    // 右栏名目 → 那一格的金额（分）；金额格读不到数当 0 参与勾稽
    let cents_at = |section: &Section, label: &str| -> Option<i64> {
        section.rows.iter().find_map(|row| match &row[2] {
            Value::Text(text) if text == label => match &row[3] {
                Value::Number(number) => Some((number * 100.0).round() as i64),
                _ => Some(0),
            },
            _ => None,
        })
    };
    // 工会经费和实发之间的行就是调整款项
    let adjustment_rows = |section: &Section| -> Vec<(String, i64)> {
        let mut collecting = false;
        let mut found = Vec::new();
        for row in &section.rows {
            match &row[2] {
                Value::Text(text) if text == "代扣工会经费" => collecting = true,
                Value::Text(text) if text == "实发工资" => collecting = false,
                Value::Text(text) if collecting => {
                    let cents = match &row[3] {
                        Value::Number(number) => (number * 100.0).round() as i64,
                        _ => panic!("调整款项应当是金额格：{text}"),
                    };
                    found.push((text.clone(), cents));
                }
                _ => {}
            }
        }
        found
    };

    let names_of = |code: &str| {
        view.items
            .iter()
            .find(|item| item.code == code)
            .map(|item| item.name.clone())
            .unwrap_or_else(|| panic!("没有工资项目 {code}"))
    };
    let after_tax_label = names_of(pay_item::AFTER_TAX);
    let union_label = names_of(pay_item::UNION_FEE);
    let net_label = names_of(pay_item::NET_PAY);

    for employee_no in ["T0001", "T0004", "T0002"] {
        let section = find_section(&sections, employee_no);
        let rows = adjustment_rows(section);
        let adjustments: i64 = rows.iter().map(|(_, cents)| *cents).sum();
        if employee_no != "T0001" {
            assert!(rows.is_empty(), "{employee_no} 没有登记调整款项");
        }
        let after_tax = cents_at(section, &after_tax_label).expect("税后工资在右栏");
        let union = cents_at(section, &union_label).expect("工会经费在右栏");
        let net = cents_at(section, &net_label).expect("实发工资在右栏");
        assert_eq!(
            after_tax - union + adjustments,
            net,
            "{employee_no}：实发 ＝ 税后 − 工会经费 ＋ 调整"
        );
    }
    assert_eq!(
        adjustment_rows(find_section(&sections, "T0001")).len(),
        records.len(),
        "甲的段里一笔调整款项一行"
    );

    // 名目来自数据：种类、原月份、原因都在那一行里
    let jia_rows = adjustment_rows(find_section(&sections, "T0001"));
    for record in &records {
        let found = jia_rows
            .iter()
            .find(|(label, _)| label.contains(&record.reason));
        let found = found.unwrap_or_else(|| {
            panic!(
                "找不到含「{}」的调整行：{:?}",
                record.reason,
                jia_rows.iter().map(|(label, _)| label).collect::<Vec<_>>()
            )
        });
        assert!(
            found.0.contains(&record.kind_label),
            "「{}」里应当有种类「{}」",
            found.0,
            record.kind_label
        );
        if let Some(month) = record.origin_month {
            assert!(
                found
                    .0
                    .contains(&format!("{} 年 {} 月", month.0.year, month.0.month)),
                "「{}」里应当有关联的原月份",
                found.0
            );
        }
    }
    // 补扣是负数，带符号写
    let deduct = jia_rows
        .iter()
        .find(|(label, _)| label.contains("补扣"))
        .map(|(_, cents)| *cents)
        .expect("补扣那一行");
    assert_eq!(deduct, -yuan("50.00"), "补扣带负号");
}

/// 整份工作簿搜不到身份证号（连掩码都没有——工资条不放证件号），也没有长的数字串（银行卡号那类）。
#[test]
fn no_id_or_bank_numbers_in_the_workbook() {
    let f = Fixture::new("sensitive");
    let (people, _) = scenario(&f);

    let (sheet, _) = f.export("工资条");
    let all_text: String = sheet
        .rows
        .iter()
        .flat_map(|row| row.iter())
        .map(|cell| match cell {
            Value::Text(text) => text.clone(),
            _ => String::new(),
        })
        .collect();
    for (index, row) in sheet.rows.iter().enumerate() {
        for (column, cell) in row.iter().enumerate() {
            let Value::Text(text) = cell else {
                continue;
            };
            assert!(
                longest_digit_run(text) < 15,
                "第 {} 行第 {} 列「{text}」里有疑似证件号/银行卡号的长数字串",
                index + 1,
                column + 1
            );
        }
    }
    // 每个人的完整身份证号（编造的 18 位）都不出现
    for employee in [people.jia, people.yi, people.bing, people.ding] {
        let id = f.full_id_number(employee);
        assert_eq!(id.len(), 18, "编造的身份证号是 18 位");
        assert!(!all_text.contains(&id), "完整身份证号不在工资条里");
        assert!(!all_text.contains(&id[..6]), "身份证号的前 6 位也不在");
    }
}

/// 没填扩展名时补 `.xlsx`；写文件成功之后才记日志（`export` / `pay_period`，摘要"导出 ×× 工资条：N 人"，
/// 不含金额、不含路径）；写失败不记日志也不留文件；没算过、已作废的月份不能导出；已封账的月份照样能导出，
/// 数值和封账前一致。
#[test]
fn extension_log_failures_and_closed_month() {
    let f = Fixture::new("log");
    scenario(&f);

    // 补扩展名
    let exported = f
        .service
        .export_pay_slips(pay(MONTH), f.out("没有扩展名"))
        .expect("导出工资条");
    assert_eq!(exported.people, 3);
    assert!(f.out("没有扩展名.xlsx").is_file(), "补上了 .xlsx");

    let logs = f.export_logs();
    assert_eq!(logs.len(), 1, "一次导出一条日志");
    let log = &logs[0];
    assert_eq!(log.actor, BY);
    assert_eq!(log.entity_id, MONTH, "对象编号是月份");
    assert_eq!(log.summary, "导出 2027-01 工资条：3 人");
    assert!(
        !log.summary.contains('.'),
        "摘要里不写金额（没有带小数点的数）：{}",
        log.summary
    );
    assert!(
        !log.summary.contains('\\') && !log.summary.contains('/'),
        "摘要里不写路径：{}",
        log.summary
    );

    // 写不出文件：报错、不记日志、不留文件
    let impossible = f.out("没有这个目录").join("工资条.xlsx");
    let error = f
        .service
        .export_pay_slips(pay(MONTH), &impossible)
        .expect_err("目录不存在，写不出文件");
    assert!(
        message_of(error).starts_with("保存导出文件失败"),
        "错误提示同一期的写法"
    );
    assert!(!impossible.exists());
    assert_eq!(f.export_logs().len(), 1, "写失败不记日志");

    // 没算过的月份不能导出
    f.create_month("2027-02", "2027-03-10");
    let error = f
        .service
        .export_pay_slips(pay("2027-02"), f.out("没算过"))
        .expect_err("没算过就不能导出");
    let text = message_of(error);
    assert!(text.contains("还没计算过"), "{text}");
    assert!(!f.out("没算过.xlsx").exists());
    assert_eq!(f.export_logs().len(), 1);

    // 已作废的月份不能导出
    f.service
        .void_period(pay("2027-02"), "测试：作废月份（编造）")
        .expect("作废月份");
    let error = f
        .service
        .export_pay_slips(pay("2027-02"), f.out("已作废"))
        .expect_err("作废了就不能导出");
    let text = message_of(error);
    assert!(text.contains("已作废"), "{text}");
    assert_eq!(f.export_logs().len(), 1);

    // 已封账的月份照样能导出，数值和封账前一致
    let (before, _) = f.export("封账前");
    f.service
        .close_period(pay(MONTH), day(PAY_DATE), "测试封账说明（编造）")
        .expect("封账");
    let exported = f
        .service
        .export_pay_slips(pay(MONTH), f.out("封账后"))
        .expect("已封账的月份照样能导出");
    assert_eq!(exported.people, 3);
    let after = read(&f.out("封账后.xlsx"));
    assert_eq!(after.rows, before.rows, "封账前后导出的数值一样");
    assert_eq!(f.export_logs().len(), 3, "封账前、后两次导出都记了日志");
}

/// 一个人都没计发的月份不导出：写出一张空表没有意义。报错说明原因，不写文件、不记日志。
#[test]
fn a_month_with_nobody_paid_is_not_exported() {
    let f = Fixture::new("空月");
    let (people, _) = scenario(&f);
    for employee in [people.jia, people.yi, people.ding] {
        f.exclude(employee, OFF_SECONDMENT);
    }
    assert!(
        f.view().lines.iter().all(|line| !line.included),
        "四个人都不计发"
    );

    let error = f
        .service
        .export_pay_slips(pay(MONTH), f.out("空月"))
        .expect_err("没有人计发就不导出");
    let text = message_of(error);
    assert!(text.contains("没有计发的人"), "{text}");
    assert!(text.contains(MONTH), "错误里写明是哪个月：{text}");
    assert!(!f.out("空月.xlsx").exists(), "没有写文件");
    assert!(f.export_logs().is_empty(), "没有记日志");
}

/// 自己加的工资项目按属性归栏（版式只定了预置项目的位置）：勾"计入应发"的发放项、扣减项和自定义小计
/// 排进左栏"应发工资"之前；计入社保合计的扣减项排进左栏"社保合计"之前；其它扣款排进右栏"扣款合计"之前
/// （个税之后）；直接进出实发的发放项和手工输入项排进右栏"实发工资"之前（调整款项之前）；文字排在
/// "备注"之前。金额为空的不列、0.00 的照列、只有不计发的人填了数的不列；停用的项目编辑中的月份不列、
/// 已封账的月份照列。预置项目的位置不变由 `every_amount_matches_the_payroll_view` 逐格核对
/// （它的场景没有自定义项目，走的就是预置的那套位置）。
#[test]
fn custom_items_are_listed_in_their_anchor_slots() {
    let f = Fixture::new("自定义");
    let (people, records) = scenario(&f);

    // 每种去向各一个项目；登记先后就是显示顺序（同一种里按显示顺序排）
    let gross_earning = f.custom_item_with("交通补贴（编造）", PayItemKind::Earning, true, false);
    let gross_deduction =
        f.custom_item_with("工服押金扣款（编造）", PayItemKind::Deduction, true, false);
    let social_deduction = f.custom_item_with(
        "补充公积金个人（编造）",
        PayItemKind::Deduction,
        false,
        true,
    );
    let other_deduction =
        f.custom_item_with("水电费扣款（编造）", PayItemKind::Deduction, false, false);
    let input_manual = f.custom_item_with("年度补贴基数（编造）", PayItemKind::Input, false, false);
    let direct_earning = f.custom_item_with("节日加发（编造）", PayItemKind::Earning, false, false);
    // 小计不填数：小计一定列，没数时空格子占位
    let _subtotal = f.custom_item_with("补贴小计（编造）", PayItemKind::Subtotal, false, false);
    let text_item = f.custom_item_with("伙食说明（编造）", PayItemKind::Text, false, false);
    let zero_filled = f.custom_item_with("高原补贴（编造）", PayItemKind::Earning, true, false);
    let unused_later = f.custom_item_with("夜班津贴（编造）", PayItemKind::Earning, true, false);
    let stopped = f.custom_item_with("加班补贴（编造）", PayItemKind::Earning, true, false);

    // 甲名下各填一格：金额项填数、文字项填文字、小计不填（小计一定列，没数时空格子占位）
    f.manual(people.jia, &gross_earning, "88.00");
    f.manual(people.jia, &gross_deduction, "10.00");
    f.manual(people.jia, &social_deduction, "30.00");
    f.manual(people.jia, &other_deduction, "5.00");
    f.manual(people.jia, &input_manual, "55.00");
    f.manual(people.jia, &direct_earning, "66.00");
    f.manual_text(people.jia, &text_item, "按出差天数补贴（编造）");
    f.manual(people.jia, &stopped, "20.00");
    // 乙填一格 0.00：这一行照列；夜班津贴这会儿也有数（下面把乙关掉计发再验证）
    f.manual(people.yi, &zero_filled, "0.00");
    f.manual(people.yi, &unused_later, "3.00");
    f.deactivate(&stopped);

    let (sheet, count) = f.export("有自定义项目");
    assert_eq!(count, 3);
    let sections = parse_sections(&sheet);
    let jia = find_section(&sections, "T0001");
    let yi = find_section(&sections, "T0002");

    // 左栏里"应发工资"之前：预置的应发区项目位置不变，自己加的小计、发放项、扣减项按显示顺序排在它们后面
    let jia_left = left_labels(jia);
    let gross_at = position_of(&jia_left, "应发工资");
    assert_eq!(
        jia_left[..gross_at].to_vec(),
        vec![
            "固定工资",
            "预发绩效",
            "考勤扣款",
            "驻村补贴",
            "交通补贴（编造）",
            "工服押金扣款（编造）",
            "补贴小计（编造）"
        ],
        "应发工资之前：预置项目在前，自己加的按显示顺序排在后面（补贴小计登记在最后）"
    );

    // "社保合计"之前是计入社保合计的扣减项
    let social_at = position_of(&jia_left, "代扣代缴社保公积金合计");
    assert!(
        jia_left[gross_at..social_at].contains(&"补充公积金个人（编造）"),
        "社保合计之前有计入社保合计的扣减项：{:?}",
        &jia_left[gross_at..social_at]
    );

    // 右栏："扣款合计"之前（个税之后）是其它扣款
    let jia_right = right_labels(jia);
    let deduction_at = position_of(&jia_right, "扣款合计");
    assert_eq!(
        jia_right[deduction_at - 2..deduction_at].to_vec(),
        vec!["代扣个人所得税", "水电费扣款（编造）"],
        "其它扣款排在个税之后、扣款合计之前"
    );
    // "实发工资"之前先是手工输入项和直接进实发的发放项（按显示顺序）、再是三笔调整款项
    let net_at = position_of(&jia_right, "实发工资");
    let before_net = &jia_right[net_at - 5..net_at];
    assert_eq!(
        before_net[0], "年度补贴基数（编造）",
        "手工输入项排在调整款项之前"
    );
    assert_eq!(
        before_net[1], "节日加发（编造）",
        "直接进实发的发放项排在调整款项之前"
    );
    for (index, record) in records.iter().enumerate() {
        assert!(
            before_net[2 + index].contains(record.kind_label.as_str()),
            "第 {} 笔调整款项的名目「{}」里应当有种类「{}」",
            index,
            before_net[2 + index],
            record.kind_label
        );
    }
    // 文字项排在备注之前；备注是右栏最后一行
    assert_eq!(
        jia_right[jia_right.len() - 2..].to_vec(),
        vec!["伙食说明（编造）", "备注"],
        "文字项紧挨着备注之前"
    );

    // 金额为空的不列：甲没填的高原补贴不在甲的段里
    assert!(
        !jia_left.contains(&"高原补贴（编造）"),
        "甲没填的高原补贴不在甲的段里"
    );
    // 0.00 的照列：乙填了 0.00 的高原补贴在乙的段里（值是 0.00）
    let yi_left = left_labels(yi);
    let zero_at = position_of(&yi_left, "高原补贴（编造）");
    assert_eq!(yi.rows[zero_at][1], Value::Number(0.0), "填了 0.00 的照列");
    assert!(
        !yi_left.contains(&"加班补贴（编造）"),
        "停用的项目编辑中不列（甲填了数也不列）：乙的段里同样没有"
    );

    // 把乙关掉计发：他名下的高原补贴、夜班津贴只剩不计发的人有数，不算用到
    f.exclude(people.yi, OFF_SECONDMENT);
    let (sheet_without, count_without) = f.export("乙不计发");
    assert_eq!(count_without, 2);
    let text_without = sheet_text(&sheet_without);
    assert!(
        !text_without.contains("高原补贴"),
        "不计发的人填的数不算用到"
    );
    assert!(
        !text_without.contains("夜班津贴"),
        "不计发的人填的数不算用到"
    );
    // 乙原样回来，继续核对封账后的样子
    f.service
        .set_included(pay(MONTH), people.yi, true, "", "")
        .expect("恢复计发");

    // 已封账的月份照列（停用的也列），数值和封账前一致
    f.service
        .close_period(pay(MONTH), day(PAY_DATE), "测试：封账核对归栏（编造）")
        .expect("封账");
    let exported = f
        .service
        .export_pay_slips(pay(MONTH), f.out("封账后有自定义项目"))
        .expect("已封账的月份照样能导出");
    assert_eq!(exported.people, 3);
    let closed = read(&f.out("封账后有自定义项目.xlsx"));
    let closed_sections = parse_sections(&closed);
    let closed_jia = find_section(&closed_sections, "T0001");
    let closed_left = left_labels(closed_jia);
    let stopped_at = closed_left
        .iter()
        .position(|label| *label == "加班补贴（编造）")
        .expect("已封账的月份停用的项目照列");
    assert_eq!(
        closed_left[stopped_at + 1],
        "应发工资",
        "停用的项目还排在应发工资之前"
    );
    assert_eq!(
        closed_jia.rows[stopped_at][1],
        Value::Number(20.0),
        "停用的项目的数照列"
    );
}

/// 找一个名目在栏里的位置（从上往下第一处）；找不到就失败。
fn position_of(labels: &[&str], label: &str) -> usize {
    labels
        .iter()
        .position(|found| *found == label)
        .unwrap_or_else(|| panic!("栏里没有「{label}」这一行：{labels:?}"))
}

/// 一段里左栏的名目（按行序）；空的当空串。
fn left_labels(section: &Section) -> Vec<&str> {
    section
        .rows
        .iter()
        .map(|row| match &row[0] {
            Value::Text(text) => text.as_str(),
            _ => "",
        })
        .collect()
}

/// 一段里右栏的名目（按行序）；空的当空串。
fn right_labels(section: &Section) -> Vec<&str> {
    section
        .rows
        .iter()
        .map(|row| match &row[2] {
            Value::Text(text) => text.as_str(),
            _ => "",
        })
        .collect()
}

/// 整份工作簿的全部文字。
fn sheet_text(sheet: &Sheet) -> String {
    sheet
        .rows
        .iter()
        .flat_map(|row| row.iter())
        .map(|cell| match cell {
            Value::Text(text) => text.clone(),
            _ => String::new(),
        })
        .collect()
}
