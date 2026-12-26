//! WP41 的验收：封账演练整条走通（`AGENTS.md` 第 6 节；二期方案第 8 章；交付分册 5.3 的九个动作）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例，一条测试把九个动作按顺序做完，每一步都断言数据和日志：
//! 录入扣缴端算出的税额 → 有差异的行先补录扣除、重算，仍有差异的按扣缴端的数改 R → 实发为负的行填处理说明
//! （演练的文字把 ⑧ 排在后面，实际要先过它才封得了账）→ 封账 → 改这个月份被拦 → 扣除记录追溯进已封账的税款
//! 所属期（提示、不拦，编辑中月份按累计数补扣）→ 下月登记一笔"税款差额"（退还多扣的税款）和一笔退票重发，
//! 累计收入不变、作废之后累计变回去 → 用快照复算一致。
//!
//! 员工档案、薪酬标准、参数用 `hr-storage` 的仓储函数直接写进同一个数据文件（编造的数据），月份走 WP10 的
//! `create_period`，计算和改手工项走 WP11 的 `calculate_payroll`、`set_entries`，扣缴端税额走 WP16 的
//! `set_agent_tax`、`apply_agent_tax`，扣除记录走 WP13 的 `save_tax_deduction`，补差走 WP15 的
//! `save_adjustment`、`void_adjustment`，封账与复算走 WP17 的 `close_period`、`replay_period`——正是演练要在
//! 界面上点的那条链。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，期望值写成
//! `yuan("…")` 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。几个期望值是
//! 照着默认参数手算的（年薪 1,200,000.00：固定工资 = 1,200,000 × 0.40 ÷ 12 = 40,000.00，预发绩效 =
//! 1,200,000 × 0.60 × 0.30 ÷ 12 = 18,000.00，应发 58,000.00；第一期（税款所属期 2027-01）的税 =
//! (58,000 − 5,000) × 10% − 2,520 = 2,780.00；第二期 = (116,000 − 10,000) × 10% − 2,520 − 2,780 = 5,300.00；
//! 第三期 = (174,000 − 15,000) × 20% − 16,920 − 8,080 = 6,800.00；工会经费 = 税后取整到十元 × 0.5% 再到元，
//! 第一期 = 55,220.00 × 0.5% = 276.10 → 276.00，实发 54,944.00）。实发为负的人、追溯扣除后编辑中月份的税都拿
//! 服务层自己给的数来比，不把算不准的中间数写死。每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属
//! 目录），测完清理。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::closing::FIELD_CLOSE;
use hr_app::pay::tax_check::AgentTaxSource;
use hr_app::pay::tax_data::TRACEBACK_HINT;
use hr_app::pay::view::{
    CloseCheck, EntryChange, EntrySource, MonthTotals, PayLineView, PayrollView, TaxCheckRow,
    TaxCheckView,
};
use hr_app::{AppError, HrService};
use hr_domain::DomainError;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, EntryOrigin, NoTaxCategory, PayAdjustment, PayAdjustmentId, PayMember,
    PayMonth, PayPeriod, PayRule, PayRuleId, PeriodStatus, SalaryStandard, SalaryStandardId,
    StandardSource, TaxDeduction, TaxDeductionId, TaxMethod, TaxPeriod,
};
use hr_domain::pay_rule;
use hr_domain::tax::TaxHistory;
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 「扣除项目」里"继续教育"的编码（预置的取值）。
const KIND_CONTINUING_EDUCATION: &str = "continuing_education";
/// 「扣除项目」里"子女教育"的编码（预置的取值）。
const KIND_CHILD_EDUCATION: &str = "child_education";
/// 测试里填处理说明、登记补差和作废的原因（编造）。
const NOTE_NEGATIVE: &str = "本月考勤补缴，差额记欠扣下月补（示例）";
const REASON_DIFFERENCE: &str = "扣缴端更正申报后上月税额少了 12.00（示例）";
const REASON_REISSUE: &str = "银行卡注销退票，重发上月的实发（示例）";
const REASON_VOID: &str = "登记错了（示例）";

/// 上个月：2026-12 工资表，2027-01-10 发放，税款所属期 2027-01（本纳税年度第一期）。
const LAST_MONTH: &str = "2026-12";
const LAST_MONTH_PAY_DATE: &str = "2027-01-10";
/// 本月：2027-01 工资表，2027-02-10 发放，税款所属期 2027-02——演练里"录入税额、改 R、封账"的那个月。
const MONTH: &str = "2027-01";
const MONTH_PAY_DATE: &str = "2027-02-10";
const MONTH_TAX_PERIOD: &str = "2027-02";
/// 下个月：2027-02 工资表，2027-03-10 发放，税款所属期 2027-03——演练里"登记税款差额、退票重发"的那个月。
const NEXT_MONTH: &str = "2027-02";
const NEXT_MONTH_PAY_DATE: &str = "2027-03-10";

/// 给编造的身份证号编流水号，保证两个人不一样。
static ID_SEQUENCE: AtomicU32 = AtomicU32::new(1);

/// 以元为单位的金额换成整数"分"（`5,300.00` → 530000）。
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

/// 页面数据里某个人的那一行。
fn line_of(view: &PayrollView, employee: EmployeeId) -> &PayLineView {
    view.lines
        .iter()
        .find(|line| line.employee_id == employee)
        .unwrap_or_else(|| panic!("页面数据里没有员工编号 {}", employee.0))
}

/// 某个人某一格的生效金额。
fn amount(view: &PayrollView, employee: EmployeeId, code: &str) -> Option<i64> {
    line_of(view, employee).amounts.get(code).copied().flatten()
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_payroll_flow_{tag}_{}",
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

    /// 登记一段年薪制的薪酬标准，年度薪酬 `annual`（以元给，如 `1,200,000.00`），从 2026-01 起一直有效。
    fn standard_of(&self, employee: EmployeeId, annual: &str) {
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

    /// 新建一个月份（税款所属期按计划发放日期带出）并算一遍。
    fn create_calculated(&self, month: &str, pay_date: &str) {
        self.service
            .create_period(pay(month), day(pay_date), None)
            .expect("新建工资月份");
        self.service.calculate_payroll(pay(month)).expect("计算");
    }

    /// 重算一个月份。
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

    /// 某个月全部的格：编号 →（金额，系统数，来源）。封账前后各取一份，比"一个数都没动"。
    fn cells(
        &self,
        month: &str,
    ) -> std::collections::BTreeMap<i64, (Option<i64>, Option<i64>, EntryOrigin)> {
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

    /// 某个月的税额核对数据（走服务层）。
    fn tax_check(&self, month: &str) -> TaxCheckView {
        self.service
            .tax_check(pay(month))
            .expect("取税额核对的数据")
    }

    /// 核对表里某个人的那一行。
    fn check_row(&self, month: &str, employee: EmployeeId) -> TaxCheckRow {
        self.tax_check(month)
            .rows
            .into_iter()
            .find(|row| row.employee_id == employee)
            .unwrap_or_else(|| panic!("{month} 的核对表里没有员工编号 {}", employee.0))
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

    /// 把某个计发的人的系统数原样录成扣缴端税额（录入之后这一行的差额是 0）。
    fn enter_system_number(&self, month: &str, employee: EmployeeId) {
        let system = self
            .check_row(month, employee)
            .system_cents
            .expect("算过了，有系统数");
        self.service
            .set_agent_tax(pay(month), &[(employee, system)], AgentTaxSource::Typed)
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

    /// 给某人登记一条一直有效的扣除记录：项目 `kind`、每月 `amount`（以元给）、起始月 `start`（税款所属期）。
    /// 返回服务层带回的提示（追溯登记时有一句，平常是空的）。
    fn deduction(
        &self,
        employee: EmployeeId,
        kind: &str,
        amount: &str,
        start: &str,
    ) -> Vec<String> {
        let mut record = TaxDeduction {
            id: TaxDeductionId(0),
            employee_id: employee,
            kind: kind.to_string(),
            amount_cents: yuan(amount),
            start_month: tp(start),
            end_month: None,
            note: String::new(),
            voided: false,
        };
        self.service
            .save_tax_deduction(&mut record)
            .expect("保存扣除记录")
    }

    /// 封账前的检查（走服务层）。
    fn check(&self, month: &str) -> CloseCheck {
        self.service
            .close_check(pay(month))
            .expect("取封账前的检查")
    }

    /// 封账。
    fn close(&self, month: &str, pay_date: &str) {
        self.service
            .close_period(pay(month), day(pay_date), "")
            .expect("封账");
    }

    /// 某个月的快照行数。
    fn snapshots(&self, month: &str) -> usize {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            repo::pay::pay_snapshots(conn, period.id)
                .expect("读快照")
                .len()
        })
    }

    /// 某个月的页面数据（走服务层）。
    fn view(&self, month: &str) -> PayrollView {
        self.service.payroll(pay(month)).expect("取页面数据")
    }

    /// 某个人（按工号）某个月的名单行。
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

    /// 某个人（按工号）某个月某一项目的格：（生效的金额，系统数，来源）。
    fn cell(
        &self,
        month: &str,
        employee: EmployeeId,
        code: &str,
    ) -> Option<(Option<i64>, Option<i64>, EntryOrigin)> {
        let member = self.member(month, employee);
        self.raw(|conn| {
            let item_id = repo::pay::pay_items(conn)
                .expect("读工资项目")
                .into_iter()
                .find(|item| item.code == code)
                .unwrap_or_else(|| panic!("没有工资项目 {code}"))
                .id;
            repo::pay::pay_entries_of(conn, member.id)
                .expect("读格子")
                .into_iter()
                .find(|entry| entry.item_id == item_id)
                .map(|entry| (entry.amount_cents, entry.system_cents, entry.origin))
        })
    }

    /// 某个月的补差清单（含作废的）。
    fn adjustments(&self, month: &str) -> Vec<hr_app::pay::view::AdjustmentRow> {
        self.service.adjustments(pay(month)).expect("补差的清单")
    }

    /// 领域层装配某个月时，某个人（按工号）的个税累计数（期初数 + 已封账的期；税款差额按"存下的 R − 差额"算）。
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
                .find(|who| who.employee_no == employee_no)
                .unwrap_or_else(|| panic!("{employee_no} 不在 {month} 的输入里"))
                .tax
                .history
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
}

// ---------- 场景 ----------

/// 三个测试用的人：年薪都是 1,200,000.00（应发 58,000.00/月，第一期 R = 2,780.00）。
const THREE: &[(&str, &str)] = &[
    ("T0001", "测试甲"),
    ("T0002", "测试乙"),
    ("T0003", "测试丙"),
];

/// 参数按参考值；三个人年薪制 1,200,000.00。返回每个人的编号，顺序同 [`THREE`]。
fn people(f: &Fixture) -> Vec<EmployeeId> {
    f.seed_rules();
    THREE
        .iter()
        .map(|(employee_no, name)| {
            let employee = f.on_duty(employee_no, name);
            f.standard_of(employee, "1,200,000.00");
            employee
        })
        .collect()
}

/// 封账演练的整条链（交付分册 5.3；二期方案第 8 章）。九个动作按箭头的顺序走完，
/// 实发为负的行（⑧）按演练的说明提前到封账（④）之前处理。
#[test]
fn the_closing_drill_runs_end_to_end() {
    let f = Fixture::new("drill");
    let ids = people(&f);
    let [jia, yi, bing] = ids[..] else {
        panic!("场景里是三个人");
    };

    // 场景：上月（2026-12 工资表，税款所属期 2027-01，第一期）算过、录系统数、封账；
    // 本月（2027-01 工资表，税款所属期 2027-02，第二期）算过——R 都是 5,300.00
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE);
    for id in &ids {
        f.enter_system_number(LAST_MONTH, *id);
    }
    f.close(LAST_MONTH, LAST_MONTH_PAY_DATE);
    f.create_calculated(MONTH, MONTH_PAY_DATE);
    let view = f.view(MONTH);
    assert_eq!(
        amount(&view, jia, pay_item::INCOME_TAX),
        Some(yuan("5,300.00"))
    );
    assert_eq!(
        amount(&view, jia, pay_item::GROSS_PAY),
        Some(yuan("58,000.00"))
    );
    let jia_net_before = amount(&view, jia, pay_item::NET_PAY).expect("有实发");

    // ---------- ① 录入扣缴端算出的税额 ----------
    // 甲的扣缴端数录成系统数 − 40.00（手工录入）：面板里三项都有、差额 −40.00、还有 1 处差异没处理
    let entered_before = f
        .audit(codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD)
        .len();
    f.enter(MONTH, &[(jia, "5,260.00")]);
    let row = f.check_row(MONTH, jia);
    assert_eq!(row.system_cents, Some(yuan("5,300.00")), "系统数");
    assert_eq!(row.stored_cents, Some(yuan("5,300.00")), "生效的 R");
    assert_eq!(row.agent_cents, Some(yuan("5,260.00")), "扣缴端数");
    assert_eq!(
        row.diff_cents,
        Some(yuan("-40.00")),
        "差额 = 扣缴端数 − 生效的 R"
    );
    assert!(!row.overridden);
    assert_eq!(f.tax_check(MONTH).unresolved, 1, "还有 1 处差异没处理");
    let entered = f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD);
    assert_eq!(entered.len(), entered_before + 1);
    assert_eq!(entered[0].entity_id, MONTH);
    assert_eq!(
        entered[0].summary,
        format!("录入 {MONTH} 的扣缴端税额：1 人（手工录入）")
    );
    let member = f.member(MONTH, jia);
    assert_eq!(member.agent_tax_cents, Some(yuan("5,260.00")));
    assert_eq!(member.agent_tax_by, BY);
    assert_eq!(member.agent_tax_source, "typed");

    // ---------- ② 有差异的行先补录扣除、重算 ----------
    // 给甲登记一条继续教育 400.00/月，起始月 = 本月的税款所属期（2027-02，此时本月还在编辑中，没有追溯提示）；
    // 重算之后系统数变成 5,260.00、和扣缴端一致，应发不变、实发多 40.00；日志里多"登记扣除"和"计算"两条
    let deductions_before = f
        .audit(codes::audit::REGISTER, codes::entity::TAX_DEDUCTION)
        .len();
    let calculations_before = f
        .audit(codes::audit::CALCULATE, codes::entity::PAY_PERIOD)
        .len();
    let hints = f.deduction(jia, KIND_CONTINUING_EDUCATION, "400.00", MONTH_TAX_PERIOD);
    assert!(
        hints.is_empty(),
        "起始月不在已封账的期：没有追溯提示，实际是 {hints:?}"
    );
    f.calculate(MONTH);
    let row = f.check_row(MONTH, jia);
    assert_eq!(
        row.system_cents,
        Some(yuan("5,260.00")),
        "(116,000 − 10,000 − 400) × 10% − 2,520 − 2,780 = 5,260.00"
    );
    assert_eq!(row.agent_cents, Some(yuan("5,260.00")));
    assert_eq!(row.diff_cents, Some(yuan("0.00")));
    assert_eq!(f.tax_check(MONTH).unresolved, 0, "还有 0 处差异没处理");
    let view = f.view(MONTH);
    assert_eq!(
        amount(&view, jia, pay_item::GROSS_PAY),
        Some(yuan("58,000.00")),
        "应发工资没有变"
    );
    assert_eq!(
        amount(&view, jia, pay_item::NET_PAY),
        Some(jia_net_before + yuan("40.00")),
        "税少了 40.00，实发多 40.00"
    );
    let registered = f.audit(codes::audit::REGISTER, codes::entity::TAX_DEDUCTION);
    assert_eq!(registered.len(), deductions_before + 1);
    assert!(
        registered[0].summary.contains("测试甲"),
        "日志里带着姓名：{}",
        registered[0].summary
    );
    assert_eq!(
        f.audit(codes::audit::CALCULATE, codes::entity::PAY_PERIOD)
            .len(),
        calculations_before + 1,
        "日志里多了\"计算\"一条"
    );

    // ---------- ③ 仍有差异的，按扣缴端的数改 R ----------
    // 乙的扣缴端数录成系统数 + 0.50：补录输入也抹不掉（差异是人造的），按扣缴端的数改 R
    f.enter(MONTH, &[(yi, "5,300.50")]);
    assert_eq!(f.check_row(MONTH, yi).diff_cents, Some(yuan("0.50")));
    let yi_net_before = amount(&f.view(MONTH), yi, pay_item::NET_PAY).expect("有实发");
    let applied_before = f
        .audit(codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY)
        .len();
    assert_eq!(
        f.service
            .apply_agent_tax(pay(MONTH), &[yi])
            .expect("按扣缴端的数改 R"),
        1
    );
    // 那一格：生效的数是扣缴端的数，系统数留着，来源是"改过的"；实发少 0.50
    assert_eq!(
        f.cell(MONTH, yi, pay_item::INCOME_TAX),
        Some((
            Some(yuan("5,300.50")),
            Some(yuan("5,300.00")),
            EntryOrigin::Override
        )),
        "R 变成扣缴端的数、系统数留着、格角上有记号"
    );
    let view = f.view(MONTH);
    assert_eq!(
        line_of(&view, yi)
            .system
            .get(pay_item::INCOME_TAX)
            .copied()
            .flatten(),
        Some(yuan("5,300.00")),
        "面板里系统数和生效的数都看得到"
    );
    assert_eq!(
        amount(&view, yi, pay_item::NET_PAY),
        Some(yi_net_before - yuan("0.50")),
        "V 少 0.50"
    );
    assert_eq!(f.check_row(MONTH, yi).diff_cents, Some(yuan("0.00")));
    assert_eq!(f.tax_check(MONTH).unresolved, 0);
    let applied = f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY);
    assert_eq!(applied.len(), applied_before + 1);
    assert_eq!(
        applied[0].summary,
        format!("{MONTH} 按扣缴端的数修改了 1 人的代扣个人所得税（测试乙）")
    );

    // ---------- ⑧ 实发为负的行被标红、不处理就不能封账（在 ④ 之前做） ----------
    // 给丙填一笔 70,000.00 的考勤扣款：应发 −12,000.00，实发为负。改手工项自动重算，丙的 R 变了，
    // 把丙的系统数录成扣缴端数，之后拦住封账的就只剩这一条
    f.manual(MONTH, bing, pay_item::ATTENDANCE_DEDUCTION, "70,000.00");
    f.enter_system_number(MONTH, bing);
    let net_of_bing = amount(&f.view(MONTH), bing, pay_item::NET_PAY).expect("有实发");
    assert!(
        net_of_bing < 0,
        "场景本身：丙的实发为负（{net_of_bing} 分）"
    );
    let check = f.check(MONTH);
    let texts = texts_of(&check.blockers);
    let index = blocker_index(&texts, "测试丙（T0003）的实发工资为负");
    assert_eq!(
        check.blockers[index].field,
        Some(FIELD_CLOSE),
        "拦在封账这一条上"
    );
    assert_eq!(texts.len(), 1, "{texts:#?}");
    assert_eq!(check.negative_rows.len(), 1);
    assert_eq!(check.negative_rows[0].employee, bing);
    assert_eq!(check.negative_rows[0].net_cents, Some(net_of_bing));
    assert_eq!(check.negative_rows[0].negative_note, "", "还没有处理说明");
    // 不处理直接封账：被拦住，什么都不写
    let closing_before = f
        .audit(codes::audit::CLOSE_PERIOD, codes::entity::PAY_PERIOD)
        .len();
    let error = f
        .service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect_err("实发为负又没写说明，封不了");
    assert_eq!(texts_of(&issues_of(error)), texts);
    assert_eq!(f.period(MONTH).status, PeriodStatus::Open);
    assert_eq!(f.snapshots(MONTH), 0, "被拒不写快照");
    // 在他的行上填处理说明再点：这一条消失
    f.service
        .set_negative_note(pay(MONTH), bing, NOTE_NEGATIVE)
        .expect("填处理说明");
    let check = f.check(MONTH);
    assert!(check.blockers.is_empty(), "{:?}", check.blockers);
    assert_eq!(check.negative_rows.len(), 1, "填了说明的行照旧列出来");
    assert_eq!(check.negative_rows[0].negative_note, NOTE_NEGATIVE);

    // ---------- ④ 封账 ----------
    // 确认框要用的三份都在：本月和上个月并排（名单 3 人、计发 3 人），个税、实发两行的变化显然超过阈值
    let check = f.check(MONTH);
    let this: MonthTotals = check.this_month.clone();
    assert_eq!((this.member_count, this.included_count), (3, 3));
    let last = check.previous.as_ref().expect("有上个月");
    assert_eq!(last.month, pay(LAST_MONTH));
    assert_eq!((last.member_count, last.included_count), (3, 3));
    assert_eq!(check.change_threshold.as_deref(), Some("10.0%"));
    let income_tax = check
        .changes
        .iter()
        .find(|row| row.item_code == pay_item::INCOME_TAX)
        .expect("变化里有代扣个人所得税");
    assert!(income_tax.notable, "个税的月合计跌了三成多：{income_tax:?}");
    let net = check
        .changes
        .iter()
        .find(|row| row.item_code == pay_item::NET_PAY)
        .expect("变化里有实发工资");
    assert!(net.notable, "实发合计因为丙的负数跌了一成多：{net:?}");
    let report = f
        .service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");
    assert_eq!(
        f.period(MONTH).status,
        PeriodStatus::Closed,
        "确认后状态变成已封账"
    );
    assert_eq!(report.member_count, 3);
    assert_eq!(report.included_count, 3);
    assert_eq!(f.snapshots(MONTH), 3, "快照一人一行（三个人都在）");
    let closed = f.audit(codes::audit::CLOSE_PERIOD, codes::entity::PAY_PERIOD);
    assert_eq!(closed.len(), closing_before + 1);
    assert_eq!(
        closed[0].summary,
        format!("封账 {MONTH}：共 3 人（计发 3 人）；计划发放日期 {MONTH_PAY_DATE}")
    );

    // ---------- ⑤ 改这个月份的工资表被拦住并说明原因 ----------
    let period = f.period(MONTH);
    let expected = format!(
        "{MONTH} 已于{}封账，更正请在之后的月份做补发或补扣",
        period.closed_at.split_whitespace().next().unwrap_or("某日")
    );
    let refused = |error: AppError| assert_eq!(message_of(error), expected);
    let cells_before = f.cells(MONTH);
    refused(
        f.service
            .set_entries(
                pay(MONTH),
                &[EntryChange {
                    employee: jia,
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
            .set_included(pay(MONTH), jia, false, "secondment", "（编造）")
            .expect_err("试关某人的计发"),
    );
    refused(f.service.calculate_payroll(pay(MONTH)).expect_err("重算"));
    refused(
        f.service
            .set_agent_tax(pay(MONTH), &[(jia, 1)], AgentTaxSource::Typed)
            .expect_err("录扣缴端税额"),
    );
    refused(
        f.service
            .apply_agent_tax(pay(MONTH), &[jia])
            .expect_err("按扣缴端的数改 R"),
    );
    let mut adjustment = PayAdjustment {
        id: PayAdjustmentId(0),
        period_id: period.id,
        employee_id: jia,
        kind: AdjustmentKind::BackPay,
        amount_cents: yuan("100.00"),
        tax_method: TaxMethod::None,
        category: Some(NoTaxCategory::Reissue),
        in_gross: false,
        in_union_base: false,
        reason: REASON_REISSUE.to_string(),
        origin_period_id: Some(f.period(LAST_MONTH).id),
        auto: false,
        voided: false,
    };
    refused(
        f.service
            .save_adjustment(&mut adjustment)
            .expect_err("试给他登记一笔补差"),
    );
    // 绕过程序直接用 SQL 写：被数据库触发器拒绝（存储层有专门的测试，这里确认第二道防线在）
    let message = f.raw(|conn| {
        conn.execute(
            "UPDATE pay_member SET included = 1 - included WHERE period_id = ?1",
            [period.id.0],
        )
        .expect_err("触发器拦住了直写")
        .to_string()
    });
    assert!(
        message.contains("这个工资月份已封账或已作废，不能再修改"),
        "{message}"
    );
    assert_eq!(f.cells(MONTH), cells_before, "一个数都没动");

    // ---------- ⑥ 把一条扣除记录的起始月填进已封账的税款所属期 ----------
    // 先"新建下月工资表"并算一遍：乙第三期的 R = 6,799.50
    f.create_calculated(NEXT_MONTH, NEXT_MONTH_PAY_DATE);
    assert_eq!(
        amount(&f.view(NEXT_MONTH), yi, pay_item::INCOME_TAX),
        Some(yuan("6,799.50"))
    );
    // 乙新增子女教育 2,000.00/月，起始月 = 本月（刚封账的那个月）的税款所属期 2027-02：提示、不拦
    let hints = f.deduction(yi, KIND_CHILD_EDUCATION, "2,000.00", MONTH_TAX_PERIOD);
    assert_eq!(hints, vec![TRACEBACK_HINT.to_string()], "提示语逐字一致");
    // 已封账月份的数不变、复算仍一致
    let cells_closed = f.cells(MONTH);
    assert_eq!(f.period(MONTH).status, PeriodStatus::Closed);
    let replay = f.service.replay_period(pay(MONTH)).expect("复算");
    assert_eq!(
        (replay.rows, replay.matched),
        (3, 3),
        "已封账月份复算仍一致"
    );
    // 编辑中月份重算：乙的 R 按累计数补扣回来，少了 400.00（2,000 × 两个月的扣除 × 10%）
    f.calculate(NEXT_MONTH);
    assert_eq!(
        amount(&f.view(NEXT_MONTH), yi, pay_item::INCOME_TAX),
        Some(yuan("5,999.50")),
        "(174,000 − 15,000 − 2,000 × 2) × 20% − 16,920 − 8,080.50 = 5,999.50"
    );
    assert_eq!(f.cells(MONTH), cells_closed, "已封账月份存的格一个没动");
    assert_eq!(
        f.service
            .tax_deductions(Some(yi))
            .expect("读扣除记录")
            .len(),
        1,
        "扣除记录登记上了"
    );

    // ---------- ⑦ 下个月登记一笔"税款差额"和一笔退票重发，累计收入不变 ----------
    // 甲的第三期 R = 6,680.00（②登记的 400.00/月延续过来）；扣缴端更正了申报，第二期实际扣的比封账少 12.00，
    // 所以扣缴端的第三期数比系统数大 12.00：录成 6,692.00，差额 +12.00
    assert_eq!(
        amount(&f.view(NEXT_MONTH), jia, pay_item::INCOME_TAX),
        Some(yuan("6,680.00")),
        "(174,000 − 15,000 − 400 × 2) × 20% − 16,920 − 8,040 = 6,680.00"
    );
    f.enter(NEXT_MONTH, &[(jia, "6,692.00")]);
    assert_eq!(
        f.check_row(NEXT_MONTH, jia).diff_cents,
        Some(yuan("12.00")),
        "面板里他的差额 +12.00"
    );
    let history_before = f.history_of(NEXT_MONTH, "T0001");
    assert_eq!(
        history_before.tax_paid_cents,
        yuan("8,040.00"),
        "装配出的累计已预扣 = 第一期 2,780.00 + 第二期封账存下的 5,260.00"
    );
    let jia_net_before_difference =
        amount(&f.view(NEXT_MONTH), jia, pay_item::NET_PAY).expect("有实发");

    // 登记税款差额：退还多扣的税款 12.00，原月份 = 刚封账的本月
    let mut difference = PayAdjustment {
        id: PayAdjustmentId(0),
        period_id: f.period(NEXT_MONTH).id,
        employee_id: jia,
        kind: AdjustmentKind::TaxDifference,
        amount_cents: yuan("12.00"),
        tax_method: TaxMethod::None,
        category: Some(NoTaxCategory::RefundTax),
        in_gross: false,
        in_union_base: false,
        reason: REASON_DIFFERENCE.to_string(),
        origin_period_id: Some(f.period(MONTH).id),
        auto: false,
        voided: false,
    };
    f.service
        .save_adjustment(&mut difference)
        .expect("税款差额登记成功");
    // 存下去的那一笔：种类、名目、金额、原月份
    let rows = f.adjustments(NEXT_MONTH);
    assert_eq!(rows.len(), 1);
    let record = &rows[0].record;
    assert_eq!(record.id, difference.id);
    assert_eq!(record.kind, AdjustmentKind::TaxDifference);
    assert_eq!(record.category, Some(NoTaxCategory::RefundTax));
    assert_eq!(record.amount_cents, yuan("12.00"));
    assert_eq!(record.tax_method, TaxMethod::None);
    assert_eq!(record.origin_period_id, Some(f.period(MONTH).id));
    // 以后各月的累计跟着扣缴端走：累计已预扣按 8,040 − 12 = 8,028 装配（第二期那一份 = 5,260 − 12 = 5,248），
    // 甲第三期的 R = 14,720 − 8,028 = 6,692.00，和扣缴端一致——税额核对里他的差额回到 0.00
    let history = f.history_of(NEXT_MONTH, "T0001");
    assert_eq!(history.tax_paid_cents, yuan("8,028.00"));
    assert_eq!(
        history.income_cents, history_before.income_cents,
        "累计收入不变"
    );
    assert_eq!(
        amount(&f.view(NEXT_MONTH), jia, pay_item::INCOME_TAX),
        Some(yuan("6,692.00")),
        "下月的 R 与扣缴端一致"
    );
    assert_eq!(
        f.check_row(NEXT_MONTH, jia).diff_cents,
        Some(yuan("0.00")),
        "登记前是 +12.00"
    );
    assert_eq!(f.tax_check(NEXT_MONTH).unresolved, 0, "差异处理完了");
    // 这笔只进实发：多退的 12.00 被多扣的 12.00 抵掉，拿到手的钱和登记前一样
    assert_eq!(
        f.view(NEXT_MONTH).adjustment_net[&jia],
        yuan("12.00"),
        "这笔 12.00 进了实发"
    );
    assert_eq!(
        amount(&f.view(NEXT_MONTH), jia, pay_item::NET_PAY).expect("有实发"),
        jia_net_before_difference,
        "多退的 12.00 和多扣的 12.00 抵掉（实发不变）"
    );

    // 登记错了会被拦：原月份选编辑中的月份自己
    let mut bad_origin = PayAdjustment {
        origin_period_id: Some(f.period(NEXT_MONTH).id),
        ..difference.clone()
    };
    let issues = issues_of(
        f.service
            .save_adjustment(&mut bad_origin)
            .expect_err("原月份不能是编辑中的月份"),
    );
    assert_eq!(
        issues,
        [DomainError::new(
            "origin_period",
            "税款差额要关联一个已封账的月份；这个月自己的差异在税额核对里处理"
        )]
    );
    // 金额 −12.00 而名目是"退还多扣的税款"：符号和名目对不上
    let mut bad_sign = PayAdjustment {
        amount_cents: -yuan("12.00"),
        ..difference.clone()
    };
    let issues = issues_of(
        f.service
            .save_adjustment(&mut bad_sign)
            .expect_err("退还多扣的税款要填正数"),
    );
    assert_eq!(
        issues,
        [DomainError::new(
            "amount",
            "退还多扣的税款金额要填正数；补收少扣的税款要填负数"
        )]
    );
    // 退还的金额超过原月份实际扣的税额（5,260.00）：保存不了，文字里有那个月实际扣了多少、最多还能退多少
    let mut too_much = PayAdjustment {
        amount_cents: yuan("5,300.00"),
        ..difference.clone()
    };
    let issues = issues_of(
        f.service
            .save_adjustment(&mut too_much)
            .expect_err("超过了原月份实际扣的税额"),
    );
    let message = issues[0].message.clone();
    assert!(
        message.contains("2027-01 在系统里实际扣了 5,260.00 元"),
        "{message}"
    );
    assert!(message.contains("最多还能退"), "{message}");
    assert_eq!(f.adjustments(NEXT_MONTH).len(), 1, "被拒的几笔一笔都没写");

    // 退票重发：丙上月（已封账）的实发重发一遍，不计税，原月份 = 上个月
    let bing_reissue = amount(&f.view(LAST_MONTH), bing, pay_item::NET_PAY).expect("上月实发");
    let bing_history_before = f.history_of(NEXT_MONTH, "T0003");
    let mut reissue = PayAdjustment {
        id: PayAdjustmentId(0),
        period_id: f.period(NEXT_MONTH).id,
        employee_id: bing,
        kind: AdjustmentKind::BackPay,
        amount_cents: bing_reissue,
        tax_method: TaxMethod::None,
        category: Some(NoTaxCategory::Reissue),
        in_gross: false,
        in_union_base: false,
        reason: REASON_REISSUE.to_string(),
        origin_period_id: Some(f.period(LAST_MONTH).id),
        auto: false,
        voided: false,
    };
    f.service
        .save_adjustment(&mut reissue)
        .expect("退票重发登记成功");
    let rows = f.adjustments(NEXT_MONTH);
    assert_eq!(rows.len(), 2, "两笔都列在补差清单里");
    let bing_row = rows
        .iter()
        .find(|row| row.record.employee_id == bing)
        .expect("丙那一笔");
    assert_eq!(bing_row.record.id, reissue.id);
    assert_eq!(bing_row.record.kind, AdjustmentKind::BackPay);
    assert_eq!(bing_row.record.tax_method, TaxMethod::None, "不计税");
    assert_eq!(bing_row.record.category, Some(NoTaxCategory::Reissue));
    assert_eq!(bing_row.record.amount_cents, bing_reissue);
    assert_eq!(
        bing_row.record.origin_period_id,
        Some(f.period(LAST_MONTH).id)
    );
    // 丙：实发加上这笔，应发不变、个税不变、累计收入不变
    let view = f.view(NEXT_MONTH);
    assert_eq!(
        amount(&view, bing, pay_item::GROSS_PAY),
        Some(yuan("58,000.00")),
        "应发不变"
    );
    assert_eq!(
        view.adjustment_net[&bing], bing_reissue,
        "实发加上他上月的实发"
    );
    let bing_history = f.history_of(NEXT_MONTH, "T0003");
    assert_eq!(
        bing_history.income_cents, bing_history_before.income_cents,
        "累计收入不变"
    );
    assert_eq!(
        bing_history.tax_paid_cents, bing_history_before.tax_paid_cents,
        "别人的已预扣装配不受影响"
    );
    // 日志：两笔各一条 adjust（新的在前：后登记的丙在前）
    let adjust_logs = f.audit(codes::audit::ADJUST, codes::entity::PAY_ADJUSTMENT);
    assert_eq!(adjust_logs.len(), 2);
    assert!(
        adjust_logs[0].summary.contains("测试丙")
            && adjust_logs[0].summary.contains("退票重发")
            && adjust_logs[0].summary.contains("关联 2026-12"),
        "丙的退票重发：{}",
        adjust_logs[0].summary
    );
    assert!(
        adjust_logs[1].summary.contains("测试甲")
            && adjust_logs[1]
                .summary
                .contains("税款差额（退还多扣的税款）")
            && adjust_logs[1].summary.contains("关联 2027-01"),
        "甲的税款差额：{}",
        adjust_logs[1].summary
    );

    // 把甲那笔税款差额作废（要原因）：累计变回去，差额又变成 +12.00
    f.service
        .void_adjustment(difference.id, REASON_VOID)
        .expect("作废税款差额");
    assert_eq!(
        f.history_of(NEXT_MONTH, "T0001").tax_paid_cents,
        yuan("8,040.00"),
        "累计变回按封账存下的 R 算（8,040.00 = 2,780.00 + 5,260.00）"
    );
    assert_eq!(
        amount(&f.view(NEXT_MONTH), jia, pay_item::INCOME_TAX),
        Some(yuan("6,680.00")),
        "R 回到登记前的数"
    );
    assert_eq!(
        f.check_row(NEXT_MONTH, jia).diff_cents,
        Some(yuan("12.00")),
        "差额又变成 +12.00"
    );
    assert_eq!(
        amount(&f.view(NEXT_MONTH), jia, pay_item::NET_PAY).expect("有实发"),
        jia_net_before_difference,
        "实发回到登记前的数（多扣的 12.00 和退掉的 12.00 一起消失）"
    );
    let rows = f.adjustments(NEXT_MONTH);
    assert_eq!(rows.len(), 2, "作废的记录还在清单里");
    assert!(
        rows.iter()
            .find(|row| row.record.id == difference.id)
            .expect("甲那一笔还在")
            .record
            .voided,
        "标着已作废"
    );
    let void_logs = f.audit(codes::audit::VOID, codes::entity::PAY_ADJUSTMENT);
    assert_eq!(void_logs.len(), 1);
    assert!(
        void_logs[0].summary.contains("测试甲") && void_logs[0].summary.contains(REASON_VOID),
        "{}",
        void_logs[0].summary
    );

    // ---------- ⑨ 用快照复算，结果一致 ----------
    let replay = f.service.replay_period(pay(MONTH)).expect("复算");
    assert_eq!(replay.matched, replay.rows, "N 人全部一致");
    assert!(replay.mismatches.is_empty() && replay.notes.is_empty());
    assert_eq!(
        f.audit(codes::audit::REPLAY, codes::entity::PAY_SNAPSHOT)[0].summary,
        format!("复算 {MONTH}：{} 人全部一致", replay.rows)
    );
    // 随后改一个人的薪酬标准、改一个参数（自某月起），快照自包含：复算仍然全部一致
    let mut standard = f
        .service
        .salary_standards(Some(jia))
        .expect("取薪酬标准")
        .into_iter()
        .find(|row| row.standard.employee_id == jia)
        .expect("有甲的标准")
        .standard;
    standard.amount_cents = yuan("1,320,000.00");
    f.service
        .save_salary_standard(&mut standard)
        .expect("改薪酬标准");
    f.service
        .save_pay_rule(
            pay_rule::keys::UNION_RATIO,
            hr_domain::dates::YearMonth::parse("2027-03").expect("测试年月有效"),
            "0.005",
            "测试：编造的说明",
        )
        .expect("改参数");
    let replay = f.service.replay_period(pay(MONTH)).expect("复算");
    assert_eq!(replay.matched, replay.rows, "改了输入之后复算仍然全部一致");
}

/// 下月装配的已预扣合计：每个人都是"第一期的 2,780.00 + 第二期封账存下的 R"——封账存下的格（含丙按扣缴端
/// 录的数）才是以后各月个税的起点，快照只管复算。
#[test]
fn the_next_month_assembles_the_withheld_totals_from_the_closed_cells() {
    let f = Fixture::new("assembled_totals");
    let ids = people(&f);
    let [jia, yi, bing] = ids[..] else {
        panic!("场景里是三个人");
    };

    // 上月封账（第一期，人人 R = 2,780.00）；本月算好、录系统数、给丙填处理说明（实发为负）之后封账
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE);
    for id in &ids {
        f.enter_system_number(LAST_MONTH, *id);
    }
    f.close(LAST_MONTH, LAST_MONTH_PAY_DATE);
    f.create_calculated(MONTH, MONTH_PAY_DATE);
    for id in &ids {
        f.enter_system_number(MONTH, *id);
    }
    f.manual(MONTH, bing, pay_item::ATTENDANCE_DEDUCTION, "70,000.00");
    f.enter_system_number(MONTH, bing);
    f.service
        .set_negative_note(pay(MONTH), bing, NOTE_NEGATIVE)
        .expect("填处理说明");
    f.close(MONTH, MONTH_PAY_DATE);

    // 下月装配：每个人的已预扣合计都是"第一期的 2,780.00 + 第二期封账存下的 R"
    f.create_calculated(NEXT_MONTH, NEXT_MONTH_PAY_DATE);
    let paid_of = |no: &str| f.history_of(NEXT_MONTH, no).tax_paid_cents;
    assert_eq!(paid_of("T0001"), yuan("2,780.00") + yuan("5,300.00"));
    assert_eq!(paid_of("T0002"), yuan("2,780.00") + yuan("5,300.00"));
    let bing_second = f
        .cell(MONTH, bing, pay_item::INCOME_TAX)
        .expect("有个税这一格")
        .0
        .expect("丙的个税格有数");
    assert_eq!(paid_of("T0003"), yuan("2,780.00") + bing_second);
    // 下月各人的 R：甲乙 = 14,880 − 8,080 = 6,800.00；丙按自己的累计（含负的应发）算，不写死
    assert_eq!(
        amount(&f.view(NEXT_MONTH), jia, pay_item::INCOME_TAX),
        Some(yuan("6,800.00"))
    );
    assert_eq!(
        amount(&f.view(NEXT_MONTH), yi, pay_item::INCOME_TAX),
        Some(yuan("6,800.00"))
    );
}
