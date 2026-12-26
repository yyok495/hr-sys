//! WP10 的验收：工资月份与名单的用例（`hr_app::pay::periods`）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例：员工档案、薪酬标准、参数、部门用 `hr-storage` 的仓储函数直接写进同一个
//! 数据文件（编造的数据）；状态变动走一期的 `apply_status_change`，所以取名单读到的履历和正式使用时一模一样。已封账的月份
//! 在测试里直接把状态改成"已封账"（封账本身是 WP17 的用例，这里只要它的效果）。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，期望值写成 `yuan("…")`
//! 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。每个测试用自己的临时目录
//! （系统临时目录下带进程号的本项目专属目录），测完清理。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::view::{DiffRow, MemberLabel, PeriodDefaults};
use hr_app::{AppError, FieldChange, HrService, StatusExtra};
use hr_domain::civil::Date;
use hr_domain::clock;
use hr_domain::dates::{YearMonth, add_days};
use hr_domain::model::codes;
use hr_domain::model::{
    AuditEntry, ChangeFields, Department, DepartmentId, Employee, EmployeeId, EmployeeInput,
    EmploymentChange, ItemStatus, RecordId, Unit, UnitId,
};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    EntryOrigin, JoinSource, PayEntry, PayEntryId, PayMember, PayMemberId, PayMethod, PayMonth,
    PayPeriod, PayPeriodId, PayRule, PayRuleId, PeriodStatus, SalaryStandard, SalaryStandardId,
    StandardSource, TaxPeriod,
};
use hr_domain::pay_rule::{self, keys};
use hr_storage::repo;
use rusqlite::{Connection, params};

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 「不计发原因」字典的取值编码（预置的五条；领域层还没有给它们定常量，测试里先写在这里）。
const OFF_SECONDMENT: &str = "secondment";
const OFF_LONG_SICK: &str = "long_sick";
/// 「离职原因」里"辞职"的编码。
const LEAVE_RESIGN: &str = "resign";

/// 给编造的身份证号编流水号，保证两个人不一样。
static ID_SEQUENCE: AtomicU32 = AtomicU32::new(1);

/// 以元为单位的金额换成整数"分"（`6,000.00` → 600000）。
fn yuan(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

fn day(text: &str) -> Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

fn ym(text: &str) -> YearMonth {
    YearMonth::parse(text).expect("测试月份有效")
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

/// 一组人（按工号）。
fn numbers(labels: &[MemberLabel]) -> Vec<String> {
    labels
        .iter()
        .map(|label| label.employee_no.clone())
        .collect()
}

/// 差异里某个人的那一行。
fn diff_row<'a>(rows: &'a [DiffRow], employee_no: &str) -> &'a DiffRow {
    rows.iter()
        .find(|row| row.employee_no == employee_no)
        .unwrap_or_else(|| panic!("{employee_no} 不在差异里：{rows:?}"))
}

/// 一笔"辞职"的状态变动。
fn resign() -> StatusExtra {
    StatusExtra::Leave {
        reason: LEAVE_RESIGN.to_string(),
        severance_note: String::new(),
        severance_amount_cents: None,
    }
}

/// 一笔内退的状态变动（两个金额是编造的数）。
fn early_retire() -> StatusExtra {
    StatusExtra::EarlyRetire {
        allowance_before_tax_cents: Some(yuan("3,000.00")),
        allowance_after_tax_cents: Some(yuan("2,800.00")),
    }
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_periods_{tag}_{}",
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

    /// 登记一个人：最初入职日期和进入本公司时间都是 `entry`，状态是 `status`，在 `department`（可以没有部门）。
    /// 身份证号用不存在的地址码，全部编造。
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
                company_entry_date: Some(day(entry)),
                first_entry_date: Some(day(entry)),
                employment_status: status.to_string(),
                department_id: department,
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
    }

    /// 登记一个没有部门的在岗的人。
    fn on_duty(&self, employee_no: &str, name: &str) -> EmployeeId {
        self.employee_in(
            employee_no,
            name,
            "2015-07-01",
            codes::status::ON_DUTY,
            None,
        )
    }

    /// 办一次状态变动（走一期的用例：改主数据、留履历、办离职和内退时顺带登记离职、内退信息）。
    fn status(&self, employee: EmployeeId, to: &str, effective: &str, extra: StatusExtra) {
        self.service
            .apply_status_change(
                employee,
                to,
                None,
                day(effective),
                "测试：编造的变动",
                extra,
            )
            .expect("办状态变动");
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
                effective_from: ym(from),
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

    /// 登记一版参数。
    fn rule(&self, key: &str, effective: &str, value: &str) -> PayRuleId {
        self.raw(|conn| {
            let mut rule = PayRule {
                id: PayRuleId(0),
                rule_key: key.to_string(),
                effective_from: ym(effective),
                value_text: value.to_string(),
                note: String::new(),
                voided: false,
            };
            repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写参数");
            rule.id
        })
    }

    /// 作废某个键在 `effective` 生效的那一版参数。
    fn void_rule(&self, key: &str, effective: &str) {
        self.raw(|conn| {
            let id = repo::pay::pay_rules(conn)
                .expect("读参数")
                .into_iter()
                .find(|rule| rule.rule_key == key && rule.effective_from == ym(effective))
                .expect("有这一版")
                .id;
            repo::pay::void_pay_rule(conn, id, AT, BY).expect("作废参数");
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

    /// 新建一个月份：计划发放日期是 `pay_date`，税款所属期由服务层按它带出。
    fn create(&self, month: &str, pay_date: &str) -> PayPeriod {
        self.service
            .create_period(pay(month), day(pay_date), None)
            .expect("新建工资月份")
    }

    /// 某个月全部还在名单里的行，各是哪个工号（排序后比较）。
    fn roster_numbers(&self, month: &str) -> Vec<String> {
        let mut numbers = self
            .member_rows(month)
            .iter()
            .filter(|member| member.active)
            .map(|member| self.employee_no_of(member.employee_id))
            .collect::<Vec<_>>();
        numbers.sort();
        numbers
    }

    /// 名单行按库里的先后各是哪个工号（新建时按部门、工号排好写进去的）。
    fn member_order(&self, month: &str) -> Vec<String> {
        self.member_rows(month)
            .iter()
            .map(|member| self.employee_no_of(member.employee_id))
            .collect()
    }

    /// 某个月全部名单行（含已移出的），按编号。
    fn member_rows(&self, month: &str) -> Vec<PayMember> {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            repo::pay::pay_members(conn, period.id).expect("读名单")
        })
    }

    /// 某人在某个月的名单行（含已移出的）；没有返回 `None`。
    fn member_row(&self, month: &str, employee: EmployeeId) -> Option<PayMember> {
        self.member_rows(month)
            .into_iter()
            .find(|member| member.employee_id == employee)
    }

    fn employee_no_of(&self, employee: EmployeeId) -> String {
        self.raw(|conn| {
            repo::employee::employee(conn, employee)
                .expect("读员工")
                .expect("员工在")
                .input
                .employee_no
        })
    }

    /// 给名单成员写一格手工项；金额以元为单位给。
    fn manual(&self, member: PayMemberId, code: &str, amount: &str) {
        self.raw(|conn| {
            let item_id = repo::pay::pay_items(conn)
                .expect("读工资项目")
                .into_iter()
                .find(|item| item.code == code)
                .unwrap_or_else(|| panic!("没有工资项目 {code}"))
                .id;
            let mut entry = PayEntry {
                id: PayEntryId(0),
                member_id: member,
                item_id,
                amount_cents: Some(yuan(amount)),
                system_cents: None,
                text_value: String::new(),
                origin: EntryOrigin::Manual,
            };
            repo::pay::insert_pay_entry(conn, &mut entry, AT, BY).expect("写格子");
        })
    }

    /// 某人某项目的格：（生效的金额，来源）；没有这一格返回 `None`。
    fn cell(&self, member: PayMemberId, code: &str) -> Option<(Option<i64>, EntryOrigin)> {
        self.raw(|conn| {
            let item_id = repo::pay::pay_items(conn)
                .expect("读工资项目")
                .into_iter()
                .find(|item| item.code == code)
                .unwrap_or_else(|| panic!("没有工资项目 {code}"))
                .id;
            repo::pay::pay_entries_of(conn, member)
                .expect("读格子")
                .into_iter()
                .find(|entry| entry.item_id == item_id)
                .map(|entry| (entry.amount_cents, entry.origin))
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
        });
    }

    /// 绕过服务层直接写一个编辑中的月份（"新建只能建在最后一个月之后"的规则挡着的时候用）；计划发放日期是次月 10 日。
    fn raw_period(&self, month: &str) {
        self.raw(|conn| {
            let next = pay(month).next().expect("下一个月");
            let mut period = PayPeriod {
                id: PayPeriodId(0),
                month: pay(month),
                planned_pay_date: add_days(next.first_day().expect("月初"), 9).expect("发放日期"),
                actual_pay_date: None,
                tax_period: TaxPeriod(next.0),
                status: PeriodStatus::Open,
                void_reason: String::new(),
                voided_at: String::new(),
                voided_by: String::new(),
                calculated_at: None,
                calculated_by: String::new(),
                rule_versions_json: String::new(),
                closed_at: String::new(),
                closed_by: String::new(),
                close_note: String::new(),
            };
            repo::pay::insert_pay_period(conn, &mut period, AT, BY).expect("写工资月份");
        });
    }

    /// 把「在岗状态」某个取值的属性整段换成 `attrs_json`（老库里只有名册口径、或者干脆是 `{}`）。
    fn set_status_attrs(&self, code: &str, attrs_json: &str) {
        self.raw(|conn| {
            let updated = conn
                .execute(
                    "UPDATE dict_item SET attrs = ?1 WHERE type_code = ?2 AND code = ?3",
                    params![attrs_json, codes::dict::EMPLOYMENT_STATUS, code],
                )
                .expect("改字典取值的属性");
            assert_eq!(updated, 1, "「{code}」这一个取值");
        });
    }

    /// 停用「不计发原因」的一个取值。
    fn disable_off_reason(&self, code: &str) {
        self.raw(|conn| {
            let updated = conn
                .execute(
                    "UPDATE dict_item SET enabled = 0 WHERE type_code = ?1 AND code = ?2",
                    params![codes::dict::PAY_OFF_REASON, code],
                )
                .expect("停用取值");
            assert_eq!(updated, 1);
        });
    }

    /// 升级前登记的"职务调整"：只记了调整前后的职务名称，没有编号快照，也没有状态名称（示例数据里的职务调整
    /// 就是这个样子，`crates/hr-app/src/sample.rs` 的 `POSITION_CHANGE` 那一条）。这种变动没有改状态。
    fn old_position_change(&self, employee: EmployeeId, effective: &str) {
        self.raw(|conn| {
            let mut change = EmploymentChange {
                id: RecordId(0),
                employee_id: employee,
                change_type: codes::change_type::POSITION_CHANGE.to_string(),
                effective_date: day(effective),
                before: ChangeFields {
                    position: Some("测试职员".to_string()),
                    ..ChangeFields::default()
                },
                after: ChangeFields {
                    position: Some("测试主办".to_string()),
                    ..ChangeFields::default()
                },
                before_ref: None,
                after_ref: None,
                reason: "工作需要（编造）".to_string(),
                operator: BY.to_string(),
                created_at: AT.to_string(),
                voided: false,
                voided_at: String::new(),
                voided_by: String::new(),
                void_reason: String::new(),
            };
            repo::records::insert_change(conn, &mut change, AT).expect("写旧履历");
        });
    }
}

// ---------- 新建月份 ----------

/// 同一个月只能建一次：再建被拒，名单、日志都只有一份。
#[test]
fn the_same_month_cannot_be_created_twice() {
    let f = Fixture::new("twice");
    f.on_duty("T0001", "测试甲");

    let first = f
        .service
        .create_period(pay("2027-01"), day("2027-01-10"), None)
        .expect("新建成功");
    assert_eq!(first.month, pay("2027-01"));
    assert_eq!(first.status, PeriodStatus::Open);
    assert_eq!(first.planned_pay_date, day("2027-01-10"));
    assert_eq!(first.tax_period, tax("2027-01"));
    assert!(first.calculated_at.is_none(), "新建时不自动计算");
    assert_eq!(f.roster_numbers("2027-01"), ["T0001"]);

    let again = f
        .service
        .create_period(pay("2027-01"), day("2027-01-10"), None)
        .expect_err("同一个月不能建两次");
    assert_eq!(message_of(again), "2027-01 的工资表已经建过，不能重复建");
    assert_eq!(f.member_rows("2027-01").len(), 1, "名单没有多写");

    let created = f.audit(codes::audit::REGISTER, codes::entity::PAY_PERIOD);
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].entity_id, "2027-01");
    assert_eq!(created[0].actor, BY);
    assert_eq!(
        created[0].summary,
        "新建 2027-01 工资表：计划 2027-01-10 发放，税款所属期 2027-01，名单 1 人"
    );
}

/// 只能建在最后一个月份之后（不补建过去的月份）；最后一个月份作废了也算。
#[test]
fn a_new_month_must_come_after_the_last_one() {
    let f = Fixture::new("after_last");
    f.on_duty("T0001", "测试甲");
    f.create("2027-03", "2027-04-10");

    let back = f
        .service
        .create_period(pay("2027-02"), day("2027-03-10"), None)
        .expect_err("不能补建过去的月份");
    assert_eq!(
        message_of(back),
        "新建的月份要在 2027-03 之后，过去的月份不补建"
    );
    let same = f
        .service
        .create_period(pay("2027-03"), day("2027-04-10"), None)
        .expect_err("同一个月");
    assert_eq!(message_of(same), "2027-03 的工资表已经建过，不能重复建");

    // 3 月作废了：2 月仍然补不了，同一个月也建不回来（作废的月份占着这个月）
    f.service
        .void_period(pay("2027-03"), "测试：误建（编造）")
        .expect("作废");
    let after_void = f
        .service
        .create_period(pay("2027-02"), day("2027-03-10"), None)
        .expect_err("作废的月份之后的规则不变");
    assert_eq!(
        message_of(after_void),
        "新建的月份要在 2027-03 之后，过去的月份不补建"
    );
    let rebuild = f
        .service
        .create_period(pay("2027-03"), day("2027-04-10"), None)
        .expect_err("作废的月份不能重建");
    assert_eq!(message_of(rebuild), "2027-03 的工资表已经建过，不能重复建");
    // 跳着建在下一个月之后是允许的
    f.create("2027-05", "2027-06-10");
    assert_eq!(f.service.pay_periods().expect("月份清单").len(), 2);
}

/// 没给税款所属期时按发放日期所在月带出（含跨年的那一个月：12 月工资次年 1 月发）；给了就用给的；
/// 计划发放日期不能早于本月 1 日。
#[test]
fn the_tax_period_follows_the_pay_date_when_not_given() {
    let f = Fixture::new("tax_period");
    f.on_duty("T0001", "测试甲");

    let december = f.create("2026-12", "2027-01-15");
    assert_eq!(december.month, pay("2026-12"));
    assert_eq!(
        december.tax_period,
        tax("2027-01"),
        "税款所属期归发放日期所在的月"
    );
    assert_eq!(
        f.audit(codes::audit::REGISTER, codes::entity::PAY_PERIOD)[0].summary,
        "新建 2026-12 工资表：计划 2027-01-15 发放，税款所属期 2027-01，名单 1 人"
    );

    let january = f
        .service
        .create_period(pay("2027-01"), day("2027-02-10"), Some(tax("2027-01")))
        .expect("给了税款所属期");
    assert_eq!(
        january.tax_period,
        tax("2027-01"),
        "给了就用给的，可以和发放日期所在的月不同"
    );

    let early = f
        .service
        .create_period(pay("2027-02"), day("2027-01-28"), None)
        .expect_err("提前到上个月发不行");
    assert_eq!(message_of(early), "计划发放日期不能在这个月之前");
    // 本月 1 日发当月的可以
    let february = f.create("2027-02", "2027-02-01");
    assert_eq!(february.tax_period, tax("2027-02"));
    assert_eq!(f.roster_numbers("2027-02"), ["T0001"]);
}

/// 提示里"不能往回填"的那句话：`earlier` 是新建月份填的税款所属期，`later` 是已经发过工资的那一期。
fn backfill_message(earlier: &str, later: &str) -> String {
    format!(
        "税款所属期 {earlier} 早于已经发过工资的 {later}，个税按税款所属期先后累计，不能往回填；少发的在下个月做补发"
    )
}

/// 税款所属期不能往回填：已经有发过工资（已封账）的月份落在更晚的税款所属期时，新建的月份填更早的税款所属期被拒，
/// 什么也不写、不记日志，文字点出最早的那个更晚的税款所属期；填同一个税款所属期（同期的几笔）或者不早于它的可以。
///
/// 不算的三种：编辑中的月份（它们的数还没有存下，封账的先后由 `close_check` 按税款所属期管，`pay_closing.rs`）、
/// 已作废的月份、更正过实际发放日期的已封账月份（下一个用例）。跨年的往回填同样拒绝——12 月工资表次年 1 月发、
/// 已经封账，新建的月份不能填回上一年。
#[test]
fn a_tax_period_earlier_than_a_closed_month_s_is_refused() {
    let f = Fixture::new("tax_period_backfill");
    f.on_duty("T0001", "测试甲");
    f.on_duty("T0002", "测试乙");
    // 三笔都落在税款所属期 2027-06（同期发了几笔），都已封账
    for (month, pay_date) in [
        ("2027-05", "2027-06-10"),
        ("2027-06", "2027-06-25"),
        ("2027-07", "2027-07-10"),
    ] {
        f.service
            .create_period(pay(month), day(pay_date), Some(tax("2027-06")))
            .expect("新建同期的一笔");
        f.close(month, "2027-08-01 09:00:00");
    }
    let audits = f.audit_count();

    let back = f
        .service
        .create_period(pay("2027-08"), day("2027-08-10"), Some(tax("2027-05")))
        .expect_err("不能往回填");
    assert_eq!(message_of(back), backfill_message("2027-05", "2027-06"));
    assert_eq!(
        f.service.pay_periods().expect("月份清单").len(),
        3,
        "被拒时什么也不写"
    );
    assert_eq!(f.audit_count(), audits, "被拒不记日志");

    // 同一个税款所属期可以（同期的几笔，工资月份在前的都已封账）
    let same = f
        .service
        .create_period(pay("2027-08"), day("2027-08-10"), Some(tax("2027-06")))
        .expect("同期可以");
    assert_eq!(same.tax_period, tax("2027-06"));
    // 不早于已封账月份的都可以
    let later = f.create("2027-09", "2027-09-10");
    assert_eq!(later.tax_period, tax("2027-09"));
    assert_eq!(f.roster_numbers("2027-09"), ["T0001", "T0002"]);

    // 编辑中的月份不算：1 月工资表计划推迟到 3 月发（税款所属期 2027-03），2 月工资表照常 2 月 28 日发（税款所属期 2027-02）
    let g = Fixture::new("tax_period_backfill_open");
    g.on_duty("T0001", "测试甲");
    g.service
        .create_period(pay("2027-01"), day("2027-03-10"), None)
        .expect("1 月工资表");
    let february = g
        .service
        .create_period(pay("2027-02"), day("2027-02-28"), None)
        .expect("编辑中的月份不挡");
    assert_eq!(february.tax_period, tax("2027-02"));

    // 已作废的月份不算
    let h = Fixture::new("tax_period_backfill_voided");
    h.on_duty("T0001", "测试甲");
    h.service
        .create_period(pay("2027-05"), day("2027-06-10"), Some(tax("2027-06")))
        .expect("误建的月份");
    h.service
        .void_period(pay("2027-05"), "测试：误建（编造）")
        .expect("作废");
    h.service
        .create_period(pay("2027-06"), day("2027-06-25"), Some(tax("2027-05")))
        .expect("已作废的月份不挡");

    // 跨年的往回填同样拒绝
    let k = Fixture::new("tax_period_backfill_cross_year");
    k.on_duty("T0001", "测试甲");
    k.service
        .create_period(pay("2026-12"), day("2027-01-10"), None)
        .expect("12 月工资表，税款所属期 2027-01");
    k.close("2026-12", "2027-02-01 09:00:00");
    let back = k
        .service
        .create_period(pay("2027-01"), day("2027-02-10"), Some(tax("2026-12")))
        .expect_err("不能填回上一年");
    assert_eq!(message_of(back), backfill_message("2026-12", "2027-01"));
    assert_eq!(
        k.service.pay_periods().expect("月份清单").len(),
        1,
        "被拒时什么也不写"
    );
}

/// 更正过实际发放日期的已封账月份不挡新建月份——封账那一半的对称（`pay_closing.rs` 的
/// `a_closed_month_corrected_past_this_tax_period_does_not_block_closing`）。已封账的 2027-04 工资表（税款所属期 2027-04）
/// 用「更正实际发放日期」改到 2027-10-20，税款所属期变成 2027-10：之后再建 2027-09 工资表（9 月 10 日发放，税款所属期
/// 2027-09）建得出来。它的税款所属期排在更正过去的那一笔之前，累计里本来就不该有它；更正返回的说明让人"在之后的月份做
/// 不计税的补发或补扣"，之后的月份得建得出来——不然只能先把日期改回去、建完月份再改过来，提示里没有一句说可以这样做。
///
/// 只放过更正过的那一个：没更正过的已封账月份照旧拦，文字点出的是它们里最早的那个更晚的税款所属期（不是更正过去的那一期）。
/// 判定看的是有没有实际发放日期，所以更正过、税款所属期没变的月份也不挡。
#[test]
fn a_corrected_closed_month_does_not_block_a_new_month_in_an_earlier_tax_period() {
    let f = Fixture::new("tax_period_backfill_corrected");
    f.on_duty("T0001", "测试甲");
    // 4 月、8 月的工资表各自在本月 10 日发，都已封账，都还没更正过
    f.create("2027-04", "2027-04-10");
    f.close("2027-04", "2027-05-01 09:00:00");
    f.create("2027-08", "2027-08-10");
    f.close("2027-08", "2027-09-01 09:00:00");

    // 更正 4 月工资表的实际发放日期：推迟到 10 月 20 日发，税款所属期变成 2027-10，排到了 9 月工资表之后
    let correction = f
        .service
        .correct_pay_date(pay("2027-04"), day("2027-10-20"))
        .expect("更正实际发放日期");
    assert!(correction.tax_period_changed);
    assert_eq!(correction.tax_period_after, tax("2027-10"));
    assert!(
        correction
            .note
            .contains("差额在之后的月份做不计税的补发或补扣处理"),
        "{}",
        correction.note
    );
    let april = f.raw(|conn| {
        repo::pay::pay_period_by_month(conn, pay("2027-04"))
            .expect("取月份")
            .expect("月份已经建了")
    });
    assert_eq!(april.actual_pay_date, Some(day("2027-10-20")));
    assert_eq!(april.tax_period, tax("2027-10"));
    assert_eq!(april.status, PeriodStatus::Closed, "更正不解除封账");

    // 9 月工资表建得出来：税款所属期 2027-09 早于更正过去的 2027-10，不早于其余没更正过的已封账月份（2027-08）
    let september = f.create("2027-09", "2027-09-10");
    assert_eq!(september.tax_period, tax("2027-09"));
    assert_eq!(f.roster_numbers("2027-09"), ["T0001"]);
    // 日志照常记：4 月、8 月、9 月各一条，新的在前
    let created = f.audit(codes::audit::REGISTER, codes::entity::PAY_PERIOD);
    assert_eq!(created.len(), 3);
    assert_eq!(created[0].entity_id, "2027-09");
    assert_eq!(
        created[0].summary,
        "新建 2027-09 工资表：计划 2027-09-10 发放，税款所属期 2027-09，名单 1 人"
    );

    // 没更正过的 8 月工资表（税款所属期 2027-08）照旧拦：新建的月份填 2027-07 被拒，文字点出的是 2027-08、
    // 不是更正过去的 2027-10；被拒时什么也不写、不记日志
    let audits = f.audit_count();
    let back = f
        .service
        .create_period(pay("2027-10"), day("2027-10-10"), Some(tax("2027-07")))
        .expect_err("没更正过的已封账月份照样不能往回填");
    assert_eq!(message_of(back), backfill_message("2027-07", "2027-08"));
    assert_eq!(f.service.pay_periods().expect("月份清单").len(), 3);
    assert_eq!(f.audit_count(), audits, "被拒不记日志");

    // 更正过、税款所属期没变的也算更正过：8 月的实际发放日期更正到 8 月 12 日（还在 2027-08 这一期）之后，
    // 新建 2027-10 工资表填 2027-07 就建得出来了（这时已封账的月份里，税款所属期比 2027-07 晚的都更正过）
    let correction = f
        .service
        .correct_pay_date(pay("2027-08"), day("2027-08-12"))
        .expect("更正实际发放日期");
    assert!(!correction.tax_period_changed);
    let october = f
        .service
        .create_period(pay("2027-10"), day("2027-10-10"), Some(tax("2027-07")))
        .expect("更正过的月份不挡");
    assert_eq!(october.tax_period, tax("2027-07"));
}

// ---------- 取名单的规则 ----------

/// 名单是"这个月至少一天处于在岗、待岗、内退（工资口径不是不进）的人"：在岗、待岗、内退进；退休、未入职不进；
/// 当月离职、当月退休的进当月这一期；月中入职且已办入职变动的进。
#[test]
fn the_roster_takes_people_in_service_with_a_pay_policy() {
    let f = Fixture::new("roster");
    let on_duty = codes::status::ON_DUTY;
    let _jia = f.on_duty("T0001", "测试甲");
    // 乙：去年 6 月起待岗
    let yi = f.on_duty("T0002", "测试乙");
    f.status(yi, codes::status::STANDBY, "2026-06-01", StatusExtra::None);
    // 丙：去年 9 月起内退
    let bing = f.on_duty("T0003", "测试丙");
    f.status(
        bing,
        codes::status::EARLY_RETIRED,
        "2026-09-01",
        early_retire(),
    );
    // 丁：这个月 20 日退休
    let ding = f.on_duty("T0004", "测试丁");
    f.status(
        ding,
        codes::status::RETIRED,
        "2027-01-20",
        StatusExtra::None,
    );
    // 戊：这个月 10 日入职，已办入职变动
    let wu = f.employee_in(
        "T0005",
        "测试戊",
        "2027-01-10",
        codes::status::NOT_JOINED,
        None,
    );
    f.status(wu, on_duty, "2027-01-10", StatusExtra::None);
    // 己：下个月 1 日才来
    let _ji = f.employee_in(
        "T0006",
        "测试己",
        "2027-02-01",
        codes::status::NOT_JOINED,
        None,
    );
    // 庚：这个月 15 日离职
    let geng = f.on_duty("T0007", "测试庚");
    f.status(geng, codes::status::LEFT, "2027-01-15", resign());
    // 辛：上个月 15 日退休；壬：上个月 31 日离职
    let xin = f.on_duty("T0008", "测试辛");
    f.status(xin, codes::status::RETIRED, "2026-12-15", StatusExtra::None);
    let ren = f.on_duty("T0009", "测试壬");
    f.status(ren, codes::status::LEFT, "2026-12-31", resign());

    f.create("2027-01", "2027-02-10");
    assert_eq!(
        f.roster_numbers("2027-01"),
        ["T0001", "T0002", "T0003", "T0004", "T0005", "T0007"],
        "在岗、待岗、内退、当月退休、月中入职、当月离职的进；上个月已经离开的和还没来的不进"
    );
    for member in f.member_rows("2027-01") {
        assert!(member.active && member.included, "按规则带进来的人默认计发");
        assert_eq!(member.joined_by, JoinSource::Rule);
        assert!(member.off_reason.is_empty() && member.off_note.is_empty());
        assert!(member.negative_note.is_empty());
        assert!(member.agent_tax_cents.is_none());
    }

    // 下个月：退休、离职的不再进
    f.create("2027-02", "2027-03-10");
    assert_eq!(
        f.roster_numbers("2027-02"),
        ["T0001", "T0002", "T0003", "T0005"],
        "退休、离职之后的月份不进；没办入职变动的没来的不进"
    );
}

/// 名单口径：内退、待岗的人按固定月金额，在岗的按年薪制；有薪酬标准的按那一段的发法（哪怕和状态的默认口径不一样）。
#[test]
fn early_retired_people_are_taken_as_monthly_pay() {
    let f = Fixture::new("pay_method");
    // 甲：在岗、没有薪酬标准 → 年薪制
    let _jia = f.on_duty("T0001", "测试甲");
    // 乙：待岗 → 固定月金额
    let yi = f.on_duty("T0002", "测试乙");
    f.status(yi, codes::status::STANDBY, "2026-06-01", StatusExtra::None);
    // 丙：内退 → 固定月金额
    let bing = f.on_duty("T0003", "测试丙");
    f.status(
        bing,
        codes::status::EARLY_RETIRED,
        "2026-09-01",
        early_retire(),
    );
    // 丁：在岗，但有"固定月金额"的薪酬标准 → 按标准
    let ding = f.on_duty("T0004", "测试丁");
    f.standard(ding, PayMethod::Monthly, "2027-01", "5,000.00");
    // 戊：内退（WP33 起办内退会自动生成一段固定月金额的薪酬标准），现行那段被改成年薪制 → 按标准
    let wu = f.on_duty("T0005", "测试戊");
    f.status(
        wu,
        codes::status::EARLY_RETIRED,
        "2026-09-01",
        early_retire(),
    );
    let mut generated = f.raw(|conn| {
        let mut all = repo::pay::salary_standards(conn, Some(wu), false).expect("读薪酬标准");
        assert_eq!(all.len(), 1, "办内退生成了一段");
        all.remove(0)
    });
    generated.method = PayMethod::Annual;
    generated.amount_cents = yuan("120,000.00");
    f.service
        .save_salary_standard(&mut generated)
        .expect("把现行那段改成年薪制");
    // 己：在岗，"固定月金额"的标准下个月才生效 → 这个月按状态
    let ji = f.on_duty("T0006", "测试己");
    f.standard(ji, PayMethod::Monthly, "2027-02", "5,000.00");

    f.create("2027-01", "2027-02-10");
    let methods: Vec<(String, PayMethod)> = f
        .member_rows("2027-01")
        .iter()
        .map(|member| (f.employee_no_of(member.employee_id), member.pay_method))
        .collect();
    assert_eq!(
        methods,
        [
            ("T0001".to_string(), PayMethod::Annual),
            ("T0002".to_string(), PayMethod::Monthly),
            ("T0003".to_string(), PayMethod::Monthly),
            ("T0004".to_string(), PayMethod::Monthly),
            ("T0005".to_string(), PayMethod::Annual),
            ("T0006".to_string(), PayMethod::Annual),
        ]
    );
}

/// 名单带着"这个月月末所在的部门"，按部门的排序值、再按工号排；月中调了部门的，从生效的那个月起取新部门。
#[test]
fn the_roster_takes_the_month_end_department_and_sorts_by_department() {
    let f = Fixture::new("departments");
    let (dept_a, dept_b) = f.raw(|conn| {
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
        // "乙部"排在"甲部"前面
        let mut second = make("B", "测试乙部", 1);
        repo::org::insert_department(conn, &mut second, AT, BY).expect("写部门");
        let mut first = make("A", "测试甲部", 2);
        repo::org::insert_department(conn, &mut first, AT, BY).expect("写部门");
        (first.id, second.id)
    });
    let jia = f.employee_in(
        "T0001",
        "测试甲",
        "2015-07-01",
        codes::status::ON_DUTY,
        Some(dept_a),
    );
    let _yi = f.employee_in(
        "T0002",
        "测试乙",
        "2015-07-01",
        codes::status::ON_DUTY,
        Some(dept_b),
    );
    let _bing = f.employee_in(
        "T0003",
        "测试丙",
        "2015-07-01",
        codes::status::ON_DUTY,
        Some(dept_b),
    );

    f.create("2027-01", "2027-02-10");
    assert_eq!(
        f.member_order("2027-01"),
        ["T0002", "T0003", "T0001"],
        "先按部门的排序值，再按工号"
    );
    assert_eq!(
        f.member_row("2027-01", jia)
            .expect("甲在名单里")
            .department_id,
        Some(dept_a)
    );

    // 甲 2 月 5 日调到乙部：2 月的名单取新部门，1 月的还是旧部门
    f.service
        .apply_field_change(
            jia,
            codes::change_type::DEPARTMENT_CHANGE,
            day("2027-02-05"),
            "测试：调整部门（编造）",
            &FieldChange {
                department_id: Some(dept_b),
                ..FieldChange::default()
            },
        )
        .expect("调整部门");
    f.create("2027-02", "2027-03-10");
    assert_eq!(f.member_order("2027-02"), ["T0001", "T0002", "T0003"]);
    assert_eq!(
        f.member_row("2027-02", jia)
            .expect("甲在名单里")
            .department_id,
        Some(dept_b)
    );
    f.service
        .refresh_members(pay("2027-01"))
        .expect("重新取 1 月的名单");
    assert_eq!(
        f.member_row("2027-01", jia)
            .expect("甲在名单里")
            .department_id,
        Some(dept_a),
        "2 月才生效的调动不影响 1 月的月末部门"
    );
}

/// 老库里「在岗状态」的取值没有工资口径属性（属性是 `{}`，或者只有名册口径）：取名单按默认口径；
/// 挂了属性的按字典来。
#[test]
fn an_old_library_without_the_pay_attribute_gets_the_default_roster() {
    let f = Fixture::new("old_library");
    // 老库：属性只有名册口径（没有 pay），有的连名册口径都没有
    f.set_status_attrs(
        codes::status::ON_DUTY,
        r#"{"counts_as_active":true,"roster":"active"}"#,
    );
    f.set_status_attrs(codes::status::STANDBY, "{}");
    f.set_status_attrs(codes::status::EARLY_RETIRED, "{}");
    f.set_status_attrs(codes::status::RETIRED, "{}");
    f.set_status_attrs(codes::status::NOT_JOINED, "{}");
    let _jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    f.status(yi, codes::status::STANDBY, "2026-06-01", StatusExtra::None);
    let bing = f.on_duty("T0003", "测试丙");
    f.status(
        bing,
        codes::status::EARLY_RETIRED,
        "2026-09-01",
        early_retire(),
    );
    let ding = f.on_duty("T0004", "测试丁");
    f.status(
        ding,
        codes::status::RETIRED,
        "2026-12-15",
        StatusExtra::None,
    );
    let _wu = f.employee_in(
        "T0005",
        "测试戊",
        "2027-02-01",
        codes::status::NOT_JOINED,
        None,
    );

    f.create("2027-01", "2027-02-10");
    let methods: Vec<(String, PayMethod)> = f
        .member_rows("2027-01")
        .iter()
        .map(|member| (f.employee_no_of(member.employee_id), member.pay_method))
        .collect();
    assert_eq!(
        methods,
        [
            ("T0001".to_string(), PayMethod::Annual),
            ("T0002".to_string(), PayMethod::Monthly),
            ("T0003".to_string(), PayMethod::Monthly),
        ],
        "没有工资口径属性时按默认口径：在岗年薪制，待岗、内退固定月金额，退休、未入职不进"
    );

    // 挂了属性就按字典来：在岗改成"固定月金额"、待岗改成"不进工资表"
    f.set_status_attrs(
        codes::status::ON_DUTY,
        r#"{"counts_as_active":true,"roster":"active","pay":"monthly"}"#,
    );
    f.set_status_attrs(
        codes::status::STANDBY,
        r#"{"counts_as_active":true,"roster":"active","pay":"excluded"}"#,
    );
    f.create("2027-02", "2027-03-10");
    let methods: Vec<(String, PayMethod)> = f
        .member_rows("2027-02")
        .iter()
        .map(|member| (f.employee_no_of(member.employee_id), member.pay_method))
        .collect();
    assert_eq!(
        methods,
        [
            ("T0001".to_string(), PayMethod::Monthly),
            ("T0003".to_string(), PayMethod::Monthly),
        ],
        "字典上的工资口径优先于默认口径"
    );
}

/// 履历里有升级前的"职务调整"（不带状态）的人，这个月离职：离职之前的日子还是"在岗"，要进当月的名单
/// （服务分册 5.1"离职当月进、折算"）。不带状态的变动不能把之后的状态倒灌到它之前的日子上去。
#[test]
fn a_person_with_old_history_who_leaves_this_month_still_enters_this_months_roster() {
    let f = Fixture::new("old_history_leave");
    let jia = f.on_duty("T0001", "测试甲");
    f.old_position_change(jia, "2026-06-01");
    f.status(jia, codes::status::LEFT, "2027-01-20", resign());
    // 对照：没有旧履历的乙，同样这个月 20 日离职
    let yi = f.on_duty("T0002", "测试乙");
    f.status(yi, codes::status::LEFT, "2027-01-20", resign());

    f.create("2027-01", "2027-02-10");
    assert_eq!(
        f.roster_numbers("2027-01"),
        ["T0001", "T0002"],
        "当月离职的人进当月的名单，有没有旧履历都一样"
    );
    for member in f.member_rows("2027-01") {
        assert_eq!(
            member.pay_method,
            PayMethod::Annual,
            "离职之前的日子还是在岗"
        );
    }
    let diff = f.service.member_diff(pay("2027-01")).expect("名单差异");
    assert!(
        diff_row(&diff.paid_not_in_roster, "T0001")
            .explanation
            .contains("当月离职"),
        "{}",
        diff_row(&diff.paid_not_in_roster, "T0001").explanation
    );
    assert!(diff.unexplained.is_empty(), "{:?}", diff.unexplained);

    // 下个月两个人都不在名单里
    f.create("2027-02", "2027-03-10");
    assert!(f.roster_numbers("2027-02").is_empty());
}

/// 预先登记、下个月才生效的变动（退休、待岗、内退）：档案上现在的状态已经是变动后的了，可这个月的人还在岗——
/// 本月的名单和名单口径都不受影响，名单差异里也说得清；下个月才按新的状态来。
#[test]
fn a_change_registered_in_advance_for_next_month_does_not_touch_this_months_roster() {
    let f = Fixture::new("advance_change");
    // 甲：预先登记下月 5 日退休
    let jia = f.on_duty("T0001", "测试甲");
    f.old_position_change(jia, "2026-06-01");
    f.status(jia, codes::status::RETIRED, "2027-02-05", StatusExtra::None);
    // 乙：预先登记下月 1 日起待岗
    let yi = f.on_duty("T0002", "测试乙");
    f.old_position_change(yi, "2026-06-01");
    f.status(yi, codes::status::STANDBY, "2027-02-01", StatusExtra::None);
    // 丙：预先登记下月 10 日起内退
    let bing = f.on_duty("T0003", "测试丙");
    f.old_position_change(bing, "2026-06-01");
    f.status(
        bing,
        codes::status::EARLY_RETIRED,
        "2027-02-10",
        early_retire(),
    );
    // 档案上现在的状态已经是变动后的了
    assert_eq!(
        f.service
            .employee(jia)
            .expect("读档案")
            .expect("档案在")
            .input
            .employment_status,
        codes::status::RETIRED
    );

    f.create("2027-01", "2027-02-10");
    assert_eq!(
        f.roster_numbers("2027-01"),
        ["T0001", "T0002", "T0003"],
        "这个月三个人都还在岗，都进名单"
    );
    for member in f.member_rows("2027-01") {
        assert_eq!(
            member.pay_method,
            PayMethod::Annual,
            "这个月还是在岗，按年薪制"
        );
    }
    let diff = f.service.member_diff(pay("2027-01")).expect("名单差异");
    assert!(diff.unexplained.is_empty(), "{:?}", diff.unexplained);
    let listed: Vec<&str> = diff
        .paid_not_in_roster
        .iter()
        .map(|row| row.employee_no.as_str())
        .collect();
    assert_eq!(listed, ["T0001", "T0003"], "乙是待岗，本来就在在职名册里");
    let row = diff_row(&diff.paid_not_in_roster, "T0001");
    assert!(
        row.explanation.contains("2027-02-05") && row.explanation.contains("本月还在岗"),
        "{}",
        row.explanation
    );
    let row = diff_row(&diff.paid_not_in_roster, "T0003");
    assert!(
        row.explanation.contains("2027-02-10") && row.explanation.contains("本月还在岗"),
        "{}",
        row.explanation
    );

    // 下个月：甲 1～4 日还在职，进名单、按年薪制；乙待岗、丙内退，按固定月金额
    f.create("2027-02", "2027-03-10");
    let methods: Vec<(String, PayMethod)> = f
        .member_rows("2027-02")
        .iter()
        .map(|member| (f.employee_no_of(member.employee_id), member.pay_method))
        .collect();
    assert_eq!(
        methods,
        [
            ("T0001".to_string(), PayMethod::Annual),
            ("T0002".to_string(), PayMethod::Monthly),
            ("T0003".to_string(), PayMethod::Monthly),
        ]
    );
}

// ---------- 计发开关 ----------

/// 关掉计发必须选「不计发原因」里启用的取值；不改档案里的状态；记日志；保存后自动重算；恢复时原因清空。
#[test]
fn switching_off_included_requires_a_reason_and_leaves_the_status_alone() {
    let f = Fixture::new("included");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.standard(yi, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let jia_member = f.member_row("2027-01", jia).expect("甲在名单里").id;
    let yi_member = f.member_row("2027-01", yi).expect("乙在名单里").id;
    let month = pay("2027-01");

    // 原因空着、不在字典里、已经停用：都被拒，什么都不写
    f.disable_off_reason(OFF_LONG_SICK);
    let before = f.audit_count();
    let empty = f
        .service
        .set_included(month, jia, false, "", "")
        .expect_err("原因必选");
    assert_eq!(message_of(empty), "关掉本月计发要选原因");
    let unknown = f
        .service
        .set_included(month, jia, false, "not_a_reason", "")
        .expect_err("原因要在字典里");
    assert_eq!(
        message_of(unknown),
        "「not_a_reason」不在不计发原因里，请重新选择"
    );
    let disabled = f
        .service
        .set_included(month, jia, false, OFF_LONG_SICK, "")
        .expect_err("停用的取值不能选");
    assert_eq!(
        message_of(disabled),
        "不计发原因「长期病假」已经停用，请重新选择"
    );
    assert_eq!(f.audit_count(), before, "被拒时不记日志");
    assert!(f.member_row("2027-01", jia).expect("甲在名单里").included);
    // 不在名单里的人
    let bing = f.on_duty("T0003", "测试丙");
    let outside = f
        .service
        .set_included(month, bing, false, OFF_SECONDMENT, "")
        .expect_err("不在名单里");
    assert_eq!(message_of(outside), "测试丙（T0003）不在 2027-01 的名单里");

    // 关掉：原因的编码存进名单行，说明两头的空白去掉
    f.service
        .set_included(
            month,
            jia,
            false,
            OFF_SECONDMENT,
            " 借调到上级单位（编造） ",
        )
        .expect("关掉计发");
    let row = f.member_row("2027-01", jia).expect("甲在名单里");
    assert!(!row.included);
    assert_eq!(row.off_reason, OFF_SECONDMENT);
    assert_eq!(row.off_note, "借调到上级单位（编造）");
    assert!(row.active, "关掉计发不移出名单");
    assert_eq!(
        f.service
            .employee(jia)
            .expect("读档案")
            .expect("档案在")
            .input
            .employment_status,
        codes::status::ON_DUTY,
        "关掉计发不改档案里的状态"
    );
    let logs = f.audit(codes::audit::MODIFY, codes::entity::PAY_MEMBER);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].entity_id, "2027-01:T0001");
    assert_eq!(logs[0].actor, BY);
    assert_eq!(
        logs[0].summary,
        "2027-01 测试甲（T0001）本月不计发（借调）；说明：借调到上级单位（编造）"
    );
    assert!(
        !logs[0].summary.contains("870") && !logs[0].summary.contains("600"),
        "日志里不写金额"
    );

    // 保存后自动重算：不计发的人公式格写空（留着空格，不留上一次的旧数），别人照常算
    assert_eq!(
        f.cell(jia_member, pay_item::FIXED_WAGE),
        Some((None, EntryOrigin::Calculated)),
        "不计发的人公式格是空的"
    );
    assert_eq!(
        f.cell(yi_member, pay_item::FIXED_WAGE),
        Some((Some(yuan("6,000.00")), EntryOrigin::Calculated)),
        "乙：180,000.00 × 0.40 ÷ 12"
    );
    let periods = f.service.pay_periods().expect("月份清单");
    assert_eq!(periods.len(), 1);
    assert!(
        periods[0].calculated_at.is_some(),
        "改了计发开关之后自动重算"
    );
    assert_eq!(periods[0].member_count, 2, "名单人数含不计发的");

    // 恢复：原因和说明清空，公式格回来；恢复时原因参数被忽略
    f.service
        .set_included(month, jia, true, OFF_LONG_SICK, "忽略这段说明")
        .expect("恢复计发");
    let row = f.member_row("2027-01", jia).expect("甲在名单里");
    assert!(row.included);
    assert!(row.off_reason.is_empty() && row.off_note.is_empty());
    assert_eq!(
        f.cell(jia_member, pay_item::FIXED_WAGE),
        Some((Some(yuan("6,000.00")), EntryOrigin::Calculated))
    );
    let logs = f.audit(codes::audit::MODIFY, codes::entity::PAY_MEMBER);
    assert_eq!(logs.len(), 2);
    assert_eq!(logs[0].summary, "2027-01 测试甲（T0001）恢复本月计发");
}

// ---------- 重新取名单 ----------

/// 重新取名单保留已关掉的开关；移出的人只是置成"不在名单里"，行和手工项都在；回来的人开关还是关着的；
/// 手工加入的人不会因为规则里没有他而被移出。
#[test]
fn refreshing_the_roster_keeps_switched_off_members_and_never_deletes() {
    let f = Fixture::new("refresh");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    let ding = f.on_duty("T0004", "测试丁");
    for employee in [jia, yi, ding] {
        f.standard(employee, PayMethod::Annual, "2026-01", "180,000.00");
    }
    // 丙：这个月 5 日来上班，建月份的时候还没办入职变动
    let bing = f.employee_in(
        "T0003",
        "测试丙",
        "2027-01-05",
        codes::status::NOT_JOINED,
        None,
    );
    f.create("2027-01", "2027-02-10");
    assert_eq!(f.roster_numbers("2027-01"), ["T0001", "T0002", "T0004"]);
    let month = pay("2027-01");
    f.service
        .set_included(month, jia, false, OFF_SECONDMENT, "")
        .expect("关掉甲");
    f.service
        .set_included(month, yi, false, OFF_LONG_SICK, "")
        .expect("关掉乙");
    let yi_member = f.member_row("2027-01", yi).expect("乙在名单里").id;
    f.manual(yi_member, pay_item::ATTENDANCE_DEDUCTION, "100.00");
    // 乙其实上个月 31 日就走了（离职登记得晚）
    f.status(yi, codes::status::LEFT, "2026-12-31", resign());
    // 丙办了入职
    f.status(
        bing,
        codes::status::ON_DUTY,
        "2027-01-05",
        StatusExtra::None,
    );
    // 戊：上个月退休的人，手工加进来发一笔补贴
    let wu = f.on_duty("T0005", "测试戊");
    f.status(wu, codes::status::RETIRED, "2026-12-15", StatusExtra::None);
    f.standard(wu, PayMethod::Monthly, "2026-01", "3,000.00");

    // 第一次：丙进来，乙出去，甲的开关保留
    let first = f.service.refresh_members(month).expect("重新取名单");
    assert_eq!(numbers(&first.added), ["T0003"]);
    assert_eq!(numbers(&first.removed), ["T0002"]);
    assert!(first.reactivated.is_empty());
    assert_eq!(first.kept_off, 1, "甲的开关还是关着的");
    assert_eq!(first.deactivated, 1);
    let yi_row = f.member_row("2027-01", yi).expect("乙的行还在，没有删除");
    assert!(!yi_row.active);
    assert!(!yi_row.included && yi_row.off_reason == OFF_LONG_SICK);
    assert!(
        f.cell(yi_member, pay_item::ATTENDANCE_DEDUCTION).is_some(),
        "移出的人手工项还在"
    );
    let jia_row = f.member_row("2027-01", jia).expect("甲在名单里");
    assert!(jia_row.active && !jia_row.included && jia_row.off_reason == OFF_SECONDMENT);
    let bing_row = f.member_row("2027-01", bing).expect("丙进了名单");
    assert!(bing_row.active && bing_row.included && bing_row.joined_by == JoinSource::Rule);
    assert_eq!(
        f.audit(codes::audit::MODIFY, codes::entity::PAY_PERIOD)[0].summary,
        "重新取名单 2027-01：新增 1 人、移出 1 人、重新进入 0 人；已关掉的计发开关 1 个保留"
    );
    assert!(
        f.service.pay_periods().expect("月份清单")[0]
            .calculated_at
            .is_some(),
        "重新取名单之后自动重算"
    );

    // 乙这个月 20 日又回来了（复职）：重新进入名单，开关还是关着的
    f.status(
        yi,
        codes::status::ON_DUTY,
        "2027-01-20",
        StatusExtra::Rehire {
            fields: FieldChange::default(),
        },
    );
    let second = f.service.refresh_members(month).expect("重新取名单");
    assert!(second.added.is_empty() && second.removed.is_empty());
    assert_eq!(numbers(&second.reactivated), ["T0002"]);
    assert_eq!(second.kept_off, 2, "甲、乙的开关都保留");
    let yi_row = f.member_row("2027-01", yi).expect("乙回来了");
    assert!(yi_row.active);
    assert!(
        !yi_row.included && yi_row.off_reason == OFF_LONG_SICK,
        "回来的人开关保留"
    );
    assert_eq!(yi_row.id, yi_member, "还是原来那一行");

    // 手工加入的戊：规则里没有他，重新取名单也不会被移出
    f.service.add_member(month, wu).expect("手工加入戊");
    let third = f.service.refresh_members(month).expect("重新取名单");
    assert!(third.added.is_empty() && third.removed.is_empty() && third.reactivated.is_empty());
    let wu_row = f.member_row("2027-01", wu).expect("戊在名单里");
    assert!(wu_row.active && wu_row.joined_by == JoinSource::Manual);
}

/// 已封账的月份不能重取、改开关、加人、移出、改说明，提示是那句固定的；已作废的月份另一种提示；什么都不写。
#[test]
fn a_closed_period_cannot_be_refreshed_or_edited() {
    let f = Fixture::new("locked");
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    f.create("2027-01", "2027-02-10");
    f.create("2027-02", "2027-03-10");
    f.close("2027-01", "2027-02-10 15:30:00");
    let january = pay("2027-01");
    let fixed = "2027-01 已于2027-02-10封账，更正请在之后的月份做补发或补扣";
    let before = f.audit_count();

    assert_eq!(
        message_of(
            f.service
                .refresh_members(january)
                .expect_err("已封账不能重取")
        ),
        fixed
    );
    assert_eq!(
        message_of(
            f.service
                .set_included(january, jia, false, OFF_SECONDMENT, "")
                .expect_err("已封账不能改开关")
        ),
        fixed
    );
    assert_eq!(
        message_of(
            f.service
                .add_member(january, yi)
                .expect_err("已封账不能加人")
        ),
        fixed
    );
    assert_eq!(
        message_of(
            f.service
                .remove_member(january, jia, "测试：移出（编造）")
                .expect_err("已封账不能移出")
        ),
        fixed
    );
    assert_eq!(
        message_of(
            f.service
                .set_negative_note(january, jia, "测试：说明（编造）")
                .expect_err("已封账不能改说明")
        ),
        fixed
    );
    assert_eq!(
        message_of(
            f.service
                .void_period(january, "测试：误建（编造）")
                .expect_err("已封账不能作废")
        ),
        "已封账的月份不能作废"
    );
    assert_eq!(f.audit_count(), before, "被拒时不记日志");
    assert_eq!(
        f.roster_numbers("2027-01"),
        ["T0001", "T0002"],
        "名单没有变"
    );
    assert!(f.member_row("2027-01", jia).expect("甲在名单里").included);

    // 编辑中的月份照常
    f.service
        .refresh_members(pay("2027-02"))
        .expect("编辑中的月份可以重取");

    // 已作废的月份：另一种提示
    f.service
        .void_period(pay("2027-02"), "测试：误建（编造）")
        .expect("作废");
    assert_eq!(
        message_of(
            f.service
                .refresh_members(pay("2027-02"))
                .expect_err("已作废不能重取")
        ),
        "2027-02 的工资表已作废，不能再修改"
    );
}

// ---------- 手工加入与移出 ----------

/// 手工加入的人 `joined_by = manual`、计发、有日志；已在名单里的、不存在的、按状态不进又没有薪酬标准的都加不进来；
/// 移出过的旧行拿回来接着用。
#[test]
fn add_member_takes_people_the_rule_leaves_out_and_logs_it() {
    let f = Fixture::new("add_member");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    f.standard(yi, PayMethod::Monthly, "2026-01", "3,000.00");
    f.status(yi, codes::status::RETIRED, "2026-12-15", StatusExtra::None);
    let bing = f.employee_in(
        "T0003",
        "测试丙",
        "2027-02-01",
        codes::status::NOT_JOINED,
        None,
    );
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");

    let inside = f.service.add_member(month, jia).expect_err("已在名单里");
    assert_eq!(message_of(inside), "测试甲（T0001）已经在 2027-01 的名单里");
    let missing = f
        .service
        .add_member(month, EmployeeId(9_999))
        .expect_err("没有这个人");
    assert_eq!(message_of(missing), "这名员工不存在，或者已经被作废");
    let excluded = f
        .service
        .add_member(month, bing)
        .expect_err("按状态不进、又没有薪酬标准");
    assert_eq!(
        message_of(excluded),
        "这个人按状态不进工资表，也没有现行有效的薪酬标准；确实要发请先到薪酬标准里登记"
    );
    assert_eq!(f.member_rows("2027-01").len(), 1, "被拒时什么都不写");

    // 乙：上个月退休的，有"固定月金额"的薪酬标准 → 加进来，按标准的发法
    f.service.add_member(month, yi).expect("手工加入乙");
    let row = f.member_row("2027-01", yi).expect("乙在名单里");
    assert!(row.active && row.included);
    assert_eq!(row.joined_by, JoinSource::Manual);
    assert_eq!(row.pay_method, PayMethod::Monthly);
    let logs = f.audit(codes::audit::REGISTER, codes::entity::PAY_MEMBER);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].entity_id, "2027-01:T0002");
    assert_eq!(logs[0].summary, "2027-01 手工加入 测试乙（T0002）");
    assert!(
        f.service.pay_periods().expect("月份清单")[0]
            .calculated_at
            .is_some(),
        "手工加入之后自动重算"
    );

    // 移出之后再加回来：还是原来那一行，计发、原因清空
    f.service
        .set_included(month, yi, false, OFF_SECONDMENT, "")
        .expect("关掉乙");
    f.service
        .remove_member(month, yi, "测试：移出（编造）")
        .expect("移出乙");
    f.service.add_member(month, yi).expect("再加回来");
    let again = f.member_row("2027-01", yi).expect("乙在名单里");
    assert_eq!(again.id, row.id, "拿回原来那一行");
    assert!(again.active && again.included && again.joined_by == JoinSource::Manual);
    assert!(again.off_reason.is_empty() && again.off_note.is_empty());
}

/// `remove_member` 只对手工加入的行：置 `active = 0` 不删除、手工项还在、要原因、有日志；按规则进名单的人移出被拒，
/// 提示去关掉计发；移出后再"重新取名单"不会被带回来，规则里以后有了才重新激活。
#[test]
fn remove_member_only_removes_manually_joined_rows_and_needs_a_reason() {
    let f = Fixture::new("remove_member");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    // 乙：下个月 5 日才正式入职（这个月按规则不进），有"固定月金额"的薪酬标准
    let yi = f.employee_in(
        "T0002",
        "测试乙",
        "2027-01-05",
        codes::status::NOT_JOINED,
        None,
    );
    f.standard(yi, PayMethod::Monthly, "2026-01", "3,000.00");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");

    let by_rule = f
        .service
        .remove_member(month, jia, "测试：不该发（编造）")
        .expect_err("按规则进名单的不能手工移出");
    assert_eq!(
        message_of(by_rule),
        "测试甲 是按规则进名单的，不能手工移出；这个月确实不该发，请关掉本月计发并选原因"
    );
    let outside = f
        .service
        .remove_member(month, yi, "测试：不该发（编造）")
        .expect_err("不在名单里");
    assert_eq!(message_of(outside), "测试乙（T0002）不在 2027-01 的名单里");

    f.service.add_member(month, yi).expect("手工加入乙");
    let row = f.member_row("2027-01", yi).expect("乙在名单里");
    let empty = f
        .service
        .remove_member(month, yi, "  ")
        .expect_err("原因必填");
    assert_eq!(message_of(empty), "移出名单要填写原因，原因会记进操作日志");
    f.manual(row.id, pay_item::VILLAGE_ALLOWANCE, "300.00");

    f.service
        .remove_member(month, yi, " 测试：不该发（编造） ")
        .expect("移出乙");
    let removed = f.member_row("2027-01", yi).expect("行还在，没有删除");
    assert_eq!(removed.id, row.id);
    assert!(!removed.active);
    assert!(
        f.cell(row.id, pay_item::VILLAGE_ALLOWANCE).is_some(),
        "移出的人手工项还在"
    );
    let logs = f.audit(codes::audit::VOID, codes::entity::PAY_MEMBER);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].entity_id, "2027-01:T0002");
    assert_eq!(
        logs[0].summary,
        "2027-01 把手工加入的 测试乙（T0002）移出名单；原因：测试：不该发（编造）"
    );

    // 重新取名单：规则里没有他，不会被带回来
    let refresh = f.service.refresh_members(month).expect("重新取名单");
    assert!(refresh.reactivated.is_empty() && refresh.added.is_empty());
    assert!(!f.member_row("2027-01", yi).expect("行还在").active);

    // 补办了这个月 5 日的入职变动，规则里有了：重新取名单把他重新激活，加入方式还是"手工加入"
    f.status(yi, codes::status::ON_DUTY, "2027-01-05", StatusExtra::None);
    let refresh = f.service.refresh_members(month).expect("重新取名单");
    assert_eq!(numbers(&refresh.reactivated), ["T0002"]);
    assert!(refresh.added.is_empty() && refresh.removed.is_empty());
    let back = f.member_row("2027-01", yi).expect("行还在");
    assert_eq!(back.id, row.id);
    assert!(back.active && back.included);
    assert_eq!(back.joined_by, JoinSource::Manual);
}

// ---------- 名单差异 ----------

/// `member_diff` 的每一处差异都能被原因解释：借调出去的人 = 不计发 + 原因；内退、当月离职、手工加入各有解释；
/// 没刷新的、当月不在职的、状态不进的各有说明；`unexplained` 只收真解释不了的。
#[test]
fn every_difference_in_member_diff_is_explained() {
    let f = Fixture::new("diff");
    // 甲：在岗，计发
    let _jia = f.on_duty("T0001", "测试甲");
    // 乙：在岗，借调出去，关掉计发
    let yi = f.on_duty("T0002", "测试乙");
    // 丙：这个月 10 日起内退（按规则进名单，固定月金额）
    let bing = f.on_duty("T0003", "测试丙");
    f.status(
        bing,
        codes::status::EARLY_RETIRED,
        "2027-01-10",
        early_retire(),
    );
    // 丁：这个月 20 日离职（按规则进当月的名单）
    let ding = f.on_duty("T0004", "测试丁");
    f.status(ding, codes::status::LEFT, "2027-01-20", resign());
    // 戊：下个月才来
    let _wu = f.employee_in(
        "T0005",
        "测试戊",
        "2027-02-01",
        codes::status::NOT_JOINED,
        None,
    );
    // 己：这个月 5 日来上班，建月份的时候还没办入职变动
    let ji = f.employee_in(
        "T0006",
        "测试己",
        "2027-01-05",
        codes::status::NOT_JOINED,
        None,
    );
    // 辛：档案上是在岗，却有一条上个月 31 日的离职记录（没办状态变动）
    let xin = f.on_duty("T0008", "测试辛");
    f.raw(|conn| {
        repo::records::insert_departure(
            conn,
            &mut hr_domain::model::Departure {
                id: hr_domain::model::RecordId(0),
                employee_id: xin,
                leave_date: day("2026-12-31"),
                reason: LEAVE_RESIGN.to_string(),
                severance_note: String::new(),
                severance_amount_cents: None,
                voided: false,
            },
            AT,
            BY,
        )
        .expect("写离职记录");
    });
    // 壬：上个月退休的，有"固定月金额"的薪酬标准 → 手工加进来
    let ren = f.on_duty("T0009", "测试壬");
    f.status(ren, codes::status::RETIRED, "2026-12-15", StatusExtra::None);
    f.standard(ren, PayMethod::Monthly, "2026-01", "3,000.00");
    // 癸：建月份的时候在岗、计发；之后补办了上个月 31 日的离职
    let gui = f.on_duty("T0010", "测试癸");
    // 丑：这个月 5 日起算在职，入职变动 2 月 1 日才生效
    let chou = f.employee_in(
        "T0011",
        "测试丑",
        "2027-01-05",
        codes::status::NOT_JOINED,
        None,
    );
    f.status(
        chou,
        codes::status::ON_DUTY,
        "2027-02-01",
        StatusExtra::None,
    );
    // 卯：和丑一样这个月不进名单，手工加进来又移出了
    let mao = f.employee_in(
        "T0012",
        "测试卯",
        "2027-01-05",
        codes::status::NOT_JOINED,
        None,
    );
    f.standard(mao, PayMethod::Monthly, "2026-01", "3,000.00");

    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");
    f.service
        .set_included(month, yi, false, OFF_SECONDMENT, "")
        .expect("关掉乙");
    f.status(ji, codes::status::ON_DUTY, "2027-01-05", StatusExtra::None);
    f.status(mao, codes::status::ON_DUTY, "2027-02-01", StatusExtra::None);
    f.service.add_member(month, ren).expect("手工加入壬");
    f.service.add_member(month, mao).expect("手工加入卯");
    f.service
        .remove_member(month, mao, "测试：不该发（编造）")
        .expect("移出卯");
    f.status(gui, codes::status::LEFT, "2026-12-31", resign());

    let diff = f.service.member_diff(month).expect("名单差异");
    assert_eq!(diff.month, month);

    // 名册里有、没计发
    let not_paid = &diff.in_roster_not_paid;
    let listed: Vec<&str> = not_paid
        .iter()
        .map(|row| row.employee_no.as_str())
        .collect();
    assert_eq!(
        listed,
        ["T0002", "T0006", "T0008", "T0011", "T0012"],
        "甲计发、戊不在在职名册里，都不出现"
    );
    let row = diff_row(not_paid, "T0002");
    assert_eq!(row.explanation, "借调");
    assert_eq!(row.name, "测试乙");
    assert_eq!(row.status, "在岗");
    assert_eq!(
        diff_row(not_paid, "T0006").explanation,
        "按档案应当在名单里，但名单里还没有他：请点「重新取名单」"
    );
    assert_eq!(
        diff_row(not_paid, "T0008").explanation,
        "当月不在职（离职日期 2026-12-31）"
    );
    assert_eq!(
        diff_row(not_paid, "T0011").explanation,
        "当月在职的日子状态是「未正式入职」，不进工资表"
    );
    assert_eq!(
        diff_row(not_paid, "T0012").explanation,
        "手工加入后又移出了名单（原因记在操作日志里）"
    );

    // 计发了、不在在职名册里
    let not_in_roster = &diff.paid_not_in_roster;
    let listed: Vec<&str> = not_in_roster
        .iter()
        .map(|row| row.employee_no.as_str())
        .collect();
    assert_eq!(listed, ["T0003", "T0004", "T0009"]);
    assert_eq!(
        diff_row(not_in_roster, "T0003").explanation,
        "内退（固定月金额）"
    );
    assert_eq!(diff_row(not_in_roster, "T0003").status, "内退");
    assert_eq!(diff_row(not_in_roster, "T0004").explanation, "当月离职");
    assert_eq!(diff_row(not_in_roster, "T0009").explanation, "手工加入");

    // 真解释不了的：癸在计发，档案却是上个月就离职了
    let listed: Vec<&str> = diff
        .unexplained
        .iter()
        .map(|row| row.employee_no.as_str())
        .collect();
    assert_eq!(listed, ["T0010"]);
    let row = diff_row(&diff.unexplained, "T0010");
    assert!(
        row.explanation.contains("说不清为什么在计发"),
        "{}",
        row.explanation
    );
    assert!(row.explanation.contains("离职"), "{}", row.explanation);
}

// ---------- 作废月份 ----------

/// 作废要原因；作废后名单、手工项都还在；同一个月不能再建；下一个月份的预填是它下一个月，照着预填建能成功。
#[test]
fn voiding_a_period_keeps_its_rows_and_the_month_cannot_be_rebuilt() {
    let f = Fixture::new("void");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    let _yi = f.on_duty("T0002", "测试乙");
    f.create("2027-01", "2027-02-10");
    f.create("2027-02", "2027-03-10");
    let jia_member = f.member_row("2027-01", jia).expect("甲在名单里").id;
    f.manual(jia_member, pay_item::VILLAGE_ALLOWANCE, "300.00");
    let month = pay("2027-01");

    let empty = f.service.void_period(month, "  ").expect_err("原因必填");
    assert_eq!(message_of(empty), "作废月份要填写原因，原因会记进操作日志");
    assert_eq!(
        f.audit(codes::audit::VOID, codes::entity::PAY_PERIOD).len(),
        0
    );

    f.service
        .void_period(month, " 测试：误建（编造） ")
        .expect("作废");
    let periods = f.service.pay_periods().expect("月份清单");
    assert_eq!(periods.len(), 2, "作废的月份还在清单里");
    assert_eq!(periods[0].month, pay("2027-02"), "新的在前");
    assert_eq!(periods[0].status, PeriodStatus::Open);
    let voided = &periods[1];
    assert_eq!(voided.month, month);
    assert_eq!(voided.status, PeriodStatus::Voided);
    assert_eq!(voided.void_reason, "测试：误建（编造）");
    assert_eq!(voided.voided_by, BY);
    assert!(!voided.voided_at.is_empty());
    assert_eq!(voided.member_count, 2, "名单还在");
    assert_eq!(
        f.roster_numbers("2027-01"),
        ["T0001", "T0002"],
        "名单行都还在"
    );
    assert!(
        f.cell(jia_member, pay_item::VILLAGE_ALLOWANCE).is_some(),
        "手工项还在"
    );
    let logs = f.audit(codes::audit::VOID, codes::entity::PAY_PERIOD);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].entity_id, "2027-01");
    assert_eq!(
        logs[0].summary,
        "作废 2027-01 工资表（2 人）；原因：测试：误建（编造）"
    );
    // 再作废一次
    let again = f
        .service
        .void_period(month, "测试：再作废（编造）")
        .expect_err("已经作废");
    assert_eq!(message_of(again), "这个月份已经作废");

    // 下一个月份的预填：最后一个月份（2 月）的下一个月
    let defaults = f.service.next_period_defaults().expect("预填值");
    assert_eq!(defaults.month, pay("2027-03"));
    f.service
        .create_period(defaults.month, day("2027-04-10"), defaults.tax_period)
        .expect("照着预填的月份建得成");
}

/// 最新月份刚作废：预填的仍是它下一个月（不是那个作废月份），照着预填值保存能建成功（总纲第 2 轮修订）。
#[test]
fn defaults_after_voiding_the_latest_month_point_past_the_voided_month() {
    let f = Fixture::new("void_defaults");
    f.on_duty("T0001", "测试甲");
    f.rule(keys::PAY_DAY, "2026-01", "15");
    f.rule(keys::PAY_MONTH_LAG, "2026-01", "0");
    f.create("2027-01", "2027-01-15");
    assert_eq!(
        f.service.next_period_defaults().expect("预填值").month,
        pay("2027-02")
    );

    f.service
        .void_period(pay("2027-01"), "测试：误建（编造）")
        .expect("作废最新的月份");
    let defaults = f.service.next_period_defaults().expect("预填值");
    assert_eq!(
        defaults,
        PeriodDefaults {
            month: pay("2027-02"),
            pay_date: Some(day("2027-02-15")),
            tax_period: Some(tax("2027-02")),
        }
    );
    let created = f
        .service
        .create_period(
            defaults.month,
            defaults.pay_date.expect("有日期"),
            defaults.tax_period,
        )
        .expect("照着预填值保存能建成功");
    assert_eq!(created.month, pay("2027-02"));
}

// ---------- 新建月份的预填值 ----------

/// 下一个月份是最后一个月（含已作废）的下一个月，库里一个月份都没有时是"今天"所在的月；发薪日带出计划发放日期和
/// 税款所属期（15 日、次月发；31 日在二月就是月末）；没设发薪日时都是空；只设了一条时报错、文字来自领域层；不写库。
#[test]
fn next_period_defaults_fill_the_next_month_pay_date_and_tax_period() {
    let f = Fixture::new("defaults");
    let today_month = PayMonth::of(clock::today());

    // 一个月份都没有、没设发薪日：月份是"今天"所在的月，日期和税款所属期都是空
    let defaults = f.service.next_period_defaults().expect("预填值");
    assert_eq!(
        defaults,
        PeriodDefaults {
            month: today_month,
            pay_date: None,
            tax_period: None,
        }
    );
    let audits = f.audit_count();
    assert!(f.service.pay_periods().expect("月份清单").is_empty());

    // 只设了一条：报错，文字是领域层的
    f.rule(keys::PAY_MONTH_LAG, "2026-01", "1");
    let half = f
        .service
        .next_period_defaults()
        .expect_err("发薪日的两项要一起设置");
    assert_eq!(
        message_of(half),
        format!(
            "「{}」和「{}」要一起设置，请到工资规则里填入并核对",
            pay_rule::spec(keys::PAY_DAY).expect("登记过").label,
            pay_rule::spec(keys::PAY_MONTH_LAG).expect("登记过").label
        )
    );

    // 两项都有了（15 日、次月发）：日期和税款所属期照它带出
    f.rule(keys::PAY_DAY, "2026-01", "15");
    let next = today_month.next().expect("下一个月");
    let fifteenth = add_days(next.first_day().expect("月初"), 14).expect("15 日");
    assert_eq!(
        f.service.next_period_defaults().expect("预填值"),
        PeriodDefaults {
            month: today_month,
            pay_date: Some(fifteenth),
            tax_period: Some(TaxPeriod::of(fifteenth)),
        }
    );
    // 只读：没有多出月份，也没有记日志
    assert!(f.service.pay_periods().expect("月份清单").is_empty());
    assert_eq!(f.audit_count(), audits);

    // 库里有月份：下一个月份是最后一个月的下一个月；31 日在二月自然就是月末
    let g = Fixture::new("defaults_after");
    g.raw_period("2026-12");
    g.raw_period("2027-01");
    g.rule(keys::PAY_DAY, "2026-01", "31");
    g.rule(keys::PAY_MONTH_LAG, "2026-01", "0");
    assert_eq!(
        g.service.next_period_defaults().expect("预填值"),
        PeriodDefaults {
            month: pay("2027-02"),
            pay_date: Some(day("2027-02-28")),
            tax_period: Some(tax("2027-02")),
        }
    );
    g.raw_period("2027-02");
    // 发薪日从 3 月起改成 15 日、次月发
    g.rule(keys::PAY_DAY, "2027-03", "15");
    g.rule(keys::PAY_MONTH_LAG, "2027-03", "1");
    assert_eq!(
        g.service.next_period_defaults().expect("预填值"),
        PeriodDefaults {
            month: pay("2027-03"),
            pay_date: Some(day("2027-04-15")),
            tax_period: Some(tax("2027-04")),
        }
    );
    // 作废 3 月起的那一版日期：回到 31 日、当月发
    g.void_rule(keys::PAY_DAY, "2027-03");
    g.void_rule(keys::PAY_MONTH_LAG, "2027-03");
    assert_eq!(
        g.service.next_period_defaults().expect("预填值").pay_date,
        Some(day("2027-03-31"))
    );
}

// ---------- 实发为负的处理说明 ----------

/// 说明非空；只写名单行，不重算；不在名单里的人被拒；有日志。
#[test]
fn a_negative_note_is_required_written_without_recalculation_and_logged() {
    let f = Fixture::new("negative_note");
    f.seed_rules("2026-01");
    let jia = f.on_duty("T0001", "测试甲");
    let yi = f.on_duty("T0002", "测试乙");
    f.create("2027-01", "2027-02-10");
    let month = pay("2027-01");

    let empty = f
        .service
        .set_negative_note(month, jia, "  ")
        .expect_err("说明必填");
    assert_eq!(message_of(empty), "请填写处理说明，说明会记进操作日志");
    let outside = f
        .service
        .set_negative_note(month, EmployeeId(9_999), "测试：说明（编造）")
        .expect_err("不在名单里");
    assert_eq!(
        message_of(outside),
        "员工编号 9999（档案不存在）不在 2027-01 的名单里"
    );

    f.service
        .set_negative_note(month, jia, " 测试：欠扣下月补回（编造） ")
        .expect("写说明");
    assert_eq!(
        f.member_row("2027-01", jia)
            .expect("甲在名单里")
            .negative_note,
        "测试：欠扣下月补回（编造）"
    );
    assert!(
        f.member_row("2027-01", yi)
            .expect("乙在名单里")
            .negative_note
            .is_empty()
    );
    assert!(
        f.service.pay_periods().expect("月份清单")[0]
            .calculated_at
            .is_none(),
        "填说明不改金额，不重算"
    );
    let logs = f.audit(codes::audit::MODIFY, codes::entity::PAY_MEMBER);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].entity_id, "2027-01:T0001");
    assert_eq!(
        logs[0].summary,
        "2027-01 测试甲（T0001）实发为负的处理说明：测试：欠扣下月补回（编造）"
    );
}
