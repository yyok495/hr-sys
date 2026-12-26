//! WP17 的验收：封账、发放日期更正、快照复算的用例（`hr_app::pay::closing`）——封账前的九条检查、确认框的本月 / 上个月
//! 合计和变化、封账本身（写结果 → 写快照 → 改状态）、封账后改不了、更正实际发放日期留痕不改金额、拿快照复算
//! （二期开发方案 3.6；存储与服务分册 4.8）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例。员工档案、薪酬标准、参数用 `hr-storage` 的仓储函数直接写进同一个
//! 数据文件（编造的数据），月份走 WP10 的 `create_period`、`set_included`、`set_negative_note`、`void_period`，计算和改手工项
//! 走 WP11 的 `calculate_payroll`、`set_entries`、`clear_override`，录入扣缴端税额和按扣缴端的数改 R 走 WP16 的
//! `set_agent_tax`、`apply_agent_tax`，改薪酬标准、作废薪酬标准和参数走 WP12、WP14 的用例。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，期望值写成 `yuan("…")`
//! 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。几个期望值是照着默认参数手算的
//! （年薪 180,000.00：固定工资 = 180,000 × 0.40 ÷ 12 = 6,000.00，预发绩效 = 180,000 × 0.60 × 0.30 ÷ 12 = 2,700.00，
//! 应发 8,700.00；本纳税年度第一期的税 =（8,700 − 5,000）× 3% = 111.00；工会经费 = 税后 8,589.00 取整到十元 8,590.00 × 0.5%
//! = 42.95 → 到元 43.00，实发 8,546.00；考勤扣款 10,000.00 的人应发 −1,300.00、税 0、税后为负不收工会经费（使用者
//! 2026-12-26 定"负数时按 0"），实发 −1,300.00）。每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属目录），测完清理。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::closing::{
    APPENDIX_FROM, APPENDIX_PAY_DATE_CORRECTED, APPENDIX_TAX_PERIOD_FROM, APPENDIX_TAX_PERIOD_TO,
    APPENDIX_TO, AppendixEntry, FIELD_CLOSE,
};
use hr_app::pay::tax_check::AgentTaxSource;
use hr_app::pay::view::{
    AdjustmentTemplate, CloseCheck, EntryChange, EntrySource, MonthTotals, PayLineView,
    PayrollView, TotalChangeRow,
};
use hr_app::{AppError, HrService};
use hr_domain::DomainError;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, EntryOrigin, PayItem, PayMember, PayMonth, PayPeriod, PayRule, PayRuleId,
    PaySnapshot, PeriodStatus, SalaryStandard, SalaryStandardId, StandardSource, TaxMethod,
    TaxPeriod,
};
use hr_domain::pay_rule;
use hr_domain::payroll_run::PayLineResult;
use hr_domain::snapshot;
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 「不计发原因」里"借调"的编码（预置的取值）。
const OFF_SECONDMENT: &str = "secondment";
/// 测试里作废月份、薪酬标准、参数的原因（编造）。
const VOID_REASON: &str = "测试：编造的作废原因";

/// 本月：2027-01 工资表，2027-02-10 发放，税款所属期 2027-02（本纳税年度第一期）。
const MONTH: &str = "2027-01";
const MONTH_PAY_DATE: &str = "2027-02-10";
const MONTH_TAX_PERIOD: &str = "2027-02";
/// 上个月：2026-12 工资表，2027-01-10 发放，税款所属期 2027-01。
const LAST_MONTH: &str = "2026-12";
const LAST_MONTH_PAY_DATE: &str = "2027-01-10";
const LAST_MONTH_TAX_PERIOD: &str = "2027-01";

const NOT_CALCULATED: &str = "还没有计算过，请先点「计算」";
const STALE_RESULT: &str = "计算之后又改了薪酬标准、扣除记录或参数，结果不是最新的，请重新计算";
const NO_AGENT_TAX: &str = "没有录入扣缴端税额；确实拿不到的，封账时在说明里写明原因";
const NEGATIVE_PREFIX: &str = "的实发工资为负（";
const NEGATIVE_SUFFIX: &str =
    " 元）：请填手工处理的说明，或记成欠扣、下个月做一笔不计税的补扣，之后再封账";

/// 给编造的身份证号编流水号，保证两个人不一样。
static ID_SEQUENCE: AtomicU32 = AtomicU32::new(1);

/// 以元为单位的金额换成整数"分"（`6,000.00` → 600000）。
fn yuan(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

fn pay(text: &str) -> PayMonth {
    PayMonth::parse(text).expect("测试工资月份有效")
}

fn tp(text: &str) -> TaxPeriod {
    TaxPeriod::parse(text).expect("测试税款所属期有效")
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

/// 用例按字段报回的问题（`Issues`）里的全部错误。
fn issues_of(error: AppError) -> Vec<DomainError> {
    match error {
        AppError::Issues(issues) => issues.errors,
        other => panic!("应当是按字段报回的问题，实际是 {other:?}"),
    }
}

/// 拦住封账的各条原因的文字，按顺序。
fn texts_of(errors: &[DomainError]) -> Vec<String> {
    errors.iter().map(|error| error.message.clone()).collect()
}

/// 哪一条原因里带着这句话；没有就报出全部原因。
fn blocker_index(texts: &[String], needle: &str) -> usize {
    texts
        .iter()
        .position(|text| text.contains(needle))
        .unwrap_or_else(|| panic!("拦住的原因里没有「{needle}」，实际是 {texts:#?}"))
}

/// 合计和变化里某个项目的那一行。
fn change<'a>(rows: &'a [TotalChangeRow], code: &str) -> &'a TotalChangeRow {
    rows.iter()
        .find(|row| row.item_code == code)
        .unwrap_or_else(|| panic!("合计和变化里没有 {code} 这一行"))
}

/// 页面数据里某个人的那一行。
fn line_of(view: &PayrollView, employee: EmployeeId) -> &PayLineView {
    view.lines
        .iter()
        .find(|line| line.employee_id == employee)
        .unwrap_or_else(|| panic!("页面数据里没有员工编号 {}", employee.0))
}

/// 页面数据里某人某一项目的生效金额。
fn amount(view: &PayrollView, employee: EmployeeId, code: &str) -> Option<i64> {
    line_of(view, employee).amounts.get(code).copied().flatten()
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_closing_{tag}_{}",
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
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 一个打开着的服务和它的数据目录。测试数据直接写进同一个数据文件，用例走服务层。
// 字段按这个顺序声明：Rust 按声明顺序释放字段，服务（连同它打开的连接）先关掉，临时目录才删得掉（Windows 上文件被占用着删不了）。
struct Fixture {
    service: Arc<HrService>,
    _dir: TempDir,
}

impl Fixture {
    /// 用服务打开（第一次打开会预置字典、工资项目），操作人是 [`BY`]。
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let (service, _) = HrService::open(dir.path(), BY).expect("打开数据文件");
        Self { service, _dir: dir }
    }

    /// 另开一个到同一个数据文件的连接，交给仓储函数写测试数据或读库核对；用完就关掉，
    /// 不在服务层做事的时候占着它。
    fn raw<T>(&self, work: impl FnOnce(&Connection) -> T) -> T {
        let conn = Connection::open(self.service.database_path()).expect("直接打开数据文件");
        conn.pragma_update(None, "foreign_keys", "ON")
            .expect("打开外键检查");
        work(&conn)
    }

    /// 登记一个在岗的人：最初入职日期和进入本公司时间都是 2015-07-01，没有部门。身份证号用不存在的地址码，全部编造。
    fn on_duty(&self, employee_no: &str, name: &str) -> EmployeeId {
        let sequence = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.raw(|conn| {
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: format!("00000020150701{sequence:04}"),
                company_entry_date: Some(day("2015-07-01")),
                first_entry_date: Some(day("2015-07-01")),
                employment_status: codes::status::ON_DUTY.to_string(),
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
    }

    /// 登记一段年薪制的薪酬标准，年度薪酬 `annual`（以元给，如 `180,000.00`），从 2026-01 起一直有效。
    fn standard_of(&self, employee: EmployeeId, annual: &str) -> SalaryStandardId {
        self.raw(|conn| {
            let mut standard = SalaryStandard {
                id: SalaryStandardId(0),
                employee_id: employee,
                method: hr_domain::pay_model::PayMethod::Annual,
                effective_from: hr_domain::dates::YearMonth::parse("2026-01")
                    .expect("测试年月有效"),
                effective_to: None,
                amount_cents: yuan(annual),
                source: StandardSource::Manual,
                note: String::new(),
                voided: false,
            };
            repo::pay::insert_salary_standard(conn, &mut standard, AT, BY).expect("写薪酬标准");
            standard.id
        })
    }

    /// 登记一段年薪制的薪酬标准，年度薪酬 180,000.00，从 2026-01 起一直有效（固定工资 6,000.00 + 预发绩效 2,700.00 =
    /// 应发 8,700.00）。
    fn standard(&self, employee: EmployeeId) -> SalaryStandardId {
        self.standard_of(employee, "180,000.00")
    }

    /// 把计算要用的参数按参考值各登一版（没有参考值的不登），`skipped` 里的键不登。
    fn seed_rules_except(&self, skipped: &[&str]) {
        self.raw(|conn| {
            for spec in pay_rule::RULES {
                if let Some(value) = pay_rule::default_value(spec.key)
                    && !value.is_empty()
                    && !skipped.contains(&spec.key)
                {
                    let mut rule = PayRule {
                        id: PayRuleId(0),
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
        });
    }

    /// 新建一个月份（不计算）；税款所属期给了就用给的，没给按计划发放日期带出。
    fn create(&self, month: &str, pay_date: &str, tax_period: Option<&str>) -> PayPeriod {
        self.service
            .create_period(pay(month), day(pay_date), tax_period.map(tp))
            .expect("新建工资月份")
    }

    /// 新建一个月份并算一遍。
    fn create_calculated(&self, month: &str, pay_date: &str, tax_period: Option<&str>) {
        self.create(month, pay_date, tax_period);
        self.calculate(month);
    }

    fn calculate(&self, month: &str) {
        self.service.calculate_payroll(pay(month)).expect("计算");
    }

    /// 某个月份记录的现值。
    fn period(&self, month: &str) -> PayPeriod {
        self.raw(|conn| {
            repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了")
        })
    }

    /// 某个工资项目。
    fn item(&self, code: &str) -> PayItem {
        self.raw(|conn| {
            repo::pay::pay_items(conn)
                .expect("读工资项目")
                .into_iter()
                .find(|item| item.code == code)
                .unwrap_or_else(|| panic!("没有工资项目 {code}"))
        })
    }

    /// 某个月全部的格：编号 →（金额，系统数，来源）。更正发放日期前后各取一份，比"一个数都没动"。
    fn cells(&self, month: &str) -> BTreeMap<i64, (Option<i64>, Option<i64>, EntryOrigin)> {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            repo::pay::pay_entries(conn, period.id)
                .expect("读格子")
                .into_iter()
                .map(|entry| {
                    (
                        entry.id.0,
                        (entry.amount_cents, entry.system_cents, entry.origin),
                    )
                })
                .collect()
        })
    }

    /// 某个月份记录的修改时间（库里 `pay_period.updated_at`；`PayPeriod` 结构里没有这一栏，直接读表）。
    fn period_updated_at(&self, month: &str) -> String {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            conn.query_row(
                "SELECT updated_at FROM pay_period WHERE id = ?1",
                [period.id.0],
                |row| row.get::<_, String>(0),
            )
            .expect("读修改时间")
        })
    }

    /// 某个月封账前的检查（走服务层；当没有封账说明看）。
    fn check(&self, month: &str) -> CloseCheck {
        self.service
            .close_check(pay(month))
            .expect("取封账前的检查")
    }

    /// 把某个计发的人的系统数原样录成扣缴端税额（录入之后这一行的差额是 0）。
    fn enter_system_number(&self, month: &str, employee: EmployeeId) {
        let system = self
            .service
            .tax_check(pay(month))
            .expect("取税额核对的数据")
            .rows
            .into_iter()
            .find(|row| row.employee_id == employee)
            .expect("核对表里有这个人")
            .system_cents
            .expect("算过了，有系统数");
        self.service
            .set_agent_tax(pay(month), &[(employee, system)], AgentTaxSource::Typed)
            .expect("录入扣缴端税额");
    }

    /// 给每个人录系统数。
    fn enter_system_numbers(&self, month: &str, employees: &[EmployeeId]) {
        for employee in employees {
            self.enter_system_number(month, *employee);
        }
    }

    /// 录入扣缴端税额（手工录入）：`figures` 是（人，以元给的税额）。
    fn enter(&self, month: &str, figures: &[(EmployeeId, &str)]) {
        let rows: Vec<(EmployeeId, i64)> = figures
            .iter()
            .map(|(employee, cents)| (*employee, yuan(cents)))
            .collect();
        self.service
            .set_agent_tax(pay(month), &rows, AgentTaxSource::Typed)
            .expect("录入扣缴端税额");
    }

    /// 改一格手工项（金额以元给，带千分位也行）；保存后服务层自动重算。
    fn manual(&self, month: &str, employee: EmployeeId, code: &str, amount: &str) {
        self.service
            .set_entries(
                pay(month),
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

    /// 填一格文字项（备注）。
    fn remark(&self, month: &str, employee: EmployeeId, text: &str) {
        self.service
            .set_entries(
                pay(month),
                &[EntryChange {
                    employee,
                    item_code: pay_item::REMARK.to_string(),
                    amount_text: None,
                    text: Some(text.to_string()),
                }],
                EntrySource::Single,
            )
            .expect("填备注");
    }

    /// 把某人本月的计发关掉（原因：借调）。
    fn not_paid(&self, month: &str, employee: EmployeeId) {
        self.service
            .set_included(
                pay(month),
                employee,
                false,
                OFF_SECONDMENT,
                "借调到外单位（编造）",
            )
            .expect("关掉计发");
    }

    /// 某个月的全部快照。
    fn snapshots(&self, month: &str) -> Vec<PaySnapshot> {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            repo::pay::pay_snapshots(conn, period.id).expect("读快照")
        })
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

    /// 操作日志的总条数。
    fn audit_count(&self) -> usize {
        self.raw(|conn| {
            repo::system::audit_log(conn, None, 100_000)
                .expect("读操作日志")
                .len()
        })
    }

    /// 某个月的页面数据（走服务层）。
    fn view(&self, month: &str) -> PayrollView {
        self.service.payroll(pay(month)).expect("取页面数据")
    }
}

// ---------- 场景 ----------

/// 参数按参考值（`skipped` 里的键不登）；每个人都登记成在岗、年薪制 180,000.00。返回每个人的编号，顺序同 `names`。
fn people_except(f: &Fixture, names: &[(&str, &str)], skipped: &[&str]) -> Vec<EmployeeId> {
    f.seed_rules_except(skipped);
    names
        .iter()
        .map(|(employee_no, name)| {
            let employee = f.on_duty(employee_no, name);
            f.standard(employee);
            employee
        })
        .collect()
}

/// 参数按参考值；每个人都登记成在岗、年薪制 180,000.00。返回每个人的编号，顺序同 `names`。
fn people(f: &Fixture, names: &[(&str, &str)]) -> Vec<EmployeeId> {
    people_except(f, names, &[])
}

/// 参数按参考值；每个人都登记成在岗、年薪制，年度薪酬 `annual`（以元给）。返回每个人的编号，顺序同 `names`。
fn people_earning(f: &Fixture, names: &[(&str, &str)], annual: &str) -> Vec<EmployeeId> {
    f.seed_rules_except(&[]);
    names
        .iter()
        .map(|(employee_no, name)| {
            let employee = f.on_duty(employee_no, name);
            f.standard_of(employee, annual);
            employee
        })
        .collect()
}

/// 一个月的场景：2027-01 工资表（2027-02-10 发放，税款所属期 2027-02，本纳税年度第一期），算过一遍，每个计发的人
/// 都录了扣缴端税额（等于系统数，R 都是 111.00）——封账前的九条都过得去。返回每个人的编号，顺序同 `names`。
fn ready(f: &Fixture, names: &[(&str, &str)]) -> Vec<EmployeeId> {
    let ids = people(f, names);
    f.create_calculated(MONTH, MONTH_PAY_DATE, None);
    for id in &ids {
        f.enter_system_number(MONTH, *id);
    }
    assert!(f.check(MONTH).blockers.is_empty(), "场景本身没有拦住的原因");
    ids
}

/// 连续两个月的场景：2026-12 工资表（2027-01-10 发放，税款所属期 2027-01）和 2027-01 工资表（2027-02-10 发放，
/// 税款所属期 2027-02），都算过一遍。返回每个人的编号，顺序同 `names`。
fn two_months(f: &Fixture, names: &[(&str, &str)]) -> Vec<EmployeeId> {
    let ids = people(f, names);
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE, None);
    f.create_calculated(MONTH, MONTH_PAY_DATE, None);
    ids
}

/// 三个测试用的人。
const THREE: &[(&str, &str)] = &[
    ("T0001", "测试甲"),
    ("T0002", "测试乙"),
    ("T0003", "测试丙"),
];

// ---------- 拦住的原因 ①：没算过 ----------

/// 没算过的月份拦住："还没有计算过"，结果不是最新的。这时不做干跑：没有人算不出来、没有税额差异这类原因，
/// 阈值也没有（`None`），`notable` 全是 `false`；"没有扣缴端税额"和封账的先后照查。每条原因的 `field` 都是 `close`。
#[test]
fn a_month_that_was_never_calculated_is_blocked() {
    let f = Fixture::new("never_calculated");
    people(&f, THREE);
    f.create(MONTH, MONTH_PAY_DATE, None);

    let check = f.check(MONTH);
    let texts = texts_of(&check.blockers);
    assert_eq!(
        texts,
        [NOT_CALCULATED.to_string(), format!("有 3 人{NO_AGENT_TAX}"),]
    );
    assert!(
        check
            .blockers
            .iter()
            .all(|error| error.field == Some(FIELD_CLOSE))
    );
    assert!(check.needs_recalc);
    assert!(check.tax_diffs.is_empty());
    assert_eq!(check.without_agent_tax, 3);
    assert!(check.negative_rows.is_empty());
    assert_eq!(check.change_threshold, None, "没算过没有做 resolve");
    assert!(check.changes.iter().all(|row| !row.notable));
    assert!(check.must_close_first.is_empty());
    // 没算过时公式格是空的：合计里只有手工项，这里什么都没有
    assert!(check.this_month.totals.is_empty());
    assert_eq!(
        (
            check.this_month.member_count,
            check.this_month.included_count
        ),
        (3, 3)
    );

    // 算一遍、录上扣缴端税额之后就没有拦住的原因了（计算、录入走 WP11、WP16 的用例）
    f.calculate(MONTH);
    let employees = f.raw(|conn| {
        repo::employee::employees(conn, &hr_storage::repo::employee::EmployeeQuery::default())
            .expect("读员工")
            .into_iter()
            .map(|employee| employee.id)
            .collect::<Vec<EmployeeId>>()
    });
    f.enter_system_numbers(MONTH, &employees);
    let check = f.check(MONTH);
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    assert!(!check.needs_recalc);
    assert_eq!(check.change_threshold.as_deref(), Some("10.0%"));
    assert_eq!(
        change(&check.changes, pay_item::GROSS_PAY).this_cents,
        yuan("26,100.00")
    );
}

// ---------- 拦住的原因 ②：算完又改了输入 ----------

/// 算完之后改了薪酬标准：拦住"结果不是最新的"，重新计算之后这一条消失。
#[test]
fn changing_an_input_after_calculating_is_blocked() {
    let f = Fixture::new("stale");
    let ids = ready(&f, THREE);

    // 走 WP12 的用例把甲的年度薪酬改成 200,000.00（保存不重算："计算"按钮留给薪酬标准改了之后）
    let mut standard = f
        .service
        .salary_standards(Some(ids[0]))
        .expect("取薪酬标准")
        .into_iter()
        .find(|row| row.standard.employee_id == ids[0])
        .expect("有甲的标准")
        .standard;
    standard.amount_cents = yuan("200,000.00");
    f.service
        .save_salary_standard(&mut standard)
        .expect("改薪酬标准");

    let check = f.check(MONTH);
    let texts = texts_of(&check.blockers);
    assert_eq!(texts, [STALE_RESULT.to_string()]);
    assert!(check.needs_recalc);
    assert_eq!(check.change_threshold.as_deref(), Some("10.0%"));

    f.calculate(MONTH);
    // 重算之后甲的 R 变了，录过的扣缴端数成了差异：录入新的系统数，原因就全清了
    f.enter_system_number(MONTH, ids[0]);
    let check = f.check(MONTH);
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    assert!(!check.needs_recalc);
}

// ---------- 拦住的原因 ③：有人算不出来 ----------

/// 有人算不出来（薪酬标准被作废了）：每人一条原因，前面带着"某（工号）"；他的公式格该写空，结果同时不是最新的。
#[test]
fn a_person_who_cannot_be_computed_blocks_closing() {
    let f = Fixture::new("problems");
    let ids = ready(&f, THREE);
    let standard = f
        .service
        .salary_standards(Some(ids[1]))
        .expect("取薪酬标准")
        .into_iter()
        .find(|row| row.standard.employee_id == ids[1])
        .expect("有乙的标准")
        .standard;
    f.service
        .void_salary_standard(standard.id, VOID_REASON)
        .expect("作废薪酬标准");

    let check = f.check(MONTH);
    let texts = texts_of(&check.blockers);
    assert_eq!(texts[0], STALE_RESULT, "先说结果不是最新的");
    let index = blocker_index(&texts, "测试乙（T0002）：没有现行有效的薪酬标准");
    assert_eq!(check.blockers[index].field, Some(FIELD_CLOSE));
    assert!(check.needs_recalc);
    assert!(check.tax_diffs.is_empty(), "算不出来的人没有 R，比不出差额");
    assert!(
        !texts
            .iter()
            .any(|text| text.contains("测试甲") || text.contains("测试丙")),
        "别人算得出来：{texts:#?}"
    );
    assert_eq!(texts.len(), 2, "{texts:#?}");
}

// ---------- 拦住的原因 ④：税额核对有未处理的差异 ----------

/// 税额核对里差额不为 0 的行每人一条原因，说清系统数、扣缴端数和怎么处理；`tax_diffs` 是这些行。
/// 先补录、重算，仍有差异的按扣缴端的数改 R，之后这一条消失。
#[test]
fn an_unresolved_tax_difference_blocks_closing() {
    let f = Fixture::new("tax_diff");
    let ids = people(&f, THREE);
    f.create_calculated(MONTH, MONTH_PAY_DATE, None);
    f.enter(MONTH, &[(ids[0], "100.00")]);

    let check = f.check(MONTH);
    let texts = texts_of(&check.blockers);
    let index = blocker_index(
        &texts,
        "测试甲（T0001）的个税和扣缴端相差 11.00 元（系统 111.00，扣缴端 100.00）：先补录扣除等输入并重算，仍有差异的用「按扣缴端的数改 R」",
    );
    assert_eq!(check.blockers[index].field, Some(FIELD_CLOSE));
    assert_eq!(check.tax_diffs.len(), 1);
    assert_eq!(check.tax_diffs[0].employee_id, ids[0]);
    assert_eq!(check.tax_diffs[0].diff_cents, Some(yuan("-11.00")));
    assert_eq!(check.tax_diffs[0].system_cents, Some(yuan("111.00")));
    assert_eq!(check.tax_diffs[0].agent_cents, Some(yuan("100.00")));
    blocker_index(&texts, &format!("有 2 人{NO_AGENT_TAX}"));
    assert_eq!(texts.len(), 2, "{texts:#?}");
    assert!(!check.needs_recalc, "录入扣缴端数不改金额");

    // 仍有差异：按扣缴端的数改 R；乙、丙录系统数。之后两条都没有了
    assert_eq!(
        f.service
            .apply_agent_tax(pay(MONTH), &[ids[0]])
            .expect("按扣缴端的数改 R"),
        1
    );
    f.enter_system_numbers(MONTH, &ids[1..]);
    let check = f.check(MONTH);
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    assert!(check.tax_diffs.is_empty());
}

// ---------- 拦住的原因 ⑤：本期最后一笔里没有扣缴端税额 ----------

/// 本期最后一笔里有人没录扣缴端税额：拦住，文字写明"封账时在说明里写原因"。说明非空时这一条不算拦住的原因
/// （`close_check` 自己看不到说明，照样列）。
#[test]
fn missing_agent_tax_blocks_unless_the_note_says_why() {
    let f = Fixture::new("no_agent_tax");
    people(&f, THREE);
    f.create_calculated(MONTH, MONTH_PAY_DATE, None);

    let check = f.check(MONTH);
    let texts = texts_of(&check.blockers);
    assert_eq!(texts, [format!("有 3 人{NO_AGENT_TAX}")]);
    assert_eq!(check.without_agent_tax, 3);
    assert!(!check.needs_recalc);

    // 没有说明：封账被拒，什么都不写
    let before = f.audit_count();
    let error = f
        .service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect_err("没录税额又没写说明，封不了");
    assert_eq!(texts_of(&issues_of(error)), texts);
    assert_eq!(f.period(MONTH).status, PeriodStatus::Open);
    assert!(f.snapshots(MONTH).is_empty());
    assert_eq!(f.audit_count(), before, "被拒不记日志");

    // 写了说明：可以封账，说明去掉两头的空白记在月份上，日志里带着它
    let report = f
        .service
        .close_period(
            pay(MONTH),
            day(MONTH_PAY_DATE),
            "  扣缴端的数据还没拿到（编造）  ",
        )
        .expect("写了说明就能封账");
    assert_eq!(report.member_count, 3);
    assert_eq!(f.snapshots(MONTH).len(), 3);
    let period = f.period(MONTH);
    assert_eq!(period.status, PeriodStatus::Closed);
    assert_eq!(period.close_note, "扣缴端的数据还没拿到（编造）");
    assert_eq!(
        f.audit(codes::audit::CLOSE_PERIOD, codes::entity::PAY_PERIOD)[0].summary,
        format!(
            "封账 {MONTH}：共 3 人（计发 3 人）；计划发放日期 {MONTH_PAY_DATE}；封账说明：扣缴端的数据还没拿到（编造）"
        )
    );
}

/// 同一税款所属期两份工资表：前一笔不是这一期的最后一笔，不查"没有扣缴端税额"，不用写说明就能封账；
/// 后一笔这时不查、`without_agent_tax` 是 0。
#[test]
fn the_earlier_payment_of_a_tax_period_does_not_need_agent_tax() {
    let f = Fixture::new("not_last");
    people(&f, THREE);
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE, None);
    f.create_calculated(MONTH, "2027-01-25", Some(LAST_MONTH_TAX_PERIOD));

    let check = f.check(LAST_MONTH);
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    assert_eq!(check.without_agent_tax, 0, "后面还有同期的月份：不查");
    f.service
        .close_period(pay(LAST_MONTH), day(LAST_MONTH_PAY_DATE), "")
        .expect("不是最后一笔，不用写说明");
    assert_eq!(f.period(LAST_MONTH).status, PeriodStatus::Closed);
}

// ---------- 拦住的原因 ⑥：实发为负又没填说明 ----------

/// 实发为负又没填说明：每人一条原因，带着负的实发；填了处理说明这一条消失，`negative_rows` 里照旧列着这一行
/// （填没填说明的都在，供确认框显示）。
#[test]
fn a_negative_net_without_a_note_blocks_closing() {
    let f = Fixture::new("negative");
    let ids = ready(&f, THREE);
    // 甲的考勤扣款 10,000.00：应发 −1,300.00、税 0、税后为负不收工会经费、实发 −1,300.00
    f.manual(MONTH, ids[0], pay_item::ATTENDANCE_DEDUCTION, "10,000.00");
    let net = amount(&f.view(MONTH), ids[0], pay_item::NET_PAY).expect("有实发");
    assert_eq!(net, yuan("-1,300.00"));
    // 改手工项会重算：甲的 R 变成 0，录过的扣缴端数（111.00）成了差异——录成 0，只留"实发为负"这一条原因
    f.enter(MONTH, &[(ids[0], "0.00")]);

    let check = f.check(MONTH);
    let texts = texts_of(&check.blockers);
    let index = blocker_index(
        &texts,
        &format!("测试甲（T0001）{NEGATIVE_PREFIX}−1,300.00{NEGATIVE_SUFFIX}"),
    );
    assert_eq!(check.blockers[index].field, Some(FIELD_CLOSE));
    assert_eq!(texts.len(), 1, "{texts:#?}");
    assert_eq!(check.negative_rows.len(), 1);
    assert_eq!(check.negative_rows[0].employee, ids[0]);
    assert_eq!(check.negative_rows[0].net_cents, Some(net));
    assert_eq!(check.negative_rows[0].negative_note, "");
    assert!(!check.needs_recalc, "改手工项时已经重算过");

    f.service
        .set_negative_note(pay(MONTH), ids[0], "本月补缴扣款，差额记欠扣下月补（编造）")
        .expect("填处理说明");
    let check = f.check(MONTH);
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    assert_eq!(check.negative_rows.len(), 1, "填了说明的行照旧列出来");
    assert_eq!(
        check.negative_rows[0].negative_note,
        "本月补缴扣款，差额记欠扣下月补（编造）"
    );
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("填了说明就能封账");
}

// ---------- 拦住的原因 ⑦ ⑧：封账的先后 ----------

/// 同一税款所属期里工资月份在前的月份还没封账：拦住，`must_close_first` 里是那几个月；封了它之后这一条消失。
/// 已作废的月份不算。
#[test]
fn an_earlier_month_of_the_same_tax_period_must_be_closed_first() {
    let f = Fixture::new("same_period_order");
    let ids = people(&f, THREE);
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE, None);
    f.create_calculated(MONTH, "2027-01-25", Some(LAST_MONTH_TAX_PERIOD));
    f.enter_system_numbers(MONTH, &ids);

    let check = f.check(MONTH);
    let texts = texts_of(&check.blockers);
    let index = blocker_index(
        &texts,
        "和本月同一个税款所属期的 2026-12 还没有封账，同期的几笔要合并计算，请先封账它",
    );
    assert_eq!(check.blockers[index].field, Some(FIELD_CLOSE));
    assert_eq!(texts.len(), 1, "{texts:#?}");
    assert_eq!(check.must_close_first, [pay(LAST_MONTH)]);
    let error = f
        .service
        .close_period(pay(MONTH), day("2027-01-25"), "")
        .expect_err("同期的前一笔没封账");
    assert_eq!(texts_of(&issues_of(error)), texts);
    assert_eq!(f.period(MONTH).status, PeriodStatus::Open);
    assert!(f.snapshots(MONTH).is_empty());

    // 封了前一笔之后：这一条消失、must_close_first 清空。本月这一期合起来的数变了（前一笔成了同期的前一笔，
    // 第二笔的税 = 372.00 − 111.00 = 261.00），库里存的还是旧数：结果不是最新的，税额核对也跟着对不上；
    // 重新计算、重录扣缴端税额之后才没有原因
    f.service
        .close_period(pay(LAST_MONTH), day(LAST_MONTH_PAY_DATE), "")
        .expect("前一笔不是最后一笔，不用说明就能封");
    let check = f.check(MONTH);
    assert!(check.must_close_first.is_empty());
    let texts = texts_of(&check.blockers);
    assert!(
        !texts.iter().any(|text| text.contains("同一个税款所属期")),
        "{texts:#?}"
    );
    assert_eq!(texts[0], STALE_RESULT);
    assert_eq!(
        texts.len(),
        4,
        "结果不是最新的，加上三个人的税额差异：{texts:#?}"
    );
    assert!(
        texts[1..]
            .iter()
            .all(|text| text.contains("相差 111.00 元（系统 222.00，扣缴端 111.00）"))
    );
    f.calculate(MONTH);
    f.enter_system_numbers(MONTH, &ids);
    let check = f.check(MONTH);
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);

    // 已作废的前一笔不算
    let f = Fixture::new("same_period_order_voided");
    let ids = people(&f, THREE);
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE, None);
    f.create_calculated(MONTH, "2027-01-25", Some(LAST_MONTH_TAX_PERIOD));
    f.enter_system_numbers(MONTH, &ids);
    f.service
        .void_period(pay(LAST_MONTH), VOID_REASON)
        .expect("作废前一笔");
    let check = f.check(MONTH);
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    assert!(check.must_close_first.is_empty());
}

/// 本纳税年度里税款所属期在前的月份还在编辑中：每个月份一条原因，`must_close_first` 是那几个月（工资月份从小到大）。
/// 已作废的月份不算，上一个纳税年度的不算。
#[test]
fn open_months_of_earlier_tax_periods_of_the_same_tax_year_must_be_closed_first() {
    let f = Fixture::new("tax_period_order");
    let ids = people(&f, THREE);
    f.create_calculated("2026-11", "2026-12-10", None);
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE, None);
    f.create_calculated(MONTH, MONTH_PAY_DATE, None);
    f.create_calculated("2027-02", "2027-03-10", None);
    f.service
        .void_period(pay("2026-11"), VOID_REASON)
        .expect("作废上一年度的月份");
    f.enter_system_numbers("2027-02", &ids);

    let check = f.check("2027-02");
    let texts = texts_of(&check.blockers);
    blocker_index(
        &texts,
        "2026 年 12 月（税款所属期 2027-01）还没有封账，个税按税款所属期先后累计，请先封账它",
    );
    blocker_index(
        &texts,
        "2027 年 1 月（税款所属期 2027-02）还没有封账，个税按税款所属期先后累计，请先封账它",
    );
    assert_eq!(texts.len(), 2, "{texts:#?}");
    assert!(
        check
            .blockers
            .iter()
            .all(|error| error.field == Some(FIELD_CLOSE))
    );
    assert_eq!(
        check.must_close_first,
        [pay(LAST_MONTH), pay(MONTH)],
        "工资月份从小到大"
    );
    assert!(
        !texts.iter().any(|text| text.contains("2026 年 11 月")),
        "已作废的月份不算：{texts:#?}"
    );

    // 跨年那一期不拦：2026-11 工资表（税款所属期 2026-12）排在 2027-01（税款所属期 2027-02，新一年第一期）之前，
    // 但不在同一个纳税年度，累计本来就不相干
    let f = Fixture::new("tax_period_order_cross_year");
    let ids = people(&f, THREE);
    f.create_calculated("2026-11", "2026-12-10", None);
    f.create_calculated(MONTH, MONTH_PAY_DATE, None);
    f.enter_system_numbers(MONTH, &ids);
    let check = f.check(MONTH);
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    assert!(check.must_close_first.is_empty());
}

/// 已封账月份的税款所属期排到本期之后，只可能是封账之后更正了实际发放日期（新建月份时已经不许往回填，`pay_periods.rs`）。
/// 这时**不**因为"已封账月份的税款所属期晚于本期"拦住：本期的税款所属期在它之前，累计里本来就不该有它，本期按自己
/// 这一期算（R 成了第一期的数）、封得了账；被挪到后面的那个月份存下的数一个不动，它的差额按二期方案 5.6 在之后的月份
/// 做税款差额处理——更正发放日期返回的说明里写的就是这一句。拦住的话，"上个月的工资推迟到下下个月才发"这种真事就
/// 没有出路：那个月份改不回真实的日期，本月份作废了又不能重建。
///
/// 年薪 540,000.00：应发 26,100.00，每期应纳税所得额 21,100.00。第一期的税 = 21,100 × 3% = 633.00；第二期 =
/// 42,200 × 10% − 2,520 = 1,700.00；第三期 = 63,300 × 10% − 2,520 = 3,810.00。
#[test]
fn a_closed_month_corrected_past_this_tax_period_does_not_block_closing() {
    let f = Fixture::new("corrected_order");
    let ids = people_earning(&f, THREE, "540,000.00");
    // 2026-12 工资表（税款所属期 2027-01，本纳税年度第一期）：R = 633.00，封账
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE, None);
    f.enter_system_numbers(LAST_MONTH, &ids);
    f.service
        .close_period(pay(LAST_MONTH), day(LAST_MONTH_PAY_DATE), "")
        .expect("封账");
    let december_cells = f.cells(LAST_MONTH);
    // 2027-01 工资表（税款所属期 2027-02，第二期）：R = 1,700.00 − 633.00 = 1,067.00
    f.create_calculated(MONTH, MONTH_PAY_DATE, None);
    assert_eq!(
        amount(&f.view(MONTH), ids[0], pay_item::INCOME_TAX),
        Some(yuan("1,067.00"))
    );
    f.enter_system_numbers(MONTH, &ids);
    assert!(f.check(MONTH).blockers.is_empty());

    // 更正 2026-12 的实际发放日期：推迟到 3 月 5 日发，税款所属期变成 2027-03，排到了 2027-01 工资表（2027-02）之后
    let correction = f
        .service
        .correct_pay_date(pay(LAST_MONTH), day("2027-03-05"))
        .expect("更正");
    assert!(correction.tax_period_changed);
    assert_eq!(correction.tax_period_after, tp("2027-03"));
    assert!(
        correction
            .note
            .starts_with("税款所属期从 2027-01 变成 2027-03，归期变了会影响个税的累计"),
        "{}",
        correction.note
    );

    // 拦住的只有"结果不是最新的"（本期成了 2027-02 这一期的唯一一笔，库里存的还是按第二期算的数）；
    // 没有哪一条说已封账的月份排在后面，must_close_first 也是空的（它已经封了，没有可去封的）
    let check = f.check(MONTH);
    assert_eq!(texts_of(&check.blockers), [STALE_RESULT.to_string()]);
    assert!(check.must_close_first.is_empty());
    f.calculate(MONTH);
    assert_eq!(
        amount(&f.view(MONTH), ids[0], pay_item::INCOME_TAX),
        Some(yuan("633.00")),
        "累计里不再有 2026-12 那一笔：本期是 2027-02 这一期的第一笔"
    );
    f.enter_system_numbers(MONTH, &ids);
    let check = f.check(MONTH);
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    assert!(check.must_close_first.is_empty());
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");
    assert_eq!(f.period(MONTH).status, PeriodStatus::Closed);
    assert_eq!(f.period(LAST_MONTH).tax_period, tp("2027-03"));
    assert_eq!(
        f.cells(LAST_MONTH),
        december_cells,
        "已封账的月份一个数都没动"
    );

    // 再建 2027-02 工资表（2027-04-10 发放，税款所属期 2027-04，第三期）：两笔已封账的（2027-02、2027-03）都进累计，
    // 各 633.00，R = 63,300 × 10% − 2,520 − 1,266.00 = 2,544.00
    f.create_calculated("2027-02", "2027-04-10", None);
    assert_eq!(f.period("2027-02").tax_period, tp("2027-04"));
    assert_eq!(
        amount(&f.view("2027-02"), ids[0], pay_item::INCOME_TAX),
        Some(yuan("2,544.00"))
    );
}

/// 更正之后，"之后的月份"建得出来、算得出正确的数、封得了账——上一个用例只走了封账这一半，这里走真实封账（带快照）
/// 的全程：已封账的 2026-12 工资表（税款所属期 2027-01）更正到 4 月 5 日发、税款所属期变成 2027-04；再建 2027-02 工资表
/// （3 月 10 日发，税款所属期 2027-03）——税款所属期排在更正过去的那一笔之前，新建月份不拿它挡（`pay/periods.rs`；
/// 只看新建规则的那个用例在 `pay_periods.rs`）。算出来累计里只有 2027-01 那一笔：两期 42,200 × 10% − 2,520 = 1,700.00，
/// 减去已预扣的 1,067.00，R = 633.00——不是把 2026-12 也算进去的第三期的 2,110.00。封账前的九条都过得去。
#[test]
fn a_month_created_after_the_correction_computes_and_closes_without_the_corrected_month() {
    let f = Fixture::new("corrected_then_created");
    let ids = people_earning(&f, THREE, "540,000.00");
    // 2026-12 工资表（税款所属期 2027-01，第一期）：R = 633.00，封账
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE, None);
    f.enter_system_numbers(LAST_MONTH, &ids);
    f.service
        .close_period(pay(LAST_MONTH), day(LAST_MONTH_PAY_DATE), "")
        .expect("封账");
    // 2027-01 工资表（税款所属期 2027-02，第二期）：R = 1,067.00，封账
    f.create_calculated(MONTH, MONTH_PAY_DATE, None);
    f.enter_system_numbers(MONTH, &ids);
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");

    // 更正 2026-12 的实际发放日期：推迟到 4 月 5 日发，税款所属期变成 2027-04
    let correction = f
        .service
        .correct_pay_date(pay(LAST_MONTH), day("2027-04-05"))
        .expect("更正");
    assert_eq!(correction.tax_period_after, tp("2027-04"));

    // 2027-02 工资表（3 月 10 日发，税款所属期 2027-03）建得出来，累计里没有挪到 2027-04 的那一笔
    f.create_calculated("2027-02", "2027-03-10", None);
    assert_eq!(f.period("2027-02").tax_period, tp("2027-03"));
    assert_eq!(
        amount(&f.view("2027-02"), ids[0], pay_item::INCOME_TAX),
        Some(yuan("633.00"))
    );
    f.enter_system_numbers("2027-02", &ids);
    let check = f.check("2027-02");
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    f.service
        .close_period(pay("2027-02"), day("2027-03-10"), "")
        .expect("封账");
    assert_eq!(f.period("2027-02").status, PeriodStatus::Closed);
    assert_eq!(
        f.period(LAST_MONTH).tax_period,
        tp("2027-04"),
        "挪过去的那个月份还在 2027-04，已封账"
    );
}

/// 编辑中的月份税款所属期排在本期之后（工资月份在前、计划推迟发放）：新建时不拦（`pay_periods.rs`），封账的先后由
/// 第 ⑧ 条按税款所属期管，不看工资月份谁先谁后——先封税款所属期在后的那个会被拦、指着本期；先封本期可以，
/// 之后那一个封账时累计里有本期。
#[test]
fn an_open_month_in_a_later_tax_period_closes_after_this_one_whatever_the_pay_month_order() {
    let f = Fixture::new("tax_period_order_reversed");
    let ids = people_earning(&f, THREE, "540,000.00");
    // 1 月工资表计划推迟到 3 月 10 日发（税款所属期 2027-03）；2 月工资表 2 月 28 日发（税款所属期 2027-02）
    f.create_calculated("2027-01", "2027-03-10", None);
    f.create_calculated("2027-02", "2027-02-28", None);
    f.enter_system_numbers("2027-01", &ids);
    f.enter_system_numbers("2027-02", &ids);

    // 先封 1 月（税款所属期 2027-03）不行：2 月（税款所属期 2027-02）还在编辑中
    let check = f.check("2027-01");
    let texts = texts_of(&check.blockers);
    blocker_index(
        &texts,
        "2027 年 2 月（税款所属期 2027-02）还没有封账，个税按税款所属期先后累计，请先封账它",
    );
    assert_eq!(texts.len(), 1, "{texts:#?}");
    assert_eq!(check.must_close_first, [pay("2027-02")]);
    let error = f
        .service
        .close_period(pay("2027-01"), day("2027-03-10"), "")
        .expect_err("税款所属期在前的月份还在编辑中");
    assert_eq!(texts_of(&issues_of(error)), texts);
    assert_eq!(f.period("2027-01").status, PeriodStatus::Open);

    // 先封 2 月（税款所属期 2027-02）：它是这一期唯一的一笔，R = 633.00
    assert_eq!(
        amount(&f.view("2027-02"), ids[0], pay_item::INCOME_TAX),
        Some(yuan("633.00"))
    );
    let check = f.check("2027-02");
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    assert!(check.must_close_first.is_empty());
    f.service
        .close_period(pay("2027-02"), day("2027-02-28"), "")
        .expect("先封税款所属期在前的");

    // 再封 1 月（税款所属期 2027-03）：累计里有 2 月那一笔，R = 1,700.00 − 633.00 = 1,067.00
    f.calculate("2027-01");
    assert_eq!(
        amount(&f.view("2027-01"), ids[0], pay_item::INCOME_TAX),
        Some(yuan("1,067.00"))
    );
    f.enter_system_numbers("2027-01", &ids);
    let check = f.check("2027-01");
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    assert!(check.must_close_first.is_empty());
    f.service
        .close_period(pay("2027-01"), day("2027-03-10"), "")
        .expect("封账");
    assert_eq!(f.period("2027-01").status, PeriodStatus::Closed);
}

// ---------- 给确认框的汇总 ----------

/// 本月和上个月的人数（名单人数含不计发的、计发人数另算）、各项合计，每一项的变化和"变化大"的标记；
/// 上个月还在编辑中时照样给，状态是编辑中；阈值是 `10.0%`。
#[test]
fn totals_and_changes_of_this_month_and_the_previous_one() {
    let f = Fixture::new("changes");
    let ids = two_months(&f, THREE);
    // 甲：驻村补贴（发放项）1,000.00 → 1,123.00（12.3%）；考勤扣款 2,000.00 → 2,199.20（9.96%，显示 10.0%）；
    //     代扣其他单位养老 2,000.00 → 2,198.80（9.94%，显示 9.9%；这一项按分存，不像公积金会取整到元）
    f.manual(LAST_MONTH, ids[0], pay_item::VILLAGE_ALLOWANCE, "1,000.00");
    f.manual(
        LAST_MONTH,
        ids[0],
        pay_item::ATTENDANCE_DEDUCTION,
        "2,000.00",
    );
    f.manual(
        LAST_MONTH,
        ids[0],
        pay_item::SOCIAL_PENSION_OTHER,
        "2,000.00",
    );
    f.manual(MONTH, ids[0], pay_item::VILLAGE_ALLOWANCE, "1,123.00");
    f.manual(MONTH, ids[0], pay_item::ATTENDANCE_DEDUCTION, "2,199.20");
    f.manual(MONTH, ids[0], pay_item::SOCIAL_PENSION_OTHER, "2,198.80");
    // 本月丙不计发
    f.not_paid(MONTH, ids[2]);

    let check = f.check(MONTH);
    assert_eq!(check.change_threshold.as_deref(), Some("10.0%"));

    let this: MonthTotals = check.this_month.clone();
    assert_eq!(this.month, pay(MONTH));
    assert_eq!(this.status, PeriodStatus::Open);
    assert_eq!((this.member_count, this.included_count), (3, 2));
    // 应发：甲 8,700.00 + 1,123.00 − 2,199.20 = 7,623.80（代扣其他单位养老不计入应发，只在社保合计里扣），乙 8,700.00，
    // 丙不计发
    assert_eq!(
        this.totals.get(pay_item::GROSS_PAY),
        Some(&yuan("16,323.80"))
    );
    assert_eq!(
        this.totals.get(pay_item::VILLAGE_ALLOWANCE),
        Some(&yuan("1,123.00"))
    );
    assert_eq!(
        this.totals.get(pay_item::ANNUAL_SALARY),
        Some(&yuan("360,000.00"))
    );
    assert_eq!(
        this.totals.get(pay_item::FIXED_AMOUNT),
        None,
        "没有人按固定月金额发，这一项没有合计"
    );
    // 和工资表页面的合计是同一份
    assert_eq!(this.totals, f.view(MONTH).totals);

    let last = check.previous.as_ref().expect("有上个月");
    assert_eq!(last.month, pay(LAST_MONTH));
    assert_eq!(
        last.status,
        PeriodStatus::Open,
        "上个月还在编辑中时照样给，状态是编辑中"
    );
    assert_eq!((last.member_count, last.included_count), (3, 3));
    // 上个月的应发：甲 8,700.00 + 1,000.00 − 2,000.00 = 7,700.00，乙、丙各 8,700.00
    assert_eq!(
        last.totals.get(pay_item::GROSS_PAY),
        Some(&yuan("25,100.00"))
    );
    assert_eq!(
        last.totals.get(pay_item::VILLAGE_ALLOWANCE),
        Some(&yuan("1,000.00"))
    );

    let village = change(&check.changes, pay_item::VILLAGE_ALLOWANCE);
    assert_eq!(village.item_label, f.item(pay_item::VILLAGE_ALLOWANCE).name);
    assert_eq!(
        (village.last_cents, village.this_cents, village.change_cents),
        (
            Some(yuan("1,000.00")),
            yuan("1,123.00"),
            Some(yuan("123.00"))
        )
    );
    assert_eq!(village.change_ratio.as_deref(), Some("12.3%"));
    assert!(village.notable);
    let attendance = change(&check.changes, pay_item::ATTENDANCE_DEDUCTION);
    assert_eq!(attendance.change_ratio.as_deref(), Some("10.0%"));
    assert!(attendance.notable, "显示 10.0% 就标黄");
    let other_pension = change(&check.changes, pay_item::SOCIAL_PENSION_OTHER);
    assert_eq!(other_pension.change_ratio.as_deref(), Some("9.9%"));
    assert!(!other_pension.notable);
    let gross = change(&check.changes, pay_item::GROSS_PAY);
    assert_eq!(
        (gross.last_cents, gross.this_cents, gross.change_cents),
        (
            Some(yuan("25,100.00")),
            yuan("16,323.80"),
            Some(yuan("-8,776.20"))
        )
    );
    // 8,776.20 ÷ 25,100.00 = 34.96…% → 35.0%
    assert_eq!(gross.change_ratio.as_deref(), Some("35.0%"));
    assert!(gross.notable);
    // 年度薪酬：上个月三个人 540,000.00，本月丙不计发 360,000.00
    let annual = change(&check.changes, pay_item::ANNUAL_SALARY);
    assert_eq!(
        (
            annual.last_cents,
            annual.this_cents,
            annual.change_ratio.as_deref()
        ),
        (Some(yuan("540,000.00")), yuan("360,000.00"), Some("33.3%"))
    );
    // 文字项没有金额，不列；本月、上个月都没有合计的项目也不列
    for code in [pay_item::REMARK, pay_item::FIXED_AMOUNT] {
        assert!(
            check.changes.iter().all(|row| row.item_code != code),
            "{code} 不该列：{:?}",
            check.changes
        );
    }
}

/// 没有上个月时没有对比：`previous` 是 `None`，每一项的上月合计、变化、比例都是 `None`、不标黄。
#[test]
fn without_a_previous_month_there_is_no_comparison() {
    let f = Fixture::new("no_previous");
    ready(&f, THREE);
    let check = f.check(MONTH);
    assert!(check.previous.is_none());
    assert!(check.changes.iter().all(|row| {
        row.last_cents.is_none()
            && row.change_cents.is_none()
            && row.change_ratio.is_none()
            && !row.notable
    }));
    assert!(!check.changes.is_empty(), "本月有合计的项目照列");
    assert_eq!(
        change(&check.changes, pay_item::GROSS_PAY).this_cents,
        yuan("26,100.00")
    );
}

/// 上个月已作废：不算"上个月"，没有对比。
#[test]
fn a_voided_previous_month_is_no_comparison() {
    let f = Fixture::new("voided_previous");
    two_months(&f, THREE);
    assert!(f.check(MONTH).previous.is_some());
    f.service
        .void_period(pay(LAST_MONTH), VOID_REASON)
        .expect("作废上个月");
    let check = f.check(MONTH);
    assert!(check.previous.is_none());
    assert!(check.changes.iter().all(|row| row.last_cents.is_none()));
}

/// 上个月已封账：`previous` 照样给，状态是已封账。
#[test]
fn a_closed_previous_month_is_given_as_closed() {
    let f = Fixture::new("closed_previous");
    let ids = two_months(&f, THREE);
    f.enter_system_numbers(LAST_MONTH, &ids);
    f.service
        .close_period(pay(LAST_MONTH), day(LAST_MONTH_PAY_DATE), "")
        .expect("封账上个月");
    let check = f.check(MONTH);
    let last = check.previous.as_ref().expect("有上个月");
    assert_eq!(last.status, PeriodStatus::Closed);
    assert_eq!((last.member_count, last.included_count), (3, 3));
    assert_eq!(
        last.totals.get(pay_item::GROSS_PAY),
        Some(&yuan("26,100.00"))
    );
    assert!(check.must_close_first.is_empty());
}

/// 库里没有设置 `pay.close_change_ratio` 时照样算得出：阈值取参考值 `10.0%`；设置成别的值时阈值跟着变。
#[test]
fn the_threshold_falls_back_to_the_reference_value_when_no_version_is_set() {
    let f = Fixture::new("threshold_default");
    let ids = people_except(&f, THREE, &[pay_rule::keys::CLOSE_CHANGE_RATIO]);
    two_months_of(&f);
    f.manual(LAST_MONTH, ids[0], pay_item::VILLAGE_ALLOWANCE, "1,000.00");
    f.manual(MONTH, ids[0], pay_item::VILLAGE_ALLOWANCE, "1,049.90");
    let check = f.check(MONTH);
    assert_eq!(check.change_threshold.as_deref(), Some("10.0%"));
    let village = change(&check.changes, pay_item::VILLAGE_ALLOWANCE);
    assert_eq!(village.change_ratio.as_deref(), Some("5.0%"));
    assert!(!village.notable);
    // 10.04% 显示成 10.0%：标黄
    f.manual(MONTH, ids[0], pay_item::VILLAGE_ALLOWANCE, "1,100.40");
    let check = f.check(MONTH);
    let village = change(&check.changes, pay_item::VILLAGE_ALLOWANCE);
    assert_eq!(village.change_ratio.as_deref(), Some("10.0%"));
    assert!(village.notable, "显示多少按多少判");

    // 设置成 5%：阈值文字是 5.0%，5.2% 标黄、4.9% 不标
    let f = Fixture::new("threshold_set");
    let ids = people(&f, THREE);
    f.service
        .save_pay_rule(
            pay_rule::keys::CLOSE_CHANGE_RATIO,
            hr_domain::dates::YearMonth::parse("2026-01").expect("测试年月有效"),
            "0.05",
            "测试：编造的说明",
        )
        .expect("设置阈值（同键同月份是覆盖）");
    two_months_of(&f);
    f.manual(LAST_MONTH, ids[0], pay_item::VILLAGE_ALLOWANCE, "1,000.00");
    f.manual(MONTH, ids[0], pay_item::VILLAGE_ALLOWANCE, "1,052.00");
    let check = f.check(MONTH);
    assert_eq!(check.change_threshold.as_deref(), Some("5.0%"));
    assert!(change(&check.changes, pay_item::VILLAGE_ALLOWANCE).notable);
    f.manual(MONTH, ids[0], pay_item::VILLAGE_ALLOWANCE, "1,049.00");
    let check = f.check(MONTH);
    assert_eq!(
        change(&check.changes, pay_item::VILLAGE_ALLOWANCE)
            .change_ratio
            .as_deref(),
        Some("4.9%")
    );
    assert!(!change(&check.changes, pay_item::VILLAGE_ALLOWANCE).notable);
}

/// 连续两个月（都算过一遍）；人已经登记好。
fn two_months_of(f: &Fixture) {
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE, None);
    f.create_calculated(MONTH, MONTH_PAY_DATE, None);
}

// ---------- 整月算不出来 ----------

/// 某个必需参数一版都不剩、`calculate` 返回 `Err`：也拦住，文字是领域层那一句、`field` 是 `close`；
/// 没有阈值（`None`）、`notable` 全是 `false`；没有干跑的结果，不说谁算不出来、不查税额差异；
/// 实发为负看库里存的格、没有扣缴端税额照查。
#[test]
fn a_month_that_cannot_be_calculated_at_all_is_blocked() {
    let f = Fixture::new("whole_month");
    let ids = people(&f, THREE);
    f.create_calculated(MONTH, MONTH_PAY_DATE, None);
    // 甲实发为负、不填说明（库里存的实发格是负的）；改手工项会重算，甲的 R 变成 0，扣缴端数录成 0
    f.manual(MONTH, ids[0], pay_item::ATTENDANCE_DEDUCTION, "10,000.00");
    f.enter(MONTH, &[(ids[0], "0.00")]);
    // 乙的扣缴端数和存下的 R（111.00）差 11.00；丙没录
    f.enter(MONTH, &[(ids[1], "100.00")]);
    let fixed_ratio = f.raw(|conn| {
        repo::pay::pay_rules(conn)
            .expect("读参数")
            .into_iter()
            .find(|rule| rule.rule_key == pay_rule::keys::FIXED_RATIO)
            .expect("有固定工资比例")
            .id
    });
    f.service
        .void_pay_rule(fixed_ratio, VOID_REASON)
        .expect("作废固定工资比例");

    let check = f.check(MONTH);
    let texts = texts_of(&check.blockers);
    let index = blocker_index(
        &texts,
        "还没有设置「固定工资比例」，请到工资规则里填入并核对",
    );
    assert_eq!(
        check.blockers[index].field,
        Some(FIELD_CLOSE),
        "领域层那条的 field 是参数的键，这里换成 close"
    );
    assert!(
        !texts[index].contains("值「"),
        "是缺参数，不是值不对：{texts:#?}"
    );
    assert!(check.needs_recalc);
    assert_eq!(check.change_threshold, None);
    assert!(check.changes.iter().all(|row| !row.notable));
    assert!(check.tax_diffs.is_empty(), "整月算不出来时不查税额差异");
    assert!(
        !texts.iter().any(|text| text.contains("相差")),
        "不查税额差异：{texts:#?}"
    );
    assert!(
        !texts.iter().any(|text| text.contains("薪酬标准")),
        "没有干跑的结果，不说谁算不出来：{texts:#?}"
    );
    // 实发为负（看库里存的实发格）、没有扣缴端税额（丙）照查
    blocker_index(
        &texts,
        &format!("测试甲（T0001）{NEGATIVE_PREFIX}−1,300.00{NEGATIVE_SUFFIX}"),
    );
    blocker_index(&texts, &format!("有 1 人{NO_AGENT_TAX}"));
    assert_eq!(texts.len(), 3, "{texts:#?}");
    assert_eq!(check.without_agent_tax, 1);
    assert_eq!(check.negative_rows.len(), 1);
    assert_eq!(check.negative_rows[0].net_cents, Some(yuan("-1,300.00")));

    let error = f
        .service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect_err("整月算不出来，封不了");
    assert_eq!(texts_of(&issues_of(error)), texts);
    assert_eq!(f.period(MONTH).status, PeriodStatus::Open);
    assert!(f.snapshots(MONTH).is_empty());
}

// ---------- 封账 ----------

/// 全部解决之后封账成功：状态变已封账、`planned_pay_date` 写成传入的日期、快照一人一行（含不计发的人）、
/// `closed_at` 有值、有日志。快照的输入是封账那一刻这个人的输入，结果和页面上的那一行一样。
#[test]
fn closing_succeeds_once_everything_is_resolved() {
    let f = Fixture::new("close_ok");
    let ids = ready(&f, THREE);
    // 甲：一句备注、R 按扣缴端的数改过（100.00）、实发为负并填了处理说明；丙不计发
    f.remark(MONTH, ids[0], "本月起执行新标准（编造）");
    f.enter(MONTH, &[(ids[0], "100.00")]);
    assert_eq!(
        f.service
            .apply_agent_tax(pay(MONTH), &[ids[0]])
            .expect("按扣缴端的数改 R"),
        1
    );
    f.manual(MONTH, ids[0], pay_item::ATTENDANCE_DEDUCTION, "9,000.00");
    f.service
        .set_negative_note(pay(MONTH), ids[0], "补缴扣款，差额记欠扣（编造）")
        .expect("填处理说明");
    f.not_paid(MONTH, ids[2]);
    let before = f.check(MONTH);
    assert!(before.blockers.is_empty(), "{:?}", before.blockers);

    let report = f
        .service
        .close_period(
            pay(MONTH),
            day("2027-02-12"),
            "  扣缴端数据已核对（编造）  ",
        )
        .expect("封账");

    assert_eq!(report.month, pay(MONTH));
    assert_eq!((report.member_count, report.included_count), (3, 2));
    assert_eq!(report.totals, before.this_month.totals);
    assert_eq!(report.planned_pay_date, day("2027-02-12"));
    assert_eq!(report.tax_period, tp(MONTH_TAX_PERIOD));
    assert!(report.tax_period_matches_pay_date);
    assert!(!report.closed_at.is_empty());

    let period = f.period(MONTH);
    assert_eq!(period.status, PeriodStatus::Closed);
    assert_eq!(period.planned_pay_date, day("2027-02-12"));
    assert_eq!(period.actual_pay_date, None);
    assert_eq!(period.closed_at, report.closed_at);
    assert_eq!(period.closed_by, BY);
    assert_eq!(period.close_note, "扣缴端数据已核对（编造）");
    assert!(!period.rule_versions_json.is_empty(), "参数版本从此定稿");
    assert!(period.rule_versions_json.contains(r#""pay.fixed_ratio""#));

    // 快照一人一行，含不计发的人
    let snapshots = f.snapshots(MONTH);
    assert_eq!(snapshots.len(), 3);
    let view = f.view(MONTH);
    for snapshot in &snapshots {
        assert_eq!(snapshot.taken_at, report.closed_at);
        assert_eq!(snapshot.taken_by, BY);
        assert_eq!(snapshot.appendix_json, "[]");
        let document = snapshot::decode(&snapshot.document_json).expect("快照解得回来");
        assert_eq!(document.format, snapshot::SNAPSHOT_FORMAT);
        assert_eq!(document.input.month, pay(MONTH));
        assert_eq!(document.input.tax_period, tp(MONTH_TAX_PERIOD));
        assert_eq!(document.input.employees.len(), 1, "一份快照只装一个人");
        let who = &document.input.employees[0];
        assert_eq!(who.employee_id, snapshot.employee_id);
        assert!(!document.input.rules.is_empty(), "输入自包含：带着参数版本");
        let stored = snapshot::decode_result(&snapshot.result_json).expect("存的那一行解得回来");
        assert_eq!(stored.employee_id, snapshot.employee_id);
        // 结果就是页面上的那一行：计不计发、每一格金额、实发
        let line = line_of(&view, snapshot.employee_id);
        assert_eq!(stored.included, line.included);
        let shown: Vec<(String, i64)> = line
            .amounts
            .iter()
            .filter_map(|(code, cents)| cents.map(|cents| (code.clone(), cents)))
            .collect();
        let kept: Vec<(String, i64)> = stored
            .amounts
            .iter()
            .map(|(code, cents)| (code.clone(), *cents))
            .collect();
        assert_eq!(kept, shown);
        assert_eq!(
            stored.net_cents,
            amount(&view, snapshot.employee_id, pay_item::NET_PAY)
        );
        if snapshot.employee_id == ids[0] {
            assert!(who.included);
            assert_eq!(
                who.texts,
                [(
                    pay_item::REMARK.to_string(),
                    "本月起执行新标准（编造）".to_string()
                )]
            );
            assert_eq!(
                stored.texts.get(pay_item::REMARK).map(String::as_str),
                Some("本月起执行新标准（编造）")
            );
            assert_eq!(
                who.overrides,
                [(pay_item::INCOME_TAX.to_string(), yuan("100.00"))]
            );
            assert_eq!(stored.overrides, [pay_item::INCOME_TAX.to_string()]);
            assert_eq!(
                stored.amounts.get(pay_item::INCOME_TAX),
                Some(&yuan("100.00"))
            );
        }
        if snapshot.employee_id == ids[2] {
            assert!(!who.included, "不计发的人也一行");
            assert!(!stored.included);
            assert!(stored.amounts.is_empty());
            assert_eq!(stored.net_cents, None);
            assert!(stored.overrides.is_empty());
        }
    }

    let logs = f.audit(codes::audit::CLOSE_PERIOD, codes::entity::PAY_PERIOD);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].actor, BY);
    assert_eq!(logs[0].entity_id, MONTH);
    assert_eq!(
        logs[0].summary,
        format!(
            "封账 {MONTH}：共 3 人（计发 2 人）；计划发放日期 2027-02-12；封账说明：扣缴端数据已核对（编造）"
        )
    );

    // 封账之后页面只读存的格：不装配、不干跑
    let view = f.view(MONTH);
    assert!(!view.needs_recalc);
    assert!(view.problems.is_empty());
    assert!(view.warnings.is_empty());
    assert_eq!(view.period.status, PeriodStatus::Closed);
    assert_eq!(view.period.planned_pay_date, day("2027-02-12"));
}

/// 税款所属期和封账时填的发放日期不在同一个月：报告里 `tax_period_matches_pay_date` 是假（界面据此提示核对），
/// 税款所属期本身不跟着改；说明为空时日志里不写那一段。
#[test]
fn the_report_says_when_the_tax_period_does_not_match_the_pay_date() {
    let f = Fixture::new("pay_date_mismatch");
    ready(&f, THREE);
    let report = f
        .service
        .close_period(pay(MONTH), day("2027-01-28"), "")
        .expect("封账");
    assert_eq!(report.planned_pay_date, day("2027-01-28"));
    assert_eq!(report.tax_period, tp(MONTH_TAX_PERIOD));
    assert!(!report.tax_period_matches_pay_date);
    assert_eq!(
        f.period(MONTH).tax_period,
        tp(MONTH_TAX_PERIOD),
        "税款所属期不跟着改"
    );
    assert_eq!(f.period(MONTH).close_note, "");
    assert_eq!(
        f.audit(codes::audit::CLOSE_PERIOD, codes::entity::PAY_PERIOD)[0].summary,
        format!("封账 {MONTH}：共 3 人（计发 3 人）；计划发放日期 2027-01-28")
    );
}

/// 已封账、已作废的月份不能再封：报一句话，什么都不写。
#[test]
fn a_closed_or_voided_month_cannot_be_closed_again() {
    let f = Fixture::new("close_twice");
    ready(&f, THREE);
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");
    let before = f.audit_count();
    let again = format!("{MONTH} 已经封账，不能再封一次；发放日期填错了请用「更正实际发放日期」");
    assert_eq!(
        message_of(
            f.service
                .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
                .expect_err("不能再封")
        ),
        again
    );
    assert_eq!(
        message_of(
            f.service
                .close_check(pay(MONTH))
                .expect_err("已封账的月份不做封账前的检查")
        ),
        again
    );
    assert_eq!(
        message_of(
            f.service
                .close_check(pay("2027-05"))
                .expect_err("没建的月份")
        ),
        "还没有建立 2027-05 的工资表"
    );
    assert_eq!(f.audit_count(), before, "被拒的几次都不记日志");

    f.create_calculated("2027-02", "2027-03-10", None);
    f.service
        .void_period(pay("2027-02"), VOID_REASON)
        .expect("作废");
    let settled = f.audit_count();
    let voided = "2027-02 的工资表已作废，不能封账";
    assert_eq!(
        message_of(
            f.service
                .close_period(pay("2027-02"), day("2027-03-10"), "")
                .expect_err("已作废的月份")
        ),
        voided
    );
    assert_eq!(
        message_of(
            f.service
                .close_check(pay("2027-02"))
                .expect_err("已作废的月份")
        ),
        voided
    );
    assert_eq!(f.audit_count(), settled, "被拒的几次都不记日志");
}

// ---------- 封账之后改不了 ----------

/// 封账之后改工资表、改名单、加补差、录扣缴端税额都被服务层拒绝，提示是那句固定的话，一个数都没动；
/// 服务层没有任何"解除封账"的用例。
#[test]
fn after_closing_the_month_cannot_be_changed() {
    let f = Fixture::new("locked");
    let ids = ready(&f, THREE);
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");
    let period = f.period(MONTH);
    assert_ne!(period.closed_at, "", "封账时间有值");
    let expected = format!(
        "{MONTH} 已于{}封账，更正请在之后的月份做补发或补扣",
        period.closed_at.split_whitespace().next().unwrap_or("某日")
    );
    let cells_before = f.cells(MONTH);
    let members_before: Vec<PayMember> =
        f.raw(|conn| repo::pay::pay_members(conn, period.id).expect("读名单"));
    let refused = |error: AppError| assert_eq!(message_of(error), expected);

    refused(
        f.service
            .set_entries(
                pay(MONTH),
                &[EntryChange {
                    employee: ids[0],
                    item_code: pay_item::VILLAGE_ALLOWANCE.to_string(),
                    amount_text: Some("100.00".to_string()),
                    text: None,
                }],
                EntrySource::Single,
            )
            .expect_err("改工资表"),
    );
    refused(
        f.service
            .clear_override(pay(MONTH), ids[0], pay_item::INCOME_TAX)
            .expect_err("恢复系统数"),
    );
    refused(
        f.service
            .calculate_payroll(pay(MONTH))
            .expect_err("已封账的月份不重算"),
    );
    refused(
        f.service
            .set_included(pay(MONTH), ids[0], false, OFF_SECONDMENT, "（编造）")
            .expect_err("关掉计发"),
    );
    refused(
        f.service
            .refresh_members(pay(MONTH))
            .expect_err("重新取名单"),
    );
    refused(
        f.service
            .add_member(pay(MONTH), ids[0])
            .expect_err("手工加入"),
    );
    refused(
        f.service
            .set_negative_note(pay(MONTH), ids[0], "（编造）")
            .expect_err("填处理说明"),
    );
    refused(
        f.service
            .set_agent_tax(pay(MONTH), &[(ids[0], 1)], AgentTaxSource::Typed)
            .expect_err("录扣缴端税额"),
    );
    refused(
        f.service
            .apply_agent_tax(pay(MONTH), &[ids[0]])
            .expect_err("按扣缴端的数改 R"),
    );
    let template = AdjustmentTemplate {
        kind: AdjustmentKind::OneOff,
        amount_cents: yuan("100.00"),
        tax_method: TaxMethod::Merged,
        category: None,
        in_gross: false,
        in_union_base: false,
        reason: "测试：编造的一次性发放".to_string(),
        origin_period_id: None,
    };
    let mut adjustment = hr_domain::pay_model::PayAdjustment {
        id: hr_domain::pay_model::PayAdjustmentId(0),
        period_id: period.id,
        employee_id: ids[0],
        kind: template.kind,
        amount_cents: template.amount_cents,
        tax_method: template.tax_method,
        category: template.category,
        in_gross: template.in_gross,
        in_union_base: template.in_union_base,
        reason: template.reason.clone(),
        origin_period_id: template.origin_period_id,
        auto: false,
        voided: false,
    };
    refused(
        f.service
            .save_adjustment(&mut adjustment)
            .expect_err("加补差"),
    );
    refused(
        f.service
            .save_adjustments(pay(MONTH), &template, &ids)
            .expect_err("一次给多个人加补差"),
    );

    // 一个数都没动
    assert_eq!(f.cells(MONTH), cells_before);
    let members_after: Vec<PayMember> =
        f.raw(|conn| repo::pay::pay_members(conn, period.id).expect("读名单"));
    assert_eq!(members_after, members_before);
    assert_eq!(f.period(MONTH).status, PeriodStatus::Closed);
}

// ---------- 更正实际发放日期 ----------

/// 更正实际发放日期（税款所属期没变）：写上实际发放日期，往每一行快照的附录追加一条，记日志；不改任何金额，
/// 快照的输入和结果不动，复算仍然一致。
#[test]
fn correcting_the_pay_date_leaves_a_trace_and_changes_no_amounts() {
    let f = Fixture::new("correct_same_period");
    let ids = ready(&f, THREE);
    f.not_paid(MONTH, ids[2]);
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");
    let cells_before = f.cells(MONTH);
    let snapshots_before = f.snapshots(MONTH);
    assert_eq!(snapshots_before.len(), 3);

    let correction = f
        .service
        .correct_pay_date(pay(MONTH), day("2027-02-12"))
        .expect("更正实际发放日期");
    assert_eq!(correction.month, pay(MONTH));
    assert_eq!(
        correction.planned_pay_date,
        day(MONTH_PAY_DATE),
        "计划发放日期不改"
    );
    assert_eq!(correction.previous_actual, None);
    assert_eq!(correction.actual_pay_date, day("2027-02-12"));
    assert_eq!(correction.tax_period_before, tp(MONTH_TAX_PERIOD));
    assert_eq!(correction.tax_period_after, tp(MONTH_TAX_PERIOD));
    assert!(!correction.tax_period_changed);
    assert_eq!(correction.note, "", "归期没变就不说");

    let period = f.period(MONTH);
    assert_eq!(period.actual_pay_date, Some(day("2027-02-12")));
    assert_eq!(period.tax_period, tp(MONTH_TAX_PERIOD));
    assert_eq!(period.status, PeriodStatus::Closed, "更正不解除封账");
    assert_eq!(period.planned_pay_date, day(MONTH_PAY_DATE));

    // 附录一人一条：原日期是计划发放日期（没更正过）、新日期、前后两个税款所属期
    let snapshots = f.snapshots(MONTH);
    assert_eq!(snapshots.len(), 3);
    for (after, before) in snapshots.iter().zip(&snapshots_before) {
        assert_eq!(after.document_json, before.document_json);
        assert_eq!(after.result_json, before.result_json);
        let appendix: Vec<AppendixEntry> =
            serde_json::from_str(&after.appendix_json).expect("附录解得回来");
        assert_eq!(appendix.len(), 1);
        assert_eq!(appendix[0].kind, APPENDIX_PAY_DATE_CORRECTED);
        assert_eq!(appendix[0].by, BY);
        assert_eq!(
            appendix[0].at,
            f.period_updated_at(MONTH),
            "追加的时间就是这次更正的时间"
        );
        assert_eq!(
            appendix[0].detail,
            BTreeMap::from([
                (APPENDIX_FROM.to_string(), MONTH_PAY_DATE.to_string()),
                (APPENDIX_TO.to_string(), "2027-02-12".to_string()),
                (
                    APPENDIX_TAX_PERIOD_FROM.to_string(),
                    MONTH_TAX_PERIOD.to_string()
                ),
                (
                    APPENDIX_TAX_PERIOD_TO.to_string(),
                    MONTH_TAX_PERIOD.to_string()
                ),
            ])
        );
    }
    // 一个数都没动
    assert_eq!(f.cells(MONTH), cells_before);
    let logs = f.audit(codes::audit::MODIFY, codes::entity::PAY_PERIOD);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].actor, BY);
    assert_eq!(logs[0].entity_id, MONTH);
    assert_eq!(
        logs[0].summary,
        format!(
            "更正 {MONTH} 的实际发放日期：从 {MONTH_PAY_DATE} 到 2027-02-12，税款所属期从 {MONTH_TAX_PERIOD} 到 {MONTH_TAX_PERIOD}"
        )
    );

    let replay = f.service.replay_period(pay(MONTH)).expect("复算");
    assert_eq!(replay.matched, 3);
}

/// 更正到另一个月的日期：税款所属期按新日期重算并写回，返回的说明讲清影响；再更正一次时"从几号"是上一次的实际发放日期，
/// 附录追加第二条。编辑中的月份不能更正。
#[test]
fn correcting_into_another_tax_period_rewrites_it_and_explains() {
    let f = Fixture::new("correct_other_period");
    ready(&f, THREE);
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");

    // 第一次：更正到 2027-03-01，税款所属期变成 2027-03
    let correction = f
        .service
        .correct_pay_date(pay(MONTH), day("2027-03-01"))
        .expect("更正实际发放日期");
    assert!(correction.tax_period_changed);
    assert_eq!(correction.tax_period_after, tp("2027-03"));
    assert_eq!(
        correction.note,
        "税款所属期从 2027-02 变成 2027-03，归期变了会影响个税的累计，差额在之后的月份做不计税的补发或补扣处理",
        "没有别的月份落在 2027-03"
    );
    assert_eq!(f.period(MONTH).tax_period, tp("2027-03"));
    assert_eq!(
        f.audit(codes::audit::MODIFY, codes::entity::PAY_PERIOD)[0].summary,
        format!(
            "更正 {MONTH} 的实际发放日期：从 {MONTH_PAY_DATE} 到 2027-03-01，税款所属期从 {MONTH_TAX_PERIOD} 到 2027-03"
        )
    );

    // 第二次：更正回 2027-02-12，"从几号"是上一次的实际发放日期
    let correction = f
        .service
        .correct_pay_date(pay(MONTH), day("2027-02-12"))
        .expect("再更正一次");
    assert_eq!(correction.previous_actual, Some(day("2027-03-01")));
    assert_eq!(correction.tax_period_before, tp("2027-03"));
    assert_eq!(correction.tax_period_after, tp(MONTH_TAX_PERIOD));
    assert!(correction.tax_period_changed);
    assert_eq!(f.period(MONTH).actual_pay_date, Some(day("2027-02-12")));
    let appendix: Vec<AppendixEntry> =
        serde_json::from_str(&f.snapshots(MONTH)[0].appendix_json).expect("附录解得回来");
    assert_eq!(appendix.len(), 2);
    assert_eq!(appendix[1].detail[APPENDIX_FROM], "2027-03-01");
    assert_eq!(appendix[1].detail[APPENDIX_TO], "2027-02-12");
    assert_eq!(appendix[1].detail[APPENDIX_TAX_PERIOD_FROM], "2027-03");
    assert_eq!(appendix[1].detail[APPENDIX_TAX_PERIOD_TO], MONTH_TAX_PERIOD);
    assert_eq!(
        f.audit(codes::audit::MODIFY, codes::entity::PAY_PERIOD)
            .len(),
        2
    );
    assert_eq!(
        f.service.replay_period(pay(MONTH)).expect("复算").matched,
        3
    );

    // 编辑中的月份没有实际发放日期可以更正；已作废的也不行
    f.create_calculated("2027-02", "2027-03-10", None);
    assert_eq!(
        message_of(
            f.service
                .correct_pay_date(pay("2027-02"), day("2027-03-12"))
                .expect_err("编辑中的月份")
        ),
        "这个月份还没有封账，没有实际发放日期可以更正"
    );
    assert_eq!(f.period("2027-02").actual_pay_date, None);
    f.service
        .void_period(pay("2027-02"), VOID_REASON)
        .expect("作废");
    assert_eq!(
        message_of(
            f.service
                .correct_pay_date(pay("2027-02"), day("2027-03-12"))
                .expect_err("已作废的月份")
        ),
        "2027-02 的工资表已作废，没有实际发放日期可以更正"
    );
}

/// 新的税款所属期和别的月份相同时，说明里提醒一句：和已封账的月份同一期、和还在编辑中的月份同一期。服务层都不拦。
#[test]
fn the_correction_notes_when_the_new_tax_period_is_shared() {
    let f = Fixture::new("correct_shared");
    let ids = ready(&f, THREE);
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");
    // 2027-02 工资表（2027-03-10 发放，税款所属期 2027-03），还在编辑中
    f.create_calculated("2027-02", "2027-03-10", None);

    let correction = f
        .service
        .correct_pay_date(pay(MONTH), day("2027-03-01"))
        .expect("更正");
    assert_eq!(
        correction.note,
        "税款所属期从 2027-02 变成 2027-03，归期变了会影响个税的累计，差额在之后的月份做不计税的补发或补扣处理。\
         注意：它和还在编辑中的 2027-02 是同一个税款所属期：那些月份重算时按同期的几笔合并计算——\
         排在本月之后，本月就是它的同期的前一笔；排在本月之前，它封账时没有前一笔、会自己认领月份，\
         和本月重复算一个月的减除费用，差额只能在之后的月份补发或补扣"
    );

    // 2027-02 也封了账（归期变了，它要先重算）：这时再更正 2027-01，说明里提醒"两个已封账的月份落在同一期"
    f.calculate("2027-02");
    f.enter_system_numbers("2027-02", &ids);
    f.service
        .close_period(pay("2027-02"), day("2027-03-10"), "")
        .expect("封账 2027-02");
    let correction = f
        .service
        .correct_pay_date(pay(MONTH), day("2027-02-12"))
        .expect("更正回去");
    assert!(
        correction
            .note
            .starts_with("税款所属期从 2027-03 变成 2027-02，归期变了会影响个税的累计"),
        "{}",
        correction.note
    );
    assert!(
        !correction.note.contains("同一个税款所属期"),
        "2027-02 这一期没有别的月份了：{}",
        correction.note
    );
    let correction = f
        .service
        .correct_pay_date(pay(MONTH), day("2027-03-01"))
        .expect("再更正过去");
    assert_eq!(
        correction.note,
        "税款所属期从 2027-02 变成 2027-03，归期变了会影响个税的累计，差额在之后的月份做不计税的补发或补扣处理。\
         注意：它和已封账的 2027-02 是同一个税款所属期（两个已封账的月份落在同一期），请核对这几月的个税"
    );
}

// ---------- 快照复算 ----------

/// 封账之后复算全部一致；之后改了薪酬标准、改了参数，复算仍然一致（快照自包含）；把一行快照的 `result_json` 改掉之后
/// 复算报出不一致（工号、姓名、项目名称、存的数、重算的数）；没封账的月份没有快照可复算。
#[test]
fn replay_matches_after_inputs_change_and_reports_a_tampered_snapshot() {
    let f = Fixture::new("replay");
    let ids = ready(&f, THREE);
    f.remark(MONTH, ids[0], "备注（编造）");
    f.not_paid(MONTH, ids[2]);
    // 没封账：没有快照
    assert_eq!(
        message_of(f.service.replay_period(pay(MONTH)).expect_err("没封账")),
        format!("{MONTH} 还没有封账，没有快照可以复算")
    );
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");

    let replay = f.service.replay_period(pay(MONTH)).expect("复算");
    assert_eq!(
        (replay.month, replay.rows, replay.matched),
        (pay(MONTH), 3, 3)
    );
    assert!(replay.mismatches.is_empty());
    assert!(replay.notes.is_empty());
    assert_eq!(
        f.audit(codes::audit::REPLAY, codes::entity::PAY_SNAPSHOT)[0].summary,
        format!("复算 {MONTH}：3 人全部一致")
    );

    // 封账之后改薪酬标准、改参数：复算不查库里的这些，仍然一致
    let mut standard = f
        .service
        .salary_standards(Some(ids[0]))
        .expect("取薪酬标准")
        .into_iter()
        .find(|row| row.standard.employee_id == ids[0])
        .expect("有甲的标准")
        .standard;
    standard.amount_cents = yuan("240,000.00");
    f.service
        .save_salary_standard(&mut standard)
        .expect("改薪酬标准");
    f.service
        .save_pay_rule(
            pay_rule::keys::FIXED_RATIO,
            hr_domain::dates::YearMonth::parse("2026-01").expect("测试年月有效"),
            "0.50",
            "测试：编造的说明",
        )
        .expect("改参数");
    let replay = f.service.replay_period(pay(MONTH)).expect("复算");
    assert_eq!(replay.matched, 3, "{replay:?}");

    // 把甲那一行快照存的实发改掉 1 分：复算报出不一致——工号、姓名、项目名称、存的数、重算的数
    let jia = f
        .snapshots(MONTH)
        .into_iter()
        .find(|snapshot| snapshot.employee_id == ids[0])
        .expect("有甲的快照");
    let stored: PayLineResult = snapshot::decode_result(&jia.result_json).expect("解得回来");
    let original_net = stored.amounts[pay_item::NET_PAY];
    let mut tampered = stored.clone();
    tampered
        .amounts
        .insert(pay_item::NET_PAY.to_string(), original_net + 1);
    f.raw(|conn| {
        conn.execute(
            "UPDATE pay_snapshot SET result_json = ?1 WHERE id = ?2",
            rusqlite::params![
                serde_json::to_string(&tampered).expect("写成 JSON"),
                jia.id.0
            ],
        )
        .expect("改快照的结果")
    });
    let replay = f.service.replay_period(pay(MONTH)).expect("复算");
    assert_eq!((replay.rows, replay.matched), (3, 2));
    assert!(replay.notes.is_empty(), "{:?}", replay.notes);
    assert_eq!(replay.mismatches.len(), 1, "{:?}", replay.mismatches);
    let mismatch = &replay.mismatches[0];
    assert_eq!(
        (mismatch.employee_no.as_str(), mismatch.name.as_str()),
        ("T0001", "测试甲")
    );
    assert_eq!(
        mismatch.item_label,
        f.item(pay_item::NET_PAY).name,
        "项目的名称"
    );
    assert_eq!(
        (mismatch.stored_cents, mismatch.replayed_cents),
        (original_net + 1, original_net)
    );
    assert_eq!(
        f.audit(codes::audit::REPLAY, codes::entity::PAY_SNAPSHOT)[0].summary,
        format!("复算 {MONTH}：3 人里有 1 人不一致")
    );

    // 换一种改法：金额都相同，只有"计不计发"不一样——表达不成金额差异，原因写进 notes
    let mut retyped = stored.clone();
    retyped.included = false;
    f.raw(|conn| {
        conn.execute(
            "UPDATE pay_snapshot SET result_json = ?1 WHERE id = ?2",
            rusqlite::params![
                serde_json::to_string(&retyped).expect("写成 JSON"),
                jia.id.0
            ],
        )
        .expect("改快照的结果")
    });
    let replay = f.service.replay_period(pay(MONTH)).expect("复算");
    assert_eq!((replay.rows, replay.matched), (3, 2));
    assert!(replay.mismatches.is_empty());
    assert_eq!(
        replay.notes,
        [
            "测试甲（T0001）：计不计发、被改过的计算项或备注的文字和封账时存的不一样（金额都相同）"
                .to_string()
        ]
    );

    // 快照本身读不出来：也只算不一致，原因写进 notes
    f.raw(|conn| {
        conn.execute(
            "UPDATE pay_snapshot SET document_json = ?1 WHERE id = ?2",
            rusqlite::params!["不是快照的文本", jia.id.0],
        )
        .expect("改快照的输入")
    });
    let replay = f.service.replay_period(pay(MONTH)).expect("复算");
    assert_eq!(replay.matched, 2);
    assert_eq!(replay.notes.len(), 1);
    assert!(
        replay.notes[0].starts_with("测试甲（T0001）："),
        "{}",
        replay.notes[0]
    );
    assert!(
        replay.notes[0].contains("认不出这份快照"),
        "{}",
        replay.notes[0]
    );
}

/// 快照样例重新编一遍再解回来和原来的一样（服务层写的快照走的是领域层那套编解码）。
#[test]
fn a_snapshot_written_by_closing_round_trips_through_the_domain_codec() {
    let f = Fixture::new("round_trip");
    ready(&f, THREE);
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");
    let snapshot = &f.snapshots(MONTH)[0];
    let document = snapshot::decode(&snapshot.document_json).expect("解得回来");
    assert_eq!(document.format, snapshot::SNAPSHOT_FORMAT);
    assert_eq!(
        snapshot::decode(&snapshot::encode(&document).expect("编码")).expect("解码"),
        document
    );
}
