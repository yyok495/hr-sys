//! S4 的验收（二）：欠款与垫付（`hr_app::pay::social_payroll` 的自动记账）——社保造成的负实发
//! 自动记欠款（单位垫付中）、不拦封账；其他原因的负实发照旧拦；下个月按余额自动补扣、以实发
//! 不为负为限；当月不计发但参保的人全额记欠款；本月新产生的欠款不在本月补扣；重算幂等；
//! 作废的记录不进余额；"补扣欠扣"的补差允许不关联原月份、别的补发补扣仍必填（二期第 2 步
//! 开发方案 0.3 假设 1～3、1.4.4；工作包表 S4 行）。
//!
//! 数都是编造的、照参考参数手算：三个人的基数都是 4,403.00，五项个人部分合计 674.51
//! （养老 352.24 + 失业 13.21 + 医疗 88.06 + 大病 1.00 + 公积金 220.00）。
//! 场景里没有人登记专项附加扣除，所以计发的人正常实发是 7,894.73
//! （税 =（8,700 − 674.51 − 5,000）× 3% = 90.76，工会经费 40.00）；
//! 考勤扣款 8,600.00 的实发是 −574.51（扣社保之前是 +100.00，差额是社保压出来的；税后为负不收工会经费，
//! 使用者 2026-12-26 定"负数时按 0"）；考勤扣款 9,600.00 的人扣社保之前就是负数，负实发出在别的原因。
//!
//! "启用自动计算"走服务层真正的用例（S10 换掉了 S4 时代直改 `pay_item` 的辅助；
//! 场景调用它时还没有工资月份，行为等价）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hr_app::pay::view::{AdjustmentRow, EntryChange, EntrySource, PayrollView, WarningKind};
use hr_app::{AppError, HrService};
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, EnrollStatus, NoTaxCategory, PayAdjustment, PayAdjustmentId, PayMonth,
    PayPeriod, PayPeriodId, PayRule, PayRuleId, SalaryStandard, SalaryStandardId, SocialBase,
    SocialBaseId, SocialEnrollment, SocialEnrollmentId, SocialKind, StandardSource, TaxMethod,
};
use hr_domain::pay_rule;
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2026-12-01 09:00:00";

/// 第一个月：2026-11 工资表（记欠款）。
const M1: &str = "2026-11";
const M1_PAY_DATE: &str = "2026-12-10";
/// 第二个月：2026-12 工资表（自动补扣）。
const M2: &str = "2026-12";
const M2_PAY_DATE: &str = "2027-01-10";
/// 第三个月：2027-01 工资表（余额用完之后不再补扣）。
const M3: &str = "2027-01";
const M3_PAY_DATE: &str = "2027-02-10";

/// 五项个人部分的合计（单位"分"）。
const SOCIAL_TOTAL: i64 = 67_451;
/// 考勤扣款 8,600.00 的人的欠款（= −实发 574.51）。
const JIA_ARREARS: i64 = 57_451;

/// 自动记账的固定作废原因。
const ARREARS_VOID_REASON: &str = "重算后不再产生";
const BACK_DEDUCT_VOID_REASON: &str = "重算后不需要补扣";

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

/// 页面数据里某个人的实发工资。
fn net_of(view: &PayrollView, employee: EmployeeId) -> Option<i64> {
    view.lines
        .iter()
        .find(|line| line.employee_id == employee)
        .expect("页面里有这个人")
        .amounts
        .get(pay_item::NET_PAY)
        .copied()
        .flatten()
}

// ---------- 夹具 ----------

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_arrears_{tag}_{}",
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

// 字段按这个顺序声明：服务（连同连接）先释放，临时目录才删得掉（Windows 上文件被占用着删不了）。
struct Fixture {
    service: Arc<HrService>,
    _dir: TempDir,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let (service, _) = HrService::open(dir.path(), BY).expect("打开数据文件");
        Self { service, _dir: dir }
    }

    fn raw<T>(&self, work: impl FnOnce(&Connection) -> T) -> T {
        let conn = Connection::open(self.service.database_path()).expect("直接打开数据文件");
        conn.pragma_update(None, "foreign_keys", "ON")
            .expect("打开外键检查");
        work(&conn)
    }

    /// 计算要用的参数：按参考值各登一版（2026-01 起），公积金缴存比例按 5% 填。
    fn seed_rules(&self) {
        self.raw(|conn| {
            for spec in pay_rule::RULES {
                let value: Option<String> = if spec.key == pay_rule::keys::RATE_HPF {
                    Some(r#"{"rate":"0.05"}"#.to_string())
                } else {
                    pay_rule::default_value(spec.key)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                };
                let Some(value) = value else {
                    continue;
                };
                let mut rule = PayRule {
                    id: PayRuleId(0),
                    rule_key: spec.key.to_string(),
                    effective_from: hr_domain::dates::YearMonth::parse("2026-01")
                        .expect("测试年月有效"),
                    value_text: value,
                    note: String::new(),
                    voided: false,
                };
                repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写参数");
            }
        });
    }

    /// 登记一个在岗的人（2015-07-01 入职，编造的身份证号），年薪制 180,000.00。
    fn person(&self, employee_no: &str, name: &str) -> EmployeeId {
        self.raw(|conn| {
            let sequence: u32 = employee_no[1..].parse().expect("工号是 T 加数字");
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
            let mut standard = SalaryStandard {
                id: SalaryStandardId(0),
                employee_id: employee.id,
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
            employee.id
        })
    }

    /// 四个险种都登记成"本单位缴"，基数 2026-01 起、不设截止。
    fn enroll(&self, employee: EmployeeId, base_cents: i64) {
        for kind in [
            SocialKind::Pension,
            SocialKind::Unemployment,
            SocialKind::Medical,
            SocialKind::Hpf,
        ] {
            self.raw(|conn| {
                let mut enrollment = SocialEnrollment {
                    id: SocialEnrollmentId(0),
                    employee_id: employee,
                    kind,
                    status: EnrollStatus::Own,
                    start_month: hr_domain::dates::YearMonth::parse("2026-01")
                        .expect("测试年月有效"),
                    end_month: None,
                    note: String::new(),
                    voided: false,
                };
                repo::social::insert_social_enrollment(conn, &mut enrollment, AT, BY)
                    .expect("写参保");
                let mut row = SocialBase {
                    id: SocialBaseId(0),
                    employee_id: employee,
                    kind,
                    base_cents,
                    start_month: hr_domain::dates::YearMonth::parse("2026-01")
                        .expect("测试年月有效"),
                    end_month: None,
                    note: String::new(),
                    voided: false,
                };
                repo::social::insert_social_base(conn, &mut row, AT, BY).expect("写基数");
            });
        }
    }

    fn create(&self, month: &str, pay_date: &str) -> PayPeriod {
        self.service
            .create_period(pay(month), day(pay_date), None)
            .expect("新建工资月份")
    }

    fn calculate(&self, month: &str) {
        self.service.calculate_payroll(pay(month)).expect("计算");
    }

    /// 把某人本月的计发关掉（原因：借调，编造）。
    fn not_paid(&self, month: &str, employee: EmployeeId) {
        self.service
            .set_included(
                pay(month),
                employee,
                false,
                "secondment",
                "借调到外单位（编造）",
            )
            .expect("关掉计发");
    }

    /// 改一格手工项（考勤扣款）。
    fn attendance(&self, month: &str, employee: EmployeeId, amount: Option<&str>) {
        self.service
            .set_entries(
                pay(month),
                &[EntryChange {
                    employee,
                    item_code: pay_item::ATTENDANCE_DEDUCTION.to_string(),
                    amount_text: amount.map(str::to_string),
                    text: None,
                }],
                EntrySource::Single,
            )
            .expect("改考勤扣款");
    }

    fn view(&self, month: &str) -> PayrollView {
        self.service.payroll(pay(month)).expect("取页面数据")
    }

    /// 某个月份记录的编号（补差的 `period_id` 要它）。
    fn period_id(&self, month: &str) -> PayPeriodId {
        self.raw(|conn| {
            repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了")
                .id
        })
    }

    fn close_check_blockers(&self, month: &str) -> Vec<String> {
        self.service
            .close_check(pay(month))
            .expect("取封账前的检查")
            .blockers
            .into_iter()
            .map(|error| error.message)
            .collect()
    }

    /// 某个月没作废的自动欠款行：（人，金额，原因）。
    fn charged_rows(&self, month: &str) -> Vec<(EmployeeId, i64, String)> {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            repo::social::social_arrears_list(conn, Some(period.id), None, false)
                .expect("读欠款")
                .into_iter()
                .map(|row| (row.employee_id, row.amount_cents, row.reason))
                .collect()
        })
    }

    /// 某个月没作废的自动补扣：（人，金额，原因）。
    fn auto_back_deducts(&self, month: &str) -> Vec<(EmployeeId, i64, String)> {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            repo::pay::pay_adjustments(conn, Some(period.id), None, false)
                .expect("读补差")
                .into_iter()
                .filter(|record| record.auto)
                .map(|record| (record.employee_id, record.amount_cents, record.reason))
                .collect()
        })
    }

    /// 某个月的补差清单（含作废的，走服务层）。
    fn adjustments(&self, month: &str) -> Vec<AdjustmentRow> {
        self.service.adjustments(pay(month)).expect("读补差清单")
    }

    /// 某个月的欠款台账（含作废的）。
    fn all_arrears(&self, month: &str) -> Vec<(EmployeeId, i64, bool, String)> {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            repo::social::social_arrears_list(conn, Some(period.id), None, true)
                .expect("读欠款")
                .into_iter()
                .map(|row| {
                    (
                        row.employee_id,
                        row.amount_cents,
                        row.voided,
                        row.void_reason,
                    )
                })
                .collect()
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

/// 三个人、三个月份的场景：甲（T0001 计发）、乙（T0002 计发）、丙（T0003 借调不计发）；
/// 四个险种都本单位缴、基数 4,403.00。月份都建好、不算。
fn scene(tag: &str) -> (Fixture, EmployeeId, EmployeeId, EmployeeId) {
    let f = Fixture::new(tag);
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    let yi = f.person("T0002", "测试乙");
    let bing = f.person("T0003", "测试丙");
    f.enroll(jia, yuan("4,403.00"));
    f.enroll(yi, yuan("4,403.00"));
    f.enroll(bing, yuan("4,403.00"));
    // 启用自动计算走服务层真正的用例（S10 换掉了 S4 时代直改 `pay_item` 的辅助）：
    // 这时还没有任何工资月份，行为和当年的直改写法等价
    f.service.enable_social_auto().expect("启用自动计算");
    f.create(M1, M1_PAY_DATE);
    f.create(M2, M2_PAY_DATE);
    f.create(M3, M3_PAY_DATE);
    f.not_paid(M1, bing);
    f.not_paid(M2, bing);
    f.not_paid(M3, bing);
    (f, jia, yi, bing)
}

// ---------- 欠款产生 ----------

/// `NEGATIVE_NET_HINT` 的新文字（二期第 2 步 1.4.4）：说清"社保造成的会自动记欠款、以后月份补扣；
/// 其他原因照旧填说明或记欠扣补差"。
#[test]
fn the_negative_net_hint_mentions_the_arrears_way_out() {
    use hr_domain::payroll_run::NEGATIVE_NET_HINT;
    assert!(NEGATIVE_NET_HINT.contains("实发工资为负"));
    assert!(
        NEGATIVE_NET_HINT.contains("自动记为欠款"),
        "{NEGATIVE_NET_HINT}"
    );
    assert!(
        NEGATIVE_NET_HINT.contains("自动补扣"),
        "{NEGATIVE_NET_HINT}"
    );
    assert!(
        NEGATIVE_NET_HINT.contains("手工处理的说明"),
        "{NEGATIVE_NET_HINT}"
    );
    assert!(NEGATIVE_NET_HINT.contains("欠扣"), "{NEGATIVE_NET_HINT}");
    assert!(
        NEGATIVE_NET_HINT.contains("不能封账"),
        "{NEGATIVE_NET_HINT}"
    );
}

/// 社保造成的负实发：自动记欠款（金额 = −实发）、提醒是"已记欠款"那一种、不拦封账、
/// 不计发但参保的人全额记欠款；本月新产生的欠款不在本月补扣。
#[test]
fn a_social_caused_negative_net_is_charged_and_not_blocked() {
    let (f, jia, _yi, bing) = scene("charged");
    // 甲的考勤扣款把实发压成 −574.51（扣社保之前是 +100.00）
    f.attendance(M1, jia, Some("8,600.00"));
    f.calculate(M1);

    let view = f.view(M1);
    // 提醒：甲是"已记欠款"那一种，带实发金额（负数），没有"要填说明"的那一句
    let warning = view
        .warnings
        .iter()
        .find(|warning| warning.employee == jia)
        .expect("甲有提醒");
    assert_eq!(warning.kind, WarningKind::ArrearsCharged);
    assert_eq!(warning.net_cents, Some(-JIA_ARREARS));
    assert!(
        warning.message.contains("单位垫付中"),
        "{}",
        warning.message
    );
    assert!(
        !view
            .warnings
            .iter()
            .any(|warning| warning.kind == WarningKind::NegativeNet),
        "没有别的负实发提醒：{:?}",
        view.warnings
    );

    // 欠款行：甲 = −实发；丙（不计发但参保）= 应扣合计全额
    let mut rows = f.charged_rows(M1);
    rows.sort_by_key(|(employee, _, _)| employee.0);
    assert_eq!(
        rows,
        vec![
            (
                jia,
                JIA_ARREARS,
                "2026-11 社保个人部分工资不够扣".to_string()
            ),
            (
                bing,
                SOCIAL_TOTAL,
                "2026-11 当月没有工资可扣，社保个人部分由单位垫付".to_string()
            ),
        ]
    );

    // 封账检查：甲的负实发行不拦（已记欠款），确认框里照列
    let check = f.service.close_check(pay(M1)).expect("取封账前的检查");
    assert!(
        check
            .blockers
            .iter()
            .all(|error| !error.message.contains("实发工资为负")),
        "负实发不拦封账：{:?}",
        check.blockers
    );
    let charged_row = check
        .negative_rows
        .iter()
        .find(|row| row.employee == jia)
        .expect("确认框里照列甲");
    assert_eq!(charged_row.kind, WarningKind::ArrearsCharged);
    assert!(charged_row.message.contains("单位垫付中"));

    // 本月新产生的欠款不在本月补扣：M1 没有任何自动补扣
    assert!(f.auto_back_deducts(M1).is_empty());

    // 计算日志的人数不带金额
    let logs = f.audit(codes::audit::CALCULATE, codes::entity::PAY_PERIOD);
    let summary = &logs[0].summary;
    assert!(
        summary.contains("2 人社保个人部分工资不够扣已记欠款"),
        "{summary}"
    );
    assert!(
        !summary.contains("574.51") && !summary.contains("674.51"),
        "日志不写金额：{summary}"
    );
}

/// 其他原因造成的负实发：照旧是"要填说明"的提醒、照旧拦封账，不记欠款。
#[test]
fn a_non_social_negative_net_still_blocks_and_is_not_charged() {
    let (f, _jia, yi, _bing) = scene("manual_negative");
    // 乙的考勤扣款 9,600.00：扣社保之前就是 −892.00，负实发出在别的原因
    f.attendance(M1, yi, Some("9,600.00"));
    f.calculate(M1);

    let view = f.view(M1);
    let warning = view
        .warnings
        .iter()
        .find(|warning| warning.employee == yi)
        .expect("乙有提醒");
    assert_eq!(warning.kind, WarningKind::NegativeNet);
    // 乙不记欠款（丙不计发但参保，他的那笔照记）
    assert!(
        f.charged_rows(M1)
            .iter()
            .all(|(employee, _, _)| *employee != yi),
        "乙不记欠款：{:?}",
        f.charged_rows(M1)
    );

    // 填了说明才能封账：拦阻的那一条照旧
    let blockers = f.close_check_blockers(M1);
    assert!(
        blockers
            .iter()
            .any(|text| text.contains("测试乙") && text.contains("实发工资为负")),
        "{blockers:?}"
    );
}

// ---------- 补扣 ----------

/// 欠款产生 → 下月自动补扣 → 余额用完之后不再补扣；不计发的人逐月全额记欠款、没有一笔补扣。
#[test]
fn arrears_lifecycle_from_charge_to_full_recovery() {
    let (f, jia, _yi, bing) = scene("lifecycle");
    // M1：甲社保压负 574.51（欠 574.51），丙不计发欠 674.51
    f.attendance(M1, jia, Some("8,600.00"));
    f.calculate(M1);

    // M2：甲正常发薪，余额 574.51 一次性补扣（实发 7,954.73 装得下）；丙继续欠
    f.calculate(M2);
    assert_eq!(
        f.auto_back_deducts(M2),
        vec![(
            jia,
            -JIA_ARREARS,
            "补扣社保欠款（自 2026-11 起）".to_string()
        )]
    );
    // 甲 M2 的实发 = 正常实发 − 补扣：补差进实发
    let view = f.view(M2);
    assert_eq!(net_of(&view, jia), Some(789_473 - JIA_ARREARS));
    let warning = view
        .warnings
        .iter()
        .find(|warning| warning.employee == jia)
        .expect("甲有补扣提醒");
    assert_eq!(warning.kind, WarningKind::ArrearsRecovered);
    assert_eq!(warning.net_cents, None);
    assert!(warning.message.contains("补扣"), "{}", warning.message);
    // 丙没有补扣（不计发），又记了一个月的全额
    assert!(
        f.auto_back_deducts(M2)
            .iter()
            .all(|(employee, _, _)| *employee != bing)
    );
    assert_eq!(
        f.charged_rows(M2),
        vec![(
            bing,
            SOCIAL_TOTAL,
            "2026-12 当月没有工资可扣，社保个人部分由单位垫付".to_string()
        )]
    );

    // M3：甲的余额已经用完，不再补扣；丙的余额继续涨（第三笔）
    f.calculate(M3);
    assert!(f.auto_back_deducts(M3).is_empty());
    assert_eq!(
        f.charged_rows(M3),
        vec![(
            bing,
            SOCIAL_TOTAL,
            "2027-01 当月没有工资可扣，社保个人部分由单位垫付".to_string()
        )]
    );
    // 补扣记录标"系统生成"
    let rows = f.adjustments(M2);
    let auto = rows
        .iter()
        .find(|row| row.record.employee_id == jia && row.record.auto)
        .expect("有系统生成的补扣");
    assert!(auto.auto);
    assert_eq!(auto.record.kind, AdjustmentKind::BackDeduct);
    assert_eq!(auto.record.tax_method, TaxMethod::None);
    assert_eq!(auto.record.category, Some(NoTaxCategory::Arrears));
    assert!(!auto.record.in_gross);
    assert!(!auto.record.in_union_base);
    assert_eq!(auto.record.origin_period_id, None);
}

/// 补扣以实发不为负为限：第一个月欠下、第二个月实发仍是社保压负——不补扣、只继续记账；
/// 第三个月正常发薪时把两个月的欠款一起补扣。
#[test]
fn the_back_deduct_never_makes_the_net_negative() {
    let (f, jia, _yi, bing) = scene("cap");
    f.attendance(M1, jia, Some("8,600.00"));
    f.calculate(M1);
    // M2：还是不够扣——不补扣（余额虽在，实发装不下），欠款再记一个月；丙的那笔照记
    f.attendance(M2, jia, Some("8,600.00"));
    f.calculate(M2);
    assert!(
        f.auto_back_deducts(M2).is_empty(),
        "{:?}",
        f.auto_back_deducts(M2)
    );
    let mut charged = f.charged_rows(M2);
    charged.sort_by_key(|(employee, _, _)| employee.0);
    assert_eq!(
        charged,
        vec![
            (
                jia,
                JIA_ARREARS,
                "2026-12 社保个人部分工资不够扣".to_string()
            ),
            (
                bing,
                SOCIAL_TOTAL,
                "2026-12 当月没有工资可扣，社保个人部分由单位垫付".to_string()
            ),
        ]
    );
    // M3：正常发薪，两个月的欠款一起补扣（实发 7,894.73 装得下 1,143.02）
    f.calculate(M3);
    assert_eq!(
        f.auto_back_deducts(M3),
        vec![(
            jia,
            -(JIA_ARREARS * 2),
            "补扣社保欠款（自 2026-11 起）".to_string()
        )]
    );
    assert_eq!(net_of(&f.view(M3), jia), Some(789_473 - JIA_ARREARS * 2));
}

/// 重复计算幂等：连算两次，自动记录的条数、金额、作废条数都不变。
#[test]
fn repeated_calculations_are_idempotent() {
    let (f, jia, _yi, bing) = scene("idempotent");
    f.attendance(M1, jia, Some("8,600.00"));
    f.calculate(M1);
    f.calculate(M2);
    let first_arrears = f.all_arrears(M1);
    let first_arrears_m2 = f.all_arrears(M2);
    let first_back_deducts = f.adjustments(M2);

    f.calculate(M2);
    f.calculate(M2);
    assert_eq!(f.all_arrears(M1), first_arrears);
    assert_eq!(f.all_arrears(M2), first_arrears_m2);
    // 补差清单的自动行（含作废标记与原因）逐行一致
    let autos_of = |rows: &[AdjustmentRow]| -> Vec<(EmployeeId, i64, bool, String)> {
        rows.iter()
            .filter(|row| row.record.auto)
            .map(|row| {
                (
                    row.record.employee_id,
                    row.record.amount_cents,
                    row.record.voided,
                    row.record.reason.clone(),
                )
            })
            .collect()
    };
    assert_eq!(autos_of(&f.adjustments(M2)), autos_of(&first_back_deducts));
    // 甲的名字还挂着 M2 的补扣提醒
    assert!(
        f.auto_back_deducts(M2)
            .iter()
            .any(|(who, _, _)| *who == jia)
    );
    assert!(f.charged_rows(M1).iter().any(|(who, _, _)| *who == bing));
}

// ---------- 对账重写与作废 ----------

/// 有欠款余额的人自动补扣之后被移出名单：重算后他那笔自动补扣变成已作废
/// （这个月没给他算工资，那笔扣并没有真的扣），余额恢复到没扣之前（作废的补扣不进余额）。
#[test]
fn a_back_deduct_for_someone_off_the_roster_is_voided() {
    let (f, jia, _yi, _bing) = scene("off_roster");
    // M1：甲社保压负，欠 574.51；M2：正常发薪，自动补扣 574.51
    f.attendance(M1, jia, Some("8,600.00"));
    f.calculate(M1);
    f.calculate(M2);
    assert_eq!(f.auto_back_deducts(M2).len(), 1);

    // 甲被移出 M2 的名单：行保留、置成不在名单上（"重新取名单"移出人的同一做法）
    f.raw(|conn| {
        let period = repo::pay::pay_period_by_month(conn, pay(M2))
            .expect("取月份")
            .expect("月份已经建了");
        let mut member = repo::pay::pay_member_of(conn, period.id, jia)
            .expect("读名单")
            .expect("在名单里");
        member.active = false;
        repo::pay::update_pay_member(conn, &member, AT, BY).expect("移出名单");
    });

    // 重算 M2：他不进输入，名下残留的自动补扣作废（原因固定）；欠款行不动（M1 那笔照旧在）
    f.calculate(M2);
    assert!(
        f.auto_back_deducts(M2).is_empty(),
        "没有未作废的自动补扣：{:?}",
        f.auto_back_deducts(M2)
    );
    let autos: Vec<(i64, bool, String)> = f
        .adjustments(M2)
        .iter()
        .filter(|row| row.record.auto)
        .map(|row| {
            (
                row.record.amount_cents,
                row.record.voided,
                row.record.reason.clone(),
            )
        })
        .collect();
    assert_eq!(
        autos,
        vec![(-JIA_ARREARS, true, BACK_DEDUCT_VOID_REASON.to_string())],
        "作废不删除，原因写进 reason"
    );
    assert_eq!(
        f.charged_rows(M1).len(),
        2,
        "欠款行不这么办：甲和丙（不计发）的欠款行都照旧"
    );
}

/// 输入改了、不再需要记账时：自动欠款行作废（原因固定"重算后不再产生"）；
/// 作废的记录不进余额——把上个月的欠款行作废之后，本月的补扣也"不需要补扣"了。
#[test]
fn reconcile_voids_unwanted_rows_and_voided_rows_leave_the_balance() {
    let (f, jia, _yi, _bing) = scene("reconcile");
    // M1 记了欠款；M2 补扣了
    f.attendance(M1, jia, Some("8,600.00"));
    f.calculate(M1);
    f.calculate(M2);
    assert_eq!(f.auto_back_deducts(M2).len(), 1);

    // 上个月那笔欠款行作废（欠款行的作废原因有专列）：余额归零……
    let voided = f.raw(|conn| {
        let period = repo::pay::pay_period_by_month(conn, pay(M1))
            .expect("取月份")
            .expect("月份已经建了");
        let row = repo::social::social_arrears_list(conn, Some(period.id), Some(jia), false)
            .expect("读欠款")
            .into_iter()
            .next()
            .expect("甲有欠款行");
        repo::social::void_social_arrears(conn, row.id, "测试：编造的作废原因", AT, BY)
            .expect("作废欠款行");
        true
    });
    assert!(voided);
    // ……再把 M2 的输入改一下触发重算：补扣不需要了，自动作废（补差没有作废原因一列，原因写进 reason）
    f.attendance(M2, jia, Some("100.00"));
    let rows: Vec<(i64, bool, String)> = f
        .adjustments(M2)
        .iter()
        .filter(|row| row.record.auto)
        .map(|row| {
            (
                row.record.amount_cents,
                row.record.voided,
                row.record.reason.clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![(-JIA_ARREARS, true, BACK_DEDUCT_VOID_REASON.to_string())]
    );
    // 实发回到没有补扣的数（考勤 100.00：应发 8,600.00、税 (8,600 − 674.51 − 5,000) × 3% = 87.76、
    // 工会经费 39.00、实发 7,798.73）
    assert_eq!(net_of(&f.view(M2), jia), Some(779_873));
}

/// 考勤扣款取消之后重算：本月不该再有的自动欠款行作废，原因固定"重算后不再产生"。
#[test]
fn a_recalculated_month_voids_the_arrears_it_no_longer_needs() {
    let (f, jia, _yi, _bing) = scene("void_arrears");
    f.attendance(M1, jia, Some("8,600.00"));
    f.calculate(M1);
    assert_eq!(f.charged_rows(M1).len(), 2);

    // 把考勤扣款清成 0：实发为正，欠款不再产生
    f.attendance(M1, jia, Some("0.00"));
    let rows = f.all_arrears(M1);
    let jia_rows: Vec<(i64, bool, String)> = rows
        .iter()
        .filter(|(employee, _, _, _)| *employee == jia)
        .map(|(_, amount, voided, reason)| (*amount, *voided, reason.clone()))
        .collect();
    assert_eq!(
        jia_rows,
        vec![(JIA_ARREARS, true, ARREARS_VOID_REASON.to_string())],
        "作废不删除：行还在"
    );
    // 没作废的自动欠款行只剩丙的那一笔（不计发这件事没变）
    let charged = f.charged_rows(M1);
    assert_eq!(charged.len(), 1);
    assert_ne!(charged[0].0, jia);
}

// ---------- 补差的校验扩展 ----------

/// 名目"补扣欠扣"的补扣允许不关联原月份；别的补发、补扣仍必填。
#[test]
fn record_allows_empty_origin_only_for_arrears_back_deduct() {
    let (f, jia, _yi, _bing) = scene("origin");
    f.calculate(M1);

    let mut draft = PayAdjustment {
        id: PayAdjustmentId(0),
        period_id: f.period_id(M1),
        employee_id: jia,
        kind: AdjustmentKind::BackDeduct,
        amount_cents: -yuan("100.00"),
        tax_method: TaxMethod::None,
        category: Some(NoTaxCategory::Arrears),
        in_gross: false,
        in_union_base: false,
        reason: "本人交现金收回一笔（编造）".to_string(),
        origin_period_id: None,
        auto: false,
        voided: false,
    };
    f.service
        .save_adjustment(&mut draft)
        .expect("补扣欠扣可以不关联原月份");
    assert!(draft.origin_period_id.is_none());

    // 别的补扣仍必填
    let mut other = draft.clone();
    other.category = None;
    other.tax_method = TaxMethod::Merged;
    let error = match f.service.save_adjustment(&mut other) {
        Err(AppError::Issues(issues)) => issues.errors[0].message.clone(),
        other => panic!("应当按字段报回问题，实际是 {other:?}"),
    };
    assert!(error.contains("补发、补扣要关联原来的月份"), "{error}");
    // 补发也仍必填
    let mut back_pay = draft.clone();
    back_pay.kind = AdjustmentKind::BackPay;
    back_pay.amount_cents = yuan("100.00");
    let error = match f.service.save_adjustment(&mut back_pay) {
        Err(AppError::Issues(issues)) => issues.errors[0].message.clone(),
        other => panic!("应当按字段报回问题，实际是 {other:?}"),
    };
    assert!(error.contains("补发、补扣要关联原来的月份"), "{error}");
}

/// 补扣欠款的记录带 `auto = 1`，使用者手工登记的补差永远是 `auto = 0`。
#[test]
fn manual_records_are_never_auto() {
    let (f, jia, _yi, _bing) = scene("manual_flag");
    f.attendance(M1, jia, Some("8,600.00"));
    f.calculate(M1);
    f.calculate(M2);

    let rows = f.adjustments(M2);
    assert!(rows.iter().any(|row| row.record.auto), "补扣是系统生成的");
    assert!(
        rows.iter().all(|row| row.record.auto == row.auto),
        "清单行带'是否系统生成'字段"
    );
    // 手工登记的"补扣欠扣"不是 auto
    let mut draft = PayAdjustment {
        id: PayAdjustmentId(0),
        period_id: f.period_id(M2),
        employee_id: jia,
        kind: AdjustmentKind::BackDeduct,
        amount_cents: -yuan("1.00"),
        tax_method: TaxMethod::None,
        category: Some(NoTaxCategory::Arrears),
        in_gross: false,
        in_union_base: false,
        reason: "多扣了一元，补记（编造）".to_string(),
        origin_period_id: None,
        auto: false,
        voided: false,
    };
    f.service.save_adjustment(&mut draft).expect("登记成功");
    let rows = f.adjustments(M2);
    let manual = rows
        .iter()
        .find(|row| row.record.id == draft.id)
        .expect("清单里有手工那笔");
    assert!(!manual.record.auto);
    assert!(!manual.auto);
}
