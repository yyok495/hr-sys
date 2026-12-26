//! WP16 的验收：和扣缴端核对税额的用例（`hr_app::pay::tax_check`）——录入扣缴端税额、逐人比对、按扣缴端的数改 R
//! （二期开发方案 3.6；存储与服务分册 4.7、7.2）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例。员工档案、薪酬标准、参数用 `hr-storage` 的仓储函数直接写进同一个
//! 数据文件（编造的数据），月份走 WP10 的 `create_period`、`set_included`、`void_period`，计算、恢复系统数走 WP11 的
//! `calculate_payroll`、`clear_override`，扣除记录走 WP13 的 `save_tax_deduction`，税款差额走 WP15 的 `save_adjustment`、
//! `void_adjustment`。一处别的包的用例这里还没有，测试里直接写库做出同样的效果：已封账的月份（WP17 的 `close_period`，
//! 带着一人一行快照）。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，期望值写成 `yuan("…")`
//! 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。几个期望值是照着默认参数手算的
//! （年薪 180,000.00：固定工资 = 180,000 × 0.40 ÷ 12 = 6,000.00，预发绩效 = 180,000 × 0.60 × 0.30 ÷ 12 = 2,700.00，
//! 应发 8,700.00；本纳税年度第一期的税 =（8,700 − 5,000）× 3% = 111.00；每月另有一条 400.00 的扣除时 =
//! （8,700 − 400 − 5,000）× 3% = 99.00；同一税款所属期两笔合起来 =（8,700 × 2 − 5,000）× 3% = 372.00，减除费用只计一次，
//! 第二笔 = 372.00 − 第一笔），另有 `Fixture::expected_lines` 拿领域层对着库里的输入再算一遍互相印证。每个测试用自己的
//! 临时目录（系统临时目录下带进程号的本项目专属目录），测完清理。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::tax_check::{AgentTaxSource, FIELD_AMOUNT, FIELD_EMPLOYEES, FIELD_PERSON};
use hr_app::pay::view::{PayLineView, PayrollView, TaxCheckRow, TaxCheckView};
use hr_app::{AppError, HrService};
use hr_domain::DomainError;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, EntryOrigin, NoTaxCategory, PayAdjustment, PayAdjustmentId, PayItem, PayMember,
    PayMonth, PayPeriod, PayRule, PayRuleId, PaySnapshot, PeriodStatus, SalaryStandard,
    SalaryStandardId, SnapshotId, StandardSource, TaxDeduction, TaxDeductionId, TaxMethod,
    TaxPeriod,
};
use hr_domain::pay_rule;
use hr_domain::payroll_run::PayLineResult;
use hr_domain::snapshot::{self, SnapshotDoc};
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 「不计发原因」里"借调"的编码（预置的取值）。
const OFF_SECONDMENT: &str = "secondment";
/// 「扣除项目」里"继续教育"的编码（预置的取值）。
const KIND_CONTINUING_EDUCATION: &str = "continuing_education";
/// 封账时写的"已于某日封账"里的日子：`ensure_editable` 的提示取封账时间的日期部分。
const CLOSED_AT: &str = "2027-02-10 18:00:00";
/// 测试里作废月份、作废补差的原因（编造）。
const VOID_REASON: &str = "测试：编造的作废原因";
/// 测试里登记税款差额的原因（编造）。
const DIFFERENCE_REASON: &str = "测试：编造的税款差额原因";

/// 给编造的身份证号编流水号，保证两个人不一样。
static ID_SEQUENCE: AtomicU32 = AtomicU32::new(1);

/// 以元为单位的金额换成整数"分"（`6,000.00` → 600000）。
fn yuan(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

/// `Some(以元给的数)`。
fn s(text: &str) -> Option<i64> {
    Some(yuan(text))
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

/// 核对表一行的四个数：（系统数，生效的 R，扣缴端数，差额）。
fn figures(row: &TaxCheckRow) -> (Option<i64>, Option<i64>, Option<i64>, Option<i64>) {
    (
        row.system_cents,
        row.stored_cents,
        row.agent_cents,
        row.diff_cents,
    )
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
            "hr_sys_app_pay_tax_check_{tag}_{}",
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

    /// 登记一段年薪制的薪酬标准，年度薪酬 180,000.00，从 2026-01 起一直有效（固定工资 6,000.00 + 预发绩效 2,700.00 =
    /// 应发 8,700.00）。
    fn standard(&self, employee: EmployeeId) -> SalaryStandardId {
        self.raw(|conn| {
            let mut standard = SalaryStandard {
                id: SalaryStandardId(0),
                employee_id: employee,
                method: hr_domain::pay_model::PayMethod::Annual,
                effective_from: hr_domain::dates::YearMonth::parse("2026-01")
                    .expect("测试年月有效"),
                effective_to: None,
                amount_cents: yuan("180,000.00"),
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
            for spec in pay_rule::RULES {
                if let Some(value) = pay_rule::default_value(spec.key)
                    && !value.is_empty()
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

    /// 新建一个月份并算一遍：计划发放日期是 `pay_date`，税款所属期由服务层按它带出。
    fn create(&self, month: &str, pay_date: &str) -> PayPeriod {
        self.create_in_tax_period(month, pay_date, None)
    }

    /// 新建一个月份并算一遍；`tax_period` 给了就用给的（`None` 时按计划发放日期带出）。
    fn create_in_tax_period(
        &self,
        month: &str,
        pay_date: &str,
        tax_period: Option<&str>,
    ) -> PayPeriod {
        let period = self
            .service
            .create_period(pay(month), day(pay_date), tax_period.map(tp))
            .expect("新建工资月份");
        self.service.calculate_payroll(pay(month)).expect("计算");
        period
    }

    /// 某个月份记录的现值。
    fn period(&self, month: &str) -> PayPeriod {
        self.raw(|conn| {
            repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了")
        })
    }

    /// 某人在某个月的名单行（还在名单里的）。
    fn member(&self, month: &str, employee: EmployeeId) -> PayMember {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            repo::pay::pay_member_of(conn, period.id, employee)
                .expect("取名单行")
                .expect("在名单里")
        })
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

    /// 某人某项目的格：（生效的金额，系统数，来源）；没有这一格返回 `None`。
    fn cell(
        &self,
        month: &str,
        employee: EmployeeId,
        code: &str,
    ) -> Option<(Option<i64>, Option<i64>, EntryOrigin)> {
        let member = self.member(month, employee);
        let item = self.item(code);
        self.raw(|conn| {
            repo::pay::pay_entries_of(conn, member.id)
                .expect("读格子")
                .into_iter()
                .find(|entry| entry.item_id == item.id)
                .map(|entry| (entry.amount_cents, entry.system_cents, entry.origin))
        })
    }

    /// 某个月的税额核对数据（走服务层）。
    fn check(&self, month: &str) -> TaxCheckView {
        self.service
            .tax_check(pay(month))
            .expect("取税额核对的数据")
    }

    /// 核对表里某个人的那一行。
    fn row(&self, month: &str, employee: EmployeeId) -> TaxCheckRow {
        self.check(month)
            .rows
            .into_iter()
            .find(|row| row.employee_id == employee)
            .unwrap_or_else(|| panic!("{month} 的核对表里没有员工编号 {}", employee.0))
    }

    /// 录入扣缴端税额（手工录入）：`figures` 是（人，以元给的税额）。返回写入的人数。
    fn enter(&self, month: &str, figures: &[(EmployeeId, &str)]) -> usize {
        let rows: Vec<(EmployeeId, i64)> = figures
            .iter()
            .map(|(employee, cents)| (*employee, yuan(cents)))
            .collect();
        self.service
            .set_agent_tax(pay(month), &rows, AgentTaxSource::Typed)
            .expect("录入扣缴端税额")
    }

    /// 直接把一个编辑中的月份改成已封账，不写快照（封账本身的用例在 WP17）。只用来看"已封账的月份写不进去"。
    fn close(&self, month: &str, closed_at: &str) {
        self.raw(|conn| {
            let mut period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            assert_eq!(period.status, PeriodStatus::Open, "只有编辑中的月份能封账");
            period.status = PeriodStatus::Closed;
            period.closed_at = closed_at.to_string();
            period.closed_by = "测试封账人".to_string();
            repo::pay::update_pay_period(conn, &period, AT, BY).expect("直接改成已封账");
        });
    }

    /// 按封账的顺序把一个编辑中的月份封掉，带上快照（封账本身的用例在 WP17）：给每个进了输入的人写一行快照——
    /// 输入取现在的装配结果，结果取对着它再算一遍的那一行——再把状态改成已封账。之后的月份装配个税累计时，
    /// 这一笔才算"本期之前的月份"。调用前先点过"计算"。
    fn close_with_snapshots(&self, month: &str, closed_at: &str) {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            assert_eq!(period.status, PeriodStatus::Open, "只有编辑中的月份能封账");
            let assembled = hr_app::pay::input::assemble_readonly(conn, &period).expect("装配");
            assert!(assembled.skipped.is_empty(), "{:?}", assembled.skipped);
            let output = hr_domain::payroll_run::calculate(&assembled.input).expect("整月算得出来");
            assert!(output.problems.is_empty(), "{:?}", output.problems);
            let tx = conn.unchecked_transaction().expect("事务");
            for (index, line) in output.lines.iter().enumerate() {
                let mut input = assembled.input.clone();
                input.employees = vec![assembled.input.employees[index].clone()];
                let document = SnapshotDoc {
                    format: snapshot::SNAPSHOT_FORMAT,
                    input,
                };
                let mut row = PaySnapshot {
                    id: SnapshotId(0),
                    period_id: period.id,
                    employee_id: line.employee_id,
                    document_json: snapshot::encode(&document).expect("编码快照"),
                    result_json: serde_json::to_string(line).expect("结果写成 JSON"),
                    appendix_json: "[]".to_string(),
                    taken_at: closed_at.to_string(),
                    taken_by: BY.to_string(),
                };
                repo::pay::insert_pay_snapshot(&tx, &mut row).expect("写快照");
            }
            let mut closed = period.clone();
            closed.status = PeriodStatus::Closed;
            closed.closed_at = closed_at.to_string();
            closed.closed_by = "测试封账人".to_string();
            repo::pay::update_pay_period(&tx, &closed, AT, BY).expect("封账");
            tx.commit().expect("提交");
        });
    }

    /// 某个月的页面数据（走服务层）。
    fn view(&self, month: &str) -> PayrollView {
        self.service.payroll(pay(month)).expect("取页面数据")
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

    /// 用领域层对着库里的输入再算一遍（不写库），按工号给出每个人算出来的那一行；测试拿它和库里存的格互相印证。
    fn expected_lines(&self, month: &str) -> BTreeMap<String, PayLineResult> {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            let assembled = hr_app::pay::input::assemble_readonly(conn, &period).expect("装配");
            let output = hr_domain::payroll_run::calculate(&assembled.input).expect("算得出来");
            assembled
                .input
                .employees
                .iter()
                .zip(output.lines)
                .map(|(employee, line)| (employee.employee_no.clone(), line))
                .collect()
        })
    }

    /// 领域层装配某个工资月份时，给某人算的"同期的前几笔已经扣掉的税"（`already_withheld_cents`）：核对表和改 R 用的
    /// "前几笔已经扣掉的数"要和它是同一个定义，测试拿它互相印证。
    fn already_withheld(&self, month: &str, employee: EmployeeId) -> i64 {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            let assembled = hr_app::pay::input::assemble_readonly(conn, &period).expect("装配");
            assembled
                .input
                .employees
                .iter()
                .find(|who| who.employee_id == employee)
                .unwrap_or_else(|| panic!("{month} 的输入里没有员工编号 {}", employee.0))
                .tax
                .already_withheld_cents
        })
    }
}

// ---------- 场景 ----------

/// 参数按参考值；每个人都登记成在岗、年薪制 180,000.00。返回每个人的编号，顺序同 `names`。
fn people(f: &Fixture, names: &[(&str, &str)]) -> Vec<EmployeeId> {
    f.seed_rules();
    names
        .iter()
        .map(|(employee_no, name)| {
            let employee = f.on_duty(employee_no, name);
            f.standard(employee);
            employee
        })
        .collect()
}

/// 一个月的场景：2027-01 工资表（2027-02-10 发放，税款所属期 2027-02，本纳税年度第一期），算过一遍。每个人的 R 都是 111.00。
fn one_month(f: &Fixture, names: &[(&str, &str)]) -> Vec<EmployeeId> {
    let ids = people(f, names);
    f.create("2027-01", "2027-02-10");
    ids
}

/// 同一税款所属期的两份工资表（都还在编辑中）：2026-12 工资表（2027-01-10 发放，税款所属期按发放日期带出 = 2027-01）、
/// 2027-01 工资表（2027-01-25 发放，税款所属期手工指定为 2027-01），都算过一遍。两笔的 R 这时都是 111.00——前一笔没封账，
/// 累计只认已封账的月份，后一笔各算各的。前一笔带着快照封账、后一笔重算之后：这一期合起来 372.00，第二笔 = 372.00 − 111.00 = 261.00。
fn two_payments(f: &Fixture, names: &[(&str, &str)]) -> Vec<EmployeeId> {
    let ids = people(f, names);
    f.create("2026-12", "2027-01-10");
    f.create_in_tax_period("2027-01", "2027-01-25", Some("2027-01"));
    ids
}

/// 同 [`two_payments`]，但第一笔每个人的 R 已经按扣缴端的数改成了 100.00（系统数 111.00 留着），并且带着快照封了账。
/// 这时第二笔的 R = 372.00 − 100.00 = 272.00。
fn two_payments_after_an_overridden_first(f: &Fixture, names: &[(&str, &str)]) -> Vec<EmployeeId> {
    let ids = people(f, names);
    f.create("2026-12", "2027-01-10");
    // 第一笔此刻是这一期里唯一的一笔，也就是最后一笔：可以录入、可以按扣缴端的数改
    let figures: Vec<(EmployeeId, &str)> = ids.iter().map(|id| (*id, "100.00")).collect();
    assert_eq!(f.enter("2026-12", &figures), ids.len());
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2026-12"), &ids)
            .expect("按扣缴端的数改第一笔的 R"),
        ids.len()
    );
    f.close_with_snapshots("2026-12", CLOSED_AT);
    f.create_in_tax_period("2027-01", "2027-01-25", Some("2027-01"));
    ids
}

/// 一条某人从本月税款所属期起、一直有效的扣除记录：继续教育，每月 `amount`（以元给）。
fn monthly_deduction(f: &Fixture, month: &str, employee: EmployeeId, amount: &str) -> TaxDeduction {
    TaxDeduction {
        id: TaxDeductionId(0),
        employee_id: employee,
        kind: KIND_CONTINUING_EDUCATION.to_string(),
        amount_cents: yuan(amount),
        start_month: f.period(month).tax_period,
        end_month: None,
        note: String::new(),
        voided: false,
    }
}

/// 同一税款所属期两份工资表、前一笔已经带着快照封了账、后一笔重算过：前一笔的 R 是 111.00；后一笔这一期合起来 372.00，
/// 减去前一笔 = 261.00。返回每个人的编号，顺序同 `names`。
fn closed_earlier_payment(f: &Fixture, names: &[(&str, &str)]) -> Vec<EmployeeId> {
    let ids = two_payments(f, names);
    f.close_with_snapshots("2026-12", CLOSED_AT);
    f.service
        .calculate_payroll(pay("2027-01"))
        .expect("前一笔封账之后重算后一笔");
    ids
}

/// 在 `month` 给某人登记一笔税款差额，关联原月份 `origin`（走 WP15 的 `save_adjustment`，保存后自动重算）：
/// `refund` 为真是"退还多扣的税款"（金额为正），为假是"补收少扣的税款"（金额为负）。`amount` 以元给、不带符号。
fn tax_difference(
    f: &Fixture,
    month: &str,
    employee: EmployeeId,
    amount: &str,
    refund: bool,
    origin: &str,
) -> PayAdjustmentId {
    let mut record = PayAdjustment {
        id: PayAdjustmentId(0),
        period_id: f.period(month).id,
        employee_id: employee,
        kind: AdjustmentKind::TaxDifference,
        amount_cents: if refund { yuan(amount) } else { -yuan(amount) },
        tax_method: TaxMethod::None,
        category: Some(if refund {
            NoTaxCategory::RefundTax
        } else {
            NoTaxCategory::CollectTax
        }),
        in_gross: false,
        in_union_base: false,
        reason: DIFFERENCE_REASON.to_string(),
        origin_period_id: Some(f.period(origin).id),
        auto: false,
        voided: false,
    };
    f.service
        .save_adjustment(&mut record)
        .expect("登记税款差额");
    record.id
}

// ---------- 录入后逐人三项都有 ----------

/// 录入扣缴端税额之后，每个计发的人一行，系统数、生效的 R、扣缴端数和差额都有：和扣缴端一致的差额是 0，不一致的差额是
/// "扣缴端数 − 生效的 R"，没录的人扣缴端数和差额是空的。不计发的人不列。名单行上记下了数、来源、操作人；日志一条。
#[test]
fn after_entering_agent_figures_every_person_has_three_numbers() {
    let f = Fixture::new("three_numbers");
    let ids = one_month(
        &f,
        &[
            ("T0001", "测试甲"),
            ("T0002", "测试乙"),
            ("T0003", "测试丙"),
            ("T0004", "测试丁"),
        ],
    );
    let [jia, yi, bing, ding] = ids[..] else {
        panic!("场景里是四个人");
    };
    f.not_paid("2027-01", ding);

    // 还没录：每个人只有系统数和生效的 R，都是 111.00
    let before = f.check("2027-01");
    assert_eq!(before.month, pay("2027-01"));
    assert_eq!(before.tax_period, tp("2027-02"));
    assert!(before.siblings.is_empty());
    assert_eq!(
        before.rows.len(),
        3,
        "不计发的人没有税额，不列：{:?}",
        before.rows
    );
    for row in &before.rows {
        assert_eq!(figures(row), (s("111.00"), s("111.00"), None, None));
        assert!(!row.overridden);
    }

    let written = f
        .service
        .set_agent_tax(
            pay("2027-01"),
            &[(jia, yuan("111.00")), (yi, yuan("100.00"))],
            AgentTaxSource::Typed,
        )
        .expect("录入扣缴端税额");
    assert_eq!(written, 2, "返回写入的人数");

    let view = f.check("2027-01");
    // 行的顺序同一期名册：按工号
    assert_eq!(
        view.rows
            .iter()
            .map(|row| row.employee_id)
            .collect::<Vec<_>>(),
        [jia, yi, bing]
    );
    let jia_row = f.row("2027-01", jia);
    assert_eq!(
        (jia_row.employee_no.as_str(), jia_row.name.as_str()),
        ("T0001", "测试甲")
    );
    assert_eq!(
        figures(&jia_row),
        (s("111.00"), s("111.00"), s("111.00"), s("0.00"))
    );
    assert!(!jia_row.overridden, "没按扣缴端的数改过");
    assert_eq!(
        figures(&f.row("2027-01", yi)),
        (s("111.00"), s("111.00"), s("100.00"), s("-11.00"))
    );
    assert_eq!(
        figures(&f.row("2027-01", bing)),
        (s("111.00"), s("111.00"), None, None)
    );
    assert_eq!(view.unresolved, 1, "只有乙一个人有差异");
    assert_eq!(view.without_agent_tax(), 1, "丙还没录");

    // 名单行上记下了数、时间、操作人、来源；不计发的丁没有
    let member = f.member("2027-01", jia);
    assert_eq!(member.agent_tax_cents, s("111.00"));
    assert!(!member.agent_tax_at.is_empty(), "记下录入的时间");
    assert_eq!(member.agent_tax_by, BY);
    assert_eq!(member.agent_tax_source, "typed");
    assert_eq!(f.member("2027-01", ding).agent_tax_cents, None);

    // 日志：一条，对象是月份，摘要里不写金额
    let log = f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD);
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(log[0].entity_id, "2027-01");
    assert_eq!(log[0].actor, BY);
    assert_eq!(
        log[0].summary,
        "录入 2027-01 的扣缴端税额：2 人（手工录入）"
    );
}

/// 没录扣缴端税额的人数从核对表的行里数出来（面板汇总行"已录入扣缴端税额 N 人"、封账前的检查第 ⑤ 条都用它）；
/// 没录的人不算"未处理的差异"。
#[test]
fn people_without_agent_figures_are_counted() {
    let f = Fixture::new("without_figures");
    let ids = one_month(
        &f,
        &[
            ("T0001", "测试甲"),
            ("T0002", "测试乙"),
            ("T0003", "测试丙"),
        ],
    );
    let [jia, yi, _bing] = ids[..] else {
        panic!("场景里是三个人");
    };

    let view = f.check("2027-01");
    assert_eq!(view.rows.len(), 3);
    assert_eq!(view.without_agent_tax(), 3, "一个都还没录");
    assert_eq!(view.unresolved, 0, "没录的人不算未处理的差异");

    f.enter("2027-01", &[(jia, "111.00")]);
    let view = f.check("2027-01");
    assert_eq!(view.without_agent_tax(), 2);
    assert_eq!(view.unresolved, 0, "甲的数和系统数一致");

    // 乙的数和系统数不一致：他录了，但有一处差异
    f.enter("2027-01", &[(yi, "100.00")]);
    let view = f.check("2027-01");
    assert_eq!(view.without_agent_tax(), 1, "还剩丙没录");
    assert_eq!(view.rows.len() - view.without_agent_tax(), 2, "已录入 2 人");
    assert_eq!(view.unresolved, 1);
}

// ---------- 按扣缴端的数改 R ----------

/// 按扣缴端的数改 R 之后：R 等于扣缴端的数，系统数留着，格标成"改过的"，实发按它重算；核对表上差额 0.00、
/// `unresolved` 归零；日志一条，带着姓名、不带金额。别人不动。
#[test]
fn applying_agent_tax_makes_r_the_agent_number_keeps_the_system_number_marks_the_override_and_logs()
{
    let f = Fixture::new("apply");
    let ids = one_month(&f, &[("T0001", "测试甲"), ("T0002", "测试乙")]);
    let [jia, yi] = ids[..] else {
        panic!("场景里是两个人");
    };
    let before = f.view("2027-01");
    assert_eq!(amount(&before, jia, pay_item::INCOME_TAX), s("111.00"));
    let net_before = amount(&before, jia, pay_item::NET_PAY).expect("有实发");
    assert!(line_of(&before, jia).overrides.is_empty());

    f.enter("2027-01", &[(jia, "120.00")]);
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("111.00"), s("111.00"), s("120.00"), s("9.00"))
    );
    assert_eq!(f.check("2027-01").unresolved, 1);

    let changed = f
        .service
        .apply_agent_tax(pay("2027-01"), &[jia])
        .expect("按扣缴端的数改 R");
    assert_eq!(changed, 1);

    // 那一格：生效的数是扣缴端的数，系统数留着，来源是"改过的"
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("120.00"), s("111.00"), EntryOrigin::Override))
    );
    // 页面上：R 是扣缴端的数，系统数另给，这一格在"改过的"清单里；实发少了 9.00（税多了 9.00，工会经费不变）
    let after = f.view("2027-01");
    let line = line_of(&after, jia);
    assert_eq!(line.amounts.get(pay_item::INCOME_TAX), Some(&s("120.00")));
    assert_eq!(line.system.get(pay_item::INCOME_TAX), Some(&s("111.00")));
    assert_eq!(line.overrides, vec![pay_item::INCOME_TAX.to_string()]);
    assert_eq!(
        amount(&after, jia, pay_item::NET_PAY),
        Some(net_before - yuan("9.00"))
    );
    assert!(!after.needs_recalc, "改 R 的同一个事务里重算过了");
    // 领域层对着库里的输入（含改过的 R）再算一遍，也是这个数
    let expected = f.expected_lines("2027-01");
    let expected_line = &expected["T0001"];
    assert_eq!(
        expected_line.amounts.get(pay_item::INCOME_TAX),
        Some(&yuan("120.00"))
    );
    assert_eq!(
        expected_line.overrides,
        vec![pay_item::INCOME_TAX.to_string()]
    );
    assert_eq!(expected_line.net_cents, Some(net_before - yuan("9.00")));

    // 别人不动
    assert_eq!(
        f.cell("2027-01", yi, pay_item::INCOME_TAX),
        Some((s("111.00"), s("111.00"), EntryOrigin::Calculated))
    );

    // 核对表：系统数、生效的 R、扣缴端数都看得到，差额 0.00
    let view = f.check("2027-01");
    let row = f.row("2027-01", jia);
    assert_eq!(
        figures(&row),
        (s("111.00"), s("120.00"), s("120.00"), s("0.00"))
    );
    assert!(row.overridden, "格角上有记号");
    assert_eq!(view.unresolved, 0, "差异处理完了");
    assert!(!f.row("2027-01", yi).overridden);

    // 日志：一条，对象是工资表（编号是月份），带着姓名，不带金额
    let log = f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY);
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(log[0].entity_id, "2027-01");
    assert_eq!(log[0].actor, BY);
    assert_eq!(
        log[0].summary,
        "2027-01 按扣缴端的数修改了 1 人的代扣个人所得税（测试甲）"
    );
    assert!(
        !log[0].summary.contains("120") && !log[0].summary.contains("111"),
        "摘要里不写金额：{}",
        log[0].summary
    );

    // 录入那一步也有一条日志，两条都是 tax_check
    assert_eq!(
        f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD)
            .len(),
        1
    );
}

/// 未处理的差异处数随处理归零：两处差异逐个处理掉；改过之后再录一个不同的数，差额重新出现；恢复成系统数（WP11）之后
/// 和扣缴端的差又成了未处理的差异，再按扣缴端的数改一次才归零。
#[test]
fn unresolved_drops_to_zero() {
    let f = Fixture::new("unresolved");
    let ids = one_month(&f, &[("T0001", "测试甲"), ("T0002", "测试乙")]);
    let [jia, yi] = ids[..] else {
        panic!("场景里是两个人");
    };

    f.enter("2027-01", &[(jia, "100.00"), (yi, "130.00")]);
    assert_eq!(f.check("2027-01").unresolved, 2);
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("111.00"), s("111.00"), s("100.00"), s("-11.00"))
    );
    assert_eq!(
        figures(&f.row("2027-01", yi)),
        (s("111.00"), s("111.00"), s("130.00"), s("19.00"))
    );

    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[jia])
            .expect("处理甲"),
        1
    );
    assert_eq!(f.check("2027-01").unresolved, 1, "还剩乙");
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("111.00"), s("100.00"), s("100.00"), s("0.00"))
    );
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[yi])
            .expect("处理乙"),
        1
    );
    assert_eq!(f.check("2027-01").unresolved, 0);
    assert_eq!(
        f.cell("2027-01", yi, pay_item::INCOME_TAX),
        Some((s("130.00"), s("111.00"), EntryOrigin::Override))
    );

    // 扣缴端后来给了别的数：改过的 R 和新的数又对不上
    f.enter("2027-01", &[(jia, "125.00")]);
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("111.00"), s("100.00"), s("125.00"), s("25.00"))
    );
    assert_eq!(f.check("2027-01").unresolved, 1);

    // 恢复成系统计算的数：R 回到 111.00，记号消失，和扣缴端的 125.00 又是一处差异
    f.service
        .clear_override(pay("2027-01"), jia, pay_item::INCOME_TAX)
        .expect("恢复系统数");
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("111.00"), s("111.00"), EntryOrigin::Calculated))
    );
    let row = f.row("2027-01", jia);
    assert_eq!(
        figures(&row),
        (s("111.00"), s("111.00"), s("125.00"), s("14.00"))
    );
    assert!(!row.overridden);
    assert_eq!(f.check("2027-01").unresolved, 1);

    // 再按扣缴端的数改一次
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[jia])
            .expect("再改一次"),
        1
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("125.00"), s("111.00"), EntryOrigin::Override))
    );
    assert_eq!(f.check("2027-01").unresolved, 0);
}

// ---------- 同一税款所属期两份工资表 ----------

/// 同一税款所属期两份工资表：扣缴端的数录在**后一笔**上，后一笔比对的是两笔合起来的数（系统数之和、生效的 R 之和）；
/// 已封账的前一笔只看自己的数。按扣缴端的数改 R 改的也是后一笔，值 = 扣缴端的数 − 前一笔的 R。
#[test]
fn figures_go_on_the_later_month_when_two_months_share_a_tax_period_and_the_comparison_sums_both() {
    let f = Fixture::new("two_payments");
    let ids = two_payments(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };

    // 两笔都还在编辑中时各算各的：前一笔没封账，不算"本期之前的月份"，后一笔也按本纳税年度第一期算——两笔的 R 都是 111.00
    assert_eq!(
        f.cell("2026-12", jia, pay_item::INCOME_TAX),
        Some((s("111.00"), s("111.00"), EntryOrigin::Calculated))
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("111.00"), s("111.00"), EntryOrigin::Calculated))
    );

    // 前一笔还没封账：它的数还会变，后一笔先只看自己的
    let open = f.check("2027-01");
    assert!(open.siblings.is_empty(), "前一笔还没封账，不合进来");
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("111.00"), s("111.00"), None, None)
    );

    // 前一笔封账，后一笔重算：这一期合起来 372.00（减除费用只计一次），第二笔 = 372.00 − 111.00 = 261.00
    f.close_with_snapshots("2026-12", CLOSED_AT);
    f.service
        .calculate_payroll(pay("2027-01"))
        .expect("前一笔封账之后重算后一笔");
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("261.00"), s("261.00"), EntryOrigin::Calculated))
    );
    assert_eq!(
        f.expected_lines("2027-01")["T0001"]
            .amounts
            .get(pay_item::INCOME_TAX),
        Some(&yuan("261.00"))
    );

    let view = f.check("2027-01");
    assert_eq!(view.siblings, vec![pay("2026-12")]);
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("372.00"), s("372.00"), None, None),
        "三列是这一期合起来的数"
    );
    // 已封账的前一笔事后查：只看自己的数，扣缴端数是空的（数录在后一笔上）
    let earlier = f.check("2026-12");
    assert!(earlier.siblings.is_empty());
    assert_eq!(
        figures(&f.row("2026-12", jia)),
        (s("111.00"), s("111.00"), None, None)
    );

    // 数录在后一笔上：扣缴端给的是这一期合起来的数
    assert_eq!(f.enter("2027-01", &[(jia, "372.00")]), 1);
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("372.00"), s("372.00"), s("372.00"), s("0.00"))
    );
    f.enter("2027-01", &[(jia, "380.00")]);
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("372.00"), s("372.00"), s("380.00"), s("8.00"))
    );
    assert_eq!(f.check("2027-01").unresolved, 1);

    // 按扣缴端的数改：新的 R = 380.00 − 前一笔的 111.00 = 269.00
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[jia])
            .expect("按扣缴端的数改后一笔"),
        1
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("269.00"), s("261.00"), EntryOrigin::Override))
    );
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("372.00"), s("380.00"), s("380.00"), s("0.00"))
    );
    assert_eq!(f.check("2027-01").unresolved, 0);
    // 已封账的前一笔原样没动
    assert_eq!(
        f.cell("2026-12", jia, pay_item::INCOME_TAX),
        Some((s("111.00"), s("111.00"), EntryOrigin::Calculated))
    );
    assert_eq!(f.period("2026-12").status, PeriodStatus::Closed);
}

/// 同期的前一笔封账之后，在后一笔上按扣缴端的数改 R：新的 R = 扣缴端的数（这一期合起来的）− 前一笔生效的 R
/// （前一笔的 R 自己也被改成过扣缴端的数，按改过的数算）。
#[test]
fn applying_agent_tax_on_the_later_month_subtracts_the_earlier_months_tax() {
    let f = Fixture::new("subtract_earlier");
    let ids = two_payments_after_an_overridden_first(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };

    // 后一笔的 R：这一期合起来 372.00，前一笔已经扣了 100.00 → 272.00
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("272.00"), s("272.00"), EntryOrigin::Calculated))
    );
    assert_eq!(
        f.expected_lines("2027-01")["T0001"]
            .amounts
            .get(pay_item::INCOME_TAX),
        Some(&yuan("272.00"))
    );
    assert_eq!(f.check("2027-01").siblings, vec![pay("2026-12")]);

    // 扣缴端这一期的数是 350.00：合起来生效的 R 是 100.00 + 272.00 = 372.00，差 −22.00
    f.enter("2027-01", &[(jia, "350.00")]);
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("383.00"), s("372.00"), s("350.00"), s("-22.00"))
    );

    // 新的 R = 350.00 − 100.00 = 250.00（不是 350.00：前一笔已经扣掉了 100.00）
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[jia])
            .expect("按扣缴端的数改后一笔"),
        1
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("250.00"), s("272.00"), EntryOrigin::Override))
    );
    let row = f.row("2027-01", jia);
    assert_eq!(
        figures(&row),
        (s("383.00"), s("350.00"), s("350.00"), s("0.00"))
    );
    assert!(row.overridden);
    assert_eq!(f.check("2027-01").unresolved, 0);

    // 已封账的前一笔原样没动：还是改成扣缴端的数的那一格
    assert_eq!(
        f.cell("2026-12", jia, pay_item::INCOME_TAX),
        Some((s("100.00"), s("111.00"), EntryOrigin::Override))
    );
    assert_eq!(f.period("2026-12").status, PeriodStatus::Closed);
}

/// 前一笔的 R 被改成扣缴端的数之后封了账：后一笔合起来的系统数取前一笔 `pay_entry.system_cents`（111.00），
/// 不是它生效的 R（100.00）；合起来生效的 R 另按生效的数加（100.00 + 272.00）。
#[test]
fn the_system_number_of_a_closed_earlier_month_comes_from_its_entries() {
    let f = Fixture::new("system_of_earlier");
    let ids = two_payments_after_an_overridden_first(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    assert_eq!(
        f.cell("2026-12", jia, pay_item::INCOME_TAX),
        Some((s("100.00"), s("111.00"), EntryOrigin::Override)),
        "前一笔：生效的 R 是扣缴端的数，系统数留着"
    );
    let row = f.row("2027-01", jia);
    assert_eq!(
        row.system_cents,
        // 111.00 + 272.00：系统数取前一笔格里的系统数
        s("383.00"),
        "合起来的系统数不是按生效的 R 加出来的 372.00"
    );
    assert_eq!(
        row.stored_cents,
        // 100.00 + 272.00：生效的 R 取前一笔格里生效的数
        s("372.00"),
        "合起来生效的 R 不是按系统数加出来的 383.00"
    );
    assert!(!row.overridden, "后一笔自己还没改过");
}

// ---------- 同期前几笔上挂着的税款差额 ----------

/// 前几笔"已经扣掉的"要按"存下的 R − 挂在前几笔上的税款差额"算（和 `pay/input.rs` 装配已预扣税额是同一个定义）。
/// 前一笔多扣了 11.00（已封账，R = 111.00 改不了），扣缴端这一期一共只扣 100.00：没登记税款差额时后一笔的 R 会是负数，
/// 被拒；在后一笔上登记一笔"退还多扣的税款"关联前一笔之后，后一笔按扣缴端的数改 R 得到 0.00，这一期实际扣走
/// 111.00 − 11.00 + 0.00 = 100.00，差额归零。作废那笔税款差额，累计和差额都变回去。
#[test]
fn a_refund_on_the_earlier_payment_lets_the_later_one_reconcile() {
    let f = Fixture::new("refund_earlier");
    let ids = closed_earlier_payment(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("261.00"), s("261.00"), EntryOrigin::Calculated))
    );
    assert_eq!(f.already_withheld("2027-01", jia), yuan("111.00"));

    // 扣缴端这一期一共只扣 100.00，比前一笔已经扣掉的 111.00 还少
    f.enter("2027-01", &[(jia, "100.00")]);
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("372.00"), s("372.00"), s("100.00"), s("-272.00"))
    );
    assert_eq!(f.check("2027-01").unresolved, 1);
    let error = f
        .service
        .apply_agent_tax(pay("2027-01"), &[jia])
        .expect_err("后一笔的 R 会是负数");
    let issues = issues_of(error);
    assert_eq!(issues.len(), 1, "{issues:?}");
    let message = issues[0].message.clone();
    assert!(message.contains("前几笔已经扣掉的还少"), "{message}");
    assert!(message.contains("税款差额"), "话里要指出路：{message}");
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("261.00"), s("261.00"), EntryOrigin::Calculated)),
        "整批不写"
    );

    // 前一笔多扣了 11.00：在后一笔上登记"退还多扣的税款"，关联前一笔。后一笔自动重算：
    // 已预扣税额 = 111.00 − 11.00 = 100.00，后一笔的系统数 = 372.00 − 100.00 = 272.00
    let difference = tax_difference(&f, "2027-01", jia, "11.00", true, "2026-12");
    assert_eq!(f.already_withheld("2027-01", jia), yuan("100.00"));
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("272.00"), s("272.00"), EntryOrigin::Calculated))
    );
    // 合起来：系统数 111.00 + 272.00；实际扣掉的 =（111.00 − 11.00）+ 272.00 = 372.00，和领域层的口径一致
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("383.00"), s("372.00"), s("100.00"), s("-272.00"))
    );

    // 新的 R = 100.00 − 100.00 = 0.00
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[jia])
            .expect("登记税款差额之后可以按扣缴端的数改 R"),
        1
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("0.00"), s("272.00"), EntryOrigin::Override))
    );
    let row = f.row("2027-01", jia);
    assert_eq!(
        figures(&row),
        (s("383.00"), s("100.00"), s("100.00"), s("0.00"))
    );
    assert!(row.overridden);
    assert_eq!(f.check("2027-01").unresolved, 0);
    // 多扣的 11.00 从后一笔的实发里退回去
    assert_eq!(
        f.view("2027-01").adjustment_net.get(&jia),
        Some(&yuan("11.00"))
    );

    // 作废那笔税款差额：已预扣税额变回 111.00，后一笔的系统数变回 261.00，和扣缴端的差又成了 −11.00
    f.service
        .void_adjustment(difference, VOID_REASON)
        .expect("作废税款差额");
    assert_eq!(f.already_withheld("2027-01", jia), yuan("111.00"));
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("372.00"), s("111.00"), s("100.00"), s("-11.00"))
    );
    assert_eq!(f.check("2027-01").unresolved, 1);
}

/// 同一口径的另一半：前一笔少扣了 28.00，在后一笔上登记"补收少扣的税款"关联前一笔。已预扣税额变成 111.00 + 28.00 = 139.00，
/// 扣缴端这一期 400.00 时后一笔的 R 要改成 400.00 − 139.00 = 261.00——这一期实际扣走 111.00 + 28.00 + 261.00 = 400.00。
/// （不扣税款差额的话会改成 289.00，多扣 28.00，核对表却显示一致。）
#[test]
fn a_collection_on_the_earlier_payment_is_counted_in_what_was_withheld() {
    let f = Fixture::new("collect_earlier");
    let ids = closed_earlier_payment(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };

    tax_difference(&f, "2027-01", jia, "28.00", false, "2026-12");
    assert_eq!(f.already_withheld("2027-01", jia), yuan("139.00"));
    // 后一笔的系统数 = 372.00 − 139.00 = 233.00
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("233.00"), s("233.00"), EntryOrigin::Calculated))
    );

    f.enter("2027-01", &[(jia, "400.00")]);
    // 合起来：系统数 111.00 + 233.00；实际扣掉的 =（111.00 + 28.00）+ 233.00 = 372.00，差 +28.00
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("344.00"), s("372.00"), s("400.00"), s("28.00"))
    );
    assert_eq!(f.check("2027-01").unresolved, 1);

    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[jia])
            .expect("按扣缴端的数改 R"),
        1
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("261.00"), s("233.00"), EntryOrigin::Override))
    );
    let row = f.row("2027-01", jia);
    assert_eq!(
        figures(&row),
        (s("344.00"), s("400.00"), s("400.00"), s("0.00"))
    );
    assert!(row.overridden);
    assert_eq!(f.check("2027-01").unresolved, 0);
    // 少扣的 28.00 从后一笔的实发里补收
    assert_eq!(
        f.view("2027-01").adjustment_net.get(&jia),
        Some(&-yuan("28.00"))
    );
}

/// 同一期三份工资表、前两笔都已封账：税款差额按原月份各归各——前两笔里一笔少扣（补收 20.00）、一笔多扣（退还 5.00），
/// 后一笔的比对和改 R 用的都是（111.00 + 20.00）+（261.00 − 5.00）= 387.00，和领域层装配的数一致。
#[test]
fn tax_differences_on_each_earlier_payment_are_summed_per_month() {
    let f = Fixture::new("three_payments_differences");
    let ids = people(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    // 三份工资表都归到税款所属期 2027-01；前两笔依次封账，每封一笔后面就重算
    f.create_in_tax_period("2026-11", "2027-01-05", Some("2027-01"));
    f.create_in_tax_period("2026-12", "2027-01-10", Some("2027-01"));
    f.create_in_tax_period("2027-01", "2027-01-25", Some("2027-01"));
    f.close_with_snapshots("2026-11", "2026-11-30 17:00:00");
    f.service
        .calculate_payroll(pay("2026-12"))
        .expect("第一笔封账之后重算第二笔");
    assert_eq!(
        f.cell("2026-12", jia, pay_item::INCOME_TAX),
        Some((s("261.00"), s("261.00"), EntryOrigin::Calculated))
    );
    f.close_with_snapshots("2026-12", "2026-12-31 17:00:00");
    f.service
        .calculate_payroll(pay("2027-01"))
        .expect("第二笔封账之后重算第三笔");
    // 三笔合起来 =（8,700 × 3 − 5,000）× 3% = 633.00，第三笔 = 633.00 − 372.00 = 261.00
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("261.00"), s("261.00"), EntryOrigin::Calculated))
    );
    let view = f.check("2027-01");
    assert_eq!(view.siblings, vec![pay("2026-11"), pay("2026-12")]);
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("633.00"), s("633.00"), None, None)
    );
    assert_eq!(f.already_withheld("2027-01", jia), yuan("372.00"));

    // 两笔税款差额分别关联前两笔：2026-11 少扣了 20.00（补收）、2026-12 多扣了 5.00（退还）
    tax_difference(&f, "2027-01", jia, "20.00", false, "2026-11");
    tax_difference(&f, "2027-01", jia, "5.00", true, "2026-12");
    // 前两笔实际扣掉的 =（111.00 + 20.00）+（261.00 − 5.00）= 387.00；第三笔的系统数 = 633.00 − 387.00 = 246.00
    assert_eq!(f.already_withheld("2027-01", jia), yuan("387.00"));
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("246.00"), s("246.00"), EntryOrigin::Calculated))
    );

    f.enter("2027-01", &[(jia, "650.00")]);
    // 合起来：系统数 111.00 + 261.00 + 246.00；实际扣掉的 387.00 + 246.00 = 633.00
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("618.00"), s("633.00"), s("650.00"), s("17.00"))
    );
    assert_eq!(f.check("2027-01").unresolved, 1);

    // 新的 R = 650.00 − 387.00 = 263.00：这一期实际扣走 131.00 + 256.00 + 263.00 = 650.00
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[jia])
            .expect("按扣缴端的数改 R"),
        1
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("263.00"), s("246.00"), EntryOrigin::Override))
    );
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("618.00"), s("650.00"), s("650.00"), s("0.00"))
    );
    assert_eq!(f.check("2027-01").unresolved, 0);
}

/// 挂在前几笔上的税款差额比那个月存下的 R 还多（服务层登记时就拦着，这里绕过服务层直接写库造出坏数据）：
/// 核对表和改 R 都报错，说清是谁、哪个月，不悄悄按 0 计；改 R 整批不写。
#[test]
fn a_tax_difference_bigger_than_what_the_earlier_payment_withheld_is_reported_not_clamped() {
    let f = Fixture::new("bad_difference");
    let ids = closed_earlier_payment(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    let later = f.period("2027-01").id;
    let earlier = f.period("2026-12").id;
    // 退还 500.00，而原月份存下的 R 只有 111.00
    f.raw(|conn| {
        let mut record = PayAdjustment {
            id: PayAdjustmentId(0),
            period_id: later,
            employee_id: jia,
            kind: AdjustmentKind::TaxDifference,
            amount_cents: yuan("500.00"),
            tax_method: TaxMethod::None,
            category: Some(NoTaxCategory::RefundTax),
            in_gross: false,
            in_union_base: false,
            reason: DIFFERENCE_REASON.to_string(),
            origin_period_id: Some(earlier),
            auto: false,
            voided: false,
        };
        repo::pay::insert_pay_adjustment(conn, &mut record, AT, BY)
            .expect("直接写一笔数据坏的税款差额");
    });
    f.enter("2027-01", &[(jia, "372.00")]);

    let said = "测试甲（T0001）挂在 2026-12 上的税款差额比那个月存下的代扣个人所得税还多，实际扣掉的税算出来是负数；\
                请到「一次性发放与补差」里检查关联 2026-12 的税款差额";
    let error = f
        .service
        .tax_check(pay("2027-01"))
        .expect_err("实际扣掉的税是负数");
    assert_eq!(message_of(error), said);
    let logs_before = f.audit_count();
    let error = f
        .service
        .apply_agent_tax(pay("2027-01"), &[jia])
        .expect_err("同样报错");
    assert_eq!(message_of(error), said);
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("261.00"), s("261.00"), EntryOrigin::Calculated)),
        "整批不写"
    );
    assert_eq!(f.audit_count(), logs_before);
}

// ---------- 补录之后差异消失 ----------

/// 有差异的行先补录扣除等输入、重算：系统数变成和扣缴端一样，差异消失，不用按扣缴端的数改 R。重算之前面板上的系统数
/// 是库里存的格（不是现算的）；重算之后应发不变、实发多 12.00。
#[test]
fn entering_a_missed_deduction_and_recalculating_clears_the_difference() {
    let f = Fixture::new("missed_deduction");
    let ids = one_month(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    f.enter("2027-01", &[(jia, "99.00")]);
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("111.00"), s("111.00"), s("99.00"), s("-12.00"))
    );
    assert_eq!(f.check("2027-01").unresolved, 1);
    let before = f.view("2027-01");
    let net_before = amount(&before, jia, pay_item::NET_PAY).expect("有实发");
    let gross_before = amount(&before, jia, pay_item::GROSS_PAY).expect("有应发");

    // 漏录的扣除：继续教育每月 400.00，起始月 = 本月的税款所属期
    let mut record = monthly_deduction(&f, "2027-01", jia, "400.00");
    let hints = f
        .service
        .save_tax_deduction(&mut record)
        .expect("登记扣除记录");
    assert!(
        hints.is_empty(),
        "起始月不在已封账的期，没有追溯提示：{hints:?}"
    );

    // 还没重算：系统数还是库里存的格
    assert_eq!(f.row("2027-01", jia).system_cents, s("111.00"));
    assert!(f.view("2027-01").needs_recalc);

    f.service.calculate_payroll(pay("2027-01")).expect("重算");

    let view = f.check("2027-01");
    let row = f.row("2027-01", jia);
    assert_eq!(
        figures(&row),
        (s("99.00"), s("99.00"), s("99.00"), s("0.00"))
    );
    assert!(!row.overridden, "没有按扣缴端的数改过");
    assert_eq!(view.unresolved, 0, "差异消失了");
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("99.00"), s("99.00"), EntryOrigin::Calculated))
    );
    let after = f.view("2027-01");
    assert!(!after.needs_recalc);
    assert_eq!(
        amount(&after, jia, pay_item::GROSS_PAY),
        Some(gross_before),
        "扣除不进应发"
    );
    assert_eq!(
        amount(&after, jia, pay_item::NET_PAY),
        Some(net_before + yuan("12.00")),
        "少扣了 12.00 的税，实发多 12.00"
    );
    // 没有"按扣缴端的数改 R"的日志
    assert!(
        f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY)
            .is_empty()
    );
}

// ---------- 同期多笔的拦住 ----------

/// 同一税款所属期两份工资表：数只能录在后一笔上——在前一笔上录入、按扣缴端的数改 R 都被拒，话里写明该录在哪个月，
/// 什么都不写。
#[test]
fn figures_cannot_be_entered_on_the_earlier_month() {
    let f = Fixture::new("not_the_last");
    let ids = two_payments(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };

    // 前一笔只看自己的数
    let earlier = f.check("2026-12");
    assert!(earlier.siblings.is_empty());
    assert_eq!(
        figures(&f.row("2026-12", jia)),
        (s("111.00"), s("111.00"), None, None)
    );

    let error = f
        .service
        .set_agent_tax(
            pay("2026-12"),
            &[(jia, yuan("100.00"))],
            AgentTaxSource::Typed,
        )
        .expect_err("前一笔不能录入");
    assert_eq!(
        message_of(error),
        "这个税款所属期的扣缴端税额要录在后一笔 2027-01 上，扣缴端给的是这一期合起来的数"
    );
    assert_eq!(f.member("2026-12", jia).agent_tax_cents, None, "什么都没写");
    assert!(
        f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD)
            .is_empty()
    );

    let error = f
        .service
        .apply_agent_tax(pay("2026-12"), &[jia])
        .expect_err("前一笔不能按扣缴端的数改 R");
    assert_eq!(
        message_of(error),
        "这个税款所属期里本月之后还有 2027-01 的工资表，扣缴端的数录在后一笔上；请到 2027-01 的税额核对里按扣缴端的数改 R"
    );
    assert_eq!(
        f.cell("2026-12", jia, pay_item::INCOME_TAX),
        Some((s("111.00"), s("111.00"), EntryOrigin::Calculated))
    );
    assert!(
        f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY)
            .is_empty()
    );

    // 录在后一笔上就行
    assert_eq!(f.enter("2027-01", &[(jia, "372.00")]), 1);
}

/// 同一期排在前面的月份还没封账时不能按扣缴端的数改 R（前几笔的数还会变）；录入不受影响。前一笔封账之后才能改。
#[test]
fn applying_agent_tax_is_refused_while_an_earlier_month_of_the_same_period_is_open() {
    let f = Fixture::new("earlier_open");
    let ids = two_payments(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    f.enter("2027-01", &[(jia, "380.00")]);
    assert_eq!(f.check("2027-01").unresolved, 1);

    let error = f
        .service
        .apply_agent_tax(pay("2027-01"), &[jia])
        .expect_err("前一笔还没封账");
    assert_eq!(
        message_of(error),
        "同一税款所属期的 2026-12 还没有封账，先封账它，再按扣缴端的数改 R"
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        // 前一笔没封账，后一笔各算各的：还是 111.00，整批不写
        Some((s("111.00"), s("111.00"), EntryOrigin::Calculated)),
        "整批不写"
    );
    assert!(
        f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY)
            .is_empty()
    );

    // 前一笔封账、后一笔重算（这一期合起来 372.00，减去前一笔 = 261.00）之后才能改
    f.close_with_snapshots("2026-12", CLOSED_AT);
    f.service
        .calculate_payroll(pay("2027-01"))
        .expect("前一笔封账之后重算后一笔");
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[jia])
            .expect("前一笔封账之后可以改"),
        1
    );
    // 380.00 − 111.00
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("269.00"), s("261.00"), EntryOrigin::Override))
    );
}

/// 同一期三份工资表：中间那笔只看自己的数（后面的月份还没发，前一笔封没封都不合进来）；在中间那笔上录入、改 R 都被拒，
/// 话里写明最后一笔是哪个月。最后一笔上前面的月份都没封账时，话里把几个月都列出来。
#[test]
fn a_middle_payment_of_three_shows_only_its_own_numbers() {
    let f = Fixture::new("three_payments");
    let ids = people(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    // 三份工资表都归到税款所属期 2027-01
    f.create_in_tax_period("2026-11", "2027-01-05", Some("2027-01"));
    f.create_in_tax_period("2026-12", "2027-01-10", Some("2027-01"));
    f.create_in_tax_period("2027-01", "2027-01-25", Some("2027-01"));
    assert_eq!(f.period("2026-12").tax_period, tp("2027-01"));
    f.close_with_snapshots("2026-11", "2026-11-30 17:00:00");
    // 中间那笔重算：和已封账的前一笔合并计算，它自己的 R = 372.00 − 111.00 = 261.00
    f.service
        .calculate_payroll(pay("2026-12"))
        .expect("重算中间那笔");

    let middle = f.check("2026-12");
    assert!(
        middle.siblings.is_empty(),
        "本月后面还有同一期的月份，不合进来：{:?}",
        middle.siblings
    );
    assert_eq!(
        figures(&f.row("2026-12", jia)),
        (s("261.00"), s("261.00"), None, None),
        "只有本月自己的数，不是这一期合起来的 372.00"
    );

    let error = f
        .service
        .set_agent_tax(
            pay("2026-12"),
            &[(jia, yuan("372.00"))],
            AgentTaxSource::Typed,
        )
        .expect_err("中间那笔不能录入");
    assert_eq!(
        message_of(error),
        "这个税款所属期的扣缴端税额要录在后一笔 2027-01 上，扣缴端给的是这一期合起来的数"
    );
    f.enter("2027-01", &[(jia, "372.00")]);
    let error = f
        .service
        .apply_agent_tax(pay("2027-01"), &[jia])
        .expect_err("中间那笔还没封账");
    assert_eq!(
        message_of(error),
        "同一税款所属期的 2026-12 还没有封账，先封账它，再按扣缴端的数改 R",
        "已经封了的 2026-11 不算"
    );

    // 最后一笔上，前面的月份都没封账时全列出来
    let f = Fixture::new("three_payments_all_open");
    let ids = people(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    f.create_in_tax_period("2026-11", "2027-01-05", Some("2027-01"));
    f.create_in_tax_period("2026-12", "2027-01-10", Some("2027-01"));
    f.create_in_tax_period("2027-01", "2027-01-25", Some("2027-01"));
    f.enter("2027-01", &[(jia, "372.00")]);
    let error = f
        .service
        .apply_agent_tax(pay("2027-01"), &[jia])
        .expect_err("前面两笔都没封账");
    assert_eq!(
        message_of(error),
        "同一税款所属期的 2026-11、2026-12 还没有封账，先按月份先后封账，再按扣缴端的数改 R"
    );
}

/// 已作废的月份不算数：它后面的月份照样是这一期的"最后一笔"，可以录入。
#[test]
fn a_voided_later_month_does_not_count() {
    let f = Fixture::new("voided_later");
    let ids = two_payments(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    f.service
        .void_period(pay("2027-01"), VOID_REASON)
        .expect("作废误建的月份");
    assert_eq!(f.enter("2026-12", &[(jia, "111.00")]), 1);
    assert_eq!(
        f.row("2026-12", jia).agent_cents,
        s("111.00"),
        "作废的月份不在了，2026-12 就是这一期的最后一笔"
    );
    assert_eq!(f.check("2026-12").siblings, Vec::<PayMonth>::new());
}

// ---------- 录入的校验 ----------

/// 不计发的人、不在名单里的人、负数都被拒，一个都没写进去，也没有日志；几个问题一起带回来；一个都不传时什么都不做。
#[test]
fn figures_are_refused_for_people_not_paid_or_negative_and_nothing_is_written() {
    let f = Fixture::new("refused_figures");
    let ids = one_month(
        &f,
        &[
            ("T0001", "测试甲"),
            ("T0002", "测试乙"),
            ("T0003", "测试丙"),
        ],
    );
    let [jia, _yi, bing] = ids[..] else {
        panic!("场景里是三个人");
    };
    f.not_paid("2027-01", bing);
    let logs_before = f.audit_count();

    // 不计发的人：和甲混在一起也整批不写
    let error = f
        .service
        .set_agent_tax(
            pay("2027-01"),
            &[(jia, yuan("111.00")), (bing, yuan("50.00"))],
            AgentTaxSource::Typed,
        )
        .expect_err("不计发的人没有税额");
    let issues = issues_of(error);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].field, Some(FIELD_PERSON));
    assert_eq!(
        issues[0].message,
        "测试丙（T0003）本月不计发，不会有扣缴端的税额"
    );
    assert_eq!(f.member("2027-01", jia).agent_tax_cents, None, "整批不写");
    assert_eq!(f.audit_count(), logs_before, "没有日志");

    // 不在名单里的人（一个编造的、档案里没有的员工编号）
    let error = f
        .service
        .set_agent_tax(
            pay("2027-01"),
            &[(EmployeeId(999_999), yuan("50.00"))],
            AgentTaxSource::Typed,
        )
        .expect_err("不在名单里");
    let issues = issues_of(error);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].field, Some(FIELD_PERSON));
    assert_eq!(
        issues[0].message,
        "员工编号 999999（档案不存在）不在 2027-01 的名单里，不能录入扣缴端税额"
    );

    // 负数
    let error = f
        .service
        .set_agent_tax(pay("2027-01"), &[(jia, -1)], AgentTaxSource::Typed)
        .expect_err("税额不能是负数");
    let issues = issues_of(error);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].field, Some(FIELD_AMOUNT));
    assert_eq!(issues[0].message, "测试甲（T0001）的扣缴端税额不能是负数");

    // 两类问题一起带回来：先名单、后金额
    let error = f
        .service
        .set_agent_tax(
            pay("2027-01"),
            &[(jia, -5), (bing, yuan("50.00"))],
            AgentTaxSource::Typed,
        )
        .expect_err("两个问题");
    let issues = issues_of(error);
    assert_eq!(issues.len(), 2, "{issues:?}");
    assert_eq!(
        (issues[0].field, issues[1].field),
        (Some(FIELD_PERSON), Some(FIELD_AMOUNT))
    );
    assert_eq!(f.audit_count(), logs_before, "始终没有日志");
    assert_eq!(f.member("2027-01", jia).agent_tax_cents, None);

    // 一个都不传：什么都不做
    assert_eq!(
        f.service
            .set_agent_tax(pay("2027-01"), &[], AgentTaxSource::Typed)
            .expect("空清单"),
        0
    );
    assert_eq!(f.audit_count(), logs_before);
}

/// 同一个人出现两次时后者为准；`apply_agent_tax` 的名单里同一个人出现两次只改一次；一个都没选时什么都不做。
#[test]
fn the_same_person_twice_takes_the_later_figure() {
    let f = Fixture::new("twice");
    let ids = one_month(&f, &[("T0001", "测试甲"), ("T0002", "测试乙")]);
    let [jia, yi] = ids[..] else {
        panic!("场景里是两个人");
    };
    let written = f
        .service
        .set_agent_tax(
            pay("2027-01"),
            &[
                (jia, yuan("100.00")),
                (jia, yuan("120.00")),
                (yi, yuan("111.00")),
            ],
            AgentTaxSource::Typed,
        )
        .expect("录入");
    assert_eq!(written, 2, "按人计，不按条数");
    assert_eq!(f.member("2027-01", jia).agent_tax_cents, s("120.00"));
    assert_eq!(
        f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD)[0].summary,
        "录入 2027-01 的扣缴端税额：2 人（手工录入）"
    );

    let changed = f
        .service
        .apply_agent_tax(pay("2027-01"), &[jia, jia])
        .expect("按扣缴端的数改 R");
    assert_eq!(changed, 1);
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("120.00"), s("111.00"), EntryOrigin::Override))
    );
    assert_eq!(
        f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY)[0].summary,
        "2027-01 按扣缴端的数修改了 1 人的代扣个人所得税（测试甲）"
    );
    // 乙没选，不动
    assert_eq!(
        f.cell("2027-01", yi, pay_item::INCOME_TAX),
        Some((s("111.00"), s("111.00"), EntryOrigin::Calculated))
    );

    // 一个都没选：什么都不做
    let logs_before = f.audit_count();
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[])
            .expect("空清单"),
        0
    );
    assert_eq!(f.audit_count(), logs_before);
}

/// 从文件导入的税额：名单行上的来源记成 `imported`，日志里写"从文件导入"。
#[test]
fn imported_figures_are_stamped_and_logged_as_imported() {
    let f = Fixture::new("imported");
    let ids = one_month(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    let written = f
        .service
        .set_agent_tax(
            pay("2027-01"),
            &[(jia, yuan("111.00"))],
            AgentTaxSource::Imported,
        )
        .expect("录入");
    assert_eq!(written, 1);
    let member = f.member("2027-01", jia);
    assert_eq!(member.agent_tax_cents, s("111.00"));
    assert_eq!(member.agent_tax_source, "imported");
    assert_eq!(member.agent_tax_by, BY);
    assert_eq!(
        f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD)[0].summary,
        "录入 2027-01 的扣缴端税额：1 人（从文件导入）"
    );
}

/// 录入扣缴端的数不改变任何金额、不重算：结果不是最新的月份录完还是不是最新的，计算时间和"计算"的日志都不变。
#[test]
fn entering_figures_changes_no_amounts_and_does_not_recalculate() {
    let f = Fixture::new("no_recalc");
    let ids = one_month(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    let calculated_at = f.period("2027-01").calculated_at.clone();
    let calculates_before = f
        .audit(codes::audit::CALCULATE, codes::entity::PAY_PERIOD)
        .len();

    // 漏了一条扣除、还没重算：结果不是最新的
    let mut record = monthly_deduction(&f, "2027-01", jia, "400.00");
    f.service
        .save_tax_deduction(&mut record)
        .expect("登记扣除记录");
    assert!(f.view("2027-01").needs_recalc);

    f.enter("2027-01", &[(jia, "99.00")]);

    assert!(
        f.view("2027-01").needs_recalc,
        "录入不重算，结果还是不是最新的"
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("111.00"), s("111.00"), EntryOrigin::Calculated)),
        "金额一个都没动"
    );
    assert_eq!(
        f.audit(codes::audit::CALCULATE, codes::entity::PAY_PERIOD)
            .len(),
        calculates_before
    );
    assert_eq!(f.period("2027-01").calculated_at, calculated_at);

    // 点过"计算"之后才是新的
    f.service.calculate_payroll(pay("2027-01")).expect("重算");
    assert!(!f.view("2027-01").needs_recalc);
    assert_eq!(f.row("2027-01", jia).system_cents, s("99.00"));
}

// ---------- 改 R 的校验 ----------

/// 按扣缴端的数改 R 的校验：没录扣缴端税额的、本月不计发的、不在名单里的都被拒；有任何一人不过就整批不写。
#[test]
fn applying_is_refused_for_people_without_a_figure_not_paid_or_not_in_the_roster() {
    let f = Fixture::new("refused_apply");
    let ids = one_month(&f, &[("T0001", "测试甲"), ("T0002", "测试乙")]);
    let [jia, yi] = ids[..] else {
        panic!("场景里是两个人");
    };
    f.enter("2027-01", &[(yi, "120.00")]);
    let logs_before = f.audit_count();

    // 甲还没录：乙本来可以改，混在一起也整批不写
    let error = f
        .service
        .apply_agent_tax(pay("2027-01"), &[jia, yi])
        .expect_err("甲没录扣缴端税额");
    let issues = issues_of(error);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].field, Some(FIELD_EMPLOYEES));
    assert_eq!(
        issues[0].message,
        "测试甲（T0001）还没有录入扣缴端税额，不能按扣缴端的数改 R；请先录入"
    );
    assert_eq!(
        f.cell("2027-01", yi, pay_item::INCOME_TAX),
        Some((s("111.00"), s("111.00"), EntryOrigin::Calculated)),
        "整批不写"
    );
    assert_eq!(f.audit_count(), logs_before);

    // 本月不计发（关掉计发自己会记一条日志，之后另取基线）
    f.not_paid("2027-01", yi);
    let logs_before = f.audit_count();
    let error = f
        .service
        .apply_agent_tax(pay("2027-01"), &[yi])
        .expect_err("不计发的人");
    let issues = issues_of(error);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].field, Some(FIELD_EMPLOYEES));
    assert_eq!(
        issues[0].message,
        "测试乙（T0002）本月不计发，不会有扣缴端的税额，也不能按扣缴端的数改 R"
    );
    assert_eq!(f.check("2027-01").rows.len(), 1, "不计发的人不在核对表里");

    // 不在名单里
    let error = f
        .service
        .apply_agent_tax(pay("2027-01"), &[EmployeeId(999_999)])
        .expect_err("不在名单里");
    let issues = issues_of(error);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(
        issues[0].message,
        "员工编号 999999（档案不存在）不在 2027-01 的名单里，不能按扣缴端的数改 R"
    );
    assert_eq!(f.audit_count(), logs_before, "始终没有日志");
}

/// 扣缴端这一期的数比同期前几笔已经扣掉的还少：新的 R 是负数，不能用；话里说清原因，什么都不写。恰好相等时新的 R 是 0，
/// 可以用。
#[test]
fn applying_is_refused_when_the_new_r_would_be_negative() {
    let f = Fixture::new("negative_new_r");
    let ids = two_payments(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    f.close_with_snapshots("2026-12", CLOSED_AT);
    // 前一笔封账之后重算后一笔：它自己的 R = 372.00 − 111.00 = 261.00
    f.service
        .calculate_payroll(pay("2027-01"))
        .expect("前一笔封账之后重算后一笔");
    // 前一笔已经扣了 111.00，扣缴端这一期一共只有 50.00
    f.enter("2027-01", &[(jia, "50.00")]);
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("372.00"), s("372.00"), s("50.00"), s("-322.00"))
    );
    let logs_before = f.audit_count();

    let error = f
        .service
        .apply_agent_tax(pay("2027-01"), &[jia])
        .expect_err("新的 R 是负数");
    let issues = issues_of(error);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].field, Some(FIELD_EMPLOYEES));
    assert_eq!(
        issues[0].message,
        "测试甲（T0001）：扣缴端的数比同一税款所属期前几笔已经扣掉的还少，不能用，请先核对录入的数；确实多扣了，\
         多扣的部分到「一次性发放与补差」登记一笔税款差额（退还多扣的税款，原月份选前几笔），登记之后再按扣缴端的数改 R"
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("261.00"), s("261.00"), EntryOrigin::Calculated)),
        "整批不写"
    );
    assert_eq!(f.audit_count(), logs_before);

    // 恰好等于前几笔扣掉的数：新的 R 是 0，可以用
    f.enter("2027-01", &[(jia, "111.00")]);
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[jia])
            .expect("新的 R 是 0"),
        1
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("0.00"), s("261.00"), EntryOrigin::Override))
    );
}

/// 没算过的月份也能录入、按扣缴端的数改 R：R 那一格是新建的，重算之后系统数补上。没算过时核对表上三列都是空的，
/// 不算未处理的差异（封账另有"没算过"拦着）。
#[test]
fn applying_creates_the_tax_cell_when_the_month_was_never_calculated() {
    let f = Fixture::new("never_calculated");
    let ids = people(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    f.service
        .create_period(pay("2027-01"), day("2027-02-10"), None)
        .expect("新建工资月份，不计算");
    assert!(f.cell("2027-01", jia, pay_item::INCOME_TAX).is_none());

    let view = f.check("2027-01");
    assert_eq!(figures(&f.row("2027-01", jia)), (None, None, None, None));
    assert_eq!((view.unresolved, view.without_agent_tax()), (0, 1));

    f.enter("2027-01", &[(jia, "88.00")]);
    let view = f.check("2027-01");
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (None, None, s("88.00"), None)
    );
    assert_eq!(view.unresolved, 0, "没有 R 可比，不算未处理的差异");

    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[jia])
            .expect("按扣缴端的数改 R"),
        1
    );
    // 格是新建的；同一个事务里重算过，系统数补上
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("88.00"), s("111.00"), EntryOrigin::Override))
    );
    let row = f.row("2027-01", jia);
    assert_eq!(
        figures(&row),
        (s("111.00"), s("88.00"), s("88.00"), s("0.00"))
    );
    assert!(row.overridden);
    assert!(!f.view("2027-01").needs_recalc);
    assert!(f.period("2027-01").calculated_at.is_some());
}

/// 改 R 的日志里带着每个人的姓名；超过 3 人时只列前两个加"等"。
#[test]
fn the_log_names_up_to_three_people_and_then_the_first_two() {
    let f = Fixture::new("names");
    let ids = one_month(
        &f,
        &[
            ("T0001", "测试甲"),
            ("T0002", "测试乙"),
            ("T0003", "测试丙"),
            ("T0004", "测试丁"),
        ],
    );
    let [jia, yi, bing, ding] = ids[..] else {
        panic!("场景里是四个人");
    };
    f.enter(
        "2027-01",
        &[(jia, "100.00"), (yi, "100.00"), (bing, "100.00")],
    );
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[jia, yi, bing])
            .expect("按扣缴端的数改 R"),
        3
    );
    assert_eq!(
        f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY)[0].summary,
        "2027-01 按扣缴端的数修改了 3 人的代扣个人所得税（测试甲、测试乙、测试丙）"
    );

    // 四个人一起改：只列前两个加"等"
    f.enter(
        "2027-01",
        &[
            (jia, "101.00"),
            (yi, "101.00"),
            (bing, "101.00"),
            (ding, "101.00"),
        ],
    );
    assert_eq!(
        f.service
            .apply_agent_tax(pay("2027-01"), &[ding, jia, yi, bing])
            .expect("按扣缴端的数改 R"),
        4
    );
    assert_eq!(
        f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY)[0].summary,
        "2027-01 按扣缴端的数修改了 4 人的代扣个人所得税（测试甲、测试乙等）",
        "姓名按名单的顺序列，不按点选的先后"
    );
    assert!(f.check("2027-01").rows.iter().all(|row| row.overridden));
}

// ---------- 封账的拦截、行的范围 ----------

/// 已封账的月份：录入、按扣缴端的数改 R 都被拒，提示是那句固定的话；核对表照样能看（事后查）。
#[test]
fn a_closed_month_refuses_both_writes_with_the_fixed_message_and_can_still_be_checked() {
    let f = Fixture::new("closed");
    let ids = one_month(&f, &[("T0001", "测试甲")]);
    let [jia] = ids[..] else {
        panic!("场景里是一个人");
    };
    f.enter("2027-01", &[(jia, "120.00")]);
    f.close("2027-01", CLOSED_AT);
    let logs_before = f.audit_count();
    let fixed = format!(
        "{} 已于{}封账，更正请在之后的月份做补发或补扣",
        "2027-01",
        CLOSED_AT.split_whitespace().next().unwrap_or("某日")
    );

    let error = f
        .service
        .set_agent_tax(
            pay("2027-01"),
            &[(jia, yuan("125.00"))],
            AgentTaxSource::Typed,
        )
        .expect_err("已封账的月份不能录入");
    assert_eq!(message_of(error), fixed);
    let error = f
        .service
        .apply_agent_tax(pay("2027-01"), &[jia])
        .expect_err("已封账的月份不能改 R");
    assert_eq!(message_of(error), fixed);
    assert_eq!(
        f.member("2027-01", jia).agent_tax_cents,
        s("120.00"),
        "没写"
    );
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((s("111.00"), s("111.00"), EntryOrigin::Calculated)),
        "没改"
    );
    assert_eq!(f.audit_count(), logs_before);

    // 事后查：核对表照样给，差异如实列着（这里是测试直接改的状态，绕过了封账前的检查）
    let view = f.check("2027-01");
    assert_eq!(
        figures(&f.row("2027-01", jia)),
        (s("111.00"), s("111.00"), s("120.00"), s("9.00"))
    );
    assert_eq!(view.unresolved, 1);
}

/// 核对表只列计发的人，顺序同一期名册（按工号，不按登记先后）。
#[test]
fn rows_follow_the_roster_order() {
    let f = Fixture::new("rows");
    let ids = one_month(
        &f,
        &[
            ("T0003", "测试丙"),
            ("T0001", "测试甲"),
            ("T0002", "测试乙"),
        ],
    );
    let [bing, jia, yi] = ids[..] else {
        panic!("场景里是三个人");
    };
    let view = f.check("2027-01");
    assert_eq!(
        view.rows
            .iter()
            .map(|row| row.employee_no.as_str())
            .collect::<Vec<_>>(),
        ["T0001", "T0002", "T0003"],
        "按工号排，不是按登记先后"
    );
    assert_eq!(
        view.rows
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["测试甲", "测试乙", "测试丙"]
    );
    // 录完之后行数、顺序都不变
    f.enter(
        "2027-01",
        &[(bing, "111.00"), (jia, "111.00"), (yi, "111.00")],
    );
    let view = f.check("2027-01");
    assert_eq!(view.rows.len(), 3);
    assert_eq!(
        view.rows
            .iter()
            .map(|row| row.employee_id)
            .collect::<Vec<_>>(),
        [jia, yi, bing]
    );
}
