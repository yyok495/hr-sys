//! WP15 的验收：一次性发放与补差的用例（`hr_app::pay::adjustments`）——单笔登记、修改、作废，一次给多个人登记，
//! 税款差额的原月份、符号和退还的上限（二期开发方案 3.6、补充口径 C；存储与服务分册 4.6、7.2）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例。员工档案、薪酬标准、参数用 `hr-storage` 的仓储函数直接写进同一个
//! 数据文件（编造的数据），月份走 WP10 的 `create_period`、`set_included`、`add_member`、`void_period`，计算走 WP11 的
//! `calculate_payroll`。两处别的包的用例这里还没有，测试里直接写库做出同样的效果：按扣缴端的数改过的 R（WP16 的
//! `apply_agent_tax`）、已封账的月份（WP17 的 `close_period`，带着一人一行快照）。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，期望值写成 `yuan("…")`
//! 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。几个公式格的期望值是照着默认参数
//! 手算的（年薪 180,000.00：固定工资 = 180,000 × 0.40 ÷ 12 = 6,000.00，预发绩效 = 180,000 × 0.60 × 0.30 ÷ 12 = 2,700.00，
//! 应发 8,700.00；税 = 累计（收入 − 每月 5,000.00）× 3% − 以前已扣的；工会经费 = 税后工资取整到十元 × 0.5% 再取整到元），
//! 另有 [`Fixture::expected_lines`] 拿领域层对着库里的输入再算一遍互相印证。每个测试用自己的临时目录（系统临时目录下
//! 带进程号的本项目专属目录），测完清理。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::view::{AdjustmentRow, AdjustmentTemplate, PayLineView, PayrollView};
use hr_app::{AppError, HrService};
use hr_domain::DomainError;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, EntryOrigin, NoTaxCategory, PayAdjustment, PayAdjustmentId, PayEntry,
    PayEntryId, PayItem, PayMemberId, PayMethod, PayMonth, PayPeriod, PayPeriodId, PayRule,
    PayRuleId, PaySnapshot, PeriodStatus, SalaryStandard, SalaryStandardId, SnapshotId,
    StandardSource, TaxMethod,
};
use hr_domain::pay_rule;
use hr_domain::payroll_run::PayLineResult;
use hr_domain::snapshot::{self, SnapshotDoc};
use hr_domain::tax::TaxHistory;
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 测试里每一笔补差的原因（编造）。
const REASON: &str = "测试：编造的补差原因";
/// 「不计发原因」里"借调"的编码（预置的取值）。
const OFF_SECONDMENT: &str = "secondment";
/// 封账时写的"已于某日封账"里的日子：`ensure_editable` 的提示取封账时间的日期部分。
const CLOSED_AT: &str = "2027-02-10 18:00:00";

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

/// 用例被拒时的逐条问题（`Issues`）。
fn issues_of(error: AppError) -> hr_domain::Issues {
    match error {
        AppError::Issues(issues) => issues,
        other => panic!("应当是逐条的问题，实际是 {other:?}"),
    }
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_adjustments_{tag}_{}",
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
                method: PayMethod::Annual,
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
        let period = self
            .service
            .create_period(pay(month), day(pay_date), None)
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

    /// 某人在某个月的名单行编号（还在名单里的）。
    fn member_id(&self, month: &str, employee: EmployeeId) -> PayMemberId {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            repo::pay::pay_member_of(conn, period.id, employee)
                .expect("取名单行")
                .expect("在名单里")
                .id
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

    /// 某人某项目的格：（生效的金额，系统数，来源）；没有这一格返回 `None`。
    fn cell(
        &self,
        month: &str,
        employee: EmployeeId,
        code: &str,
    ) -> Option<(Option<i64>, Option<i64>, EntryOrigin)> {
        let member = self.member_id(month, employee);
        let item = self.item(code);
        self.raw(|conn| {
            repo::pay::pay_entries_of(conn, member)
                .expect("读格子")
                .into_iter()
                .find(|entry| entry.item_id == item.id)
                .map(|entry| (entry.amount_cents, entry.system_cents, entry.origin))
        })
    }

    /// 模拟"按扣缴端的数改 R"（WP16 的 `apply_agent_tax`）：把某人这个月的「代扣个人所得税」改成 `origin = override`、
    /// 生效的数是 `amount`（系统数留着），再点一遍"计算"，让扣款合计、实发按改过的 R 重算。
    fn override_tax(&self, month: &str, employee: EmployeeId, amount: &str) {
        let member = self.member_id(month, employee);
        let item = self.item(pay_item::INCOME_TAX);
        let system = self
            .cell(month, employee, pay_item::INCOME_TAX)
            .and_then(|(_, system, _)| system);
        self.raw(|conn| {
            let stored = repo::pay::pay_entries_of(conn, member)
                .expect("读格子")
                .into_iter()
                .find(|entry| entry.item_id == item.id);
            let mut entry = stored.clone().unwrap_or(PayEntry {
                id: PayEntryId(0),
                member_id: member,
                item_id: item.id,
                amount_cents: None,
                system_cents: None,
                text_value: String::new(),
                origin: EntryOrigin::Calculated,
            });
            entry.amount_cents = Some(yuan(amount));
            entry.system_cents = system;
            entry.origin = EntryOrigin::Override;
            if stored.is_some() {
                repo::pay::update_pay_entry(conn, &entry, AT, BY).expect("改 R");
            } else {
                repo::pay::insert_pay_entry(conn, &mut entry, AT, BY).expect("写 R");
            }
        });
        self.service
            .calculate_payroll(pay(month))
            .expect("按改过的 R 重算");
    }

    /// 直接把一个编辑中的月份改成已封账，不写快照（封账本身的用例在 WP17）。只用来看"已封账的月份挂不上补差"。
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

    /// 某个月的补差清单（走服务层，含作废的）。
    fn adjustments(&self, month: &str) -> Vec<AdjustmentRow> {
        self.service.adjustments(pay(month)).expect("取补差清单")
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

    /// 某个月装配出来、某个工号那个人的个税累计数（期初累计数加本期之前各已封账月份）。
    fn history_of(&self, month: &str, employee_no: &str) -> TaxHistory {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            let assembled = hr_app::pay::input::assemble_readonly(conn, &period).expect("装配");
            assembled
                .input
                .employees
                .iter()
                .find(|employee| employee.employee_no == employee_no)
                .unwrap_or_else(|| panic!("{employee_no} 不在 {month} 的输入里"))
                .tax
                .history
        })
    }
}

// ---------- 场景 ----------

/// 一个"测试甲一个人"的最小场景：参数按参考值，甲年薪制，先建 2026-12（2026-12-10 发放）当可以关联的原月份，
/// 再建 2027-01（2027-02-10 发放，税款所属期 2027-02，本纳税年度第一期）并算一遍。返回甲的编号。
fn jia_with_a_previous_month(f: &Fixture) -> EmployeeId {
    f.seed_rules();
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia);
    f.create("2026-12", "2026-12-10");
    f.create("2027-01", "2027-02-10");
    jia
}

/// "上月已封账、本月编辑中"的两个月：上月 2027-01（2027-02-10 发放，税款所属期 2027-02），本月 2027-02（2027-03-10 发放，
/// 税款所属期 2027-03）。`people` 是（工号，姓名）的清单，每个人都年薪制、两个月都计发；上月的 R 各改成 `stored_r`
/// （模拟"按扣缴端的数改 R"），然后带着快照封账；本月算过一遍。返回每个人的编号，顺序同 `people`。
///
/// 没有补差时本月每个人的数都一样：累计收入 17,400.00、累计减除费用 10,000.00，累计应扣 222.00，
/// 本月 R = 222.00 − `stored_r`；应发 8,700.00。
fn two_months(f: &Fixture, people: &[(&str, &str)], stored_r: &str) -> Vec<EmployeeId> {
    f.seed_rules();
    let ids: Vec<EmployeeId> = people
        .iter()
        .map(|(employee_no, name)| {
            let employee = f.on_duty(employee_no, name);
            f.standard(employee);
            employee
        })
        .collect();
    f.create("2027-01", "2027-02-10");
    for employee in &ids {
        f.override_tax("2027-01", *employee, stored_r);
    }
    f.close_with_snapshots("2027-01", CLOSED_AT);
    f.create("2027-02", "2027-03-10");
    ids
}

/// 一笔还没保存的补差草稿：挂在 `month` 这个月、`employee` 名下，并入当月、两个勾选都不勾、原因是 [`REASON`]、没有原月份。
/// 金额以元为单位给（补扣要给负数）。
fn draft(
    f: &Fixture,
    month: &str,
    employee: EmployeeId,
    kind: AdjustmentKind,
    amount: &str,
) -> PayAdjustment {
    PayAdjustment {
        id: PayAdjustmentId(0),
        period_id: f.period(month).id,
        employee_id: employee,
        kind,
        amount_cents: yuan(amount),
        tax_method: TaxMethod::Merged,
        category: None,
        in_gross: false,
        in_union_base: false,
        reason: REASON.to_string(),
        origin_period_id: None,
        auto: false,
        voided: false,
    }
}

/// 一笔税款差额的草稿：挂在 2027-02、`employee` 名下，不计税、名目 `category`、关联原月份 `origin`。
fn difference(
    f: &Fixture,
    employee: EmployeeId,
    amount: &str,
    category: NoTaxCategory,
    origin: Option<PayPeriodId>,
) -> PayAdjustment {
    let mut record = draft(
        f,
        "2027-02",
        employee,
        AdjustmentKind::TaxDifference,
        amount,
    );
    record.tax_method = TaxMethod::None;
    record.category = Some(category);
    record.origin_period_id = origin;
    record
}

/// 整批登记的"一笔的共同内容"：种类、金额（以元为单位给）、计税方式、名目、原因；两个勾选都不勾，没有原月份。
fn template(
    kind: AdjustmentKind,
    amount: &str,
    tax_method: TaxMethod,
    category: Option<NoTaxCategory>,
    reason: &str,
) -> AdjustmentTemplate {
    AdjustmentTemplate {
        kind,
        amount_cents: yuan(amount),
        tax_method,
        category,
        in_gross: false,
        in_union_base: false,
        reason: reason.to_string(),
        origin_period_id: None,
    }
}

/// 直接把某人某个月的「代扣个人所得税」那一格写成一个数，造坏数据用（正常流程里关掉计发之后这一格会被重算清成空的）。
/// 调用前这一格要已经存在；月份要还在编辑中。
fn plant_tax_cell(f: &Fixture, month: &str, employee: EmployeeId, amount: &str) {
    let member = f.member_id(month, employee);
    let item = f.item(pay_item::INCOME_TAX);
    f.raw(|conn| {
        let mut entry = repo::pay::pay_entries_of(conn, member)
            .expect("读格子")
            .into_iter()
            .find(|entry| entry.item_id == item.id)
            .expect("有这一格");
        entry.amount_cents = Some(yuan(amount));
        entry.system_cents = Some(yuan(amount));
        repo::pay::update_pay_entry(conn, &entry, AT, BY).expect("造坏数据");
    });
}

/// 页面数据里某个工号的那一行。
fn line<'a>(view: &'a PayrollView, employee_no: &str) -> &'a PayLineView {
    view.lines
        .iter()
        .find(|line| line.employee_no == employee_no)
        .unwrap_or_else(|| panic!("{employee_no} 不在工资表里"))
}

/// 某人工号那一行的（应发工资 J，代扣个人所得税 R，实发工资 V），取页面数据里存的格。
fn jrv(view: &PayrollView, employee_no: &str) -> (Option<i64>, Option<i64>, Option<i64>) {
    let line = line(view, employee_no);
    let of = |code: &str| line.amounts.get(code).copied().flatten();
    (
        of(pay_item::GROSS_PAY),
        of(pay_item::INCOME_TAX),
        of(pay_item::NET_PAY),
    )
}

/// 以元为单位写的（J，R，V）。
fn gross_tax_net(gross: &str, tax: &str, net: &str) -> (Option<i64>, Option<i64>, Option<i64>) {
    (Some(yuan(gross)), Some(yuan(tax)), Some(yuan(net)))
}

// ---------- 原月份、原因、正负号、名目 ----------

/// 补发、补扣必须关联原月份（不能是本月、要存在）、必须填原因；几条问题一起报，各自的 `field` 是那一栏。什么都不写。
#[test]
fn back_pay_and_back_deduct_need_an_origin_month_and_a_reason() {
    let f = Fixture::new("origin_reason");
    let jia = jia_with_a_previous_month(&f);
    let previous = f.period("2026-12").id;
    let current = f.period("2027-01").id;
    let before = f.audit_count();

    // 补发没填原月份、也没填原因：两条问题，先原月份后原因
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackPay, "500.00");
    record.reason = String::new();
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("补发要关联原月份、要填原因"),
    );
    assert_eq!(
        issues.errors,
        [
            DomainError::new("origin_period", "补发、补扣要关联原来的月份"),
            DomainError::new("reason", "请填写原因，原因会记进操作日志"),
        ]
    );
    assert_eq!(record.id, PayAdjustmentId(0), "被拒时不回填编号");

    // 原月份是本月、原月份在数据文件里找不到
    let refused = [
        (Some(current), "补发、补扣关联的原月份不能是本月"),
        (
            Some(PayPeriodId(9999)),
            "关联的原月份在数据文件里找不到了，请重新选择",
        ),
    ];
    for (origin, message) in refused {
        let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackPay, "500.00");
        record.origin_period_id = origin;
        let issues = issues_of(
            f.service
                .save_adjustment(&mut record)
                .expect_err("原月份不对"),
        );
        assert_eq!(issues.errors, [DomainError::new("origin_period", message)]);
    }

    // 补扣同样：没有原月份；原因只有空白
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackDeduct, "-100.00");
    record.reason = "   ".to_string();
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("补扣也要原月份和原因"),
    );
    assert_eq!(
        issues.errors,
        [
            DomainError::new("origin_period", "补发、补扣要关联原来的月份"),
            DomainError::new("reason", "请填写原因，原因会记进操作日志"),
        ]
    );
    assert!(f.adjustments("2027-01").is_empty(), "被拒时一笔都不写");
    assert_eq!(f.audit_count(), before, "被拒时不记日志");

    // 关联了上个月、填了原因就通过：原月份存下来，原因两头的空白去掉
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackPay, "500.00");
    record.origin_period_id = Some(previous);
    record.reason = "  补发 12 月调薪差额（示例）  ".to_string();
    f.service
        .save_adjustment(&mut record)
        .expect("补发登记成功");
    assert_ne!(record.id, PayAdjustmentId(0), "保存后回填编号");
    assert_eq!(record.reason, "补发 12 月调薪差额（示例）");
    let rows = f.adjustments("2027-01");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].record, record);
    assert_eq!(rows[0].record.origin_period_id, Some(previous));
    assert_eq!(rows[0].record.kind, AdjustmentKind::BackPay);
    assert_eq!(rows[0].record.amount_cents, yuan("500.00"));
}

/// 补扣的金额必须是负数（服务层只认符号，负号由界面取）；填负数通过。补发不能是 0 或负数，一次性发放不能是 0。
#[test]
fn a_back_deduction_must_be_negative() {
    let f = Fixture::new("back_deduct");
    let jia = jia_with_a_previous_month(&f);
    let previous = f.period("2026-12").id;
    assert_eq!(
        jrv(&f.view("2027-01"), "T0001"),
        gross_tax_net("8,700.00", "111.00", "8,546.00")
    );

    // 补扣填了正数、0
    for amount in ["100.00", "0.00"] {
        let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackDeduct, amount);
        record.origin_period_id = Some(previous);
        let issues = issues_of(
            f.service
                .save_adjustment(&mut record)
                .expect_err("补扣必须为负"),
        );
        assert_eq!(
            issues.errors,
            [DomainError::new(
                "amount",
                "补扣是从工资里扣回来的，金额要填负数"
            )]
        );
    }
    // 补发填了 0 或负数
    for amount in ["0.00", "-5.00"] {
        let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackPay, amount);
        record.origin_period_id = Some(previous);
        let issues = issues_of(
            f.service
                .save_adjustment(&mut record)
                .expect_err("补发必须为正"),
        );
        assert_eq!(
            issues.errors,
            [DomainError::new("amount", "补发的金额要大于 0")]
        );
    }
    // 一次性发放填了 0
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::OneOff, "0.00");
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("一次性发放不能是 0"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new("amount", "一次性发放的金额不能是 0")]
    );
    assert!(f.adjustments("2027-01").is_empty(), "被拒时一笔都不写");

    // 填负数就通过：并入当月的补扣 100.00，R 少 3.00（(8,700 − 100 − 5,000) × 3% = 108.00），
    // 税后 8,592.00、工会经费 43.00，实发 = 8,592 − 43 − 100 = 8,449.00
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackDeduct, "-100.00");
    record.origin_period_id = Some(previous);
    f.service
        .save_adjustment(&mut record)
        .expect("补扣登记成功");
    assert_eq!(
        jrv(&f.view("2027-01"), "T0001"),
        gross_tax_net("8,700.00", "108.00", "8,449.00")
    );
    assert_eq!(
        f.expected_lines("2027-01")["T0001"].amounts[pay_item::NET_PAY],
        yuan("8,449.00")
    );
    // 存下去的是负数
    assert_eq!(record.amount_cents, yuan("-100.00"));

    // 不计税的补扣（名目"补扣欠扣"）只进实发：R 不变，实发再少 100.00
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackDeduct, "-100.00");
    record.tax_method = TaxMethod::None;
    record.category = Some(NoTaxCategory::Arrears);
    record.origin_period_id = Some(previous);
    f.service
        .save_adjustment(&mut record)
        .expect("不计税的补扣登记成功");
    assert_eq!(
        jrv(&f.view("2027-01"), "T0001"),
        gross_tax_net("8,700.00", "108.00", "8,349.00")
    );
}

/// 不计税必须选名目；并入当月的不选名目；单独计税第 1 步还没有做。修改走同一段校验。
#[test]
fn no_tax_needs_a_category() {
    let f = Fixture::new("category");
    let jia = jia_with_a_previous_month(&f);
    let before = f.audit_count();

    // 不计税、没选名目
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::OneOff, "500.00");
    record.tax_method = TaxMethod::None;
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("不计税要选名目"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new("category", "选了「不计税」，请选一个名目")]
    );
    // 并入当月却选了名目
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::OneOff, "500.00");
    record.category = Some(NoTaxCategory::Reissue);
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("并入当月不选名目"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new(
            "category",
            "只有「不计税」的才选名目，请把名目清空"
        )]
    );
    // 单独计税
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::OneOff, "500.00");
    record.tax_method = TaxMethod::Separate;
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("单独计税还没有做"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new(
            "tax_method",
            "单独计税第 1 步还没有做，请选并入当月或不计税"
        )]
    );
    assert!(f.adjustments("2027-01").is_empty());
    assert_eq!(f.audit_count(), before, "被拒时不记日志");

    // 选了名目就通过
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::OneOff, "500.00");
    record.tax_method = TaxMethod::None;
    record.category = Some(NoTaxCategory::Reissue);
    f.service
        .save_adjustment(&mut record)
        .expect("不计税的发放登记成功");
    assert_eq!(
        f.adjustments("2027-01")[0].record.category,
        Some(NoTaxCategory::Reissue)
    );

    // 修改：改成并入当月（名目清空）通过；再改成不计税却没给名目，同一段校验拦下，库里还是上一次存的
    let mut saved = f.adjustments("2027-01")[0].record.clone();
    saved.tax_method = TaxMethod::Merged;
    saved.category = None;
    f.service
        .save_adjustment(&mut saved)
        .expect("修改成并入当月");
    assert_eq!(f.adjustments("2027-01").len(), 1);
    assert_eq!(f.adjustments("2027-01")[0].record.category, None);

    saved.tax_method = TaxMethod::None;
    let issues = issues_of(
        f.service
            .save_adjustment(&mut saved)
            .expect_err("修改也要选名目"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new("category", "选了「不计税」，请选一个名目")]
    );
    assert_eq!(
        f.adjustments("2027-01")[0].record.tax_method,
        TaxMethod::Merged
    );
}

// ---------- 清单、编辑中的月份 ----------

/// 补差清单按登记先后列本月的记录（含作废的），每一行带着工号、姓名；别的月份的记录不在里面。
#[test]
fn adjustment_rows_carry_employee_number_and_name() {
    let f = Fixture::new("rows");
    f.seed_rules();
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    f.standard(jia);
    f.standard(yi);
    f.create("2026-12", "2026-12-10");
    f.create("2027-01", "2027-02-10");
    let previous = f.period("2026-12").id;
    assert!(f.adjustments("2027-01").is_empty(), "还没有登记");

    // 乙的先登记、甲的后登记（补发，关联 2026-12），甲那笔随后作废；2026-12 上另有一笔
    let mut yi_record = draft(&f, "2027-01", yi, AdjustmentKind::OneOff, "100.00");
    f.service.save_adjustment(&mut yi_record).expect("给乙登记");
    let mut jia_record = draft(&f, "2027-01", jia, AdjustmentKind::BackPay, "200.00");
    jia_record.origin_period_id = Some(previous);
    f.service
        .save_adjustment(&mut jia_record)
        .expect("给甲登记");
    let mut december = draft(&f, "2026-12", jia, AdjustmentKind::OneOff, "50.00");
    f.service
        .save_adjustment(&mut december)
        .expect("12 月上登记");
    f.service
        .void_adjustment(jia_record.id, "登记错了（示例）")
        .expect("作废");

    assert!(!jia_record.voided, "保存时回填的那一份不带作废标记");
    let rows = f.adjustments("2027-01");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].record, yi_record);
    assert_eq!(
        (rows[0].employee_no.as_str(), rows[0].name.as_str()),
        ("T0002", "测试乙")
    );
    assert_eq!(rows[1].record.id, jia_record.id);
    assert!(rows[1].record.voided, "清单里含作废的");
    assert_eq!(rows[1].record.amount_cents, yuan("200.00"), "作废不改金额");
    assert_eq!(
        (rows[1].employee_no.as_str(), rows[1].name.as_str()),
        ("T0001", "测试甲")
    );
    assert_eq!(f.adjustments("2026-12").len(), 1, "别的月份的记录不在里面");
    assert_eq!(f.adjustments("2026-12")[0].record, december);
}

/// 补差只能挂在编辑中的月份：已封账、已作废的月份上登记、整批登记、修改、作废都报那句固定的话；还没建的月份报"还没有建立"。
#[test]
fn adjustments_only_land_on_open_months() {
    let f = Fixture::new("open_months");
    let jia = jia_with_a_previous_month(&f);
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::OneOff, "100.00");
    f.service.save_adjustment(&mut record).expect("编辑中登记");
    let one_off = template(
        AdjustmentKind::OneOff,
        "20.00",
        TaxMethod::Merged,
        None,
        REASON,
    );
    f.service
        .save_adjustments(pay("2027-01"), &one_off, &[jia])
        .expect("编辑中整批登记");
    f.close("2027-01", CLOSED_AT);
    let rows_before = f.adjustments("2027-01");
    let before = f.audit_count();
    let locked = "2027-01 已于2027-02-10封账，更正请在之后的月份做补发或补扣";

    // 已封账：单笔登记、整批登记
    let mut on_closed = draft(&f, "2027-01", jia, AdjustmentKind::OneOff, "100.00");
    assert_eq!(
        message_of(
            f.service
                .save_adjustment(&mut on_closed)
                .expect_err("已封账挂不上")
        ),
        locked
    );
    assert_eq!(
        message_of(
            f.service
                .save_adjustments(pay("2027-01"), &one_off, &[jia])
                .expect_err("已封账不能整批登记")
        ),
        locked
    );
    // 已封账月份里的记录不能修改、不能作废
    let mut stored = rows_before[0].record.clone();
    stored.amount_cents = yuan("999.00");
    assert_eq!(
        message_of(
            f.service
                .save_adjustment(&mut stored)
                .expect_err("已封账不能修改")
        ),
        locked
    );
    assert_eq!(
        message_of(
            f.service
                .void_adjustment(rows_before[0].record.id, "登记错了（示例）")
                .expect_err("已封账不能作废")
        ),
        locked
    );
    assert_eq!(f.adjustments("2027-01"), rows_before, "记录一条都没变");
    assert_eq!(f.audit_count(), before, "被拒时不记日志");

    // 已作废的月份同样不行
    f.create("2027-02", "2027-03-10");
    let mut kept = draft(&f, "2027-02", jia, AdjustmentKind::OneOff, "100.00");
    f.service.save_adjustment(&mut kept).expect("编辑中登记");
    f.service
        .void_period(pay("2027-02"), "测试：误建的月份")
        .expect("作废月份");
    let before = f.audit_count();
    let voided = "2027-02 的工资表已作废，不能再修改";
    let mut another = draft(&f, "2027-02", jia, AdjustmentKind::OneOff, "100.00");
    assert_eq!(
        message_of(
            f.service
                .save_adjustment(&mut another)
                .expect_err("已作废挂不上")
        ),
        voided
    );
    assert_eq!(
        message_of(
            f.service
                .save_adjustments(pay("2027-02"), &one_off, &[jia])
                .expect_err("已作废不能整批登记")
        ),
        voided
    );
    assert_eq!(
        message_of(
            f.service
                .void_adjustment(kept.id, "登记错了（示例）")
                .expect_err("已作废不能作废记录")
        ),
        voided
    );
    let mut kept = f.adjustments("2027-02")[0].record.clone();
    kept.amount_cents = yuan("999.00");
    assert_eq!(
        message_of(
            f.service
                .save_adjustment(&mut kept)
                .expect_err("已作废不能修改")
        ),
        voided
    );
    assert_eq!(f.adjustments("2027-02").len(), 1, "记录还在，没被删掉");
    assert_eq!(f.audit_count(), before, "被拒时不记日志");

    // 还没建的月份、数据文件里找不到的月份和记录
    assert_eq!(
        message_of(
            f.service
                .save_adjustments(pay("2027-05"), &one_off, &[jia])
                .expect_err("月份还没建")
        ),
        "还没有建立 2027-05 的工资表"
    );
    assert_eq!(
        message_of(
            f.service
                .adjustments(pay("2027-05"))
                .expect_err("月份还没建")
        ),
        "还没有建立 2027-05 的工资表"
    );
    let mut orphan = draft(&f, "2026-12", jia, AdjustmentKind::OneOff, "100.00");
    orphan.period_id = PayPeriodId(9999);
    assert_eq!(
        message_of(
            f.service
                .save_adjustment(&mut orphan)
                .expect_err("月份找不到")
        ),
        "这个工资月份在数据文件里找不到了，请关掉工资表页面重新打开"
    );
    assert_eq!(
        message_of(
            f.service
                .void_adjustment(PayAdjustmentId(99999), "登记错了（示例）")
                .expect_err("记录找不到")
        ),
        "要作废的这笔补差在数据文件里找不到了，请关掉对话框重新打开"
    );
    let mut missing = draft(&f, "2026-12", jia, AdjustmentKind::OneOff, "100.00");
    missing.id = PayAdjustmentId(99999);
    assert_eq!(
        message_of(
            f.service
                .save_adjustment(&mut missing)
                .expect_err("记录找不到")
        ),
        "要修改的这笔补差在数据文件里找不到了，请关掉对话框重新打开"
    );
}

// ---------- 作废、并入当月、不计税、退票重发 ----------

/// 登记一笔并入当月的补发后作废：R 和 V 恢复到登记前的数；记录还在、标着已作废；要原因；有日志。
#[test]
fn voiding_an_adjustment_restores_r_and_v() {
    let f = Fixture::new("void_restores");
    let jia = jia_with_a_previous_month(&f);
    let previous = f.period("2026-12").id;
    let original = gross_tax_net("8,700.00", "111.00", "8,546.00");
    assert_eq!(jrv(&f.view("2027-01"), "T0001"), original);

    // 并入当月的补发 1,000.00：不计入应发（J 不变），进个税的累计收入——
    // R = (8,700 + 1,000 − 5,000) × 3% = 141.00，税后 8,559.00、工会经费 43.00，实发 = 8,559 − 43 + 1,000 = 9,516.00
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackPay, "1,000.00");
    record.origin_period_id = Some(previous);
    f.service
        .save_adjustment(&mut record)
        .expect("补发登记成功");
    assert_eq!(
        jrv(&f.view("2027-01"), "T0001"),
        gross_tax_net("8,700.00", "141.00", "9,516.00")
    );
    assert_eq!(f.view("2027-01").adjustment_net[&jia], yuan("1,000.00"));

    // 作废要原因
    assert_eq!(
        message_of(
            f.service
                .void_adjustment(record.id, "   ")
                .expect_err("作废要原因")
        ),
        "作废补差要填写原因，原因会记进操作日志"
    );
    // 作废后 R、V 恢复；记录还在，标着已作废，金额不变
    f.service
        .void_adjustment(record.id, " 登记错了（示例） ")
        .expect("作废");
    assert_eq!(jrv(&f.view("2027-01"), "T0001"), original, "R 和 V 恢复");
    assert!(!f.view("2027-01").needs_recalc, "作废后自动重算");
    assert_eq!(
        f.view("2027-01").adjustment_net.get(&jia),
        None,
        "作废的不进补差净额"
    );
    let rows = f.adjustments("2027-01");
    assert_eq!(rows.len(), 1);
    assert!(rows[0].record.voided);
    assert_eq!(rows[0].record.amount_cents, yuan("1,000.00"));
    // 已经作废的不能再作废、不能再修改
    assert_eq!(
        message_of(
            f.service
                .void_adjustment(record.id, "再作废一次")
                .expect_err("已经作废")
        ),
        "这笔补差已经作废"
    );
    let mut again = rows[0].record.clone();
    again.amount_cents = yuan("500.00");
    assert_eq!(
        message_of(
            f.service
                .save_adjustment(&mut again)
                .expect_err("已作废不能修改")
        ),
        "这笔补差已经作废，不能再修改"
    );

    // 日志：登记一条、作废一条，对象编号是记录编号，摘要里不写金额
    let logs = f.audit(codes::audit::ADJUST, codes::entity::PAY_ADJUSTMENT);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].entity_id, record.id.to_string());
    assert_eq!(logs[0].actor, BY);
    assert_eq!(
        logs[0].summary,
        "2027-01 给 测试甲（T0001）登记补发（并入当月），关联 2026-12；原因：测试：编造的补差原因"
    );
    let voids = f.audit(codes::audit::VOID, codes::entity::PAY_ADJUSTMENT);
    assert_eq!(voids.len(), 1);
    assert_eq!(voids[0].entity_id, record.id.to_string());
    assert_eq!(
        voids[0].summary,
        "作废 2027-01 给 测试甲（T0001）登记的补发（并入当月），关联 2026-12；原因：登记错了（示例）"
    );
    for summary in [&logs[0].summary, &voids[0].summary] {
        assert!(
            !summary.contains("1,000") && !summary.contains("500"),
            "日志里不写金额"
        );
    }
}

/// 并入当月的补发让 R 变大、J 不变；勾了"计入应发"的才进 J，而且只进一次（不再加进个税的收入、不再加进实发）。
#[test]
fn a_merged_back_pay_raises_r_but_not_j() {
    let f = Fixture::new("merged_back_pay");
    let jia = jia_with_a_previous_month(&f);
    let previous = f.period("2026-12").id;
    assert_eq!(
        jrv(&f.view("2027-01"), "T0001"),
        gross_tax_net("8,700.00", "111.00", "8,546.00")
    );

    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackPay, "1,000.00");
    record.origin_period_id = Some(previous);
    f.service
        .save_adjustment(&mut record)
        .expect("补发登记成功");
    // R = (8,700 + 1,000 − 5,000) × 3% = 141.00，多了 30.00；应发 J 不变
    assert_eq!(
        jrv(&f.view("2027-01"), "T0001"),
        gross_tax_net("8,700.00", "141.00", "9,516.00")
    );
    assert_eq!(
        f.expected_lines("2027-01")["T0001"].amounts[pay_item::GROSS_PAY],
        yuan("8,700.00")
    );
    let merged = record;
    f.service
        .void_adjustment(merged.id, "换成计入应发的（示例）")
        .expect("作废");

    // 勾了"计入应发"：J = 9,700.00，个税按 9,700 算一次（R 还是 141.00），
    // 税后 9,559.00、工会经费 = 9,560.00 × 0.5% = 48.00，实发 = 9,559 − 48 = 9,511.00（那 1,000.00 不再加一遍）
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackPay, "1,000.00");
    record.origin_period_id = Some(previous);
    record.in_gross = true;
    f.service
        .save_adjustment(&mut record)
        .expect("计入应发的补发登记成功");
    assert_eq!(
        jrv(&f.view("2027-01"), "T0001"),
        gross_tax_net("9,700.00", "141.00", "9,511.00")
    );
    assert_eq!(
        f.expected_lines("2027-01")["T0001"].amounts[pay_item::NET_PAY],
        yuan("9,511.00")
    );
}

/// 不计税的补发（退票重发）让 V 变大、R 不变。
#[test]
fn a_no_tax_back_pay_raises_v_but_not_r() {
    let f = Fixture::new("no_tax_back_pay");
    let jia = jia_with_a_previous_month(&f);
    let previous = f.period("2026-12").id;

    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackPay, "500.00");
    record.tax_method = TaxMethod::None;
    record.category = Some(NoTaxCategory::Reissue);
    record.origin_period_id = Some(previous);
    f.service
        .save_adjustment(&mut record)
        .expect("不计税的补发登记成功");
    let view = f.view("2027-01");
    assert_eq!(
        jrv(&view, "T0001"),
        gross_tax_net("8,700.00", "111.00", "9,046.00")
    );
    assert_eq!(view.adjustment_net[&jia], yuan("500.00"));
    assert!(!view.needs_recalc, "保存后自动重算");
    assert_eq!(
        f.expected_lines("2027-01")["T0001"].amounts[pay_item::NET_PAY],
        yuan("9,046.00")
    );
}

/// 退票重发后累计收入不变：已封账月份里不计税的重发不进下个月的累计收入，下个月的 R 和没有重发的人一样（二期方案第 8 章）。
#[test]
fn a_reissued_payment_leaves_cumulative_income_unchanged() {
    let f = Fixture::new("reissue");
    f.seed_rules();
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    f.standard(jia);
    f.standard(yi);
    f.create("2026-12", "2026-12-10");
    f.create("2027-01", "2027-02-10");
    let previous = f.period("2026-12").id;
    // 乙是对照：什么补差都不登记

    // 甲上月的工资因为银行卡注销被退票，原数重发（上月实发 8,546.00），不计税，名目"退票重发"
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::BackPay, "8,546.00");
    record.tax_method = TaxMethod::None;
    record.category = Some(NoTaxCategory::Reissue);
    record.origin_period_id = Some(previous);
    f.service
        .save_adjustment(&mut record)
        .expect("退票重发登记成功");
    assert_eq!(
        jrv(&f.view("2027-01"), "T0001"),
        gross_tax_net("8,700.00", "111.00", "17,092.00")
    );
    assert_eq!(
        jrv(&f.view("2027-01"), "T0002"),
        gross_tax_net("8,700.00", "111.00", "8,546.00")
    );

    // 封账、建下个月：累计收入（本期之前的）只有上个月的应发 8,700.00，重发的那 8,546.00 不在里面（不然会是 17,246.00）；
    // 下月的 R = (8,700 + 8,700 − 10,000) × 3% − 111.00 = 111.00，和乙一样
    f.close_with_snapshots("2027-01", CLOSED_AT);
    f.create("2027-02", "2027-03-10");
    let jia_history = f.history_of("2027-02", "T0001");
    assert_eq!(
        jia_history.income_cents,
        yuan("8,700.00"),
        "重发的不进累计收入"
    );
    assert_eq!(jia_history.tax_paid_cents, yuan("111.00"));
    assert_eq!(f.history_of("2027-02", "T0002"), jia_history);
    let view = f.view("2027-02");
    assert_eq!(jrv(&view, "T0001"), jrv(&view, "T0002"));
    assert_eq!(
        jrv(&view, "T0001"),
        gross_tax_net("8,700.00", "111.00", "8,546.00")
    );
}

// ---------- 一次给多个人 ----------

/// 整批登记要么全部写入、要么一条不写：有一人不在名单里（或本月不计发）就整批不写，`Issues` 的 `field` 是那个人的工号；
/// 全过时按传入的顺序写入、一条日志。
#[test]
fn save_adjustments_writes_all_or_nothing() {
    let f = Fixture::new("batch");
    f.seed_rules();
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    let bing = f.on_duty("T0003", "测试丙");
    for employee in [jia, yi, bing] {
        f.standard(employee);
    }
    f.create("2027-01", "2027-02-10");
    // 丙本月不计发（借调）
    f.service
        .set_included(pay("2027-01"), bing, false, OFF_SECONDMENT, "")
        .expect("关掉计发");
    // 丁是这个月建好以后才登记的，不在名单里
    let ding = f.on_duty("T0004", "测试丁");
    f.standard(ding);
    let before = f.audit_count();
    let one_off = template(
        AdjustmentKind::OneOff,
        "300.00",
        TaxMethod::Merged,
        None,
        "过节费（编造）",
    );

    // 三个人里丙本月不计发：整批不写
    let issues = issues_of(
        f.service
            .save_adjustments(pay("2027-01"), &one_off, &[jia, yi, bing])
            .expect_err("有一人不过就整批不写"),
    );
    assert_eq!(issues.errors.len(), 1);
    assert_eq!(issues.errors[0].field, Some("T0003"));
    assert_eq!(
        issues.errors[0].message,
        "测试丙（T0003）不在 2027-01 的名单里或本月不计发，补差要挂在计发的人名下"
    );
    assert!(f.adjustments("2027-01").is_empty(), "一笔都不写");
    assert_eq!(f.audit_count(), before, "被拒时不记日志");
    assert_eq!(
        jrv(&f.view("2027-01"), "T0001"),
        gross_tax_net("8,700.00", "111.00", "8,546.00"),
        "甲的数没动"
    );
    // 单笔登记同一个人：问题的 `field` 是人员那一栏
    let mut record = draft(&f, "2027-01", bing, AdjustmentKind::OneOff, "300.00");
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("不计发的人挂不上补差"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new(
            "employee",
            "测试丙（T0003）不在 2027-01 的名单里或本月不计发，补差要挂在计发的人名下"
        )]
    );
    // 不在名单里的人、档案里找不到的员工编号（这一条指不到人）
    let issues = issues_of(
        f.service
            .save_adjustments(pay("2027-01"), &one_off, &[jia, ding])
            .expect_err("不在名单里"),
    );
    assert_eq!(issues.errors[0].field, Some("T0004"));
    assert_eq!(
        issues.errors[0].message,
        "测试丁（T0004）不在 2027-01 的名单里或本月不计发，补差要挂在计发的人名下"
    );
    let issues = issues_of(
        f.service
            .save_adjustments(pay("2027-01"), &one_off, &[jia, EmployeeId(999)])
            .expect_err("档案里找不到"),
    );
    assert_eq!(issues.errors.len(), 1);
    assert_eq!(issues.errors[0].field, Some("people"));
    assert_eq!(
        issues.errors[0].message,
        "员工编号 999（档案不存在）不在 2027-01 的名单里或本月不计发，补差要挂在计发的人名下"
    );
    // 几个人同时不过就是几条
    let issues = issues_of(
        f.service
            .save_adjustments(pay("2027-01"), &one_off, &[ding, jia, bing])
            .expect_err("两个人不过"),
    );
    assert_eq!(issues.errors.len(), 2);
    assert_eq!(
        (issues.errors[0].field, issues.errors[1].field),
        (Some("T0004"), Some("T0003"))
    );
    assert!(f.adjustments("2027-01").is_empty());
    assert_eq!(f.audit_count(), before);

    // 一个都没选：什么都不做
    assert_eq!(
        f.service
            .save_adjustments(pay("2027-01"), &one_off, &[])
            .expect("没选人"),
        0
    );
    assert!(f.adjustments("2027-01").is_empty());
    assert_eq!(f.audit_count(), before);

    // 都合格（三个人）：按传入的顺序写入，一人一笔、内容相同；整月重算一次，R = (8,700 + 300 − 5,000) × 3% = 120.00，
    // 税后 8,580.00、工会经费 43.00、实发 = 8,580 − 43 + 300 = 8,837.00；记一条日志
    f.service
        .set_included(pay("2027-01"), bing, true, "", "")
        .expect("恢复计发");
    let count = f
        .service
        .save_adjustments(pay("2027-01"), &one_off, &[yi, jia, bing])
        .expect("整批登记");
    assert_eq!(count, 3);
    let rows = f.adjustments("2027-01");
    assert_eq!(
        rows.iter()
            .map(|row| row.employee_no.as_str())
            .collect::<Vec<_>>(),
        ["T0002", "T0001", "T0003"]
    );
    for row in &rows {
        let record = &row.record;
        assert_eq!(record.period_id, f.period("2027-01").id);
        assert_eq!(record.kind, AdjustmentKind::OneOff);
        assert_eq!(record.amount_cents, yuan("300.00"));
        assert_eq!(record.tax_method, TaxMethod::Merged);
        assert_eq!(record.category, None);
        assert!(!record.in_gross && !record.in_union_base && !record.voided);
        assert_eq!(record.reason, "过节费（编造）");
        assert_eq!(record.origin_period_id, None);
    }
    let view = f.view("2027-01");
    assert!(!view.needs_recalc, "保存后自动重算");
    for employee_no in ["T0001", "T0002", "T0003"] {
        assert_eq!(
            jrv(&view, employee_no),
            gross_tax_net("8,700.00", "120.00", "8,837.00"),
            "{employee_no}"
        );
    }
    assert_eq!(view.adjustment_net[&jia], yuan("300.00"));
    // 领域层对着库里的输入再算一遍一致
    assert_eq!(
        f.expected_lines("2027-01")["T0003"].amounts[pay_item::NET_PAY],
        yuan("8,837.00")
    );
    let logs = f.audit(codes::audit::ADJUST, codes::entity::PAY_ADJUSTMENT);
    assert_eq!(logs.len(), 1, "一条日志");
    assert_eq!(logs[0].entity_id, "2027-01");
    assert_eq!(logs[0].actor, BY);
    assert_eq!(
        logs[0].summary,
        "2027-01 给 测试乙（T0002）、测试甲（T0001）、测试丙（T0003）登记了同样的一笔一次性发放（并入当月）；原因：过节费（编造）"
    );
    assert!(!logs[0].summary.contains("300"), "日志里不写金额");

    // 修改时不能换月份、不能换人
    let mut moved = rows[1].record.clone();
    moved.employee_id = yi;
    assert_eq!(
        message_of(f.service.save_adjustment(&mut moved).expect_err("不能换人")),
        "修改时不能换月份或换人；要登记到别的月份或别人名下，请作废后重新登记"
    );
    assert_eq!(f.adjustments("2027-01").len(), 3, "被拒时什么都不写");
    let mut moved = rows[1].record.clone();
    moved.period_id = f.create("2027-02", "2027-03-10").id;
    assert_eq!(
        message_of(
            f.service
                .save_adjustment(&mut moved)
                .expect_err("不能换月份")
        ),
        "修改时不能换月份或换人；要登记到别的月份或别人名下，请作废后重新登记"
    );
    assert_eq!(f.adjustments("2027-01").len(), 3, "被拒时什么都不写");
    assert!(f.adjustments("2027-02").is_empty(), "别的月份也不写");

    // 再给四个人登记一笔不计税的：日志里列前两个加"等 4 人"
    f.service
        .add_member(pay("2027-01"), ding)
        .expect("手工加入丁");
    let allowance = template(
        AdjustmentKind::OneOff,
        "100.00",
        TaxMethod::None,
        Some(NoTaxCategory::Reissue),
        "高温补贴（编造）",
    );
    assert_eq!(
        f.service
            .save_adjustments(pay("2027-01"), &allowance, &[jia, yi, bing, ding])
            .expect("给四个人登记"),
        4
    );
    assert_eq!(f.adjustments("2027-01").len(), 7);
    let view = f.view("2027-01");
    assert_eq!(
        jrv(&view, "T0001"),
        gross_tax_net("8,700.00", "120.00", "8,937.00")
    );
    assert_eq!(
        jrv(&view, "T0003"),
        gross_tax_net("8,700.00", "120.00", "8,937.00")
    );
    assert_eq!(
        jrv(&view, "T0004"),
        gross_tax_net("8,700.00", "111.00", "8,646.00")
    );
    let logs = f.audit(codes::audit::ADJUST, codes::entity::PAY_ADJUSTMENT);
    assert_eq!(logs.len(), 2);
    assert_eq!(
        logs[0].summary,
        "2027-01 给 测试甲（T0001）、测试乙（T0002）等 4 人登记了同样的一笔一次性发放（退票重发）；原因：高温补贴（编造）"
    );
}

// ---------- 税款差额 ----------

/// 税款差额必须关联已封账的月份（编辑中的、已作废的、没填的、找不到的都不行），名目和符号要对得上，固定不计税；
/// 对得上的两种都通过。
#[test]
fn a_tax_difference_needs_a_closed_origin_month_matching_sign_and_category() {
    let f = Fixture::new("tax_difference_rules");
    let jia = two_months(&f, &[("T0001", "测试甲")], "200.00")[0];
    let closed = f.period("2027-01").id;
    let open = f.period("2027-02").id;
    f.create("2027-03", "2027-04-10");
    let later = f.period("2027-03").id;
    let before = f.audit_count();
    let origin_hint = "税款差额要关联一个已封账的月份；这个月自己的差异在税额核对里处理";
    let sign_hint = "退还多扣的税款金额要填正数；补收少扣的税款要填负数";

    let refused = [
        // 没填原月份、原月份是本月（编辑中）、原月份是后面的月份（编辑中）
        (
            difference(&f, jia, "12.00", NoTaxCategory::RefundTax, None),
            "origin_period",
            origin_hint,
        ),
        (
            difference(&f, jia, "12.00", NoTaxCategory::RefundTax, Some(open)),
            "origin_period",
            origin_hint,
        ),
        (
            difference(&f, jia, "12.00", NoTaxCategory::RefundTax, Some(later)),
            "origin_period",
            origin_hint,
        ),
        // 名目是"退还多扣的税款"却填了负数或 0；名目是"补收少扣的税款"却填了正数
        (
            difference(&f, jia, "-12.00", NoTaxCategory::RefundTax, Some(closed)),
            "amount",
            sign_hint,
        ),
        (
            difference(&f, jia, "0.00", NoTaxCategory::RefundTax, Some(closed)),
            "amount",
            sign_hint,
        ),
        (
            difference(&f, jia, "12.00", NoTaxCategory::CollectTax, Some(closed)),
            "amount",
            sign_hint,
        ),
        // 税款差额的名目只能是这两种
        (
            difference(&f, jia, "12.00", NoTaxCategory::Arrears, Some(closed)),
            "amount",
            sign_hint,
        ),
        // 原月份在数据文件里找不到
        (
            difference(
                &f,
                jia,
                "12.00",
                NoTaxCategory::RefundTax,
                Some(PayPeriodId(9999)),
            ),
            "origin_period",
            "关联的原月份在数据文件里找不到了，请重新选择",
        ),
    ];
    for (record, field, message) in refused {
        let mut record = record;
        let issues = issues_of(
            f.service
                .save_adjustment(&mut record)
                .expect_err("这笔税款差额不该保存"),
        );
        assert_eq!(issues.errors, [DomainError::new(field, message)]);
    }
    // 计税方式不是"不计税"
    let mut record = difference(&f, jia, "12.00", NoTaxCategory::RefundTax, Some(closed));
    record.tax_method = TaxMethod::Merged;
    record.category = None;
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("税款差额固定不计税"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new(
            "tax_method",
            "税款差额不计税，请把计税方式改成不计税"
        )]
    );
    // 已作废的月份也不行
    f.service
        .void_period(pay("2027-03"), "测试：误建的月份")
        .expect("作废月份");
    let mut record = difference(&f, jia, "12.00", NoTaxCategory::RefundTax, Some(later));
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("已作废的月份不行"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new("origin_period", origin_hint)]
    );
    assert!(f.adjustments("2027-02").is_empty(), "一笔都不写");
    let logs_after_void = f.audit(codes::audit::ADJUST, codes::entity::PAY_ADJUSTMENT);
    assert!(logs_after_void.is_empty(), "被拒时不记日志");
    assert_eq!(f.audit_count(), before + 1, "只多了作废月份那一条日志");

    // 对得上的两种都通过：退还多扣的（正数）、补收少扣的（负数）
    let mut refund = difference(&f, jia, "12.00", NoTaxCategory::RefundTax, Some(closed));
    f.service
        .save_adjustment(&mut refund)
        .expect("退还多扣的税款");
    let mut collect = difference(&f, jia, "-5.00", NoTaxCategory::CollectTax, Some(closed));
    f.service
        .save_adjustment(&mut collect)
        .expect("补收少扣的税款");
    let rows = f.adjustments("2027-02");
    assert_eq!(rows.len(), 2);
    for (row, amount) in rows.iter().zip([yuan("12.00"), yuan("-5.00")]) {
        assert_eq!(row.record.kind, AdjustmentKind::TaxDifference);
        assert_eq!(row.record.tax_method, TaxMethod::None);
        assert_eq!(row.record.amount_cents, amount);
        assert_eq!(row.record.origin_period_id, Some(closed));
    }
}

/// 税款差额只进实发（不进 J、不进累计收入、本身不计税）；以后各月的累计按"存下的 R − 税款差额"装配，下月的 R 和扣缴端一致。
#[test]
fn a_tax_difference_only_reaches_net_pay_and_moves_the_cumulative_to_the_agent_number() {
    // 一、只进实发：原月份在上一个纳税年度，本月的累计不从它起算
    let f = Fixture::new("tax_difference_net");
    f.seed_rules();
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia);
    f.create("2026-12", "2026-12-10");
    f.close_with_snapshots("2026-12", "2026-12-10 18:00:00");
    f.create("2027-01", "2027-01-10");
    let before = f.view("2027-01");
    assert_eq!(
        jrv(&before, "T0001"),
        gross_tax_net("8,700.00", "111.00", "8,546.00")
    );
    let union_before = line(&before, "T0001").amounts[pay_item::UNION_FEE];

    // 封账之后扣缴端更正了申报：上月实际扣的比系统封账的少 12.00，退还。提交上来的两个勾选都是真（服务层不采信）
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::TaxDifference, "12.00");
    record.tax_method = TaxMethod::None;
    record.category = Some(NoTaxCategory::RefundTax);
    record.in_gross = true;
    record.in_union_base = true;
    record.reason = "扣缴端更正了申报（示例）".to_string();
    record.origin_period_id = Some(f.period("2026-12").id);
    f.service
        .save_adjustment(&mut record)
        .expect("税款差额登记成功");
    let after = f.view("2027-01");
    let (gross, tax, net) = jrv(&after, "T0001");
    assert_eq!(gross, Some(yuan("8,700.00")), "不进应发 J");
    assert_eq!(tax, Some(yuan("111.00")), "本身不计税，R 不变");
    assert_eq!(
        line(&after, "T0001").amounts[pay_item::UNION_FEE],
        union_before,
        "不进工会经费基数"
    );
    assert_eq!(net, Some(yuan("8,558.00")), "只进实发：多了 12.00");
    assert_eq!(after.adjustment_net[&jia], yuan("12.00"));
    assert!(
        !record.in_gross && !record.in_union_base,
        "存下去的两个勾选是 0"
    );
    let logs = f.audit(codes::audit::ADJUST, codes::entity::PAY_ADJUSTMENT);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].entity_id, record.id.to_string());
    assert_eq!(
        logs[0].summary,
        "2027-01 给 测试甲（T0001）登记税款差额（退还多扣的税款），关联 2026-12；原因：扣缴端更正了申报（示例）"
    );

    // 二、累计跟着扣缴端走：上月（税款所属期 2027-02）封账时存下的 R 是 200.00，扣缴端实际扣的是 188.00。
    // 乙是对照，什么也不登记
    let f = Fixture::new("tax_difference_cumulative");
    let people = two_months(&f, &[("T0001", "测试甲"), ("T0002", "测试乙")], "200.00");
    let jia = people[0];
    let yi = people[1];
    // 登记前：本月装配出的已预扣税额是存下的 200.00，本月 R = 222.00 − 200.00 = 22.00；
    // 税后 8,678.00、工会经费 43.00，实发 8,635.00
    assert_eq!(
        f.history_of("2027-02", "T0001").tax_paid_cents,
        yuan("200.00")
    );
    assert_eq!(
        jrv(&f.view("2027-02"), "T0001"),
        gross_tax_net("8,700.00", "22.00", "8,635.00")
    );
    let yi_before = jrv(&f.view("2027-02"), "T0002");
    assert_eq!(
        yi_before,
        jrv(&f.view("2027-02"), "T0001"),
        "登记前两人一样"
    );
    assert_eq!(
        f.cell("2027-01", yi, pay_item::INCOME_TAX)
            .and_then(|(tax, _, _)| tax),
        Some(yuan("200.00")),
        "乙上月存下的 R 也是 200.00"
    );

    let mut record = difference(
        &f,
        jia,
        "12.00",
        NoTaxCategory::RefundTax,
        Some(f.period("2027-01").id),
    );
    f.service
        .save_adjustment(&mut record)
        .expect("税款差额登记成功");

    // 登记后：上月的已预扣税额按 200.00 − 12.00 = 188.00 算——扣缴端的数；本月 R = 222.00 − 188.00 = 34.00，
    // 和扣缴端算出来的一样（这 12.00 本身不计税，不然会是 34.36）；累计收入不变；
    // 实发里多了这 12.00，又被多扣的 12.00 税抵掉，拿到手的钱和登记前一样
    let history = f.history_of("2027-02", "T0001");
    assert_eq!(history.tax_paid_cents, yuan("188.00"));
    assert_eq!(history.income_cents, yuan("8,700.00"));
    let view = f.view("2027-02");
    assert_eq!(
        jrv(&view, "T0001"),
        gross_tax_net("8,700.00", "34.00", "8,635.00")
    );
    assert_eq!(view.adjustment_net[&jia], yuan("12.00"));
    assert_eq!(
        f.expected_lines("2027-02")["T0001"].amounts[pay_item::INCOME_TAX],
        yuan("34.00")
    );
    // 乙不受影响
    assert_eq!(jrv(&view, "T0002"), yi_before);
    assert_eq!(
        f.history_of("2027-02", "T0002").tax_paid_cents,
        yuan("200.00")
    );
    // 已封账的原月份一点没动
    let closed = f.period("2027-01");
    assert_eq!(closed.status, PeriodStatus::Closed);
    assert_eq!(closed.closed_at, CLOSED_AT);
    assert_eq!(
        f.cell("2027-01", jia, pay_item::INCOME_TAX),
        Some((
            Some(yuan("200.00")),
            Some(yuan("111.00")),
            EntryOrigin::Override
        ))
    );
}

/// 作废一笔税款差额后累计变回去：已预扣税额回到存下的 R，下月的 R 和实发回到登记前的数；上限也回来了。
#[test]
fn voiding_a_tax_difference_moves_the_cumulative_back() {
    let f = Fixture::new("tax_difference_void");
    let jia = two_months(&f, &[("T0001", "测试甲")], "200.00")[0];
    let closed = f.period("2027-01").id;
    let original = gross_tax_net("8,700.00", "22.00", "8,635.00");
    assert_eq!(jrv(&f.view("2027-02"), "T0001"), original);

    let mut record = difference(&f, jia, "12.00", NoTaxCategory::RefundTax, Some(closed));
    f.service
        .save_adjustment(&mut record)
        .expect("税款差额登记成功");
    assert_eq!(
        f.history_of("2027-02", "T0001").tax_paid_cents,
        yuan("188.00")
    );
    assert_eq!(
        jrv(&f.view("2027-02"), "T0001"),
        gross_tax_net("8,700.00", "34.00", "8,635.00")
    );

    f.service
        .void_adjustment(record.id, "扣缴端没有更正（示例）")
        .expect("作废税款差额");
    assert_eq!(
        f.history_of("2027-02", "T0001").tax_paid_cents,
        yuan("200.00"),
        "累计变回去"
    );
    assert_eq!(jrv(&f.view("2027-02"), "T0001"), original, "R 和 V 恢复");
    assert!(!f.view("2027-02").needs_recalc);
    let rows = f.adjustments("2027-02");
    assert_eq!(rows.len(), 1);
    assert!(rows[0].record.voided);
    assert_eq!(f.view("2027-02").adjustment_net.get(&jia), None);
    let voids = f.audit(codes::audit::VOID, codes::entity::PAY_ADJUSTMENT);
    assert_eq!(voids.len(), 1);
    assert_eq!(
        voids[0].summary,
        "作废 2027-02 给 测试甲（T0001）登记的税款差额（退还多扣的税款），关联 2027-01；原因：扣缴端没有更正（示例）"
    );

    // 上限回到存下的 200.00：恰好等于上限的也能登记——已预扣税额按 0 计，本月的税 = 222.00 − 0.00；
    // 税后 8,478.00、工会经费 = 8,480.00 × 0.5% = 42.00，实发 = 8,478 − 42 + 200 = 8,636.00
    let mut full = difference(&f, jia, "200.00", NoTaxCategory::RefundTax, Some(closed));
    f.service.save_adjustment(&mut full).expect("退到上限");
    assert_eq!(
        f.history_of("2027-02", "T0001").tax_paid_cents,
        yuan("0.00")
    );
    assert_eq!(
        jrv(&f.view("2027-02"), "T0001"),
        gross_tax_net("8,700.00", "222.00", "8,636.00")
    );
}

/// 退还的税款差额不能超过原月份那个人"存下的 R − 已经登记的税款差额"：超过就拒，话里说清那个月实际扣了多少、最多还能退多少，
/// 一笔都不写（混在整批里也整批不写）；同一个人在名单里出现两行直接拒；修改时不把它自己算进已登记；补收没有上限；
/// 上限因为坏数据小于 0 时按 0.00 说。
#[test]
fn a_refund_of_tax_difference_cannot_exceed_what_the_origin_month_actually_withheld() {
    let f = Fixture::new("refund_cap");
    let people = two_months(&f, &[("T0001", "测试甲"), ("T0002", "测试乙")], "200.00");
    let (jia, yi) = (people[0], people[1]);
    let closed = f.period("2027-01").id;
    let prefix = "2027-01 在系统里实际扣了 200.00 元，最多还能退 ";
    let suffix = " 元；差得比这还多，说明差异不止出在那一个月，请按月份分开登记";
    let before = f.audit_count();

    // 先登记一笔退还 150.00：上限剩 50.00。再登记 60.00 被拒
    let mut first = difference(&f, jia, "150.00", NoTaxCategory::RefundTax, Some(closed));
    f.service.save_adjustment(&mut first).expect("退还 150.00");
    let mut record = difference(&f, jia, "60.00", NoTaxCategory::RefundTax, Some(closed));
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("超过了最多还能退的数"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new("amount", format!("{prefix}50.00{suffix}"))]
    );
    assert_eq!(f.adjustments("2027-02").len(), 1, "一笔都不写");

    // 混在整批里：乙那一笔没问题，也整批不写
    let refund = AdjustmentTemplate {
        origin_period_id: Some(closed),
        ..template(
            AdjustmentKind::TaxDifference,
            "60.00",
            TaxMethod::None,
            Some(NoTaxCategory::RefundTax),
            REASON,
        )
    };
    let issues = issues_of(
        f.service
            .save_adjustments(pay("2027-02"), &refund, &[jia, yi])
            .expect_err("有一人超过上限就整批不写"),
    );
    assert_eq!(issues.errors.len(), 1, "只有甲那一条");
    assert_eq!(issues.errors[0].field, Some("T0001"));
    assert_eq!(
        issues.errors[0].message,
        format!("测试甲（T0001）：{prefix}50.00{suffix}")
    );
    assert_eq!(f.adjustments("2027-02").len(), 1, "乙那一笔也不写");
    assert_eq!(f.audit_count(), before + 1, "只多了登记 150.00 那一条日志");

    // 同一个人在名单里出现两行：直接拒。各 30.00 各自都过得了上限（还剩 50.00），合起来 60.00 却会超
    let small = AdjustmentTemplate {
        amount_cents: yuan("30.00"),
        ..refund.clone()
    };
    let issues = issues_of(
        f.service
            .save_adjustments(pay("2027-02"), &small, &[jia, yi, jia])
            .expect_err("同一个人出现两次"),
    );
    assert_eq!(issues.errors.len(), 1);
    assert_eq!(issues.errors[0].field, Some("T0001"));
    assert_eq!(
        issues.errors[0].message,
        "测试甲（T0001）在名单里出现了两次，请只留一行"
    );
    assert_eq!(f.adjustments("2027-02").len(), 1, "一笔都不写");
    assert_eq!(f.audit_count(), before + 1);

    // 修改那条 150.00 时不把它自己算进已登记：改成 180.00 通过（上限是存下的 200.00）；改成 210.00 被拒，库里还是 180.00
    let mut changed = f.adjustments("2027-02")[0].record.clone();
    changed.amount_cents = yuan("180.00");
    f.service
        .save_adjustment(&mut changed)
        .expect("修改时不把自己算进去");
    assert_eq!(
        f.adjustments("2027-02")[0].record.amount_cents,
        yuan("180.00")
    );
    changed.amount_cents = yuan("210.00");
    let issues = issues_of(
        f.service
            .save_adjustment(&mut changed)
            .expect_err("改到 210.00 超了"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new(
            "amount",
            format!("{prefix}200.00{suffix}")
        )]
    );
    assert_eq!(
        f.adjustments("2027-02")[0].record.amount_cents,
        yuan("180.00")
    );
    let mut back = f.adjustments("2027-02")[0].record.clone();
    back.amount_cents = yuan("150.00");
    f.service.save_adjustment(&mut back).expect("改回 150.00");

    // 剩下的 50.00 恰好能退；退完再退 1.00 就被拒，话里是"最多还能退 0.00 元"
    let mut second = difference(&f, jia, "50.00", NoTaxCategory::RefundTax, Some(closed));
    f.service.save_adjustment(&mut second).expect("退还 50.00");
    let mut record = difference(&f, jia, "1.00", NoTaxCategory::RefundTax, Some(closed));
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("退完了不能再退"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new("amount", format!("{prefix}0.00{suffix}"))]
    );
    // 再修改 150.00 那一条：不算它自己，算另一条已登记的 50.00——最多还能改成 150.00，180.00 不行
    let mut changed = f.adjustments("2027-02")[0].record.clone();
    assert_eq!(changed.amount_cents, yuan("150.00"));
    changed.amount_cents = yuan("180.00");
    let issues = issues_of(
        f.service
            .save_adjustment(&mut changed)
            .expect_err("修改时算别人登记的"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new(
            "amount",
            format!("{prefix}150.00{suffix}")
        )]
    );
    // 作废 50.00 那一条之后，150.00 那一条最多能改成 200.00
    f.service
        .void_adjustment(second.id, "改由另一笔退（示例）")
        .expect("作废 50.00");
    changed.amount_cents = yuan("200.00");
    f.service
        .save_adjustment(&mut changed)
        .expect("作废后上限回来");
    assert_eq!(
        f.history_of("2027-02", "T0001").tax_paid_cents,
        yuan("0.00")
    );

    // 补收（负数）没有上限：比原月份实际扣的 200.00 还多的 500.00 也能登记。已预扣税额 = 200.00 −（已登记的 200.00 − 500.00）
    // = 500.00，比累计应扣的 222.00 还多，本月的税按 0 计
    let mut collect = difference(&f, jia, "-500.00", NoTaxCategory::CollectTax, Some(closed));
    f.service
        .save_adjustment(&mut collect)
        .expect("补收没有上限");
    assert_eq!(
        f.history_of("2027-02", "T0001").tax_paid_cents,
        yuan("500.00")
    );
    assert_eq!(jrv(&f.view("2027-02"), "T0001").1, Some(yuan("0.00")));
    // 补收让上限变大：再改那条 200.00 的，上限 = 存下的 200.00 − 已登记的（−500.00）= 700.00，改成 400.00 通过
    changed.amount_cents = yuan("400.00");
    f.service
        .save_adjustment(&mut changed)
        .expect("补收之后可退的上限变大");
    assert_eq!(
        f.history_of("2027-02", "T0001").tax_paid_cents,
        yuan("300.00")
    );
    changed.amount_cents = yuan("701.00");
    let issues = issues_of(
        f.service
            .save_adjustment(&mut changed)
            .expect_err("补收之后的上限是 700.00"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new(
            "amount",
            format!("{prefix}700.00{suffix}")
        )]
    );

    // 二、坏数据让上限小于 0 时按 0.00 说；原月份的名单里没有这个人时实际扣了 0.00
    let f = Fixture::new("refund_cap_broken");
    let jia = two_months(&f, &[("T0001", "测试甲")], "50.00")[0];
    let closed = f.period("2027-01").id;
    // 绕过服务层直接写进一笔退还 80.00（坏数据）：上限 = 50.00 − 80.00 < 0
    let broken = difference(&f, jia, "80.00", NoTaxCategory::RefundTax, Some(closed));
    f.raw(|conn| {
        let mut broken = broken;
        repo::pay::insert_pay_adjustment(conn, &mut broken, AT, BY).expect("直接写进坏数据");
    });
    let mut record = difference(&f, jia, "1.00", NoTaxCategory::RefundTax, Some(closed));
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("上限已经小于 0"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new(
            "amount",
            "2027-01 在系统里实际扣了 50.00 元，最多还能退 0.00 元；差得比这还多，说明差异不止出在那一个月，请按月份分开登记"
        )]
    );
    // 丙是封账之后才加进本月名单的：原月份里没有他
    let bing = f.on_duty("T0002", "测试丙");
    f.standard(bing);
    f.service
        .add_member(pay("2027-02"), bing)
        .expect("手工加入丙");
    let mut record = difference(&f, bing, "1.00", NoTaxCategory::RefundTax, Some(closed));
    let issues = issues_of(
        f.service
            .save_adjustment(&mut record)
            .expect_err("原月份里没有这个人"),
    );
    assert_eq!(
        issues.errors,
        [DomainError::new(
            "amount",
            "2027-01 在系统里实际扣了 0.00 元，最多还能退 0.00 元；差得比这还多，说明差异不止出在那一个月，请按月份分开登记"
        )]
    );
    assert_eq!(f.adjustments("2027-02").len(), 1, "只有直接写进去的那一笔");

    // 三、"那个月扣过税"按累计装配的同一种认法——名单行还在名单里、而且那个月计发，不是的都按 0 计。不然退还放行、
    // 钱进了实发、累计却不动，话里的"实际扣了 ×× 元"也是个假数：
    //  - 名单行置成"不在名单里"（手工加入 → 计算 → 手工移出 → 封账；"重新取名单"移出的人是同一种状态）：重算只写还在
    //    名单里的人，他的格子不清、旧的 R 还留在库里，累计装配却不认他这个月的那一笔；
    //  - 那个月不计发的人：R 格本来会被重算清成空的，这里直接写回去一个旧数（坏数据），累计同样不认。
    // 正常在名单里、计发的人（甲）不受影响，照存下的 R 退
    let f = Fixture::new("refund_cap_removed");
    f.seed_rules();
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia);
    f.create("2027-01", "2027-02-10");
    // 乙是这个月建好以后才登记的：手工加进 2027-01，算出 R 111.00，再手工移出
    let yi = f.on_duty("T0002", "测试乙");
    f.standard(yi);
    f.service
        .add_member(pay("2027-01"), yi)
        .expect("手工加入乙");
    let yi_tax = |f: &Fixture| {
        f.cell("2027-01", yi, pay_item::INCOME_TAX)
            .and_then(|(tax, _, _)| tax)
    };
    assert_eq!(yi_tax(&f), Some(yuan("111.00")), "手工加入并算过一遍");
    f.service
        .remove_member(pay("2027-01"), yi, "测试：加错了人（示例）")
        .expect("手工移出乙");
    assert!(
        !f.raw(|conn| {
            repo::pay::pay_member_of(conn, f.period("2027-01").id, yi)
                .expect("取名单行")
                .expect("名单行还在")
                .active
        }),
        "名单行还在，只是置成不在名单里"
    );
    assert_eq!(
        yi_tax(&f),
        Some(yuan("111.00")),
        "移出不清格子，旧的 R 还留在库里"
    );
    // 丙也是手工加进来的：算出 R 111.00 之后关掉计发（重算把这一格清成空的），再直接写回去一个旧数当坏数据
    let bing = f.on_duty("T0003", "测试丙");
    f.standard(bing);
    f.service
        .add_member(pay("2027-01"), bing)
        .expect("手工加入丙");
    let bing_tax = |f: &Fixture| {
        f.cell("2027-01", bing, pay_item::INCOME_TAX)
            .and_then(|(tax, _, _)| tax)
    };
    assert_eq!(bing_tax(&f), Some(yuan("111.00")));
    f.service
        .set_included(pay("2027-01"), bing, false, OFF_SECONDMENT, "")
        .expect("关掉丙的计发");
    assert_eq!(bing_tax(&f), None, "不计发的人这一格被重算清空");
    plant_tax_cell(&f, "2027-01", bing, "111.00");
    assert_eq!(
        bing_tax(&f),
        Some(yuan("111.00")),
        "坏数据：不计发的人留着一个旧的 R"
    );
    f.close_with_snapshots("2027-01", CLOSED_AT);
    // 2027-02 按规则带出甲、乙、丙三个人，都计发
    f.create("2027-02", "2027-03-10");
    let closed = f.period("2027-01").id;
    for employee_no in ["T0002", "T0003"] {
        assert_eq!(
            f.history_of("2027-02", employee_no).tax_paid_cents,
            yuan("0.00"),
            "累计装配不认 {employee_no} 在 2027-01 的那一笔"
        );
    }
    let nothing_withheld = "2027-01 在系统里实际扣了 0.00 元，最多还能退 0.00 元；差得比这还多，说明差异不止出在那一个月，请按月份分开登记";
    let refused = [
        (yi, "100.00", "已经移出名单的人，那个月没有扣过税"),
        (bing, "1.00", "不计发的人留着旧的 R 也不算扣过税"),
    ];
    for (employee, amount, why) in refused {
        let mut record = difference(&f, employee, amount, NoTaxCategory::RefundTax, Some(closed));
        let issues = issues_of(f.service.save_adjustment(&mut record).expect_err(why));
        assert_eq!(
            issues.errors,
            [DomainError::new("amount", nothing_withheld)]
        );
    }
    assert!(f.adjustments("2027-02").is_empty(), "一笔都不写");
    assert_eq!(
        jrv(&f.view("2027-02"), "T0002"),
        gross_tax_net("8,700.00", "111.00", "8,546.00"),
        "实发没有多出来"
    );
    // 甲正常在名单里、计发：照存下的 R 111.00 退，累计跟着走
    assert_eq!(
        f.history_of("2027-02", "T0001").tax_paid_cents,
        yuan("111.00")
    );
    let mut record = difference(&f, jia, "1.00", NoTaxCategory::RefundTax, Some(closed));
    f.service.save_adjustment(&mut record).expect("甲照常能退");
    assert_eq!(f.adjustments("2027-02").len(), 1);
    assert_eq!(
        f.history_of("2027-02", "T0001").tax_paid_cents,
        yuan("110.00")
    );
}

// ---------- 两个勾选 ----------

/// 选"不计税"时提交上来的两个勾选是真也存成 0；选别的计税方式时照提交的写；整批登记的模板、提交上来的作废标记同样处理。
#[test]
fn no_tax_checkboxes_are_stored_as_zero_even_if_submitted_true() {
    let f = Fixture::new("checkboxes");
    let jia = jia_with_a_previous_month(&f);

    // 不计税的一次性发放，两个勾选都是真，作废标记也是真（服务层一律不采信）
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::OneOff, "500.00");
    record.tax_method = TaxMethod::None;
    record.category = Some(NoTaxCategory::Reissue);
    record.in_gross = true;
    record.in_union_base = true;
    record.voided = true;
    f.service.save_adjustment(&mut record).expect("登记成功");
    let stored = &f.adjustments("2027-01")[0].record;
    assert!(!stored.in_gross, "不计税的不进应发");
    assert!(!stored.in_union_base, "不计税的不计工会经费");
    assert!(!stored.voided, "作废只走作废的用例");
    assert_eq!(
        jrv(&f.view("2027-01"), "T0001"),
        gross_tax_net("8,700.00", "111.00", "9,046.00")
    );

    // 并入当月的按提交的写
    let mut record = draft(&f, "2027-01", jia, AdjustmentKind::OneOff, "300.00");
    record.in_gross = true;
    record.in_union_base = true;
    f.service.save_adjustment(&mut record).expect("登记成功");
    let stored = &f.adjustments("2027-01")[1].record;
    assert!(stored.in_gross && stored.in_union_base);

    // 整批登记的模板也是：不计税的存 0，并入当月的照写
    let untaxed = AdjustmentTemplate {
        in_gross: true,
        in_union_base: true,
        ..template(
            AdjustmentKind::OneOff,
            "100.00",
            TaxMethod::None,
            Some(NoTaxCategory::Reissue),
            REASON,
        )
    };
    f.service
        .save_adjustments(pay("2027-01"), &untaxed, &[jia])
        .expect("整批登记");
    let merged = AdjustmentTemplate {
        in_gross: true,
        in_union_base: true,
        ..template(
            AdjustmentKind::OneOff,
            "100.00",
            TaxMethod::Merged,
            None,
            REASON,
        )
    };
    f.service
        .save_adjustments(pay("2027-01"), &merged, &[jia])
        .expect("整批登记");
    let rows = f.adjustments("2027-01");
    assert!(!rows[2].record.in_gross && !rows[2].record.in_union_base);
    assert!(rows[3].record.in_gross && rows[3].record.in_union_base);
}
