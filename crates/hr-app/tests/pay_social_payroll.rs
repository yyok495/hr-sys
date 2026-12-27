//! S4 的验收（一）：六项代扣接进算薪与手工覆盖（`hr_app::pay::social_payroll`）——启用之后
//! K / M / O / 大病 / P 按参保、基数和比例算（上下限、大病固定加项、取整都在里面），比例换挡月
//! 各用各的版本；`own` 缺基数进"算不出来"；没启用的库照旧手工录、粘贴；启用后这五项被
//! `set_entries` 拒收、预览列为计算列；覆盖改数留原因、可恢复、日志不带金额；快照与复算
//! （二期第 2 步开发方案 1.4.2、1.4.3、1.4.5；工作包表 S4 行）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例；参保、基数直接用 `hr-storage` 的仓储函数写
//! （S3 的用例合并之后由主会话换成走用例）。"启用自动计算"走服务层真正的用例
//! （S10 换掉了 S4 时代直改 `pay_item` 的辅助）：场景调用它时还没有任何工资月份，
//! 行为和当年的直改写法等价。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）。金额期望值照昆明参考
//! 的公开数手算：基数 4,403.00 时养老 352.24（×8%）、失业 13.21（×0.3%，到分五也进位）、
//! 医疗 88.06（×2%）、大病 1.00（固定加项）、公积金 220.00（×5% = 220.15，到元四舍五入）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hr_app::pay::tax_check::AgentTaxSource;
use hr_app::pay::view::{EntryChange, EntrySource, PayLineView, PayrollView};
use hr_app::{AppError, HrService};
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    EnrollStatus, EntryOrigin, PayMonth, PayPeriod, PayRule, PayRuleId, SalaryStandard,
    SalaryStandardId, SocialBase, SocialBaseId, SocialEnrollment, SocialEnrollmentId, SocialKind,
    StandardSource,
};
use hr_domain::pay_rule;
use hr_domain::snapshot;
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-02-01 09:00:00";

/// 本月：2027-03 工资表，2027-04-10 发放，税款所属期 2027-04。
const MONTH: &str = "2027-03";
const MONTH_PAY_DATE: &str = "2027-04-10";
/// 上个月：2027-02 工资表（比例换挡用）。
const LAST_MONTH: &str = "2027-02";
const LAST_MONTH_PAY_DATE: &str = "2027-03-10";

/// 以元为单位的金额换成整数"分"（`4,403.00` → 440300）。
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

/// 用例被拒时给使用者看的那句话。
fn message_of(error: AppError) -> String {
    match error {
        AppError::Message(text) => text,
        AppError::Domain(error) => error.message,
        other => panic!("应当是给使用者看的一句话，实际是 {other:?}"),
    }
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
            "hr_sys_app_pay_social_payroll_{tag}_{}",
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

/// 一个打开着的服务和它的数据目录。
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

    /// 另开一个到同一个数据文件的连接，交给仓储函数写测试数据或读库核对。
    fn raw<T>(&self, work: impl FnOnce(&Connection) -> T) -> T {
        let conn = Connection::open(self.service.database_path()).expect("直接打开数据文件");
        conn.pragma_update(None, "foreign_keys", "ON")
            .expect("打开外键检查");
        work(&conn)
    }

    /// 计算要用的参数：按参考值各登一版（2026-01 起），公积金缴存比例的参考值留空，
    /// 按 5% 填（和领域测试同一套）。`except_prefixes` 里的键前缀不登（试"没有参数"的库）。
    fn seed_rules_except(&self, except_prefixes: &[&str]) {
        self.raw(|conn| {
            for spec in pay_rule::RULES {
                if except_prefixes
                    .iter()
                    .any(|prefix| spec.key.starts_with(prefix))
                {
                    continue;
                }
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

    /// 计算要用的参数：按参考值各登一版（见 [`Self::seed_rules_except`]）。
    fn seed_rules(&self) {
        self.seed_rules_except(&[]);
    }

    /// 测试用的临时文件路径（放本测试自己的临时目录里，随目录一起清理）。
    fn file(&self, name: &str) -> std::path::PathBuf {
        self._dir.0.join(name)
    }

    /// 登记一个在岗的人（2015-07-01 入职，身份证号用不存在的地址码），年薪制 180,000.00。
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

    /// 给一个人登记四个险种（养老、失业、医疗、公积金）的参保与基数，2026-01 起、不设截止。
    /// `base` 以元给；`None` 是"只登记参保、不登记基数"（试 `own` 缺基数）。
    fn enroll(&self, employee: EmployeeId, base: Option<&str>) {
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
                if let Some(base) = base {
                    let mut row = SocialBase {
                        id: SocialBaseId(0),
                        employee_id: employee,
                        kind,
                        base_cents: yuan(base),
                        start_month: hr_domain::dates::YearMonth::parse("2026-01")
                            .expect("测试年月有效"),
                        end_month: None,
                        note: String::new(),
                        voided: false,
                    };
                    repo::social::insert_social_base(conn, &mut row, AT, BY).expect("写基数");
                }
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

    /// 新建并计算。
    fn create_calculated(&self, month: &str, pay_date: &str) {
        self.create(month, pay_date);
        self.calculate(month);
    }

    /// 把计发的人的系统数录成扣缴端税额（差额 0，封账的那一条就过去了）。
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

    /// 页面数据。
    fn view(&self, month: &str) -> PayrollView {
        self.service.payroll(pay(month)).expect("取页面数据")
    }

    /// 某人格子里某一项目的（金额，系统数，来源）；没有这一格返回 `None`。
    fn cell(
        &self,
        month: &str,
        employee: EmployeeId,
        code: &str,
    ) -> Option<(Option<i64>, Option<i64>, EntryOrigin)> {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            let member = repo::pay::pay_member_of(conn, period.id, employee)
                .expect("读名单")
                .expect("在名单里");
            let item = repo::pay::pay_items(conn)
                .expect("读工资项目")
                .into_iter()
                .find(|item| item.code == code)
                .unwrap_or_else(|| panic!("没有工资项目 {code}"));
            repo::pay::pay_entries_of(conn, member.id)
                .expect("读格子")
                .into_iter()
                .find(|entry| entry.item_id == item.id)
                .map(|entry| (entry.amount_cents, entry.system_cents, entry.origin))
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

    /// 改一格手工项。
    fn manual(&self, month: &str, employee: EmployeeId, code: &str, amount: Option<&str>) {
        self.service
            .set_entries(
                pay(month),
                &[EntryChange {
                    employee,
                    item_code: code.to_string(),
                    amount_text: amount.map(str::to_string),
                    text: None,
                }],
                EntrySource::Single,
            )
            .expect("改手工项");
    }
}

/// 启用自动计算：走服务层真正的用例（S3 合并后换掉的 S4 时代直改库的辅助）。
/// 这些场景调用它时还没有任何工资月份，不存在"编辑中月份的手工格转覆盖值"和重算，
/// 和当年直改 `pay_item` 的写法行为等价；启用会记一条日志（`modify` / `pay_item`）。
fn enable_auto(f: &Fixture) {
    f.service.enable_social_auto().expect("启用自动计算");
}

// ---------- 接入计算 ----------

/// 启用之后：三个基数（正好够下限、低于下限、高于上限）算出各自的 K～P，大病固定 1.00 元，
/// 公积金到元四舍五入；没有人算不出来、没有提醒。
#[test]
fn an_enabled_month_computes_the_deductions_from_enrollment_and_base() {
    let f = Fixture::new("compute");
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    let yi = f.person("T0002", "测试乙");
    let bing = f.person("T0003", "测试丙");
    f.enroll(jia, Some("4,403.00")); // 正好是参考值的下限
    f.enroll(yi, Some("4,000.00")); // 低于下限 4,403.00 → 按下限算
    f.enroll(bing, Some("40,000.00")); // 高于上限 22,017.00 → 按上限算
    enable_auto(&f);
    f.create_calculated(MONTH, MONTH_PAY_DATE);

    let view = f.view(MONTH);
    assert!(view.problems.is_empty(), "{:?}", view.problems);
    assert!(view.warnings.is_empty(), "{:?}", view.warnings);
    // 甲、乙的社保四险都按下限 4,403.00 算：养老 352.24、失业 13.21、医疗 88.06、大病 1.00；
    // 公积金用自己那套上下限（本单位的一个下限，参考值按一类区 2,270.00）：乙的 4,000.00 不截断 → 200.00，
    // 甲的 4,403.00 → 220.15 → 到元 220.00
    for (who, hpf, total, label) in [
        (jia, 22_000i64, 67_451i64, "甲"),
        (yi, 20_000, 65_451, "乙"),
    ] {
        assert_eq!(
            amount(&view, who, pay_item::SOCIAL_PENSION),
            Some(35_224),
            "{label}的养老"
        );
        assert_eq!(
            amount(&view, who, pay_item::SOCIAL_UNEMPLOYMENT),
            Some(1_321),
            "{label}的失业"
        );
        assert_eq!(
            amount(&view, who, pay_item::SOCIAL_MEDICAL),
            Some(8_806),
            "{label}的医疗"
        );
        assert_eq!(
            amount(&view, who, pay_item::SOCIAL_CRITICAL_ILLNESS),
            Some(100),
            "{label}的大病"
        );
        assert_eq!(
            amount(&view, who, pay_item::SOCIAL_HPF),
            Some(hpf),
            "{label}的公积金"
        );
        assert_eq!(
            amount(&view, who, pay_item::SOCIAL_TOTAL),
            Some(total),
            "{label}的合计"
        );
    }
    // 丙按上限算：养老 22,017.00 × 8% = 1,761.36；公积金按公积金自己的上限 32,543.00 × 5% =
    // 1,627.15 → 到元 1,627.00；医疗 440.34、失业 66.05、大病 1.00
    assert_eq!(amount(&view, bing, pay_item::SOCIAL_PENSION), Some(176_136));
    assert_eq!(
        amount(&view, bing, pay_item::SOCIAL_UNEMPLOYMENT),
        Some(6_605)
    );
    assert_eq!(amount(&view, bing, pay_item::SOCIAL_MEDICAL), Some(44_034));
    assert_eq!(
        amount(&view, bing, pay_item::SOCIAL_CRITICAL_ILLNESS),
        Some(100)
    );
    assert_eq!(amount(&view, bing, pay_item::SOCIAL_HPF), Some(162_700));
    // 计算日志不带金额
    let logs = f.audit(codes::audit::CALCULATE, codes::entity::PAY_PERIOD);
    assert!(!logs.is_empty());
    assert!(
        logs.iter().all(|entry| !entry.summary.contains("352.24")),
        "{:?}",
        logs
    );
}

/// 比例换挡月：2027-03 起的养老个人比例新版本，2027-02 的月份用旧比例、2027-03 的用新比例。
#[test]
fn a_rate_version_applies_from_its_effective_month() {
    let f = Fixture::new("rate_switch");
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    f.enroll(jia, Some("4,403.00"));
    enable_auto(&f);
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE);
    // 新版本：2027-03 起个人比例 0.08 → 0.09
    f.raw(|conn| {
        let mut rule = PayRule {
            id: PayRuleId(0),
            rule_key: pay_rule::keys::RATE_PENSION.to_string(),
            effective_from: hr_domain::dates::YearMonth::parse("2027-03").expect("测试年月有效"),
            value_text: r#"{"unit":"0.16","person":"0.09"}"#.to_string(),
            note: String::new(),
            voided: false,
        };
        repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写新版本");
    });
    f.create_calculated(MONTH, MONTH_PAY_DATE);

    // 2027-02（上月）：4,403.00 × 8% = 352.24
    assert_eq!(
        amount(&f.view(LAST_MONTH), jia, pay_item::SOCIAL_PENSION),
        Some(35_224)
    );
    // 2027-03（本月）：4,403.00 × 9% = 396.27
    assert_eq!(
        amount(&f.view(MONTH), jia, pay_item::SOCIAL_PENSION),
        Some(39_627)
    );
}

/// v0.1.0 留下的库：公积金上下限按三个档位存，另有两版"本单位用哪一档"（2026-01 起一类区、2027-03 起二类区）。
/// 升级之后不改库，算出来的数不变：下限按缴费月份当月的档位定，和旧版程序一个数；
/// 另存一版现行存法的（2027-03 起上限 + 一个下限）之后，从那个月起只看新的一版，更早的月份照旧。
#[test]
fn a_legacy_database_with_three_hpf_tiers_computes_the_same_amounts() {
    let f = Fixture::new("legacy_tiers");
    f.seed_rules_except(&["social.hpf_"]);
    let legacy = r#"{"upper":"32543.00","lower":"2270.00","lower_class2":"2120.00","lower_class3":"1970.00"}"#;
    let put = |key: &str, effective: &str, value: &str| {
        f.raw(|conn| {
            let mut rule = PayRule {
                id: PayRuleId(0),
                rule_key: key.to_string(),
                effective_from: hr_domain::dates::YearMonth::parse(effective)
                    .expect("测试年月有效"),
                value_text: value.to_string(),
                note: String::new(),
                voided: false,
            };
            repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写旧版的记录");
        })
    };
    put(pay_rule::keys::HPF_BOUNDS, "2026-01", legacy);
    put(pay_rule::keys::HPF_DISTRICT, "2026-01", "class1");
    put(pay_rule::keys::HPF_DISTRICT, "2027-03", "class2");
    let jia = f.person("T0001", "测试甲");
    f.enroll(jia, Some("1,000.00")); // 低于任何一个档的下限：按下限算
    enable_auto(&f);
    f.create_calculated(LAST_MONTH, LAST_MONTH_PAY_DATE);
    f.create_calculated(MONTH, MONTH_PAY_DATE);

    // 2027-02：一类区下限 2,270.00 × 5% = 113.50 → 到元 114.00
    let view = f.view(LAST_MONTH);
    assert!(view.problems.is_empty(), "{:?}", view.problems);
    assert_eq!(
        amount(&view, jia, pay_item::SOCIAL_HPF),
        Some(11_400),
        "上月按一类区的下限"
    );
    // 2027-03：二类区下限 2,120.00 × 5% = 106.00
    let view = f.view(MONTH);
    assert!(view.problems.is_empty(), "{:?}", view.problems);
    assert_eq!(
        amount(&view, jia, pay_item::SOCIAL_HPF),
        Some(10_600),
        "本月按二类区的下限"
    );

    // 参数清单给界面的是定下来的那一个下限（不是三档的原文）：按今天那个月的档位定，
    // 所以是一类区或二类区的数，看用例在 2027-03 之前还是之后跑
    let shown = f
        .service
        .pay_rules()
        .expect("读参数清单")
        .into_iter()
        .find(|view| view.key == pay_rule::keys::HPF_BOUNDS)
        .expect("清单里应当有公积金上下限");
    assert!(shown.current_is_legacy, "库里那一版还是旧版的存法");
    let current = shown.current.expect("有现行的一版").value_text;
    assert!(
        current == r#"{"upper":"32543.00","lower":"2270.00"}"#
            || current == r#"{"upper":"32543.00","lower":"2120.00"}"#,
        "定下来的那一个下限：{current}"
    );

    // 另存一版现行存法的（2027-03 起，下限 2,000.00）：本月重算按新的一版，上月照旧
    put(
        pay_rule::keys::HPF_BOUNDS,
        "2027-03",
        r#"{"upper":"32543.00","lower":"2000.00"}"#,
    );
    f.calculate(MONTH);
    // 2,000.00 × 5% = 100.00
    assert_eq!(
        amount(&f.view(MONTH), jia, pay_item::SOCIAL_HPF),
        Some(10_000)
    );
    assert_eq!(
        amount(&f.view(LAST_MONTH), jia, pay_item::SOCIAL_HPF),
        Some(11_400),
        "上月不受影响"
    );
}

/// `own` 而缺基数：这个人进"算不出来"，那一格是空的，别人照算。
#[test]
fn own_without_a_base_goes_to_problems_and_the_cell_stays_empty() {
    let f = Fixture::new("missing_base");
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    let yi = f.person("T0002", "测试乙");
    f.enroll(jia, None); // 只登记参保、没有基数
    f.enroll(yi, Some("4,403.00"));
    enable_auto(&f);
    f.create_calculated(MONTH, MONTH_PAY_DATE);

    let view = f.view(MONTH);
    assert!(
        view.problems.iter().any(|problem| {
            problem.employee == jia && problem.message.contains("缴费基数没有登记")
        }),
        "{:?}",
        view.problems
    );
    assert!(
        !view.problems.iter().any(|problem| problem.employee == yi),
        "别人照算：{:?}",
        view.problems
    );
    assert_eq!(amount(&view, jia, pay_item::SOCIAL_PENSION), None);
    assert_eq!(amount(&view, yi, pay_item::SOCIAL_PENSION), Some(35_224));
    // 算不出来的人进封账的拦阻
    let check = f.service.close_check(pay(MONTH)).expect("取封账前的检查");
    assert!(
        check
            .blockers
            .iter()
            .any(|error| error.message.contains("测试甲")),
        "{:?}",
        check.blockers
    );
}

/// 没启用的库（第 1 步的样子）：K～P 照旧手工录，计算不报错、不碰社保——
/// 连九个社保参数一版都没有的库也一样（K～P 是手工项，计算根本不读参数）。
#[test]
fn a_step1_style_month_keeps_the_manual_entries_and_no_errors() {
    let f = Fixture::new("step1_style");
    // 九个 `social.*` 键一个版本都不登
    f.seed_rules_except(&[pay_rule::keys::SOCIAL_PREFIX]);
    let jia = f.person("T0001", "测试甲");
    f.create(MONTH, MONTH_PAY_DATE);
    // 没有参保、没有基数、没有社保参数：五个项目还是手工项
    f.manual(MONTH, jia, pay_item::SOCIAL_PENSION, Some("300.00"));
    f.calculate(MONTH);
    let view = f.view(MONTH);
    assert!(view.problems.is_empty(), "{:?}", view.problems);
    assert!(view.warnings.is_empty(), "{:?}", view.warnings);
    assert_eq!(amount(&view, jia, pay_item::SOCIAL_PENSION), Some(30_000));
    // 没录的 K～P 是空的（计算没有替它们出数）
    assert_eq!(amount(&view, jia, pay_item::SOCIAL_UNEMPLOYMENT), None);
    assert_eq!(amount(&view, jia, pay_item::SOCIAL_MEDICAL), None);
    assert_eq!(amount(&view, jia, pay_item::SOCIAL_CRITICAL_ILLNESS), None);
    assert_eq!(amount(&view, jia, pay_item::SOCIAL_HPF), None);
    assert_eq!(
        amount(&view, jia, pay_item::SOCIAL_TOTAL),
        Some(30_000),
        "Q 照旧只算勾了计入社保合计的手工项"
    );
    // 粘贴预览也不拦（同一份校验）
    let preview = f
        .service
        .preview_entries(
            pay(MONTH),
            &[EntryChange {
                employee: jia,
                item_code: pay_item::SOCIAL_UNEMPLOYMENT.to_string(),
                amount_text: Some("13.21".to_string()),
                text: None,
            }],
        )
        .expect("预览通过");
    assert_eq!(preview.error_cells, 0);
}

/// 启用之后，按模板导入的文件里 K～P 那几列同样被列为计算列（逐格记问题，整批写不进去）。
#[test]
fn once_enabled_the_imported_sheet_lists_the_slots_as_computed() {
    use rust_xlsxwriter::Workbook;

    let f = Fixture::new("import_enabled");
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    f.enroll(jia, Some("4,403.00"));
    enable_auto(&f);
    f.create_calculated(MONTH, MONTH_PAY_DATE);

    let path = f.file("工资表.xlsx");
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name("工资表").expect("工作表名");
    for (index, text) in ["姓名", "代扣养老"].iter().enumerate() {
        sheet.write_string(0, index as u16, *text).expect("表头");
    }
    sheet.write_string(1, 0, "测试甲").expect("写姓名");
    sheet.write_string(1, 1, "300.00").expect("写一格");
    book.save(&path).expect("写文件");

    let preview = f
        .service
        .preview_sheet_import(pay(MONTH), &path)
        .expect("预览能取到");
    assert_eq!(preview.error_cells, 1, "{:?}", preview.cells);
    assert!(
        preview.cells[0]
            .problem
            .as_ref()
            .expect("有问题")
            .contains("计算列")
    );
}

/// 启用之后：`set_entries` 拒收这五个项目，粘贴预览把它们列为计算列（带去路）。
#[test]
fn once_enabled_the_slots_refuse_direct_entries_and_the_preview_lists_them_as_computed() {
    let f = Fixture::new("enabled_refusal");
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    f.enroll(jia, Some("4,403.00"));
    enable_auto(&f);
    f.create_calculated(MONTH, MONTH_PAY_DATE);

    let error = f
        .service
        .set_entries(
            pay(MONTH),
            &[EntryChange {
                employee: jia,
                item_code: pay_item::SOCIAL_PENSION.to_string(),
                amount_text: Some("300.00".to_string()),
                text: None,
            }],
            EntrySource::Pasted,
        )
        .expect_err("公式格不能直接录");
    let message = match error {
        AppError::Issues(issues) => issues.errors[0].message.clone(),
        other => panic!("应当是按格子报的问题，实际是 {other:?}"),
    };
    assert!(message.contains("计算列"), "{message}");
    assert!(message.contains("覆盖录入"), "{message}");

    // 粘贴预览同样把它们列为有问题的格（error_cells 不为 0，界面不许确认）
    let preview = f
        .service
        .preview_entries(
            pay(MONTH),
            &[EntryChange {
                employee: jia,
                item_code: pay_item::SOCIAL_HPF.to_string(),
                amount_text: Some("220.00".to_string()),
                text: None,
            }],
        )
        .expect("预览能取到");
    assert_eq!(preview.error_cells, 1);
    assert!(
        preview.cells[0]
            .problem
            .as_ref()
            .expect("有问题的格")
            .contains("计算列")
    );
    // 别的手工项照常
    f.manual(MONTH, jia, pay_item::ATTENDANCE_DEDUCTION, Some("100.00"));
}

// ---------- 手工覆盖 ----------

/// 覆盖改数：生效数是覆盖值、系统数保留；恢复之后回到系统数；日志带原因不带金额。
#[test]
fn override_social_round_trip_keeps_the_system_value_and_logs_the_reason() {
    let f = Fixture::new("override");
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    f.enroll(jia, Some("4,403.00"));
    enable_auto(&f);
    f.create_calculated(MONTH, MONTH_PAY_DATE);

    let reason = "社保年审补缴分摊（编造的原因）";
    let written = f
        .service
        .override_social(
            pay(MONTH),
            jia,
            pay_item::SOCIAL_PENSION,
            Some(yuan("500.00")),
            reason,
        )
        .expect("覆盖成功");
    assert_eq!(written, 1);
    // 生效数是覆盖值，系统数是算出来的 352.24，来源是"改过的"
    assert_eq!(
        f.cell(MONTH, jia, pay_item::SOCIAL_PENSION),
        Some((Some(50_000), Some(35_224), EntryOrigin::Override))
    );
    let view = f.view(MONTH);
    assert!(
        line_of(&view, jia)
            .overrides
            .contains(&pay_item::SOCIAL_PENSION.to_string())
    );
    // Q 按覆盖值走：13.21 + 88.06 + 1.00 + 220.00 + 500.00 = 822.27
    assert_eq!(amount(&view, jia, pay_item::SOCIAL_TOTAL), Some(82_227));

    // 恢复系统数
    let written = f
        .service
        .override_social(
            pay(MONTH),
            jia,
            pay_item::SOCIAL_PENSION,
            None,
            "恢复（编造）",
        )
        .expect("恢复成功");
    assert_eq!(written, 1);
    assert_eq!(
        f.cell(MONTH, jia, pay_item::SOCIAL_PENSION),
        Some((Some(35_224), Some(35_224), EntryOrigin::Calculated))
    );
    assert!(
        !line_of(&f.view(MONTH), jia)
            .overrides
            .contains(&pay_item::SOCIAL_PENSION.to_string())
    );

    // 日志：modify / pay_entry，对象是 月份:工号，带原因、不带金额
    let logs = f.audit(codes::audit::MODIFY, codes::entity::PAY_ENTRY);
    assert!(
        logs.iter().any(|entry| entry.entity_id == "2027-03:T0001"
            && entry.summary.contains("改为手工数")
            && entry.summary.contains(reason)),
        "{:?}",
        logs
    );
    assert!(
        logs.iter()
            .all(|entry| !entry.summary.contains("500.00") && !entry.summary.contains("50000")),
        "日志不写金额：{:?}",
        logs
    );
    assert!(
        logs.iter().any(|entry| entry.entity_id == "2027-03:T0001"
            && entry.summary.contains("恢复成系统计算的数")),
        "{:?}",
        logs
    );
}

/// 覆盖的校验：原因必填、非社保项目拒、没启用的库拒、已封账月份拒、负数拒、不在名单 / 不计发拒。
#[test]
fn override_social_validations() {
    // 没启用的库：这五项还是手工项，不走覆盖
    let f = Fixture::new("override_not_enabled");
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    f.create(MONTH, MONTH_PAY_DATE);
    let error = message_of(
        f.service
            .override_social(
                pay(MONTH),
                jia,
                pay_item::SOCIAL_PENSION,
                Some(30_000),
                "原因",
            )
            .expect_err("没启用时拒"),
    );
    assert!(error.contains("还没有启用自动计算"), "{error}");

    // 启用之后的各条校验
    let f = Fixture::new("override_checks");
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    let yi = f.person("T0002", "测试乙");
    f.enroll(jia, Some("4,403.00"));
    enable_auto(&f);
    f.create_calculated(MONTH, MONTH_PAY_DATE);
    f.service
        .set_included(pay(MONTH), yi, false, "secondment", "借调到外单位（编造）")
        .expect("关掉计发");

    // 原因没填
    let error = message_of(
        f.service
            .override_social(
                pay(MONTH),
                jia,
                pay_item::SOCIAL_PENSION,
                Some(30_000),
                "  ",
            )
            .expect_err("原因必填"),
    );
    assert!(error.contains("原因"), "{error}");
    // 不是社保槽的项目
    let error = message_of(
        f.service
            .override_social(pay(MONTH), jia, pay_item::INCOME_TAX, Some(30_000), "原因")
            .expect_err("个税不走这里"),
    );
    assert!(error.contains("不是按基数和比例算的社保项目"), "{error}");
    // 负数
    let error = message_of(
        f.service
            .override_social(pay(MONTH), jia, pay_item::SOCIAL_HPF, Some(-1), "原因")
            .expect_err("扣款项不为负"),
    );
    assert!(error.contains("0 或正数"), "{error}");
    // 不在名单里的人
    let stranger = f.person("T0009", "测试壬");
    let error = message_of(
        f.service
            .override_social(pay(MONTH), stranger, pay_item::SOCIAL_HPF, Some(1), "原因")
            .expect_err("不在名单里"),
    );
    assert!(error.contains("名单"), "{error}");
    // 本月不计发的人
    let error = message_of(
        f.service
            .override_social(pay(MONTH), yi, pay_item::SOCIAL_HPF, Some(1), "原因")
            .expect_err("不计发的人没有可改的计算项"),
    );
    assert!(error.contains("不计发"), "{error}");

    // 已封账的月份：先算出正实发、录扣缴端税额、封账，再试覆盖
    f.enter_system_number(MONTH, jia);
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");
    let error = message_of(
        f.service
            .override_social(
                pay(MONTH),
                jia,
                pay_item::SOCIAL_PENSION,
                Some(30_000),
                "原因",
            )
            .expect_err("已封账的月份拒"),
    );
    assert!(error.contains("封账"), "{error}");
}

// ---------- 快照与复算 ----------

/// 启用的月份封账之后：快照带着参保、基数和社保参数版本，复算逐项一致。
#[test]
fn an_enabled_closed_month_replays_exactly() {
    let f = Fixture::new("replay_enabled");
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    f.enroll(jia, Some("4,403.00"));
    enable_auto(&f);
    f.create_calculated(MONTH, MONTH_PAY_DATE);
    f.enter_system_number(MONTH, jia);
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");

    // 快照的输入里有参保与基数
    let snapshots = f.raw(|conn| {
        let period = repo::pay::pay_period_by_month(conn, pay(MONTH))
            .expect("取月份")
            .expect("月份已经建了");
        repo::pay::pay_snapshots(conn, period.id).expect("读快照")
    });
    assert_eq!(snapshots.len(), 1);
    let doc = snapshot::decode(&snapshots[0].document_json).expect("快照读得出来");
    assert!(
        !doc.input.employees[0].social.is_empty(),
        "快照带参保与基数"
    );
    assert!(
        doc.input
            .rules
            .iter()
            .any(|rule| rule.rule_key == pay_rule::keys::BASE_BOUNDS),
        "快照的参数带社保键"
    );

    // 社保参数改版本也不影响复算（复算不查库）
    f.raw(|conn| {
        let mut rule = PayRule {
            id: PayRuleId(0),
            rule_key: pay_rule::keys::BASE_BOUNDS.to_string(),
            effective_from: hr_domain::dates::YearMonth::parse("2027-04").expect("测试年月有效"),
            value_text: r#"{"upper":"25000.00","lower":"5000.00"}"#.to_string(),
            note: String::new(),
            voided: false,
        };
        repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写新版本");
    });
    let report = f.service.replay_period(pay(MONTH)).expect("复算");
    assert_eq!(report.rows, 1);
    assert_eq!(report.matched, 1, "{:?}", report.mismatches);
    assert!(report.mismatches.is_empty());
    assert!(report.notes.is_empty(), "{:?}", report.notes);
}

/// 第 1 步式的旧快照（K～P 是手工项、输入里没有参保）在启用之后照旧复算通过。
#[test]
fn a_step1_snapshot_replays_after_enabling() {
    let f = Fixture::new("replay_step1");
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    f.create(MONTH, MONTH_PAY_DATE);
    f.manual(MONTH, jia, pay_item::SOCIAL_PENSION, Some("300.00"));
    f.calculate(MONTH);
    f.enter_system_number(MONTH, jia);
    f.service
        .close_period(pay(MONTH), day(MONTH_PAY_DATE), "")
        .expect("封账");

    // 封账之后才启用、登记参保：旧快照走手工项那条路
    enable_auto(&f);
    f.enroll(jia, Some("4,403.00"));
    let report = f.service.replay_period(pay(MONTH)).expect("复算");
    assert_eq!(report.rows, 1);
    assert_eq!(report.matched, 1, "{:?}", report.mismatches);
    assert!(report.mismatches.is_empty());
    assert!(report.notes.is_empty(), "{:?}", report.notes);
}

/// 社保参数改了版本之后：编辑中的月份亮"结果不是最新的"，封账被拦。
#[test]
fn a_rule_version_change_makes_the_month_stale_and_blocks_closing() {
    let f = Fixture::new("stale");
    f.seed_rules();
    let jia = f.person("T0001", "测试甲");
    f.enroll(jia, Some("4,403.00"));
    enable_auto(&f);
    f.create_calculated(MONTH, MONTH_PAY_DATE);
    assert!(!f.view(MONTH).needs_recalc);

    // 新版本：2027-03 起下限 4,500.00（甲的基数 4,403.00 会被截到它，算出来的数就不一样了）
    f.raw(|conn| {
        let mut rule = PayRule {
            id: PayRuleId(0),
            rule_key: pay_rule::keys::BASE_BOUNDS.to_string(),
            effective_from: hr_domain::dates::YearMonth::parse("2027-03").expect("测试年月有效"),
            value_text: r#"{"upper":"22017.00","lower":"4500.00"}"#.to_string(),
            note: String::new(),
            voided: false,
        };
        repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写新版本");
    });

    let view = f.view(MONTH);
    assert!(view.needs_recalc, "参数改了，结果不是最新的");
    // K 的库里的数还是旧的 352.24，系统数也在；重算之后按下限 4,500.00 算
    assert_eq!(amount(&view, jia, pay_item::SOCIAL_PENSION), Some(35_224));
    let check = f.service.close_check(pay(MONTH)).expect("取封账前的检查");
    assert!(
        check
            .blockers
            .iter()
            .any(|error| error.message.contains("结果不是最新的")),
        "{:?}",
        check.blockers
    );
    // 重算之后按下限 4,500.00 算：4,500.00 × 8% = 360.00
    f.calculate(MONTH);
    assert_eq!(
        amount(&f.view(MONTH), jia, pay_item::SOCIAL_PENSION),
        Some(36_000)
    );
}
