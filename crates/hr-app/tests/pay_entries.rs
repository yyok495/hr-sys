//! WP11 的验收：工资表的用例（`hr_app::pay::entries`）——取数、计算、预览与写入手工项（单格 / 粘贴 / 导入）、
//! 恢复被改过的个税（二期开发方案 3.6、3.7；存储与服务分册 4.2、7.2）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例。员工档案、薪酬标准、参数用 `hr-storage` 的仓储函数直接写进同一个
//! 数据文件（编造的数据），月份和名单走 WP10 的 `create_period`、`add_member`、`set_included`、`remove_member`。
//! 几处别的包的用例这里还没有，测试里直接写库做出同样的效果：按扣缴端的数改过的 R（WP16 的 `apply_agent_tax`）、
//! 已封账的月份（WP17 的 `close_period`）、改过的薪酬标准（WP12 的 `save_salary_standard`）、补差记录（WP15）。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，期望值写成 `yuan("…")`
//! 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。几个公式格的期望值是照着
//! 默认参数手算的（年薪 180,000.00：固定工资 = 180,000 × 0.40 ÷ 12 = 6,000.00，预发绩效 = 180,000 × 0.60 × 0.30 ÷ 12
//! = 2,700.00，应发 8,700.00；本纳税年度第一期，税 = (应发 − 5,000) × 3%；工会经费 = 税后工资取整到十元 × 0.5% 再取整到元），
//! 另有 [`expected_lines`] 拿领域层对着库里的输入再算一遍互相印证。每个测试用自己的临时目录（系统临时目录下带进程号的
//! 本项目专属目录），测完清理。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::view::{
    EntryChange, EntryEditPreview, EntrySource, PayLineView, PayrollView, PreviewCell, RuleVersion,
    WarningKind,
};
use hr_app::{AppError, HrService};
use hr_domain::model::codes;
use hr_domain::model::{
    AuditEntry, Department, DepartmentId, Employee, EmployeeId, EmployeeInput, ItemStatus, Unit,
    UnitId,
};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, EntryOrigin, JoinSource, PayAdjustment, PayAdjustmentId, PayEntry, PayEntryId,
    PayItem, PayMember, PayMemberId, PayMethod, PayMonth, PayPeriod, PayRule, PayRuleId,
    PaySnapshot, PeriodStatus, SalaryStandard, SalaryStandardId, SnapshotId, StandardSource,
    TaxMethod, TaxPeriod,
};
use hr_domain::pay_rule;
use hr_domain::payroll_run::{self, PayLineResult};
use hr_domain::snapshot::{self, SnapshotDoc};
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 「不计发原因」里"借调"的编码（预置的取值）。
const OFF_SECONDMENT: &str = "secondment";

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

fn tax(text: &str) -> TaxPeriod {
    TaxPeriod::parse(text).expect("测试税款所属期有效")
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

/// 改一格金额项的请求。
fn change(employee: EmployeeId, code: &str, text: &str) -> EntryChange {
    EntryChange {
        employee,
        item_code: code.to_string(),
        amount_text: Some(text.to_string()),
        text: None,
    }
}

/// 清空一格的请求。
fn clear(employee: EmployeeId, code: &str) -> EntryChange {
    EntryChange {
        employee,
        item_code: code.to_string(),
        amount_text: None,
        text: None,
    }
}

/// 改备注的请求。
fn remark(employee: EmployeeId, text: &str) -> EntryChange {
    EntryChange {
        employee,
        item_code: pay_item::REMARK.to_string(),
        amount_text: None,
        text: Some(text.to_string()),
    }
}

/// 页面数据里某个工号的那一行。
fn line<'a>(view: &'a PayrollView, employee_no: &str) -> &'a PayLineView {
    view.lines
        .iter()
        .find(|line| line.employee_no == employee_no)
        .unwrap_or_else(|| panic!("{employee_no} 不在工资表里"))
}

/// 预览里某人某一项目的那一格。
fn preview_cell<'a>(
    preview: &'a EntryEditPreview,
    employee_no: &str,
    code: &str,
) -> &'a PreviewCell {
    preview
        .cells
        .iter()
        .find(|cell| cell.employee_no == employee_no && cell.item_code == code)
        .unwrap_or_else(|| panic!("预览里没有 {employee_no} 的 {code}"))
}

/// 页面数据里各行的工号，按先后。
fn numbers(view: &PayrollView) -> Vec<String> {
    view.lines
        .iter()
        .map(|line| line.employee_no.clone())
        .collect()
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_entries_{tag}_{}",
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
        self.employee_in(
            employee_no,
            name,
            "2015-07-01",
            codes::status::ON_DUTY,
            None,
        )
    }

    /// 登记一个人（`entry` 是最初入职日期和进入本公司时间），状态是 `status`，在 `department`（可以没有部门）。
    fn employee_in(
        &self,
        employee_no: &str,
        name: &str,
        entry: &str,
        status: &str,
        department: Option<DepartmentId>,
    ) -> EmployeeId {
        let sequence = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.raw(|conn| {
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: format!("000000{}{sequence:04}", entry.replace('-', "")),
                company_entry_date: Some(
                    hr_domain::dates::parse_day(entry, "date").expect("测试日期有效"),
                ),
                first_entry_date: Some(
                    hr_domain::dates::parse_day(entry, "date").expect("测试日期有效"),
                ),
                employment_status: status.to_string(),
                department_id: department,
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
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

    /// 登记一段薪酬标准，从 `from` 起一直有效；金额以元为单位给（如 `180,000.00`）。
    fn standard(
        &self,
        employee: EmployeeId,
        method: PayMethod,
        from: &str,
        amount: &str,
    ) -> SalaryStandardId {
        self.raw(|conn| {
            let mut standard = SalaryStandard {
                id: SalaryStandardId(0),
                employee_id: employee,
                method,
                effective_from: hr_domain::dates::YearMonth::parse(from).expect("测试年月有效"),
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

    /// 直接改一段薪酬标准的金额（薪酬标准的保存用例在 WP12）。
    fn set_standard_amount(&self, standard: SalaryStandardId, amount: &str) {
        self.set_standard(standard, None, amount);
    }

    /// 直接改一段薪酬标准的发法和金额（`method` 为 `None` 时不改发法；薪酬标准的保存用例在 WP12）。
    fn set_standard(&self, standard: SalaryStandardId, method: Option<PayMethod>, amount: &str) {
        self.raw(|conn| {
            let mut record = repo::pay::salary_standard(conn, standard)
                .expect("读薪酬标准")
                .expect("有这一段");
            record.method = method.unwrap_or(record.method);
            record.amount_cents = yuan(amount);
            repo::pay::update_salary_standard(conn, &record, AT, BY).expect("改薪酬标准");
        })
    }

    /// 登记一版参数。
    fn rule(&self, key: &str, effective: &str, value: &str) -> PayRuleId {
        self.raw(|conn| {
            let mut rule = PayRule {
                id: PayRuleId(0),
                rule_key: key.to_string(),
                effective_from: hr_domain::dates::YearMonth::parse(effective)
                    .expect("测试年月有效"),
                value_text: value.to_string(),
                note: String::new(),
                voided: false,
            };
            repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写参数");
            rule.id
        })
    }

    /// 把计算要用的参数按参考值各登一版（没有参考值的不登）。
    fn seed_rules(&self, effective: &str) {
        for spec in pay_rule::RULES {
            if let Some(value) = pay_rule::default_value(spec.key)
                && !value.is_empty()
            {
                self.rule(spec.key, effective, value);
            }
        }
    }

    /// 作废某个键在 `effective` 生效的那一版参数。
    fn void_rule(&self, key: &str, effective: &str) {
        self.raw(|conn| {
            let id = repo::pay::pay_rules(conn)
                .expect("读参数")
                .into_iter()
                .find(|rule| {
                    rule.rule_key == key
                        && rule.effective_from
                            == hr_domain::dates::YearMonth::parse(effective).expect("测试年月有效")
                })
                .expect("有这一版")
                .id;
            repo::pay::void_pay_rule(conn, id, AT, BY).expect("作废参数");
        })
    }

    /// 新建一个月份：计划发放日期是 `pay_date`，税款所属期由服务层按它带出。
    fn create(&self, month: &str, pay_date: &str) -> PayPeriod {
        self.service
            .create_period(
                pay(month),
                hr_domain::dates::parse_day(pay_date, "date").expect("测试日期有效"),
                None,
            )
            .expect("新建工资月份")
    }

    /// 新建一个月份，税款所属期明确指定（落在别的月份已经用过的那一期上）。
    fn create_in_tax_period(&self, month: &str, pay_date: &str, tax_period: &str) -> PayPeriod {
        self.service
            .create_period(
                pay(month),
                hr_domain::dates::parse_day(pay_date, "date").expect("测试日期有效"),
                Some(tax(tax_period)),
            )
            .expect("新建工资月份")
    }

    /// 某个月份记录的现值。
    fn period(&self, month: &str) -> PayPeriod {
        self.raw(|conn| {
            repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了")
        })
    }

    /// 某人在某个月的名单行（含已移出的）；没有返回 `None`。
    fn member_row(&self, month: &str, employee: EmployeeId) -> Option<PayMember> {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            repo::pay::pay_member_of(conn, period.id, employee).expect("取名单行")
        })
    }

    /// 某人在某个月的名单行编号（还在名单里的）。
    fn member_id(&self, month: &str, employee: EmployeeId) -> PayMemberId {
        self.member_row(month, employee).expect("在名单里").id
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

    /// 写一格（没有就新建）；金额、系统数、来源由调用方给。
    fn put_cell(
        &self,
        member: PayMemberId,
        code: &str,
        cents: Option<i64>,
        system: Option<i64>,
        origin: EntryOrigin,
    ) {
        let item = self.item(code);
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
                origin: EntryOrigin::Manual,
            });
            entry.amount_cents = cents;
            entry.system_cents = system;
            entry.origin = origin;
            if stored.is_some() {
                repo::pay::update_pay_entry(conn, &entry, AT, BY).expect("改格子");
            } else {
                repo::pay::insert_pay_entry(conn, &mut entry, AT, BY).expect("写格子");
            }
        })
    }

    /// 模拟"按扣缴端的数改 R"（WP16 的 `apply_agent_tax`）：把某一格改成 `origin = override`、生效的数是 `cents`。
    fn override_cell(&self, member: PayMemberId, code: &str, cents: i64) {
        let system = self.cell(member, code).and_then(|(_, system, _)| system);
        self.put_cell(member, code, Some(cents), system, EntryOrigin::Override);
    }

    /// 某人某项目的格：（生效的金额，系统数，来源）；没有这一格返回 `None`。
    fn cell(
        &self,
        member: PayMemberId,
        code: &str,
    ) -> Option<(Option<i64>, Option<i64>, EntryOrigin)> {
        let item = self.item(code);
        self.raw(|conn| {
            repo::pay::pay_entries_of(conn, member)
                .expect("读格子")
                .into_iter()
                .find(|entry| entry.item_id == item.id)
                .map(|entry| (entry.amount_cents, entry.system_cents, entry.origin))
        })
    }

    /// 给某人登记一笔挂在 `month` 上的一次性发放（并入当月、计入应发）；补差的保存用例在 WP15。
    fn one_off(&self, month: &str, employee: EmployeeId, amount: &str) {
        let period = self.period(month);
        self.raw(|conn| {
            let mut record = PayAdjustment {
                id: PayAdjustmentId(0),
                period_id: period.id,
                employee_id: employee,
                kind: AdjustmentKind::OneOff,
                amount_cents: yuan(amount),
                tax_method: TaxMethod::Merged,
                category: None,
                in_gross: true,
                in_union_base: false,
                reason: "测试：编造的一次性发放".to_string(),
                origin_period_id: None,
                auto: false,
                voided: false,
            };
            repo::pay::insert_pay_adjustment(conn, &mut record, AT, BY).expect("写补差记录");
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

    /// 直接把一个编辑中的月份改成已封账（封账本身的用例在 WP17）。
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
        })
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
            let output = payroll_run::calculate(&assembled.input).expect("整月算得出来");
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
        })
    }

    /// 用领域层对着库里的输入再算一遍（不写库），按工号给出每个人算出来的那一行；测试拿它和库里存的格互相印证。
    fn expected_lines(&self, month: &str) -> BTreeMap<String, PayLineResult> {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            let assembled = hr_app::pay::input::assemble_readonly(conn, &period).expect("装配");
            let output = payroll_run::calculate(&assembled.input).expect("算得出来");
            assembled
                .input
                .employees
                .iter()
                .zip(output.lines)
                .map(|(employee, line)| (employee.employee_no.clone(), line))
                .collect()
        })
    }
}

// ---------- 没算过、算一遍 ----------

/// 没算过时公式格为空、`calculated_at` 为空；页面说"结果不是最新的"。
#[test]
fn formula_cells_are_empty_before_the_first_calculation() {
    let f = Fixture::new("empty");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    for employee in [jia, yi] {
        f.standard(employee, PayMethod::Annual, "2026-01", "180,000.00");
    }
    f.create("2027-01", "2027-02-10");

    let view = f.service.payroll(pay("2027-01")).expect("取页面数据");
    assert_eq!(numbers(&view), ["T0001", "T0002"]);
    assert!(view.needs_recalc, "没算过就是结果不是最新的");
    assert_eq!(view.period.calculated_at, None);
    assert_eq!(view.period.member_count, 2);
    assert_eq!(view.period.status, PeriodStatus::Open);
    assert_eq!(
        view.period.tax_period,
        tax("2027-02"),
        "税款所属期跟着计划发放日期"
    );
    assert!(view.problems.is_empty() && view.warnings.is_empty());
    for line in &view.lines {
        assert!(line.amounts.is_empty(), "{} 还没有任何格", line.employee_no);
        assert!(line.system.is_empty());
        assert!(line.texts.is_empty() && line.overrides.is_empty());
    }
    assert!(view.totals.is_empty());
    // 月份还没有建过：报"还没有建立"
    let error = f
        .service
        .payroll(pay("2027-03"))
        .expect_err("还没有这个月份");
    assert_eq!(message_of(error), "还没有建立 2027-03 的工资表");
}

/// 算一遍后 F～V 有数、`calculated_at` 有值、`rule_versions_json` 里每个参数都有版本；记一条"计算"的日志。
#[test]
fn calculating_fills_f_to_v_stamps_the_period_and_records_rule_versions() {
    let f = Fixture::new("calculate");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");

    let report = f.service.calculate_payroll(pay("2027-01")).expect("计算");
    assert_eq!(
        (
            report.employees,
            report.included,
            report.problems,
            report.warnings
        ),
        (1, 1, 0, 0)
    );

    let view = f.service.payroll(pay("2027-01")).expect("取页面数据");
    assert!(!view.needs_recalc);
    assert_eq!(
        view.period.calculated_at,
        Some(report.calculated_at.clone())
    );
    let line = line(&view, "T0001");
    for code in [
        pay_item::FIXED_WAGE,
        pay_item::ADVANCE_PERFORMANCE,
        pay_item::GROSS_PAY,
        pay_item::SOCIAL_TOTAL,
        pay_item::INCOME_TAX,
        pay_item::DEDUCTION_TOTAL,
        pay_item::AFTER_TAX,
        pay_item::UNION_FEE,
        pay_item::NET_PAY,
    ] {
        assert!(
            line.amounts.get(code).is_some_and(|cents| cents.is_some()),
            "{code} 应当有数"
        );
    }
    // 年薪制 180,000.00：固定工资 6,000.00、预发绩效 2,700.00、应发 8,700.00；没有社保扣款，
    // 税 = (8,700 − 5,000) × 3% = 111.00，扣款合计 111.00，税后 8,589.00，
    // 工会经费 = 8,590.00（税后取整到十元）× 0.5% = 42.95 → 43.00，实发 8,546.00
    assert_eq!(
        line.amounts[pay_item::ANNUAL_SALARY],
        Some(yuan("180,000.00")),
        "年度薪酬也写进格子"
    );
    assert_eq!(line.amounts[pay_item::FIXED_WAGE], Some(yuan("6,000.00")));
    assert_eq!(
        line.amounts[pay_item::ADVANCE_PERFORMANCE],
        Some(yuan("2,700.00"))
    );
    assert_eq!(line.amounts[pay_item::GROSS_PAY], Some(yuan("8,700.00")));
    assert_eq!(line.amounts[pay_item::SOCIAL_TOTAL], Some(yuan("0.00")));
    assert_eq!(line.amounts[pay_item::INCOME_TAX], Some(yuan("111.00")));
    assert_eq!(
        line.amounts[pay_item::DEDUCTION_TOTAL],
        Some(yuan("111.00"))
    );
    assert_eq!(line.amounts[pay_item::AFTER_TAX], Some(yuan("8,589.00")));
    assert_eq!(line.amounts[pay_item::UNION_FEE], Some(yuan("43.00")));
    assert_eq!(line.amounts[pay_item::NET_PAY], Some(yuan("8,546.00")));
    assert_eq!(
        line.amounts.get(pay_item::FIXED_AMOUNT),
        None,
        "年薪制的人没有固定发放额"
    );
    // 系统数就是生效的数；合计行是同一个人
    assert_eq!(line.system[pay_item::NET_PAY], Some(yuan("8,546.00")));
    assert!(line.overrides.is_empty());
    assert_eq!(view.totals[pay_item::NET_PAY], yuan("8,546.00"));
    assert_eq!(view.totals.get(pay_item::FIXED_AMOUNT), None);
    assert!(view.problems.is_empty() && view.warnings.is_empty());
    // 和领域层对着库里的输入再算一遍一致
    let expected = f.expected_lines("2027-01");
    assert_eq!(
        expected["T0001"].amounts[pay_item::NET_PAY],
        yuan("8,546.00")
    );

    // 月份：计算时间、操作人、每个参数的版本
    let period = f.period("2027-01");
    assert_eq!(period.calculated_at, Some(report.calculated_at.clone()));
    assert_eq!(period.calculated_by, BY);
    assert_eq!(period.status, PeriodStatus::Open, "计算不改状态");
    let versions: BTreeMap<String, RuleVersion> =
        serde_json::from_str(&period.rule_versions_json).expect("参数版本是 JSON");
    for spec in pay_rule::RULES {
        let Some(default) = pay_rule::default_value(spec.key) else {
            continue;
        };
        if spec.key == pay_rule::keys::DEDUCTION_STANDARDS {
            // 专项附加扣除参考标准只是录入时的提示，不参与计算
            continue;
        }
        let version = versions
            .get(spec.key)
            .unwrap_or_else(|| panic!("{} 没有版本", spec.key));
        assert_eq!(version.effective_from, "2026-01", "{}", spec.key);
        assert_eq!(version.value_text, default, "{}", spec.key);
    }
    assert!(
        !versions.contains_key(pay_rule::keys::HOLIDAYS),
        "没有登记过的参数不在里面"
    );

    // 日志：计算 / pay_period / 月份
    let logs = f.audit(codes::audit::CALCULATE, codes::entity::PAY_PERIOD);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].entity_id, "2027-01");
    assert_eq!(logs[0].actor, BY);
    assert_eq!(logs[0].summary, "计算 2027-01：1 人，0 人有问题");
}

// ---------- 改手工项 ----------

/// 改考勤扣款后 J、T、V 跟着变；被按扣缴端的数改过的 R 不变，S、T、U、V 按改过的 R 算，它的系统数按新的输入重算。
#[test]
fn editing_attendance_deduction_changes_gross_after_tax_and_net() {
    let f = Fixture::new("attendance");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service.calculate_payroll(month).expect("计算");
    let member = f.member_id("2027-01", jia);
    // 按扣缴端的数把 R 改成 45.00，重算后保留
    f.override_cell(member, pay_item::INCOME_TAX, yuan("45.00"));
    f.service.calculate_payroll(month).expect("计算");
    let view = f.service.payroll(month).expect("取页面数据");
    let before = line(&view, "T0001");
    assert_eq!(before.amounts[pay_item::GROSS_PAY], Some(yuan("8,700.00")));
    // 扣款合计 = 社保合计 0 + 改过的 R 45.00；税后 = 8,700 − 45 = 8,655.00；
    // 工会经费 = 8,660.00 × 0.5% = 43.30 → 43.00；实发 = 8,655 − 43 = 8,612.00
    assert_eq!(
        before.amounts[pay_item::DEDUCTION_TOTAL],
        Some(yuan("45.00"))
    );
    assert_eq!(before.amounts[pay_item::AFTER_TAX], Some(yuan("8,655.00")));
    assert_eq!(before.amounts[pay_item::NET_PAY], Some(yuan("8,612.00")));
    assert_eq!(before.amounts[pay_item::INCOME_TAX], Some(yuan("45.00")));
    assert_eq!(before.system[pay_item::INCOME_TAX], Some(yuan("111.00")));

    let report = f
        .service
        .set_entries(
            month,
            &[change(jia, pay_item::ATTENDANCE_DEDUCTION, "100.00")],
            EntrySource::Single,
        )
        .expect("改考勤扣款");
    assert_eq!(report.written, 1);
    assert_eq!(report.rounded_cells, 0);
    assert_eq!(report.source, EntrySource::Single);
    let view = &report.view;
    assert!(!view.needs_recalc, "保存后自动重算");
    let line = line(view, "T0001");
    assert_eq!(
        line.amounts[pay_item::ATTENDANCE_DEDUCTION],
        Some(yuan("100.00"))
    );
    assert_eq!(
        line.amounts[pay_item::GROSS_PAY],
        Some(yuan("8,600.00")),
        "考勤扣款从应发里减"
    );
    // 改过的 R 不变；系统数按新的输入重算：(8,600 − 5,000) × 3% = 108.00
    assert_eq!(line.amounts[pay_item::INCOME_TAX], Some(yuan("45.00")));
    assert_eq!(line.system[pay_item::INCOME_TAX], Some(yuan("108.00")));
    assert_eq!(line.overrides, [pay_item::INCOME_TAX]);
    // S、T、U、V 按改过的 R 算：扣款合计 45.00；税后 8,600 − 45 = 8,555.00；
    // 工会经费 = 8,560.00 × 0.5% = 42.80 → 43.00；实发 = 8,555 − 43 = 8,512.00
    assert_eq!(line.amounts[pay_item::DEDUCTION_TOTAL], Some(yuan("45.00")));
    assert_eq!(line.amounts[pay_item::AFTER_TAX], Some(yuan("8,555.00")));
    assert_eq!(line.amounts[pay_item::UNION_FEE], Some(yuan("43.00")));
    assert_eq!(line.amounts[pay_item::NET_PAY], Some(yuan("8,512.00")));
    assert_eq!(
        f.cell(member, pay_item::INCOME_TAX),
        Some((
            Some(yuan("45.00")),
            Some(yuan("108.00")),
            EntryOrigin::Override
        ))
    );
    assert_eq!(
        f.cell(member, pay_item::ATTENDANCE_DEDUCTION),
        Some((Some(yuan("100.00")), None, EntryOrigin::Manual))
    );
    // 领域层对着库里的输入（带着改过的 R）再算一遍，逐项一致
    let expected = f.expected_lines("2027-01");
    assert_eq!(
        expected["T0001"].amounts[pay_item::NET_PAY],
        yuan("8,512.00")
    );
    assert_eq!(
        expected["T0001"].amounts[pay_item::DEDUCTION_TOTAL],
        yuan("45.00")
    );
    assert_eq!(
        expected["T0001"].overrides,
        [pay_item::INCOME_TAX.to_string()]
    );
    // 重新取一遍页面数据，和写入后带回的新视图一样
    assert_eq!(&f.service.payroll(month).expect("取页面数据"), view);
    // 日志：modify / pay_entry / 月份
    let logs = f.audit(codes::audit::MODIFY, codes::entity::PAY_ENTRY);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].entity_id, "2027-01");
    assert_eq!(
        logs[0].summary,
        "修改 2027-01 工资表：1 人 1 格（考勤扣款）；来自单格"
    );
    assert!(
        !logs[0].summary.contains("100") && !logs[0].summary.contains("45"),
        "日志里不写金额"
    );
}

/// 公式格、薪酬标准和档案来的列改不了，代扣个人所得税只能经税额核对改；说清去哪里改，什么都不写。
#[test]
fn formula_cells_cannot_be_typed() {
    let f = Fixture::new("formula");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service.calculate_payroll(month).expect("计算");
    let member = f.member_id("2027-01", jia);
    let fixed_before = f.cell(member, pay_item::FIXED_WAGE);

    let refused = [
        (
            pay_item::FIXED_WAGE,
            "「固定工资」是按公式算的，不能直接修改",
        ),
        (
            pay_item::GROSS_PAY,
            "「应发工资」是按公式算的，不能直接修改",
        ),
        (
            pay_item::INCOME_TAX,
            "「代扣个人所得税」只能在税额核对里按扣缴端的数修改",
        ),
        (
            pay_item::ANNUAL_SALARY,
            "「年度薪酬」来自薪酬标准，请到「薪酬标准」里修改",
        ),
        (
            pay_item::EMPLOYEE_NO,
            "「工号」来自员工档案，请到员工档案里修改",
        ),
        (
            "no_such_item",
            "没有「no_such_item」这个工资项目，或者它已经停用",
        ),
    ];
    let changes: Vec<EntryChange> = refused
        .iter()
        .map(|(code, _)| change(jia, code, "1.00"))
        .collect();
    let preview = f.service.preview_entries(month, &changes).expect("预览");
    assert_eq!(preview.cells.len(), refused.len());
    assert_eq!(preview.error_cells, refused.len());
    for (cell, (code, problem)) in preview.cells.iter().zip(&refused) {
        assert_eq!(cell.item_code, *code);
        assert_eq!(cell.problem.as_deref(), Some(*problem));
        assert!(cell.new_cents.is_none());
    }
    // 预览里带着旧的数：固定工资现在是 6,000.00
    let fixed = preview_cell(&preview, "T0001", pay_item::FIXED_WAGE);
    assert_eq!(fixed.old_cents, Some(yuan("6,000.00")));
    assert_eq!(fixed.item_label, "固定工资");
    assert_eq!(
        (fixed.name.as_str(), fixed.employee_no.as_str()),
        ("测试甲", "T0001")
    );

    let before = f.audit_count();
    let error = f
        .service
        .set_entries(month, &changes, EntrySource::Single)
        .expect_err("公式格改不了");
    let issues = issues_of(error);
    assert_eq!(issues.errors.len(), refused.len());
    for error in &issues.errors {
        assert_eq!(error.field, Some("cells"));
    }
    assert_eq!(
        issues.errors[0].message,
        "测试甲（T0001）的「固定工资」：「固定工资」是按公式算的，不能直接修改"
    );
    assert_eq!(
        issues.errors[2].message,
        "测试甲（T0001）的「代扣个人所得税」：「代扣个人所得税」只能在税额核对里按扣缴端的数修改"
    );
    assert_eq!(
        issues.errors[5].message,
        "测试甲（T0001）的「no_such_item」：没有「no_such_item」这个工资项目，或者它已经停用"
    );
    assert_eq!(
        f.cell(member, pay_item::FIXED_WAGE),
        fixed_before,
        "固定工资原样不动"
    );
    assert_eq!(
        f.cell(member, pay_item::INCOME_TAX),
        Some((
            Some(yuan("111.00")),
            Some(yuan("111.00")),
            EntryOrigin::Calculated
        ))
    );
    assert_eq!(f.audit_count(), before, "被拒时不记日志");
}

/// 已封账、已作废的月份改不了：改格、预览、计算、恢复系统数都报那句固定的话，存的格和日志都不动。
#[test]
fn a_closed_period_cannot_be_edited() {
    let f = Fixture::new("closed");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service.calculate_payroll(month).expect("计算");
    let member = f.member_id("2027-01", jia);
    f.override_cell(member, pay_item::INCOME_TAX, yuan("45.00"));
    f.close("2027-01", "2027-02-10 18:00:00");
    let net_before = f.cell(member, pay_item::NET_PAY);
    let before = f.audit_count();
    let locked = "2027-01 已于2027-02-10封账，更正请在之后的月份做补发或补扣";

    let edit = f.service.set_entries(
        month,
        &[change(jia, pay_item::ATTENDANCE_DEDUCTION, "100.00")],
        EntrySource::Single,
    );
    assert_eq!(message_of(edit.expect_err("已封账改不了")), locked);
    let preview = f.service.preview_entries(
        month,
        &[change(jia, pay_item::ATTENDANCE_DEDUCTION, "100.00")],
    );
    assert_eq!(message_of(preview.expect_err("已封账不预览")), locked);
    let calculate = f.service.calculate_payroll(month);
    assert_eq!(message_of(calculate.expect_err("已封账不重算")), locked);
    let restore = f.service.clear_override(month, jia, pay_item::INCOME_TAX);
    assert_eq!(message_of(restore.expect_err("已封账不恢复")), locked);
    assert_eq!(f.cell(member, pay_item::NET_PAY), net_before);
    assert_eq!(f.cell(member, pay_item::ATTENDANCE_DEDUCTION), None);
    assert_eq!(f.audit_count(), before, "被拒时不记日志");

    // 作废的月份同样改不了
    f.create("2027-02", "2027-03-10");
    let later = pay("2027-02");
    f.service
        .void_period(later, "测试：误建的月份")
        .expect("作废月份");
    let voided = f.service.set_entries(
        later,
        &[change(jia, pay_item::ATTENDANCE_DEDUCTION, "100.00")],
        EntrySource::Single,
    );
    assert_eq!(
        message_of(voided.expect_err("已作废改不了")),
        "2027-02 的工资表已作废，不能再修改"
    );
}

/// 扣款项填负数被拒（系统当扣款项处理）；发放项也不能是负数；不是金额的文字被拒。什么都不写。
#[test]
fn a_negative_deduction_is_refused() {
    let f = Fixture::new("negative");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    let member = f.member_id("2027-01", jia);
    let before = f.audit_count();

    let preview = f
        .service
        .preview_entries(
            month,
            &[
                change(jia, pay_item::ATTENDANCE_DEDUCTION, "-100"),
                change(jia, pay_item::SOCIAL_PENSION, "-12.5"),
                change(jia, pay_item::VILLAGE_ALLOWANCE, "-1"),
                change(jia, pay_item::SOCIAL_HPF, "三百"),
                change(jia, pay_item::SOCIAL_UNEMPLOYMENT, "99999999999999999999"),
            ],
        )
        .expect("预览");
    assert_eq!(preview.error_cells, 5);
    assert_eq!(
        preview_cell(&preview, "T0001", pay_item::ATTENDANCE_DEDUCTION)
            .problem
            .as_deref(),
        Some("扣款项请填正数，系统当扣款项处理")
    );
    assert_eq!(
        preview_cell(&preview, "T0001", pay_item::SOCIAL_PENSION)
            .problem
            .as_deref(),
        Some("扣款项请填正数，系统当扣款项处理")
    );
    assert_eq!(
        preview_cell(&preview, "T0001", pay_item::VILLAGE_ALLOWANCE)
            .problem
            .as_deref(),
        Some("「驻村补贴」是发放项，请填 0 或正数；要扣钱请用扣款项")
    );
    assert_eq!(
        preview_cell(&preview, "T0001", pay_item::SOCIAL_HPF)
            .problem
            .as_deref(),
        Some("不是金额，请写成 1234.56 这样的数字")
    );
    assert_eq!(
        preview_cell(&preview, "T0001", pay_item::SOCIAL_UNEMPLOYMENT)
            .problem
            .as_deref(),
        Some("金额超出系统能保存的范围")
    );

    let error = f
        .service
        .set_entries(month, &preview.changes, EntrySource::Pasted)
        .expect_err("整批不写");
    let issues = issues_of(error);
    assert_eq!(issues.errors.len(), 5);
    assert_eq!(
        issues.errors[0].message,
        "测试甲（T0001）的「考勤扣款」：扣款项请填正数，系统当扣款项处理"
    );
    for code in [
        pay_item::ATTENDANCE_DEDUCTION,
        pay_item::SOCIAL_PENSION,
        pay_item::VILLAGE_ALLOWANCE,
        pay_item::SOCIAL_HPF,
        pay_item::SOCIAL_UNEMPLOYMENT,
    ] {
        assert_eq!(f.cell(member, code), None, "{code} 什么都不写");
    }
    assert_eq!(f.audit_count(), before, "被拒时不记日志");
}

/// 公积金填 1,234.40 存成 1,234.00、填 1,234.56 存成 1,235.00（到元、四舍五入），都出现在 `rounded_cells`，
/// 预览里那一格的 `rounded` 为真；合计按取整后的数算。
#[test]
fn provident_fund_is_rounded_to_yuan_half_away_from_zero_and_reported() {
    let f = Fixture::new("hpf");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    let member = f.member_id("2027-01", jia);

    let preview = f
        .service
        .preview_entries(month, &[change(jia, pay_item::SOCIAL_HPF, "1,234.40")])
        .expect("预览");
    let cell = &preview.cells[0];
    assert_eq!(cell.old_cents, None);
    assert_eq!(cell.new_cents, Some(yuan("1,234.00")));
    assert!(cell.rounded);
    assert_eq!(preview.rounded_cells, 1);
    assert_eq!(preview.error_cells, 0);
    let report = f
        .service
        .set_entries(month, &preview.changes, EntrySource::Single)
        .expect("写入");
    assert_eq!(report.rounded_cells, 1);
    assert_eq!(report.written, 1);
    assert_eq!(
        f.cell(member, pay_item::SOCIAL_HPF),
        Some((Some(yuan("1,234.00")), None, EntryOrigin::Manual))
    );
    // 社保合计、扣款合计都按取整后的数算：Q = 1,234.00
    assert_eq!(
        line(&report.view, "T0001").amounts[pay_item::SOCIAL_TOTAL],
        Some(yuan("1,234.00"))
    );

    // 填 1,234.56 进成 1,235.00；预览里旧值是上一次存的数
    let preview = f
        .service
        .preview_entries(month, &[change(jia, pay_item::SOCIAL_HPF, "1,234.56")])
        .expect("预览");
    assert_eq!(preview.cells[0].old_cents, Some(yuan("1,234.00")));
    assert_eq!(preview.cells[0].new_cents, Some(yuan("1,235.00")));
    assert!(preview.cells[0].rounded);
    let report = f
        .service
        .set_entries(month, &preview.changes, EntrySource::Single)
        .expect("写入");
    assert_eq!(report.rounded_cells, 1);
    assert_eq!(
        f.cell(member, pay_item::SOCIAL_HPF),
        Some((Some(yuan("1,235.00")), None, EntryOrigin::Manual))
    );

    // 刚好到元的不算取整
    let report = f
        .service
        .set_entries(
            month,
            &[change(jia, pay_item::SOCIAL_HPF, "1,234.00")],
            EntrySource::Single,
        )
        .expect("写入");
    assert_eq!(report.rounded_cells, 0);
}

/// 粘贴 3 人 × 2 格：预览列出 6 格（每格带着工号、姓名、项目名称和旧值），其中一格不是数字时 `error_cells = 1`，
/// 写入整批被拒；预览里的 `changes` 是去重之后要写的那一份。
#[test]
fn a_paste_with_one_bad_cell_previews_six_cells_and_writes_nothing() {
    let f = Fixture::new("paste");
    f.seed_rules("2026-01");
    let people = [
        f.on_duty("T0001", "测试甲"),
        f.on_duty("T0002", "测试乙"),
        f.on_duty("T0003", "测试丙"),
    ];
    for employee in people {
        f.standard(employee, PayMethod::Annual, "2026-01", "180,000.00");
    }
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");

    let changes = [
        change(people[0], pay_item::ATTENDANCE_DEDUCTION, "100.00"),
        change(people[0], pay_item::VILLAGE_ALLOWANCE, "200.00"),
        change(people[1], pay_item::ATTENDANCE_DEDUCTION, "300.00"),
        change(people[1], pay_item::VILLAGE_ALLOWANCE, "十二"),
        change(people[2], pay_item::ATTENDANCE_DEDUCTION, "0"),
        change(people[2], pay_item::VILLAGE_ALLOWANCE, ""),
    ];
    let preview = f.service.preview_entries(month, &changes).expect("预览");
    assert_eq!(preview.cells.len(), 6);
    assert_eq!(preview.employees, 3);
    assert_eq!(preview.error_cells, 1);
    assert_eq!(preview.rounded_cells, 0);
    assert_eq!(preview.changes.len(), 6, "去重之后要写的那一份");
    let bad = preview_cell(&preview, "T0002", pay_item::VILLAGE_ALLOWANCE);
    assert_eq!(
        bad.problem.as_deref(),
        Some("不是金额，请写成 1234.56 这样的数字")
    );
    assert!(bad.new_cents.is_none());
    let good = preview_cell(&preview, "T0001", pay_item::ATTENDANCE_DEDUCTION);
    assert_eq!(
        (
            good.employee_no.as_str(),
            good.name.as_str(),
            good.item_label.as_str()
        ),
        ("T0001", "测试甲", "考勤扣款")
    );
    assert_eq!(good.old_cents, None);
    assert_eq!(good.new_cents, Some(yuan("100.00")));
    // 0 和空白都是合法的：0 存 0，空白是清空
    assert_eq!(
        preview_cell(&preview, "T0003", pay_item::ATTENDANCE_DEDUCTION).new_cents,
        Some(0)
    );
    assert_eq!(
        preview_cell(&preview, "T0003", pay_item::VILLAGE_ALLOWANCE).new_cents,
        None
    );
    assert!(
        preview_cell(&preview, "T0003", pay_item::VILLAGE_ALLOWANCE)
            .problem
            .is_none()
    );

    let before = f.audit_count();
    let error = f
        .service
        .set_entries(month, &preview.changes, EntrySource::Pasted)
        .expect_err("有一格有问题，整批不写");
    let issues = issues_of(error);
    assert_eq!(issues.errors.len(), 1);
    assert_eq!(issues.errors[0].field, Some("cells"));
    assert_eq!(
        issues.errors[0].message,
        "测试乙（T0002）的「驻村补贴」：不是金额，请写成 1234.56 这样的数字"
    );
    for employee in people {
        let member = f.member_id("2027-01", employee);
        assert_eq!(f.cell(member, pay_item::ATTENDANCE_DEDUCTION), None);
        assert_eq!(f.cell(member, pay_item::VILLAGE_ALLOWANCE), None);
    }
    assert_eq!(f.audit_count(), before, "被拒时不记日志");
    assert!(f.period("2027-01").calculated_at.is_none(), "没有重算");

    // 同一个人同一项目出现多次时后者为准：位置留在第一次出现的地方，内容是最后那一次的
    let preview = f
        .service
        .preview_entries(
            month,
            &[
                change(people[0], pay_item::ATTENDANCE_DEDUCTION, "1.00"),
                change(people[0], pay_item::VILLAGE_ALLOWANCE, "5.00"),
                change(people[0], pay_item::ATTENDANCE_DEDUCTION, "2.00"),
            ],
        )
        .expect("预览");
    assert_eq!(preview.changes.len(), 2);
    assert_eq!(preview.cells.len(), 2);
    assert_eq!(preview.employees, 1);
    assert_eq!(preview.cells[0].new_cents, Some(yuan("2.00")));
    assert_eq!(preview.cells[1].new_cents, Some(yuan("5.00")));

    // 没有问题的一批原样交给 set_entries 就写进去了
    let report = f
        .service
        .set_entries(month, &preview.changes, EntrySource::Pasted)
        .expect("写入");
    assert_eq!(report.written, 2);
    let member = f.member_id("2027-01", people[0]);
    assert_eq!(
        f.cell(member, pay_item::ATTENDANCE_DEDUCTION),
        Some((Some(yuan("2.00")), None, EntryOrigin::Manual))
    );
    assert_eq!(
        f.cell(member, pay_item::VILLAGE_ALLOWANCE),
        Some((Some(yuan("5.00")), None, EntryOrigin::Manual))
    );
    assert_eq!(
        line(&report.view, "T0001").amounts[pay_item::GROSS_PAY],
        Some(yuan("8,703.00")),
        "8,700 + 5 − 2"
    );
}

/// 日志里的来源和传入的 `EntrySource` 一致，报告里的 `source` 也一样。
#[test]
fn the_log_names_the_source_that_was_passed_in() {
    let f = Fixture::new("source");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    for employee in [jia, yi] {
        f.standard(employee, PayMethod::Annual, "2026-01", "180,000.00");
    }
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    for (index, (source, label)) in [
        (EntrySource::Single, "单格"),
        (EntrySource::Pasted, "粘贴"),
        (EntrySource::Imported, "导入"),
    ]
    .into_iter()
    .enumerate()
    {
        let changes = [
            change(jia, pay_item::ATTENDANCE_DEDUCTION, "10.00"),
            change(yi, pay_item::VILLAGE_ALLOWANCE, "20.00"),
        ];
        let report = f
            .service
            .set_entries(month, &changes, source)
            .expect("写入");
        assert_eq!(report.source, source);
        assert_eq!(report.written, 2);
        let logs = f.audit(codes::audit::MODIFY, codes::entity::PAY_ENTRY);
        assert_eq!(logs.len(), index + 1);
        assert_eq!(
            logs[0].summary,
            format!("修改 2027-01 工资表：2 人 2 格（考勤扣款、驻村补贴）；来自{label}")
        );
    }
    // 清空一格也算写入
    let report = f
        .service
        .set_entries(
            month,
            &[clear(jia, pay_item::ATTENDANCE_DEDUCTION)],
            EntrySource::Single,
        )
        .expect("清空");
    assert_eq!(report.written, 1);
    assert_eq!(
        f.cell(f.member_id("2027-01", jia), pay_item::ATTENDANCE_DEDUCTION),
        Some((None, None, EntryOrigin::Manual)),
        "清空是把金额写成空，行还在"
    );
    assert_eq!(
        line(&report.view, "T0001")
            .amounts
            .get(pay_item::ATTENDANCE_DEDUCTION),
        None,
        "清空的格不在页面数据里"
    );
}

/// 备注是文字项：写进去的文字出现在 `texts` 里，清空之后不在；文字项提交上来两头的空白去掉。
#[test]
fn a_remark_is_edited_as_text_and_can_be_cleared() {
    let f = Fixture::new("remark");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");

    let preview = f
        .service
        .preview_entries(month, &[remark(jia, " 本月补录（编造） ")])
        .expect("预览");
    let cell = &preview.cells[0];
    assert_eq!(cell.item_label, "备注");
    assert_eq!(cell.old_text, None);
    assert_eq!(cell.new_text.as_deref(), Some("本月补录（编造）"));
    assert!(cell.old_cents.is_none() && cell.new_cents.is_none());
    let report = f
        .service
        .set_entries(month, &preview.changes, EntrySource::Single)
        .expect("写备注");
    assert_eq!(report.written, 1);
    assert_eq!(
        line(&report.view, "T0001").texts[pay_item::REMARK],
        "本月补录（编造）"
    );
    // 旧文是上一次写的内容
    let preview = f
        .service
        .preview_entries(month, &[remark(jia, "")])
        .expect("预览");
    assert_eq!(
        preview.cells[0].old_text.as_deref(),
        Some("本月补录（编造）")
    );
    let report = f
        .service
        .set_entries(month, &preview.changes, EntrySource::Single)
        .expect("清空备注");
    assert_eq!(report.written, 1);
    assert!(line(&report.view, "T0001").texts.is_empty());
}

/// 不在名单里的人、本月不计发的人不能编辑；说清原因，什么都不写。
#[test]
fn people_outside_the_roster_or_not_paid_cannot_be_edited() {
    let f = Fixture::new("outside");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    // 丙还没正式入职，按规则不进名单
    let bing = f.employee_in(
        "T0003",
        "测试丙",
        "2027-01-05",
        codes::status::NOT_JOINED,
        None,
    );
    for employee in [jia, yi] {
        f.standard(employee, PayMethod::Annual, "2026-01", "180,000.00");
    }
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service
        .set_included(month, yi, false, OFF_SECONDMENT, "")
        .expect("关掉乙的计发");

    let preview = f
        .service
        .preview_entries(
            month,
            &[
                change(jia, pay_item::ATTENDANCE_DEDUCTION, "100.00"),
                change(bing, pay_item::ATTENDANCE_DEDUCTION, "100.00"),
                change(yi, pay_item::ATTENDANCE_DEDUCTION, "100.00"),
            ],
        )
        .expect("预览");
    assert_eq!(preview.error_cells, 2);
    assert_eq!(
        preview_cell(&preview, "T0003", pay_item::ATTENDANCE_DEDUCTION)
            .problem
            .as_deref(),
        Some("不在 2027-01 的名单里")
    );
    assert_eq!(
        preview_cell(&preview, "T0002", pay_item::ATTENDANCE_DEDUCTION)
            .problem
            .as_deref(),
        Some("本月不计发的人不能编辑")
    );
    assert!(
        preview_cell(&preview, "T0001", pay_item::ATTENDANCE_DEDUCTION)
            .problem
            .is_none()
    );
    let error = f
        .service
        .set_entries(month, &preview.changes, EntrySource::Pasted)
        .expect_err("整批不写");
    let issues = issues_of(error);
    assert_eq!(issues.errors.len(), 2);
    assert_eq!(
        issues.errors[0].message,
        "测试丙（T0003）的「考勤扣款」：不在 2027-01 的名单里"
    );
    assert_eq!(
        issues.errors[1].message,
        "测试乙（T0002）的「考勤扣款」：本月不计发的人不能编辑"
    );
    assert_eq!(
        f.cell(f.member_id("2027-01", jia), pay_item::ATTENDANCE_DEDUCTION),
        None
    );
}

// ---------- 页面数据的几处 ----------

/// `payroll(month)` 的每一行带着 `joined_by`、工号、姓名、部门名称、掩码的身份证号、不计发原因的名称；
/// 行的顺序同一期名册；合计只加计发的人；手工加入的人移出之后不再出现在行里。
#[test]
fn payroll_lines_carry_how_each_person_joined() {
    let f = Fixture::new("joined");
    f.seed_rules("2026-01");
    let (dept_a, dept_b) = f.departments();
    let jia = f.employee_in(
        "T0001",
        "测试甲",
        "2015-07-01",
        codes::status::ON_DUTY,
        Some(dept_a),
    );
    let yi = f.employee_in(
        "T0002",
        "测试乙",
        "2015-07-01",
        codes::status::ON_DUTY,
        Some(dept_b),
    );
    // 丙的状态是"未正式入职"，按规则不进名单（入职日期是编造的整月，手工加入后按整月算）；有薪酬标准，可以手工加入
    let bing = f.employee_in(
        "T0003",
        "测试丙",
        "2015-07-01",
        codes::status::NOT_JOINED,
        None,
    );
    for employee in [jia, yi, bing] {
        f.standard(employee, PayMethod::Annual, "2026-01", "180,000.00");
    }
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service.add_member(month, bing).expect("手工加入");
    f.service
        .set_included(month, yi, false, OFF_SECONDMENT, "借调到上级单位（编造）")
        .expect("关掉乙的计发");
    f.service.calculate_payroll(month).expect("计算");

    let view = f.service.payroll(month).expect("取页面数据");
    assert_eq!(
        numbers(&view),
        ["T0002", "T0001", "T0003"],
        "先按部门的排序值（没有部门的排最后），再按工号"
    );
    assert_eq!(view.period.member_count, 3, "名单人数含不计发的");
    let jia_line = line(&view, "T0001");
    assert_eq!(jia_line.employee_id, jia);
    assert_eq!(jia_line.joined_by, JoinSource::Rule);
    assert_eq!(
        (jia_line.name.as_str(), jia_line.department.as_str()),
        ("测试甲", "测试甲部")
    );
    assert_eq!(jia_line.pay_method, PayMethod::Annual);
    assert!(jia_line.included);
    assert!(jia_line.off_reason.is_empty() && jia_line.off_note.is_empty());
    // 身份证号只有掩码
    let id_number = f.raw(|conn| {
        repo::employee::employee(conn, jia)
            .expect("读员工")
            .expect("档案在")
            .input
            .id_number
    });
    // 默认的掩码规则：保留前 6 位和后 4 位
    let tail = &id_number[id_number.len() - 4..];
    assert_eq!(jia_line.id_number_masked, format!("000000********{tail}"));
    let bing_line = line(&view, "T0003");
    assert_eq!(bing_line.joined_by, JoinSource::Manual, "手工加入的");
    let yi_line = line(&view, "T0002");
    assert_eq!(yi_line.joined_by, JoinSource::Rule);
    assert!(!yi_line.included);
    assert_eq!(yi_line.off_reason, "借调", "原因是名称，不是编码");
    assert_eq!(yi_line.off_note, "借调到上级单位（编造）");
    assert_eq!(
        yi_line.amounts.get(pay_item::NET_PAY),
        None,
        "不计发的人公式格是空的"
    );
    // 合计只加计发的人（甲、丙）
    assert_eq!(view.totals[pay_item::GROSS_PAY], yuan("8,700.00") * 2);
    assert!(view.problems.is_empty() && view.warnings.is_empty());

    // 移出手工加入的人之后不再出现在行里
    f.service
        .remove_member(month, bing, "测试：编造的原因")
        .expect("移出名单");
    let view = f.service.payroll(month).expect("取页面数据");
    assert_eq!(numbers(&view), ["T0002", "T0001"]);
    assert_eq!(view.period.member_count, 2);
    assert_eq!(view.totals[pay_item::GROSS_PAY], yuan("8,700.00"));
}

/// 改了薪酬标准之后 `needs_recalc = true`，存的还是旧的数；再算一遍变回 `false`。改手工项会自动重算，不会留下"不是最新的"。
#[test]
fn needs_recalc_turns_on_after_inputs_change_and_off_after_recalculating() {
    let f = Fixture::new("stale");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    let standard = f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service.calculate_payroll(month).expect("计算");
    assert!(!f.service.payroll(month).expect("取页面数据").needs_recalc);

    // 改了薪酬标准（保存用例在 WP12，这里直接改库里的数）
    f.set_standard_amount(standard, "200,000.00");
    let view = f.service.payroll(month).expect("取页面数据");
    assert!(view.needs_recalc, "算完之后又改了输入");
    assert_eq!(
        line(&view, "T0001").amounts[pay_item::FIXED_WAGE],
        Some(yuan("6,000.00")),
        "存的还是旧的数"
    );

    // 再算一遍：固定工资 = 200,000 × 0.40 ÷ 12 = 6,666.67（只在最后取整一次）
    f.service.calculate_payroll(month).expect("计算");
    let view = f.service.payroll(month).expect("取页面数据");
    assert!(!view.needs_recalc);
    assert_eq!(
        line(&view, "T0001").amounts[pay_item::FIXED_WAGE],
        Some(yuan("6,666.67"))
    );
    assert_eq!(
        line(&view, "T0001").amounts[pay_item::ANNUAL_SALARY],
        Some(yuan("200,000.00"))
    );

    // 改手工项自动重算
    let report = f
        .service
        .set_entries(month, &[remark(jia, "自动重算")], EntrySource::Single)
        .expect("写备注");
    assert!(!report.view.needs_recalc);
}

/// 被按扣缴端的数改过的 R 重算后不变，`system_cents` 是当前的系统数；页面上 `amounts` 是改过的数、`system` 是系统数。
#[test]
fn an_overridden_tax_cell_survives_recalculation_with_a_fresh_system_number() {
    let f = Fixture::new("override");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service.calculate_payroll(month).expect("计算");
    let member = f.member_id("2027-01", jia);
    f.override_cell(member, pay_item::INCOME_TAX, yuan("45.00"));

    // 显式的"计算"
    f.service.calculate_payroll(month).expect("计算");
    assert_eq!(
        f.cell(member, pay_item::INCOME_TAX),
        Some((
            Some(yuan("45.00")),
            Some(yuan("111.00")),
            EntryOrigin::Override
        )),
        "金额和来源保留，系统数是系统算的"
    );
    let view = f.service.payroll(month).expect("取页面数据");
    let first = line(&view, "T0001");
    assert_eq!(first.amounts[pay_item::INCOME_TAX], Some(yuan("45.00")));
    assert_eq!(first.system[pay_item::INCOME_TAX], Some(yuan("111.00")));
    assert_eq!(first.overrides, [pay_item::INCOME_TAX]);
    // 别的公式格的系统数就是生效的数
    assert_eq!(
        first.system[pay_item::NET_PAY],
        first.amounts[pay_item::NET_PAY]
    );
    assert!(
        !view.needs_recalc,
        "改过的格不参与「结果是不是最新的」的比较"
    );

    // 改手工项触发的自动重算同样保留它，系统数按新的输入刷新
    f.service
        .set_entries(
            month,
            &[change(jia, pay_item::SOCIAL_PENSION, "2,000.00")],
            EntrySource::Single,
        )
        .expect("录养老");
    assert_eq!(
        f.cell(member, pay_item::INCOME_TAX),
        Some((
            Some(yuan("45.00")),
            Some(yuan("51.00")),
            EntryOrigin::Override
        )),
        "系统数 = (8,700 − 2,000 − 5,000) × 3% = 51.00"
    );
    let view = f.service.payroll(month).expect("取页面数据");
    let after = line(&view, "T0001");
    assert_eq!(after.amounts[pay_item::INCOME_TAX], Some(yuan("45.00")));
    assert_eq!(after.system[pay_item::INCOME_TAX], Some(yuan("51.00")));
    assert_eq!(
        after.amounts[pay_item::DEDUCTION_TOTAL],
        Some(yuan("2,045.00")),
        "Q 2,000 + 改过的 R 45"
    );
}

/// `clear_override` 之后 R 等于系统数、`origin = calculated`，记一条日志；没被改过的格、不存在的项目被拒。
#[test]
fn clearing_an_override_restores_the_system_number() {
    let f = Fixture::new("restore");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service.calculate_payroll(month).expect("计算");
    let member = f.member_id("2027-01", jia);

    // 没被改过的格：没什么可恢复的
    let error = f
        .service
        .clear_override(month, jia, pay_item::INCOME_TAX)
        .expect_err("没改过");
    assert_eq!(message_of(error), "这一格没有被改成扣缴端的数");
    let error = f
        .service
        .clear_override(month, jia, "no_such_item")
        .expect_err("没有这个项目");
    assert_eq!(message_of(error), "没有「no_such_item」这个工资项目");

    f.override_cell(member, pay_item::INCOME_TAX, yuan("45.00"));
    f.service.calculate_payroll(month).expect("计算");
    assert_eq!(
        line(&f.service.payroll(month).expect("取页面数据"), "T0001").overrides,
        [pay_item::INCOME_TAX]
    );

    f.service
        .clear_override(month, jia, pay_item::INCOME_TAX)
        .expect("恢复系统数");
    assert_eq!(
        f.cell(member, pay_item::INCOME_TAX),
        Some((
            Some(yuan("111.00")),
            Some(yuan("111.00")),
            EntryOrigin::Calculated
        ))
    );
    let view = f.service.payroll(month).expect("取页面数据");
    let line = line(&view, "T0001");
    assert_eq!(line.amounts[pay_item::INCOME_TAX], Some(yuan("111.00")));
    assert_eq!(line.system[pay_item::INCOME_TAX], Some(yuan("111.00")));
    assert!(line.overrides.is_empty());
    assert_eq!(
        line.amounts[pay_item::NET_PAY],
        Some(yuan("8,546.00")),
        "实发按恢复后的 R 重算"
    );
    assert!(!view.needs_recalc);
    let logs = f.audit(codes::audit::MODIFY, codes::entity::PAY_ENTRY);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].entity_id, "2027-01:T0001");
    assert_eq!(logs[0].actor, BY);
    assert_eq!(
        logs[0].summary,
        "2027-01 把 测试甲（T0001）的「代扣个人所得税」恢复成系统计算的数"
    );
}

/// 缺参数时手工项照常保存、公式格仍为空、`needs_recalc = true`；显式的"计算"报"还没有设置××"，什么都不写。
#[test]
fn a_missing_rule_does_not_stop_manual_entries_from_being_saved() {
    let f = Fixture::new("missing");
    // 一版参数都不登
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    let member = f.member_id("2027-01", jia);

    let report = f
        .service
        .set_entries(
            month,
            &[
                change(jia, pay_item::ATTENDANCE_DEDUCTION, "100.00"),
                remark(jia, "规则还没填，先录手工项"),
            ],
            EntrySource::Single,
        )
        .expect("手工项照常保存");
    assert_eq!(report.written, 2);
    assert_eq!(
        f.cell(member, pay_item::ATTENDANCE_DEDUCTION),
        Some((Some(yuan("100.00")), None, EntryOrigin::Manual))
    );
    assert!(
        f.cell(member, pay_item::FIXED_WAGE).is_none(),
        "公式格仍为空"
    );
    assert!(
        f.period("2027-01").calculated_at.is_none(),
        "缺参数时不记计算时间"
    );
    assert!(report.view.needs_recalc);
    assert!(report.view.problems.is_empty() && report.view.warnings.is_empty());
    assert_eq!(
        line(&report.view, "T0001").amounts.get(pay_item::GROSS_PAY),
        None
    );

    // 显式的"计算"照常报错，文字来自领域层
    let error = f
        .service
        .calculate_payroll(month)
        .expect_err("缺参数算不出来");
    match error {
        AppError::Domain(error) => {
            assert_eq!(error.field, Some(pay_rule::keys::FIXED_RATIO));
            assert_eq!(
                error.message,
                "还没有设置「固定工资比例」，请到工资规则里填入并核对"
            );
        }
        other => panic!("应当是领域层的一句话，实际是 {other:?}"),
    }
    assert!(f.period("2027-01").calculated_at.is_none(), "什么都不写");
    assert!(f.cell(member, pay_item::FIXED_WAGE).is_none());
    assert!(
        f.audit(codes::audit::CALCULATE, codes::entity::PAY_PERIOD)
            .is_empty(),
        "被拒时不记日志"
    );
    // 改手工项的日志照常有
    assert_eq!(
        f.audit(codes::audit::MODIFY, codes::entity::PAY_ENTRY)
            .len(),
        1
    );

    // 参数补齐之后点"计算"就有了
    f.seed_rules("2026-01");
    f.service.calculate_payroll(month).expect("计算");
    let view = f.service.payroll(month).expect("取页面数据");
    assert!(!view.needs_recalc);
    assert_eq!(
        line(&view, "T0001").amounts[pay_item::GROSS_PAY],
        Some(yuan("8,600.00"))
    );

    // 算过之后把仅有的一版作废：页面又说"结果不是最新的"
    f.void_rule(pay_rule::keys::FIXED_RATIO, "2026-01");
    assert!(f.service.payroll(month).expect("取页面数据").needs_recalc);
}

/// 已封账月份改了薪酬标准之后页面不变、`needs_recalc = false`，问题和提醒为空。
#[test]
fn payroll_of_a_closed_period_reads_stored_cells_only() {
    let f = Fixture::new("closed_view");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    let standard = f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service.calculate_payroll(month).expect("计算");
    let member = f.member_id("2027-01", jia);
    f.override_cell(member, pay_item::INCOME_TAX, yuan("45.00"));
    f.close("2027-01", "2027-02-10 18:00:00");

    // 封账之后改了薪酬标准（薪酬标准不锁日期段）：页面不变
    f.set_standard_amount(standard, "200,000.00");
    let view = f.service.payroll(month).expect("取页面数据");
    assert!(!view.needs_recalc, "已封账的月份不干跑");
    assert!(view.problems.is_empty() && view.warnings.is_empty());
    assert_eq!(view.period.status, PeriodStatus::Closed);
    assert_eq!(view.period.closed_at, "2027-02-10 18:00:00");
    assert_eq!(view.period.closed_by, "测试封账人");
    let line = line(&view, "T0001");
    assert_eq!(
        line.amounts[pay_item::ANNUAL_SALARY],
        Some(yuan("180,000.00"))
    );
    assert_eq!(line.amounts[pay_item::FIXED_WAGE], Some(yuan("6,000.00")));
    // 存的格原样显示：上一次计算时 R 是 111.00，实发 8,546.00；之后 R 被改成扣缴端的数 45.00，别的格没有再算过
    assert_eq!(line.amounts[pay_item::NET_PAY], Some(yuan("8,546.00")));
    assert_eq!(line.amounts[pay_item::INCOME_TAX], Some(yuan("45.00")));
    assert_eq!(
        line.system.get(pay_item::INCOME_TAX),
        Some(&Some(yuan("111.00"))),
        "改成扣缴端的数时留着系统数"
    );
    assert_eq!(line.overrides, [pay_item::INCOME_TAX]);
}

// ---------- 页面数据的另外几处 ----------

/// 算不出来的人进 `problems`（文字带"某（工号）："），实发为负的行进 `warnings`，带着已填的处理说明。
#[test]
fn the_view_lists_people_who_cannot_be_calculated_and_negative_net_rows() {
    let f = Fixture::new("problems");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    // 乙有薪酬标准，但扣款比应发大：实发为负
    let yi = f.on_duty("T0002", "测试乙");
    // 丙在岗，没有薪酬标准：算不出来
    let bing = f.on_duty("T0003", "测试丙");
    for employee in [jia, yi] {
        f.standard(employee, PayMethod::Annual, "2026-01", "180,000.00");
    }
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service
        .set_entries(
            month,
            &[change(yi, pay_item::ATTENDANCE_DEDUCTION, "9,000.00")],
            EntrySource::Single,
        )
        .expect("录一笔大扣款");

    let view = f.service.payroll(month).expect("取页面数据");
    assert!(!view.needs_recalc);
    assert_eq!(view.problems.len(), 1);
    assert_eq!(view.problems[0].employee, bing);
    assert_eq!(
        (
            view.problems[0].employee_no.as_str(),
            view.problems[0].name.as_str()
        ),
        ("T0003", "测试丙")
    );
    assert_eq!(
        view.problems[0].message,
        "测试丙（T0003）：没有现行有效的薪酬标准，请到「薪酬标准」里给这个人登记"
    );
    assert!(
        !line(&view, "T0003")
            .amounts
            .contains_key(pay_item::FIXED_WAGE),
        "算不出来的人公式格是空的"
    );

    assert_eq!(view.warnings.len(), 1);
    let warning = &view.warnings[0];
    assert_eq!(warning.kind, WarningKind::NegativeNet);
    assert_eq!(warning.employee, yi);
    assert!(warning.net_cents.is_some_and(|net| net < 0));
    assert_eq!(
        warning.net_cents,
        line(&view, "T0002").amounts[pay_item::NET_PAY]
    );
    assert!(warning.message.contains("实发工资为负"));
    assert!(warning.negative_note.is_empty());
    // 实发为负照算：J = 8,700 − 9,000 = −300.00，税是 0
    assert_eq!(
        line(&view, "T0002").amounts[pay_item::GROSS_PAY],
        Some(yuan("-300.00"))
    );
    assert_eq!(
        line(&view, "T0002").amounts[pay_item::INCOME_TAX],
        Some(yuan("0.00"))
    );
    // 合计只是计发的人存的格相加（不是公式）：甲 8,700.00 + 乙 −300.00；丙的公式格是空的，不进合计
    assert_eq!(view.totals[pay_item::GROSS_PAY], yuan("8,400.00"));

    // 填了处理说明之后提醒里带着它
    f.service
        .set_negative_note(month, yi, "下月做一笔补扣（编造）")
        .expect("填说明");
    let view = f.service.payroll(month).expect("取页面数据");
    assert_eq!(view.warnings[0].negative_note, "下月做一笔补扣（编造）");
}

/// `shared_tax_periods` 是同一税款所属期里别的编辑中的月份；`adjustment_net` 是本月补差按人的净额，补差进应发。
#[test]
fn the_view_names_the_other_open_months_of_the_tax_period_and_the_adjustment_net() {
    let f = Fixture::new("shared");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    // 两个月份落在同一个税款所属期 2027-02
    f.create("2027-01", "2027-02-10");
    f.service
        .create_period(
            pay("2027-02"),
            hr_domain::dates::parse_day("2027-02-20", "date").expect("测试日期有效"),
            Some(tax("2027-02")),
        )
        .expect("新建同期的另一个月份");
    let month = pay("2027-01");
    f.service.calculate_payroll(month).expect("计算");
    f.service.calculate_payroll(pay("2027-02")).expect("计算");
    assert_eq!(
        f.service
            .payroll(month)
            .expect("取页面数据")
            .shared_tax_periods,
        [pay("2027-02")]
    );
    assert_eq!(
        f.service
            .payroll(pay("2027-02"))
            .expect("取页面数据")
            .shared_tax_periods,
        [month]
    );

    // 登记一笔并入当月、计入应发的一次性发放（保存用例在 WP15），改一格触发明自动重算
    f.one_off("2027-01", jia, "1,000.00");
    let report = f
        .service
        .set_entries(
            month,
            &[remark(jia, "有一笔一次性发放")],
            EntrySource::Single,
        )
        .expect("写备注");
    let view = &report.view;
    assert_eq!(view.adjustment_net.get(&jia), Some(&yuan("1,000.00")));
    assert_eq!(view.adjustment_net.len(), 1);
    assert_eq!(
        line(view, "T0001").amounts[pay_item::GROSS_PAY],
        Some(yuan("9,700.00")),
        "并入当月的发放进应发"
    );
    assert_eq!(
        line(view, "T0001").amounts[pay_item::INCOME_TAX],
        Some(yuan("141.00")),
        "税 = (9,700 − 5,000) × 3%"
    );

    // 后一个月份作废之后不再是"别的编辑中的月份"
    f.service
        .void_period(pay("2027-02"), "测试：误建的月份")
        .expect("作废月份");
    assert!(
        f.service
            .payroll(month)
            .expect("取页面数据")
            .shared_tax_periods
            .is_empty()
    );
}

// ---------- 评审补的用例：月份的两种情形、重算之后的视图、算不出来的人 ----------

/// 12 月工资次年 1 月发放（评审清单 5.1 第 2 条的那种月份）：工资规则按工资月份（2026-12）取版本，个税参数按
/// 税款所属期（2027-01）取版本；改格之后的自动重算同样按各自的月份取。
#[test]
fn rules_are_picked_by_pay_month_and_tax_parameters_by_tax_period_across_the_year() {
    let f = Fixture::new("cross_year");
    f.seed_rules("2026-01");
    // 一个工资规则、一个个税参数各从 2027-01 起换了一版
    f.rule(pay_rule::keys::FIXED_RATIO, "2027-01", "0.50");
    f.rule(pay_rule::keys::BASIC_DEDUCTION, "2027-01", "6000.00");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2026-12", "2027-01-10");
    let month = pay("2026-12");
    assert_eq!(
        f.service
            .payroll(month)
            .expect("取页面数据")
            .period
            .tax_period,
        tax("2027-01"),
        "税款所属期跟着次年的发放日期"
    );

    f.service.calculate_payroll(month).expect("计算");
    let view = f.service.payroll(month).expect("取页面数据");
    let before = line(&view, "T0001");
    // 固定工资用 2026-12 生效的那一版 0.40：180,000 × 0.40 ÷ 12 = 6,000.00（用了 2027-01 的 0.50 会是 7,500.00）
    assert_eq!(before.amounts[pay_item::FIXED_WAGE], Some(yuan("6,000.00")));
    // 税用税款所属期 2027-01 的减除费用 6,000.00：(8,700 − 6,000) × 3% = 81.00（按 5,000 算是 111.00）
    assert_eq!(before.amounts[pay_item::INCOME_TAX], Some(yuan("81.00")));
    let versions: BTreeMap<String, RuleVersion> =
        serde_json::from_str(&f.period("2026-12").rule_versions_json).expect("参数版本是 JSON");
    assert_eq!(
        versions[pay_rule::keys::FIXED_RATIO].effective_from,
        "2026-01"
    );
    assert_eq!(versions[pay_rule::keys::FIXED_RATIO].value_text, "0.40");
    assert_eq!(
        versions[pay_rule::keys::BASIC_DEDUCTION].effective_from,
        "2027-01"
    );
    assert_eq!(
        versions[pay_rule::keys::BASIC_DEDUCTION].value_text,
        "6000.00"
    );
    // 只在 2026-01 登过一版的，记的还是那一版
    assert_eq!(
        versions[pay_rule::keys::PERFORMANCE_RATIO].effective_from,
        "2026-01"
    );

    // 改格后的自动重算也按各自的月份取：考勤扣款 100.00 → (8,600 − 6,000) × 3% = 78.00
    let report = f
        .service
        .set_entries(
            month,
            &[change(jia, pay_item::ATTENDANCE_DEDUCTION, "100.00")],
            EntrySource::Single,
        )
        .expect("改格");
    let after = line(&report.view, "T0001");
    assert_eq!(after.amounts[pay_item::GROSS_PAY], Some(yuan("8,600.00")));
    assert_eq!(after.amounts[pay_item::FIXED_WAGE], Some(yuan("6,000.00")));
    assert_eq!(after.amounts[pay_item::INCOME_TAX], Some(yuan("78.00")));
}

/// 同一税款所属期两笔、前一笔已封账（评审清单 5.1 第 2 条的另一种情形）：后一笔改格自动重算后，
/// R = 合并税额 − 前一笔已预扣的 R（减除费用一期只计一次）；前一笔已封账，不受影响。
#[test]
fn a_later_month_sharing_a_tax_period_with_a_closed_month_pays_the_merged_tax_minus_the_earlier_one()
 {
    let f = Fixture::new("sibling");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    // 前一笔：1 月工资在 2 月发，税款所属期 2027-02；算过之后封账
    f.create("2027-01", "2027-02-10");
    let first = pay("2027-01");
    f.service.calculate_payroll(first).expect("计算前一笔");
    let first_member = f.member_id("2027-01", jia);
    let first_tax = Some((
        Some(yuan("111.00")),
        Some(yuan("111.00")),
        EntryOrigin::Calculated,
    ));
    assert_eq!(f.cell(first_member, pay_item::INCOME_TAX), first_tax);
    f.close_with_snapshots("2027-01", "2027-02-10 09:00:00");
    // 后一笔：2 月工资也在 2 月发，落在同一个税款所属期上
    f.create_in_tax_period("2027-02", "2027-02-20", "2027-02");
    let later = pay("2027-02");

    let report = f
        .service
        .set_entries(
            later,
            &[change(jia, pay_item::ATTENDANCE_DEDUCTION, "100.00")],
            EntrySource::Single,
        )
        .expect("改格");
    assert!(!report.view.needs_recalc);
    assert!(
        report.view.problems.is_empty(),
        "{:?}",
        report.view.problems
    );
    let line = line(&report.view, "T0001");
    assert_eq!(line.amounts[pay_item::GROSS_PAY], Some(yuan("8,600.00")));
    // 两笔合并：(8,700 + 8,600 − 5,000) × 3% = 369.00；本期只补前一笔没扣的那部分：369.00 − 111.00 = 258.00
    assert_eq!(line.amounts[pay_item::INCOME_TAX], Some(yuan("258.00")));
    assert_eq!(
        f.cell(f.member_id("2027-02", jia), pay_item::INCOME_TAX),
        Some((
            Some(yuan("258.00")),
            Some(yuan("258.00")),
            EntryOrigin::Calculated
        ))
    );
    // 前一笔已封账，它的格原样不动
    assert_eq!(f.cell(first_member, pay_item::INCOME_TAX), first_tax);
    // 和领域层对着库里的输入（带着前一笔的快照）再算一遍一致
    assert_eq!(
        f.expected_lines("2027-02")["T0001"].amounts[pay_item::INCOME_TAX],
        yuan("258.00")
    );
}

/// `set_entries` 带回的视图是重算之后的那一份：没算过的月份第一次改格，`needs_recalc` 就是假的、计算时间有值，
/// 和随后 `payroll()` 取到的完全相等（中间跨过一秒也相等）；算过之后再改一格也一样。
#[test]
fn the_view_returned_by_set_entries_is_the_one_after_recalculation() {
    let f = Fixture::new("fresh_view");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    assert!(f.period("2027-01").calculated_at.is_none(), "还没算过");

    let report = f
        .service
        .set_entries(
            month,
            &[change(jia, pay_item::ATTENDANCE_DEDUCTION, "100.00")],
            EntrySource::Single,
        )
        .expect("第一次改格");
    let view = &report.view;
    assert!(!view.needs_recalc, "自动重算之后就是最新的");
    assert_eq!(view.period.calculated_at, f.period("2027-01").calculated_at);
    assert!(
        view.period.calculated_at.is_some(),
        "计算时间是这一次重算记下的"
    );
    assert_eq!(
        line(view, "T0001").amounts[pay_item::GROSS_PAY],
        Some(yuan("8,600.00"))
    );
    assert_eq!(view, &f.service.payroll(month).expect("取页面数据"));

    f.service.calculate_payroll(month).expect("再算一遍");
    let report = f
        .service
        .set_entries(
            month,
            &[remark(jia, "算过之后再改一格")],
            EntrySource::Single,
        )
        .expect("第二次改格");
    assert!(!report.view.needs_recalc);
    assert_eq!(
        report.view.period.calculated_at,
        f.period("2027-01").calculated_at
    );
    assert_eq!(report.view, f.service.payroll(month).expect("取页面数据"));
}

/// 算过之后某人变得算不出来（薪酬标准的发法改得和名单口径不一致）：他手里上一次算出来的公式格不算数了——
/// 页面上按空的显示、合计不加他、`needs_recalc` 为真，`problems` 里说明怎么办；按提示"重新取名单"之后口径一致，
/// 重算把旧的公式格写空、按新的发法算出数来。
#[test]
fn people_who_cannot_be_calculated_anymore_lose_their_formula_cells_on_the_page() {
    let f = Fixture::new("uncalculable");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    let jia_standard = f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.standard(yi, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service.calculate_payroll(month).expect("计算");
    let jia_member = f.member_id("2027-01", jia);
    let view = f.service.payroll(month).expect("取页面数据");
    assert!(!view.needs_recalc);
    assert_eq!(view.totals[pay_item::GROSS_PAY], yuan("17,400.00"));

    // 把甲的薪酬标准改成固定月金额（保存用例在 WP12）：和名单口径（年薪制）不一致，装配时被跳过
    f.set_standard(jia_standard, Some(PayMethod::Monthly), "3,000.00");
    let view = f.service.payroll(month).expect("取页面数据");
    assert!(view.needs_recalc, "他手里还留着上一次算的旧数");
    assert_eq!(view.problems.len(), 1, "{:?}", view.problems);
    assert_eq!(view.problems[0].employee, jia);
    assert_eq!(
        view.problems[0].message,
        "测试甲（T0001）：名单口径（年薪制）和现行薪酬标准的发法（固定月金额）不一致，请点「重新取名单」"
    );
    let jia_line = line(&view, "T0001");
    for code in [
        pay_item::ANNUAL_SALARY,
        pay_item::FIXED_WAGE,
        pay_item::ADVANCE_PERFORMANCE,
        pay_item::GROSS_PAY,
        pay_item::INCOME_TAX,
        pay_item::NET_PAY,
    ] {
        assert!(!jia_line.amounts.contains_key(code), "{code} 按空的显示");
        assert!(!jia_line.system.contains_key(code), "{code} 没有系统数");
    }
    assert!(jia_line.overrides.is_empty());
    // 合计只剩乙
    assert_eq!(
        view.totals.get(pay_item::GROSS_PAY),
        Some(&yuan("8,700.00"))
    );
    assert_eq!(view.totals.get(pay_item::NET_PAY), Some(&yuan("8,546.00")));
    assert_eq!(
        line(&view, "T0002").amounts[pay_item::NET_PAY],
        Some(yuan("8,546.00")),
        "乙不受影响"
    );

    // 按提示重新取名单：名单口径跟着薪酬标准走，重算之后甲按固定月金额算，结果是最新的
    f.service.refresh_members(month).expect("重新取名单");
    let view = f.service.payroll(month).expect("取页面数据");
    assert!(!view.needs_recalc);
    assert!(view.problems.is_empty(), "{:?}", view.problems);
    let jia_line = line(&view, "T0001");
    assert_eq!(jia_line.pay_method, PayMethod::Monthly);
    assert_eq!(
        jia_line.amounts[pay_item::FIXED_AMOUNT],
        Some(yuan("3,000.00"))
    );
    assert_eq!(
        jia_line.amounts[pay_item::GROSS_PAY],
        Some(yuan("3,000.00"))
    );
    assert!(
        !jia_line.amounts.contains_key(pay_item::FIXED_WAGE),
        "按固定月金额发的人没有固定工资"
    );
    assert_eq!(view.totals[pay_item::GROSS_PAY], yuan("11,700.00"));
    assert_eq!(
        f.cell(jia_member, pay_item::FIXED_WAGE),
        Some((None, None, EntryOrigin::Calculated)),
        "旧的公式格写空，不留上一次的旧数"
    );
}
