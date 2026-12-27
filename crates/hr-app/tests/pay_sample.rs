//! S10 的验收：示例库上的工资与社保数据（二期第 2 步开发方案第三章；交付分册第三章的 S10 口径）。
//!
//! 示例库由 `HrService::with_sample` 建出来：两个月的工资表跟着它传给示例模块的固定时间戳走
//! （`2026-12-01 09:00:00`，存储与服务分册 6.2），所以自动测试里永远是"2026-11 已封账、2026-12 编辑中"。
//! S10 起生成顺序是"参数 → 参保、基数 → **先启用自动计算** → 建月份"（开发方案第三章）：
//! 已封账月份的 K / M / O / 大病 / P 由计算按基数和比例写出、随后封进快照（能复算）；编辑中的月份
//! 留着封账演练要用的几处（考勤扣款造成的实发为负）和社保的几类演示（其他单位代缴、不缴、
//! 内退欠款与自动补扣、借调全额欠款、覆盖的公积金格）。
//!
//! 期望值不抄程序的输出：社保五个槽的数用领域层的纯函数（`social::contribution` + 项目的取整属性）
//! 按参考值和基数现算（费率、上下限、基数是测试自己抄的一份——示例登记错了就比不出来）；
//! 工会经费用 `payroll::union_fee` 按参考值那一版规则算。个税链路不做独立的手算（收入结构复杂），
//! 用"扣款合计 = 社保合计 + 个税、税后 = 应发 − 扣款合计、实发 = 税后 − 工会经费 + 补差"的恒等式
//! 核对，已封账月份另外用快照复算逐项核对。
//!
//! 其余断言：补缺幂等（第二次什么都不写、不记日志）、库里已有更晚的月份时跳过工资表且不启用自动计算。
//! 人名、工号、金额全部是编造的（见 `hr-app` 的 `sample` 模块）；每个测试用自己的临时目录，测完清理。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hr_app::pay::view::{ArrearsRow, PayLineView, PayrollView, WarningKind};
use hr_app::{EmployeeFilter, HrService};
use hr_domain::model::codes;
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, EnrollStatus, PayMethod, PayMonth, PaySource, PeriodStatus, RoundMethod,
    Rounding, StandardSource, TaxPeriod,
};
use hr_domain::pay_rule::{UnionBase, UnionRule};
use hr_domain::payroll::union_fee;
use hr_domain::social::{Bounds, contribution, round_product};
use rust_decimal::Decimal;

/// `with_sample` 传给示例模块的固定时间戳（`crates/hr-app/src/service.rs`；那一行是 WP4 独占的，不要改）。
const AT: &str = "2026-12-01 09:00:00";

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("hr_sys_pay_sample_{}_{tag}", std::process::id()));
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

fn open_sample(tag: &str) -> (Arc<HrService>, TempDir) {
    let dir = TempDir::new(tag);
    let (service, _) = HrService::with_sample(dir.path(), "测试用户").expect("带示例数据打开");
    (service, dir)
}

fn open_empty(tag: &str) -> (Arc<HrService>, TempDir) {
    let dir = TempDir::new(tag);
    let (service, _) = HrService::open(dir.path(), "测试用户").expect("打开数据文件");
    (service, dir)
}

fn day(text: &str) -> hr_domain::civil::Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

/// 元的写法换整数"分"（不用浮点）。
fn cents(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

/// 小数的比例写法换 `Decimal`（"0.08" → 0.08）。
fn rate(text: &str) -> Decimal {
    text.parse().expect("比例写法有效")
}

/// 按姓名找工资表里的一行。
fn line_of<'a>(view: &'a PayrollView, name: &str) -> &'a PayLineView {
    view.lines
        .iter()
        .find(|line| line.name == name)
        .unwrap_or_else(|| panic!("{name} 不在工资表里"))
}

/// 某人格子里某一项目生效的金额（"分"）。
fn amount(line: &PayLineView, code: &str) -> i64 {
    line.amounts
        .get(code)
        .copied()
        .flatten()
        .unwrap_or_else(|| panic!("{} 没有 {} 的数", line.name, code))
}

/// 某人格子里某一项目系统算的数（"分"）。
fn system_amount(line: &PayLineView, code: &str) -> i64 {
    line.system
        .get(code)
        .copied()
        .flatten()
        .unwrap_or_else(|| panic!("{} 没有 {} 的系统数", line.name, code))
}

/// 某人格子里某一项目没有数（不出数的计算列）。
fn has_no_amount(line: &PayLineView, code: &str) -> bool {
    line.amounts.get(code).copied().flatten().is_none()
}

/// 按姓名找员工的编号。
fn employee_id(service: &HrService, name: &str) -> hr_domain::model::EmployeeId {
    service
        .employees(&EmployeeFilter::default())
        .expect("员工列表")
        .into_iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("示例员工 {name} 不在库里"))
        .id
}

/// 操作日志里和工资 / 社保有关的那几条。
fn pay_audit(service: &HrService) -> Vec<hr_domain::model::AuditEntry> {
    service
        .audit_log(None, 2000)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| {
            entry.entity_type.starts_with("pay_") || entry.entity_type.starts_with("social_")
        })
        .collect()
}

// ---------- 参考值与基数（测试自己抄的一份；来源见 docs/phase2-step2/sample-data.md） ----------

/// 2026 年度社保基数上下限（云人社发〔2026〕8 号，已核对原文）：下限 4,403.00、上限 22,017.00。
const BOUNDS: Bounds = Bounds {
    lower_cents: 440_300,
    upper_cents: 2_201_700,
};
/// 公积金 2026-09 起的上下限（昆明市住房公积金管理中心，已核对原文；本单位用一类区）：
/// 下限 2,270.00、上限 32,543.00。
const HPF_BOUNDS: Bounds = Bounds {
    lower_cents: 227_000,
    upper_cents: 3_254_300,
};
/// 参考值的个人费率：养老 8%、失业 0.3%、医疗 2%（已核对原文）；
/// 公积金 8% 是**编造的**（参考值空着，5%～12% 自主申报，示例取的一个数）。
fn rate_pension() -> Decimal {
    rate("0.08")
}
fn rate_unemployment() -> Decimal {
    rate("0.003")
}
fn rate_medical() -> Decimal {
    rate("0.02")
}
fn rate_hpf() -> Decimal {
    rate("0.08")
}
/// 大病医疗个人固定加项：每月 1.00 元（参考值）。
const CRITICAL_CENTS: i64 = 100;

/// 工会经费的参考值规则（`pay_rule` 的默认值）：基数取税后工资、先取整到十元（四舍五入），
/// 乘 0.5% 后取整到元（四舍五入）。
fn union_rule() -> UnionRule {
    UnionRule {
        ratio: rate("0.005"),
        base: UnionBase::AfterTax,
        round_base: Rounding::TenYuan(RoundMethod::HalfUp),
        round_fee: Rounding::Yuan(RoundMethod::HalfUp),
    }
}

/// 按缴费基数、上下限、比例和项目的取整属性，算一个社保槽的期望金额（领域层同一套纯函数）。
fn slot(base: i64, bounds: &Bounds, person_rate: Decimal, rounding: Rounding) -> i64 {
    let product = contribution(base, bounds, person_rate).expect("比例乘得出来");
    round_product(product, rounding).expect("取整取得出来")
}

/// 一个人的基数（"分"）：和示例的登记表同一份（`sample/social.rs` 的按档推法，见说明文档）。
/// 内退档正好是上限、待岗档低于下限；其余按职级档。
fn base_of(employee_no: &str) -> i64 {
    match employee_no {
        // 内退的两位：22,017.00（正好 2026 年度上限）
        "E1996002" | "E2002018" => 2_201_700,
        // 待岗的戚二十八：4,000.00（低于下限，按下限算）
        "E2020031" => 400_000,
        _ => panic!("测试里没列这个人的基数：{employee_no}"),
    }
}

/// 按职级档取基数（同示例的按档推法）。
fn base_by_grade(grade: &str) -> i64 {
    match grade {
        "R11" => 4_000_000,       // 40,000.00：高于社保上限，也高于公积金上限
        "R9" => 3_000_000,        // 30,000.00：高于社保上限、低于公积金上限
        "R7" => 2_500_000,        // 25,000.00：高于社保上限
        "R5" => 1_500_000,        // 15,000.00
        "R4" => 1_300_000,        // 13,000.00
        "R3" => 1_250_000,        // 12,500.00
        "R2" | "R1" => 1_000_000, // 10,000.00
        other => panic!("测试里没有职级 {other} 的基数档"),
    }
}

/// 一个人的五个社保槽期望金额：项目编码 → 金额（"分"）。`own` 的槽才出数：
/// `other_unit_slots` 里的险种（其他单位缴）和 `none_slots` 里的险种（不缴）不出数。
/// 取整属性从库里的工资项目上现读（它本来就是"每个项目一个属性"）。
fn expected_slots(
    rounding_of: impl Fn(&str) -> Rounding,
    base: i64,
    other_unit_slots: &[&str],
    none_slots: &[&str],
) -> BTreeMap<&'static str, i64> {
    let mut slots = BTreeMap::new();
    let is = |list: &[&str], kind: &str| list.contains(&kind);
    if !is(other_unit_slots, "pension") {
        slots.insert(
            pay_item::SOCIAL_PENSION,
            slot(
                base,
                &BOUNDS,
                rate_pension(),
                rounding_of(pay_item::SOCIAL_PENSION),
            ),
        );
    }
    if !is(other_unit_slots, "unemployment") {
        slots.insert(
            pay_item::SOCIAL_UNEMPLOYMENT,
            slot(
                base,
                &BOUNDS,
                rate_unemployment(),
                rounding_of(pay_item::SOCIAL_UNEMPLOYMENT),
            ),
        );
    }
    if !is(other_unit_slots, "medical") && !is(none_slots, "medical") {
        slots.insert(
            pay_item::SOCIAL_MEDICAL,
            slot(
                base,
                &BOUNDS,
                rate_medical(),
                rounding_of(pay_item::SOCIAL_MEDICAL),
            ),
        );
        // 大病跟着医疗的参保状态走（固定加项，不乘基数）
        slots.insert(pay_item::SOCIAL_CRITICAL_ILLNESS, CRITICAL_CENTS);
    }
    if !is(none_slots, "hpf") {
        slots.insert(
            pay_item::SOCIAL_HPF,
            slot(
                base,
                &HPF_BOUNDS,
                rate_hpf(),
                rounding_of(pay_item::SOCIAL_HPF),
            ),
        );
    }
    slots
}

/// 断言一行的五个社保槽正好是按基数和比例算出的期望值，其他单位代缴 / 不缴的槽没有数；
/// 顺便把社保合计 Q 对一遍（Q = 各槽 + 其他单位代缴的 L / N 手工数）。
fn assert_social_cells(
    line: &PayLineView,
    rounding_of: impl Fn(&str) -> Rounding + Copy,
    base: i64,
    other_unit_slots: &[&str],
    none_slots: &[&str],
) -> i64 {
    let expected = expected_slots(rounding_of, base, other_unit_slots, none_slots);
    let mut sum = 0;
    for (code, cents) in &expected {
        assert_eq!(
            amount(line, code),
            *cents,
            "{} 的 {} 应该是按基数和比例算出的 {}",
            line.name,
            code,
            cents
        );
        sum += cents;
    }
    for (code, kind) in [
        (pay_item::SOCIAL_PENSION, "pension"),
        (pay_item::SOCIAL_UNEMPLOYMENT, "unemployment"),
        (pay_item::SOCIAL_MEDICAL, "medical"),
        (pay_item::SOCIAL_CRITICAL_ILLNESS, "medical"),
        (pay_item::SOCIAL_HPF, "hpf"),
    ] {
        let absent =
            !expected_slots(rounding_of, base, other_unit_slots, none_slots).contains_key(code);
        let _ = kind;
        if absent {
            assert!(
                has_no_amount(line, code),
                "{} 的 {} 应该没有数（参保状态不出数）",
                line.name,
                code
            );
        }
    }
    // 其他单位代缴的 L / N 照旧手工（答复③的口径；这里只对卜四八用得到）
    for code in [
        pay_item::SOCIAL_PENSION_OTHER,
        pay_item::SOCIAL_UNEMPLOYMENT_OTHER,
    ] {
        if let Some(Some(cents)) = line.amounts.get(code).copied() {
            sum += cents;
        }
    }
    assert_eq!(
        amount(line, pay_item::SOCIAL_TOTAL),
        sum,
        "{} 的社保合计应该是各槽之和",
        line.name
    );
    sum
}

/// 断言一行的金额链路自洽（工资表页各格是同一套公式算出来的，彼此要能对上）：
/// 扣款合计 = 社保合计 + 个税；税后工资 = 应发 − 扣款合计；工会经费按参考值规则取；
/// 实发 = 税后 − 工会经费 + 补差净额。
fn assert_chain(line: &PayLineView, adjustment_net: i64) {
    let j = amount(line, pay_item::GROSS_PAY);
    let q = amount(line, pay_item::SOCIAL_TOTAL);
    let r = amount(line, pay_item::INCOME_TAX);
    let s = amount(line, pay_item::DEDUCTION_TOTAL);
    let t = amount(line, pay_item::AFTER_TAX);
    let u = amount(line, pay_item::UNION_FEE);
    let v = amount(line, pay_item::NET_PAY);
    assert_eq!(s, q + r, "{} 的扣款合计应该 = 社保合计 + 个税", line.name);
    assert_eq!(t, j - s, "{} 的税后工资应该 = 应发 − 扣款合计", line.name);
    assert_eq!(
        u,
        union_fee(t, &union_rule()).expect("工会经费按参考值规则算得出来"),
        "{} 的工会经费应该按参考值规则算",
        line.name
    );
    assert_eq!(
        v,
        t - u + adjustment_net,
        "{} 的实发应该 = 税后 − 工会经费 + 补差",
        line.name
    );
}

/// 按姓名找补差清单里的记录（过滤条件自己接在后面对）。
fn adjustments_of(
    service: &HrService,
    month: PayMonth,
    name: &str,
) -> Vec<hr_app::pay::view::AdjustmentRow> {
    service
        .adjustments(month)
        .expect("补差清单")
        .into_iter()
        .filter(|row| row.name == name)
        .collect()
}

/// 欠款清单里的某个人。
fn arrears_of<'a>(rows: &'a [ArrearsRow], name: &str) -> &'a ArrearsRow {
    rows.iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("{name} 名下没有欠款"))
}

/// 示例库上两个月的工资表能算：月份、税款所属期、发放日期、名单、社保五槽按基数和比例算出的数、
/// 工资链路自洽、几处特意做的演示（不计发、实发为负、一次性发放、补发、改过的个税和公积金）、
/// 内退与借调的欠款、已封账月份的快照能复算、时间戳都是传入的 `at`（不是"现在"）。
#[test]
fn the_sample_library_calculates_both_months_and_replays_the_closed_one() {
    let (service, dir) = open_sample("payroll");

    // 三个月份跟着 with_sample 的固定时间戳走：2026-08 和 2026-11 已封账、2026-12 编辑中；
    // 2026-08 在社保 2026-09 换挡之前（发放日 2026-09-15、税款所属期 2026-09）
    let periods = service.pay_periods().expect("工资月份");
    assert_eq!(periods.len(), 3, "{:?}", periods);
    let editing = &periods[0];
    let closed = &periods[1];
    let first = &periods[2];
    assert_eq!(editing.month, PayMonth::parse("2026-12").expect("月份"));
    assert_eq!(closed.month, PayMonth::parse("2026-11").expect("月份"));
    assert_eq!(first.month, PayMonth::parse("2026-08").expect("月份"));
    assert_eq!(editing.status, PeriodStatus::Open);
    assert_eq!(closed.status, PeriodStatus::Closed);
    assert_eq!(first.status, PeriodStatus::Closed);
    assert_eq!(
        closed.tax_period,
        TaxPeriod::parse("2026-12").expect("税期")
    );
    assert_eq!(
        editing.tax_period,
        TaxPeriod::parse("2027-01").expect("税期")
    );
    assert_eq!(first.tax_period, TaxPeriod::parse("2026-09").expect("税期"));
    assert_eq!(closed.planned_pay_date, day("2026-12-15"));
    assert_eq!(editing.planned_pay_date, day("2027-01-15"));
    assert_eq!(first.planned_pay_date, day("2026-09-15"));
    // 时间是传入的 `at`，不是"现在"
    assert_eq!(closed.closed_at, AT);
    assert_eq!(closed.closed_by, "示例用户");
    assert_eq!(closed.calculated_at.as_deref(), Some(AT));
    assert_eq!(editing.calculated_at.as_deref(), Some(AT));
    // 自动计算已随示例启用（先启用再建月份）
    assert!(
        service.social_auto_status().expect("启用状态").enabled,
        "示例库的社保自动计算应该是启用状态"
    );

    // 工资项目上现读取整属性（示例登记的项目没有动过属性）
    let items = service.pay_items().expect("工资项目");
    let rounding_of = |code: &str| {
        items
            .iter()
            .find(|item| item.code == code)
            .unwrap_or_else(|| panic!("有工资项目 {code}"))
            .rounding
    };

    // ---- 已封账的 2026-11：名单 33 人，除借调的魏二十五外人人计发 ----
    let closed_view = service.payroll(closed.month).expect("已封账月份的工资表");
    assert_eq!(closed_view.lines.len(), 33);
    let wei = line_of(&closed_view, "魏二十五");
    assert!(!wei.included, "魏二十五在已封账的月份也不计发（借调）");
    assert_eq!(wei.off_reason, "借调");
    assert_eq!(
        closed_view
            .lines
            .iter()
            .filter(|line| line.included)
            .count(),
        32,
        "计发 32 人"
    );

    // 张三丰（R11，年薪最高）：基数 40,000.00 高于社保上限也高于公积金上限——
    // K / M / O 按社保上限截断，P 按公积金上限截断，两列的截断各自独立
    let zhang = line_of(&closed_view, "张三丰");
    assert_eq!(amount(zhang, pay_item::FIXED_WAGE), cents("16,000.00"));
    assert_eq!(
        amount(zhang, pay_item::ADVANCE_PERFORMANCE),
        cents("7,200.00")
    );
    assert_eq!(amount(zhang, pay_item::GROSS_PAY), cents("23,200.00"));
    assert_social_cells(zhang, rounding_of, base_by_grade("R11"), &[], &[]);
    assert_chain(zhang, 0);

    // ---- 已封账的 2026-08：名单同 2026-11（33 人，邹三十还没入职）；它是这个月份存在的意义——
    // ---- 社保 2026-09 换挡之前的月份，换挡前后截断基数不同、同一人同一项目的代扣不同
    let first_view = service.payroll(first.month).expect("最早月份的工资表");
    assert_eq!(first_view.lines.len(), 33);
    assert!(
        !line_of(&first_view, "魏二十五").included,
        "魏二十五在 2026-08 同样借调不计发"
    );
    // 张三丰：基数 40,000.00 高过两个年度的社保上限，但上限不同——
    // 2026-08 还是换挡前的 2025 年度上限 21,789.00，代扣养老 = 21,789.00 × 8% = 1,743.12；
    // 2026-11 已经换挡到 2026 年度上限 22,017.00，同一项 = 22,017.00 × 8% = 1,761.36
    let zhang_first = line_of(&first_view, "张三丰");
    assert_eq!(
        amount(zhang_first, pay_item::SOCIAL_PENSION),
        cents("1,743.12"),
        "换挡前按 21,789.00 截断"
    );
    assert_eq!(
        amount(zhang, pay_item::SOCIAL_PENSION),
        cents("1,761.36"),
        "换挡后按 22,017.00 截断——同一人同一项目，两个月的代扣不同"
    );

    // 钱七（R5）：基数 15,000.00 在上下限之间，不截断
    let qian = line_of(&closed_view, "钱七");
    assert_eq!(amount(qian, pay_item::GROSS_PAY), cents("8,700.00"));
    assert_social_cells(qian, rounding_of, base_by_grade("R5"), &[], &[]);
    assert_chain(qian, 0);

    // 陶二十六（内退）：生活费 3,800.00 不够扣社保个人部分 4,029.75——实发为负但那是社保压出来的，
    // 计算自动记了欠款（编辑中的月份也不补扣：他的实发一直是负的，没有可扣的）
    let tao = line_of(&closed_view, "陶二十六");
    assert_eq!(amount(tao, pay_item::FIXED_AMOUNT), cents("3,800.00"));
    assert_eq!(amount(tao, pay_item::GROSS_PAY), cents("3,800.00"));
    let q = assert_social_cells(tao, rounding_of, base_of("E1996002"), &[], &[]);
    assert_eq!(q, cents("4,029.75"), "按上限截断后的五项合计");
    assert_eq!(
        amount(tao, pay_item::INCOME_TAX),
        0,
        "收入够不着起征点，个税为 0"
    );
    assert_chain(tao, 0);
    assert_eq!(
        amount(tao, pay_item::NET_PAY),
        -cents("229.75"),
        "生活费不够扣，实发为负（已记欠款）"
    );

    // 姜二十七（内退）：同样不够扣
    let jiang = line_of(&closed_view, "姜二十七");
    assert_eq!(amount(jiang, pay_item::FIXED_AMOUNT), cents("3,200.00"));
    assert_social_cells(jiang, rounding_of, base_of("E2002018"), &[], &[]);
    assert_eq!(amount(jiang, pay_item::INCOME_TAX), 0);
    assert_chain(jiang, 0);
    assert_eq!(amount(jiang, pay_item::NET_PAY), -cents("829.75"));

    // 戚二十八（待岗）：基数 4,000.00 低于下限 4,403.00，按下限算
    let qi = line_of(&closed_view, "戚二十八");
    assert_eq!(amount(qi, pay_item::FIXED_AMOUNT), cents("2,000.00"));
    let q = assert_social_cells(qi, rounding_of, base_of("E2020031"), &[], &[]);
    assert_eq!(q, cents("774.51"), "低于下限的基数按下限 4,403.00 算");
    assert_chain(qi, 0);
    assert!(
        amount(qi, pay_item::NET_PAY) > 0,
        "已封账的月份他还没有考勤扣款，实发为正"
    );

    // 卜四八：养老、失业是其他单位缴——K / M 不出数，L / N 照旧手工给数，医疗 / 大病 / 照常出
    let bu = line_of(&closed_view, "卜四八");
    assert_eq!(amount(bu, pay_item::SOCIAL_PENSION_OTHER), cents("640.00"));
    assert_eq!(
        amount(bu, pay_item::SOCIAL_UNEMPLOYMENT_OTHER),
        cents("16.00")
    );
    assert_social_cells(
        bu,
        rounding_of,
        base_by_grade("R4"),
        &["pension", "unemployment"],
        &[],
    );

    // 何二二：公积金不缴——P 不出数
    let he = line_of(&closed_view, "何二二");
    assert_social_cells(he, rounding_of, base_by_grade("R1"), &[], &["hpf"]);
    assert_chain(he, 0);

    // 备注写进了两个人的文字项
    assert_eq!(
        line_of(&closed_view, "张三丰")
            .texts
            .get(pay_item::REMARK)
            .map(String::as_str),
        Some("本月起薪级调整，具体见人事通知（示例数据）")
    );

    // ---- 编辑中的 2026-12：名单 34 人、计发 33（魏二十五不计发）----
    let editing_view = service.payroll(editing.month).expect("编辑中月份的工资表");
    assert_eq!(editing_view.lines.len(), 34);
    assert_eq!(
        editing_view
            .lines
            .iter()
            .filter(|line| line.included)
            .count(),
        33,
        "计发 33 人"
    );
    assert!(!line_of(&editing_view, "魏二十五").included);

    // 月中入职和当月离职的人按在职计薪天数折算（社保不折算：整月照扣）
    let xie = line_of(&editing_view, "谢二十九");
    assert_eq!(amount(xie, pay_item::FIXED_WAGE), cents("2,298.85"));
    assert_eq!(
        amount(xie, pay_item::ADVANCE_PERFORMANCE),
        cents("1,034.48")
    );
    assert_eq!(amount(xie, pay_item::GROSS_PAY), cents("3,333.33"));
    let q = assert_social_cells(xie, rounding_of, base_by_grade("R3"), &[], &[]);
    assert_eq!(q, cents("2,288.50"), "月中离职的人社保不折算，整月照扣");
    let zou = line_of(&editing_view, "邹三十");
    assert_eq!(amount(zou, pay_item::FIXED_WAGE), cents("2,942.53"));
    assert_eq!(amount(zou, pay_item::GROSS_PAY), cents("4,266.67"));
    assert_social_cells(zou, rounding_of, base_by_grade("R2"), &[], &[]);

    // 张三丰的编辑中行：一次性发放 36,000.00 只进实发，不进应发
    let zhang = line_of(&editing_view, "张三丰");
    assert_eq!(amount(zhang, pay_item::GROSS_PAY), cents("23,200.00"));
    assert_social_cells(zhang, rounding_of, base_by_grade("R11"), &[], &[]);
    let zhang_net = editing_view
        .adjustment_net
        .get(&employee_id(&service, "张三丰"))
        .copied()
        .unwrap_or_default();
    assert_eq!(zhang_net, cents("36,000.00"), "一次性发放挂在张三丰名下");
    assert_chain(zhang, zhang_net);

    // 吴十（R2，年薪制）：编辑中的月份有一笔不计税的补发 5,000.00（退票重发），整条链路手算得出来
    let wu = line_of(&editing_view, "吴十");
    assert_eq!(amount(wu, pay_item::FIXED_WAGE), cents("4,000.00"));
    assert_eq!(amount(wu, pay_item::GROSS_PAY), cents("5,800.00"));
    let q = assert_social_cells(wu, rounding_of, base_by_grade("R2"), &[], &[]);
    assert_eq!(q, cents("1,831.00"));
    assert_eq!(
        amount(wu, pay_item::INCOME_TAX),
        0,
        "不计税的补发不进个税，收入也够不着起征点"
    );
    let wu_net = editing_view
        .adjustment_net
        .get(&employee_id(&service, "吴十"))
        .copied()
        .unwrap_or_default();
    assert_eq!(wu_net, cents("5,000.00"));
    assert_chain(wu, wu_net);
    assert_eq!(
        amount(wu, pay_item::NET_PAY),
        cents("8,949.00"),
        "税后 3,969.00 − 工会 20.00 + 补发 5,000.00"
    );

    // 姜二十七的编辑中行：生活费从 3,200.00 上调到 4,600.00（新的一段薪酬标准）——
    // 实发由负转正，计算自动补扣了上月的欠款（补扣额以补扣前的实发为上限），实发正好归零
    let jiang = line_of(&editing_view, "姜二十七");
    assert_eq!(amount(jiang, pay_item::FIXED_AMOUNT), cents("4,600.00"));
    assert_social_cells(jiang, rounding_of, base_of("E2002018"), &[], &[]);
    assert_eq!(amount(jiang, pay_item::INCOME_TAX), 0);
    let jiang_net = editing_view
        .adjustment_net
        .get(&employee_id(&service, "姜二十七"))
        .copied()
        .unwrap_or_default();
    assert_eq!(
        jiang_net,
        -cents("567.25"),
        "自动补扣上月的欠款，扣到实发不为负为止"
    );
    assert_chain(jiang, jiang_net);
    assert_eq!(amount(jiang, pay_item::NET_PAY), 0, "补扣以实发不为负为限");
    let jiang_standards = service
        .salary_standards(Some(employee_id(&service, "姜二十七")))
        .expect("薪酬标准");
    assert_eq!(
        jiang_standards.len(),
        2,
        "内退生活费 + 编辑中月份上调的一段"
    );
    let raised = jiang_standards
        .iter()
        .find(|row| {
            row.standard.effective_from
                == hr_domain::dates::YearMonth::parse("2026-12").expect("月")
        })
        .expect("上调的那一段")
        .standard
        .clone();
    assert_eq!(raised.amount_cents, cents("4,600.00"));
    assert_eq!(raised.method, PayMethod::Monthly);

    // 陶二十六的编辑中行：实发还是负的（没有可扣的），这个月又记了一笔欠款，没有补扣
    let tao = line_of(&editing_view, "陶二十六");
    assert_eq!(
        amount(tao, pay_item::NET_PAY),
        -cents("229.75"),
        "和上月一样：生活费不够扣"
    );
    assert!(
        adjustments_of(&service, editing.month, "陶二十六")
            .iter()
            .all(|row| row.record.voided),
        "陶二十六没有一笔（未作废的）补扣：他的实发一直是负的"
    );

    // 戚二十八的编辑中行：考勤扣款 2,600.00 比生活费 2,000.00 还多——负实发是考勤扣款造成的
    // （扣社保之前就已经是负的），不是社保压出来的，所以不自动记欠款、封账照旧拦住要说明
    let qi = line_of(&editing_view, "戚二十八");
    assert_eq!(amount(qi, pay_item::FIXED_AMOUNT), cents("2,000.00"));
    assert_eq!(
        amount(qi, pay_item::GROSS_PAY),
        -cents("600.00"),
        "考勤扣款从应发里扣：2,000.00 − 2,600.00"
    );
    let q = assert_social_cells(qi, rounding_of, base_of("E2020031"), &[], &[]);
    assert_eq!(q, cents("774.51"), "待岗的人社保照常按基数扣");
    assert_chain(qi, 0);
    assert_eq!(amount(qi, pay_item::NET_PAY), -cents("1,374.51"));

    // 提醒的三种（二期第 2 步 1.5）：社保造成的负实发（已记欠款）、自动补扣、其他原因的负实发
    let warning_of = |name: &str| {
        editing_view
            .warnings
            .iter()
            .find(|warning| warning.name == name)
            .unwrap_or_else(|| panic!("{name} 应该在提醒里"))
    };
    assert_eq!(
        warning_of("陶二十六").kind,
        WarningKind::ArrearsCharged,
        "社保压出来的负实发标成「已记欠款」"
    );
    assert_eq!(warning_of("陶二十六").net_cents, Some(-cents("229.75")));
    assert_eq!(
        warning_of("姜二十七").kind,
        WarningKind::ArrearsRecovered,
        "自动补扣了欠款的人有一条「已补扣」提醒"
    );
    let qi_warning = warning_of("戚二十八");
    assert_eq!(
        qi_warning.kind,
        WarningKind::NegativeNet,
        "考勤扣款造成的负实发还是「实发为负」"
    );
    assert!(qi_warning.negative_note.is_empty(), "故意留着没处理");

    // 李四方的公积金在这个月被"改为手工数"（编造的补缴分摊）：格上有"改过"记号、
    // 生效数是改过的 1,800.00、系统数保留、原因记进操作日志
    let li = line_of(&editing_view, "李四方");
    assert!(
        li.overrides.iter().any(|code| code == pay_item::SOCIAL_HPF),
        "李四方的公积金格有改过的记号：{:?}",
        li.overrides
    );
    assert_eq!(amount(li, pay_item::SOCIAL_HPF), cents("1,800.00"));
    assert_eq!(
        system_amount(li, pay_item::SOCIAL_HPF),
        slot(
            base_by_grade("R7"),
            &HPF_BOUNDS,
            rate_hpf(),
            rounding_of(pay_item::SOCIAL_HPF)
        ),
        "系统数还是按基数和比例算的那个数"
    );
    let audit = pay_audit(&service);
    assert!(
        audit.iter().any(|entry| {
            entry.entity_type == codes::entity::PAY_ENTRY
                && entry.summary.contains("李四方")
                && entry.summary.contains("公积金补缴分摊")
        }),
        "覆盖的原因记进了操作日志：{:?}",
        audit
            .iter()
            .filter(|entry| entry.entity_type == codes::entity::PAY_ENTRY)
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );

    // 王小五的个税被按扣缴端的数改过：生效的数 = 系统数 − 12.34，角上有记号
    let wang = line_of(&editing_view, "王小五");
    assert!(
        wang.overrides
            .iter()
            .any(|code| code == pay_item::INCOME_TAX),
        "王小五的个税有记号：{:?}",
        wang.overrides
    );
    assert_eq!(
        amount(wang, pay_item::INCOME_TAX),
        system_amount(wang, pay_item::INCOME_TAX) - cents("12.34"),
        "生效的数是按扣缴端的数改过的"
    );

    // ---- 欠款台账：三类人的余额（应扣合计与补扣都能从基数和比例推出来）----
    // 内退档（基数 22,017.00）的个人部分合计：2026-08 社保上限还是换挡前的 21,789.00 →
    // 1,743.12(K) + 65.37(M，四舍五入到分) + 435.78(O) + 1.00(大病) = 2,245.27；
    // 公积金的换挡只是上限 32,470.00 → 32,543.00 的变化，基数 22,017.00 低于两个上限、两个月都不截断，
    // P = 22,017.00 × 8% = 1,761.36 → 到元 = 1,761.00；合计 2026-08 是 4,006.27、
    // 2026-11 起社保上限换到 22,017.00 → 1,761.36 + 66.05 + 440.34 + 1.00 + 1,761.00 = 4,029.75
    let arrears = service.arrears_list().expect("欠款清单");
    // 内退的陶二十六：三个月各记一笔（实发不够扣的差额），没有补扣。
    // 2026-08：3,800.00 − 4,006.27 = −206.27（换挡前的社保上限）；2026-11、2026-12：3,800.00 − 4,029.75 = −229.75
    let tao_row = arrears_of(&arrears, "陶二十六");
    assert_eq!(tao_row.balance_cents, cents("206.27") + 2 * cents("229.75"));
    assert_eq!(
        tao_row.earliest_month,
        Some(PayMonth::parse("2026-08").expect("月份")),
        "最早一笔未还的欠款在最早的演示月份"
    );
    assert_eq!(tao_row.entries.len(), 3, "三个月各一笔，都是计算自动记的");
    // 内退的姜二十七：2026-08 欠 3,200.00 − 4,006.27 = 806.27、2026-11 欠 3,200.00 − 4,029.75 = 829.75，
    // 编辑中的月份生活费上调到 4,600.00，计算自动补扣 567.25（补扣前实发：4,600.00 − 4,029.75 − 工会 3.00），
    // 还剩 806.27 + 829.75 − 567.25 = 1,068.77 没还完
    let jiang_row = arrears_of(&arrears, "姜二十七");
    assert_eq!(
        jiang_row.balance_cents,
        cents("806.27") + cents("829.75") - cents("567.25")
    );
    assert_eq!(jiang_row.entries.len(), 3);
    let jiang_back_deducts = adjustments_of(&service, editing.month, "姜二十七");
    let back_deduct = jiang_back_deducts
        .iter()
        .find(|row| row.record.kind == AdjustmentKind::BackDeduct && !row.record.voided)
        .expect("姜二十七有一笔自动补扣");
    assert!(back_deduct.auto, "补扣是系统生成的（清单里标「系统生成」）");
    assert_eq!(back_deduct.record.amount_cents, -cents("567.25"));
    assert!(
        back_deduct.record.reason.contains("2026-08"),
        "补扣的原因带「自 YYYY-MM 起」，从最早一笔未还的欠款算起：{}",
        back_deduct.record.reason
    );
    // 借调的魏二十五：不计发但参保照缴，每月全额记欠款、逐月增长，没有一笔补扣。
    // 她的基数 15,000.00 在换挡前后的上下限之内（4,357.00～21,789.00 / 4,403.00～22,017.00），
    // 三个月的个人部分合计都是 2,746.00
    let wei_row = arrears_of(&arrears, "魏二十五");
    let wei_monthly = cents("2,746.00");
    assert_eq!(wei_row.balance_cents, 3 * wei_monthly);
    assert_eq!(wei_row.entries.len(), 3, "三个月各一笔全额");
    let wei_adjustments = adjustments_of(&service, editing.month, "魏二十五");
    assert!(
        wei_adjustments
            .iter()
            .filter(|row| row.record.kind == AdjustmentKind::BackDeduct)
            .all(|row| row.record.voided),
        "魏二十五名下没有未作废的补扣（不计发的人没工资可扣）"
    );

    // 缴费明细导出的人数和工资表一致（开发方案 4.1）：明细按参保算人，工资表按名单算人
    let closed_export = service
        .export_social_detail(closed.month, dir.path().join("明细-已封账"), false)
        .expect("导出已封账月份的缴费明细");
    assert_eq!(closed_export.employees, 33);
    assert_eq!(
        closed_export.rows,
        33 * 6 - 1,
        "每人六个险种一行，何二二的公积金不缴没有行"
    );
    let editing_export = service
        .export_social_detail(editing.month, dir.path().join("明细-编辑中"), false)
        .expect("导出编辑中月份的缴费明细");
    assert_eq!(editing_export.employees, 34);
    assert_eq!(editing_export.rows, 34 * 6 - 1);

    // 已封账月份的快照一人一行、复算一致（输入里带着参保、基数和参数版本，复算不查库）
    let replay = service.replay_period(closed.month).expect("复算");
    assert_eq!(replay.rows, 33);
    assert_eq!(replay.matched, 33, "{:?}", replay.mismatches);
    assert!(replay.mismatches.is_empty());
    assert!(replay.notes.is_empty(), "{:?}", replay.notes);

    // 编辑中的月份故意留着"考勤扣款造成的负实发没处理"：直接点封账会被拦住（封账演练第 ⑧ 步的前提）；
    // 社保造成的负实发（陶二十六）不拦，确认框里注明已记欠款
    let check = service.close_check(editing.month).expect("封账前的检查");
    assert!(
        check
            .blockers
            .iter()
            .any(|error| error.message.contains("实发工资为负")),
        "{:?}",
        check.blockers
    );
    assert_eq!(
        check
            .blockers
            .iter()
            .filter(|error| error.message.contains("戚二十八"))
            .count(),
        1,
        "拦住的只有考勤扣款造成的那一行"
    );
    let tao_negative = check
        .negative_rows
        .iter()
        .find(|row| row.name == "陶二十六")
        .expect("社保造成的负实发也列在确认框里");
    assert_eq!(tao_negative.kind, WarningKind::ArrearsCharged);
    assert_eq!(check.negative_rows.len(), 2, "陶二十六、戚二十八两行");
    // 已封账的月份不能再次封账（检查直接报错）
    let again = service
        .close_check(closed.month)
        .expect_err("已封账月份不能再封");
    assert!(again.to_string().contains("封账"), "{again}");

    // 个税资料的几处演示（交付分册 3.5）：期初累计数还是启用自动计算之前口径的历史数据，
    // 给最早的演示月（2026-08）的税款所属期的上一期——截至 2026-08、n=8。
    // 张三丰（截至 2026-08 的口径，月应发按 2026-08 生效的那段标准，和 2026-11 一样是 23,200.00）：
    // 累计收入 = 8 × 23,200.00 = 185,600.00；三险一金 = 8 × 3,931.00 = 31,448.00；
    // 专项扣除（子女教育 2,000.00 + 赡养老人 3,000.00）= 8 × 5,000.00 = 40,000.00；
    // 累计应纳税所得额 = 185,600.00 − 8×5,000.00 − 31,448.00 − 40,000.00 = 74,152.00，
    // 落在预扣率第二档（36,000～144,000：10%、速算扣除 2,520.00）→ 74,152.00×10% − 2,520.00 = 4,895.20
    let openings = service.tax_openings(2026).expect("期初累计数");
    let zhang_opening = openings
        .iter()
        .find(|row| row.employee_id == employee_id(&service, "张三丰"))
        .expect("张三丰的期初累计数");
    assert_eq!(
        zhang_opening.as_of_month,
        TaxPeriod::parse("2026-08").expect("税期")
    );
    assert_eq!(zhang_opening.cumulative_income_cents, cents("185,600.00"));
    assert_eq!(
        zhang_opening.cumulative_special_deduction_cents,
        cents("31,448.00")
    );
    assert_eq!(
        zhang_opening.cumulative_extra_deduction_cents,
        cents("40,000.00")
    );
    assert_eq!(zhang_opening.cumulative_tax_cents, cents("4,895.20"));
    assert_eq!(zhang_opening.months_employed, 8);
    let zou_openings = openings
        .iter()
        .filter(|row| row.employee_id == employee_id(&service, "邹三十"))
        .count();
    assert_eq!(zou_openings, 0, "月中入职的人没有期初累计数");
    // 孔二十一的子女教育从已封账月份的税款所属期起（追溯的例子）
    let kong = service
        .tax_deductions(Some(employee_id(&service, "孔二十一")))
        .expect("扣除记录");
    let kong_child = kong
        .iter()
        .find(|row| row.record.kind == "child_education")
        .expect("孔二十一的子女教育扣除");
    assert_eq!(
        kong_child.record.start_month,
        TaxPeriod::parse("2026-12").expect("税期")
    );
    // 华二十三的金额超过参考标准（2,500.00 > 2,000.00）
    let hua = service
        .tax_deductions(Some(employee_id(&service, "华二十三")))
        .expect("扣除记录");
    assert_eq!(hua[0].record.amount_cents, cents("2,500.00"));

    // 薪酬标准的几处演示（交付分册 3.4）
    let zhao = service
        .salary_standards(Some(employee_id(&service, "赵六")))
        .expect("薪酬标准");
    let rows: Vec<_> = zhao.iter().map(|row| &row.standard).collect();
    assert_eq!(rows.len(), 2, "赵六有两段：{:?}", rows);
    let latest = rows
        .iter()
        .find(|row| {
            row.effective_from == hr_domain::dates::YearMonth::parse("2026-11").expect("月")
        })
        .expect("调薪那段");
    assert_eq!(latest.amount_cents, cents("180,000.00"));
    let earlier = rows
        .iter()
        .find(|row| {
            row.effective_from == hr_domain::dates::YearMonth::parse("2021-05").expect("月")
        })
        .expect("旧的那段");
    assert_eq!(earlier.amount_cents, cents("150,000.00"));
    assert_eq!(
        earlier.effective_to.map(|month| month.display()),
        Some("2026-10".to_string()),
        "旧的一段被调薪截止到前一个月"
    );
    // 内退的两段来源是"办内退时生成"（姜二十七另有一段上调的，见上面）
    let tao_standards = service
        .salary_standards(Some(employee_id(&service, "陶二十六")))
        .expect("薪酬标准");
    assert_eq!(tao_standards.len(), 1);
    assert_eq!(
        tao_standards[0].standard.source,
        StandardSource::EarlyRetirement
    );
    assert_eq!(tao_standards[0].standard.method, PayMethod::Monthly);
    assert_eq!(tao_standards[0].standard.amount_cents, cents("3,800.00"));

    // 规则参数：发薪日两项是演示值"15 日、次月发"（交付分册 3.2、3.6）
    let rules = service.pay_rules().expect("工资规则");
    let payday = rules
        .iter()
        .find(|view| view.key == "pay.pay_day")
        .expect("发薪日参数");
    let current = payday.current.as_ref().expect("演示库里设置过了");
    assert_eq!(current.value_text, "15");
    let lag = rules
        .iter()
        .find(|view| view.key == "pay.pay_month_lag")
        .expect("发放月份差参数");
    assert_eq!(lag.current.as_ref().expect("设置过了").value_text, "1");

    // 工资示例的每一步都记了日志，时间都是 `at`（交付分册 3.10：日志和真实操作一样）。
    // 启动时的预置（工资项目、上月月末人数快照）也写 pay_ 开头的日志、时间是打开程序的时刻，
    // 操作人是打开程序的人（`with_sample` 传的"测试用户"），不在断言范围里；示例数据统一是"示例用户"
    let audit = pay_audit(&service);
    assert!(
        audit
            .iter()
            .any(|entry| entry.entity_type == "pay_period" && entry.summary.contains("新建")),
        "{:?}",
        audit
    );
    assert!(
        audit.iter().any(|entry| entry.action == "close_period"),
        "有封账的日志：{:?}",
        audit
    );
    // 启用自动计算也有日志（S3 的用例写的）
    assert!(
        audit.iter().any(|entry| {
            entry.entity_type == codes::entity::PAY_ITEM
                && entry.summary.contains("启用社保公积金自动计算")
        }),
        "有启用自动计算的日志：{:?}",
        audit
            .iter()
            .filter(|entry| entry.summary.contains("启用"))
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );
    let demo_writes = audit.iter().filter(|entry| entry.actor == "示例用户");
    assert!(
        demo_writes.clone().all(|entry| entry.acted_at == AT),
        "工资示例的日志时间都取传入的 at：{:?}",
        demo_writes
            .filter(|entry| entry.acted_at != AT)
            .map(|entry| (entry.entity_type.clone(), entry.acted_at.clone()))
            .collect::<Vec<_>>()
    );
}

/// 示例库里的九类社保情形各有其人（二期第 2 步开发方案第三章；第 7 条"跨换挡的已封账月份"没建——
/// 演示月份都在 2026-09 换挡之后，见 `docs/phase2-step2/sample-data.md`；换挡的两版参数在库里）。
#[test]
fn the_social_scenarios_each_have_their_person_in_the_sample() {
    let (service, _dir) = open_sample("scenarios");

    let filter = hr_app::pay::view::SocialFilter::new();
    let enrollments = service.enrollments(filter).expect("参保清单");
    // 在册的 34 人（含内退、待岗、月中入职、当月离职的；退休、离职、已作废的不在）× 六个险种
    assert_eq!(enrollments.len(), 34 * 6, "每人六个险种各一段参保");
    let bases = service
        .social_bases(hr_app::pay::view::SocialFilter::new())
        .expect("基数清单");
    assert_eq!(bases.len(), 34 * 6, "每人六个险种各一段基数");

    let rows_of = |no: &str| -> Vec<_> {
        enrollments
            .iter()
            .filter(|row| row.employee_no == no)
            .map(|row| (row.enrollment.kind.as_str(), row.enrollment.status))
            .collect::<Vec<_>>()
    };
    // 第 1 条：全员本单位缴（抽查两个人）
    for (kind, status) in rows_of("E2018001") {
        assert_eq!(status, EnrollStatus::Own, "张三丰的{kind}是本单位缴");
    }
    assert_eq!(rows_of("E2011031").len(), 6, "借调的魏二十五也参保照缴");
    // 第 2 条：戚二十八的基数低于下限（按下限算的金额在上一条测试里核对）
    let qi_base = bases
        .iter()
        .find(|row| row.employee_no == "E2020031" && row.base.kind.as_str() == "pension")
        .expect("戚二十八的养老基数");
    assert_eq!(
        qi_base.base.base_cents,
        cents("4,000.00"),
        "登记的是截断前的值 4,000.00"
    );
    // 第 3 条：卜四八养老、失业是其他单位缴，其余四个险种本单位缴
    let bu = rows_of("E2020028");
    assert_eq!(bu.len(), 6);
    for (kind, status) in &bu {
        let expected = match *kind {
            "pension" | "unemployment" => EnrollStatus::OtherUnit,
            _ => EnrollStatus::Own,
        };
        assert_eq!(*status, expected, "卜四八的{kind}参保状态");
    }
    // 第 4 条：何二二的公积金不缴
    let he = rows_of("E2024030");
    assert_eq!(he.len(), 6);
    for (kind, status) in &he {
        let expected = if *kind == "hpf" {
            EnrollStatus::None
        } else {
            EnrollStatus::Own
        };
        assert_eq!(*status, expected, "何二二的{kind}参保状态");
    }
    // 第 5、6 条（内退欠款、借调全额欠款）在上一条测试的欠款台账部分核对；
    // 第 8 条（覆盖的公积金格）也在上一条。这里补第 9 条：参数的参考值和编造值。
    let rules = service.pay_rules().expect("工资规则");
    let current_of = |key: &str| -> String {
        rules
            .iter()
            .find(|view| view.key == key)
            .unwrap_or_else(|| panic!("有参数 {key}"))
            .current
            .as_ref()
            .expect("示例库里设置过了")
            .value_text
            .clone()
    };
    assert_eq!(
        current_of("social.rate_pension"),
        r#"{"unit":"0.16","person":"0.08"}"#
    );
    assert_eq!(
        current_of("social.rate_unemployment"),
        r#"{"unit":"0.007","person":"0.003"}"#
    );
    assert_eq!(
        current_of("social.rate_medical"),
        r#"{"unit":"0.099","person":"0.02"}"#
    );
    assert_eq!(
        current_of("social.rate_maternity"),
        r#"{"unit":"0","person":"0"}"#
    );
    // 工伤单位费率是编造的 0.9%（参考值空着：行业基准 0.2%～1.9% 由单位录）
    assert_eq!(
        current_of("social.rate_injury"),
        r#"{"unit":"0.009","person":"0"}"#
    );
    // 公积金比例是编造的 8%（参考值空着：5%～12% 自主申报）
    assert_eq!(current_of("social.rate_hpf"), r#"{"rate":"0.08"}"#);
    assert_eq!(
        current_of("social.critical_illness"),
        r#"{"unit":"37.70","person":"1.00"}"#
    );

    // 换挡的两版上下限（第 7 条的参数基础）：现行是 2026-09 起的 2026 年度数，前面还有一版换挡前的旧数
    let bounds = rules
        .iter()
        .find(|view| view.key == "social.base_bounds")
        .expect("社保基数上下限");
    let switch_month = hr_domain::dates::YearMonth::parse("2026-09").expect("换挡月份");
    let current = bounds.current.as_ref().expect("设置过了");
    assert_eq!(
        current.effective_from, switch_month,
        "现行的是换挡后的那一版"
    );
    assert_eq!(
        current.value_text,
        r#"{"upper":"22017.00","lower":"4403.00"}"#
    );
    let older = bounds
        .versions
        .iter()
        .find(|rule| rule.effective_from != switch_month)
        .expect("换挡之前还有一版");
    assert_eq!(
        older.value_text, r#"{"upper":"21789.00","lower":"4357.00"}"#,
        "换挡前用 2025 年度的数"
    );
    let hpf = rules
        .iter()
        .find(|view| view.key == "social.hpf_bounds")
        .expect("公积金上下限");
    assert_eq!(
        hpf.current.as_ref().expect("设置过了").effective_from,
        switch_month
    );
    // 公积金上下限只存本单位的一个下限（示例按一类区）；2026-12-27 起不再分档、没有"用哪一档"的参数
    assert_eq!(
        hpf.current.as_ref().map(|rule| rule.value_text.as_str()),
        Some(r#"{"upper":"32543.00","lower":"2270.00"}"#)
    );
    assert!(!hpf.current_is_legacy, "新生成的示例库是现行的存法");
    assert_eq!(
        hpf.versions.len(),
        2,
        "公积金上下限也是两版（年初的旧数 + 9 月起的新数）"
    );
    assert_eq!(
        hpf.versions
            .iter()
            .find(|rule| rule.effective_from != switch_month)
            .map(|rule| rule.value_text.as_str()),
        Some(r#"{"upper":"32470.00","lower":"2170.00"}"#),
        "换挡前用 2025 年度的数（一类区的下限）"
    );
    assert!(
        !rules.iter().any(|view| view.key == "social.hpf_district"),
        "「本单位公积金下限用哪一档」不再登记，清单里没有它"
    );
}

/// 补缺是幂等的（WP39 验收）：对已经带全部示例数据的库再补一次，什么都不补、操作日志不增加。
#[test]
fn a_second_top_up_writes_nothing_new() {
    let (service, _dir) = open_sample("top_up_twice");
    let before = service.audit_log(None, 2000).expect("日志").len();

    let (result, _backup) = service.top_up_sample().expect("再补一次");
    assert!(result.added.is_empty(), "{:?}", result.added);
    assert!(result.filled_parameters.is_empty());
    assert!(result.payroll.is_empty(), "{:?}", result.payroll);
    assert!(
        result.payroll_skipped.is_none(),
        "{:?}",
        result.payroll_skipped
    );
    // 社保（S10）：都已经在库里了，这次既不启用也不说话
    assert!(!result.social_auto_enabled);
    assert!(result.social_note.is_none());
    let after = service.audit_log(None, 2000).expect("日志").len();
    assert_eq!(after, before, "第二次补缺不写、不记日志");
}

/// 库里已经有比演示月份更晚的工资表时（交付分册 3.11 + S10 的补缺规则）：人员、参数、参保基数、
/// 薪酬标准、扣除记录、期初累计数照补，两个月的工资表跳过；**不启用自动计算**（五个项目保持
/// 手工项，K～P 照旧手工录），并在结果里说明原因、带去路。
#[test]
fn a_library_that_already_has_a_later_period_skips_the_demo_payroll() {
    let (service, _dir) = open_empty("skip_payroll");
    // 先建一个比演示月份更晚的月份（2027-05）；空库里还没有员工，名单是空的
    service
        .create_period(
            PayMonth::parse("2027-05").expect("月份"),
            day("2027-06-15"),
            Some(TaxPeriod::parse("2027-06").expect("税期")),
        )
        .expect("先建一个更晚的月份");

    let (result, _backup) = service.top_up_sample().expect("补示例数据");
    assert!(
        result.added.contains(&"戚二十八"),
        "示例员工照补：{:?}",
        result.added
    );
    assert!(
        result.filled_parameters.contains(&"retirement.age_table"),
        "参数照填：{:?}",
        result.filled_parameters
    );
    assert!(result.payroll.is_empty(), "{:?}", result.payroll);
    let reason = result.payroll_skipped.expect("跳过的原因要说明");
    assert!(reason.contains("没有补"), "{reason}");
    // 社保（S10）：没有启用，说明带着去路
    assert!(
        !result.social_auto_enabled,
        "已有更晚的工资月份时不启用自动计算"
    );
    let note = result.social_note.expect("不启用的说明要给");
    assert!(note.contains("没有启用"), "{note}");
    assert!(note.contains("缴费参数"), "说明里带去路：{note}");

    // 五个项目还是手工项（K～P 照旧手工录）
    let items = service.pay_items().expect("工资项目");
    for code in [
        pay_item::SOCIAL_PENSION,
        pay_item::SOCIAL_UNEMPLOYMENT,
        pay_item::SOCIAL_MEDICAL,
        pay_item::SOCIAL_CRITICAL_ILLNESS,
        pay_item::SOCIAL_HPF,
    ] {
        let item = items
            .iter()
            .find(|item| item.code == code)
            .unwrap_or_else(|| panic!("有工资项目 {code}"));
        assert_eq!(
            item.source,
            PaySource::Manual,
            "{code} 在没启用自动计算的库里还是手工项"
        );
    }
    // 演示月份没有补，但补进来的示例员工带着参保和基数（员工档案数据，跟启用无关）
    assert!(
        !service
            .enrollments(hr_app::pay::view::SocialFilter::new())
            .expect("参保清单")
            .is_empty(),
        "补进来的示例员工带着参保信息"
    );

    // 人员、薪酬标准照补（工资表跳过了）
    assert_eq!(
        service
            .salary_standards(Some(employee_id(&service, "张三丰")))
            .expect("薪酬标准")
            .len(),
        1
    );
    let periods = service.pay_periods().expect("工资月份");
    assert_eq!(periods.len(), 1, "演示用的两个月没有补");
    assert_eq!(periods[0].month, PayMonth::parse("2027-05").expect("月份"));
    // 规则参数照填了（库里原来一条都没有）
    let rules = service.pay_rules().expect("工资规则");
    assert!(
        rules
            .iter()
            .any(|view| view.key == "pay.pay_day" && view.current.is_some()),
        "发薪日照填"
    );
    // 期初累计数只在新建月份的路径上写，跳过工资表时不写（要回插演示月份得先清掉已有的工资月份）
    // 不作具体断言：日期随运行日变化，这里只确认没有因为跳过工资表而整步失败
    let _ = service.tax_openings(2026);
}

/// 补缺后再补一次也不会给已有的工资月份重算或改数（快照不动）：上一条的基础上再跑一遍。
#[test]
fn topping_up_an_existing_library_keeps_its_payroll_untouched() {
    let (service, _dir) = open_sample("keep_payroll");
    let closed_view = service
        .payroll(PayMonth::parse("2026-11").expect("月份"))
        .expect("工资表");
    let replay_before = service
        .replay_period(PayMonth::parse("2026-11").expect("月份"))
        .expect("复算");

    let _unused = service.top_up_sample().expect("再补一次");

    let closed_after = service
        .payroll(PayMonth::parse("2026-11").expect("月份"))
        .expect("工资表");
    assert_eq!(closed_view, closed_after, "已有的工资表一个数都没动");
    let replay_after = service
        .replay_period(PayMonth::parse("2026-11").expect("月份"))
        .expect("复算");
    assert_eq!(replay_before.rows, replay_after.rows);
    assert!(replay_after.mismatches.is_empty());
    // 补差的记录还在：一次性发放、补发各一笔
    let adjustments = service
        .adjustments(PayMonth::parse("2026-12").expect("月份"))
        .expect("补差的清单");
    let kinds: Vec<_> = adjustments.iter().map(|row| row.record.kind).collect();
    assert!(kinds.contains(&hr_domain::pay_model::AdjustmentKind::OneOff));
    assert!(kinds.contains(&hr_domain::pay_model::AdjustmentKind::BackPay));
    // 补发挂在已封账的那个月上
    let back_pay = adjustments
        .iter()
        .find(|row| row.record.kind == hr_domain::pay_model::AdjustmentKind::BackPay)
        .expect("补发那笔");
    assert_eq!(back_pay.record.amount_cents, cents("5,000.00"));
    assert_eq!(
        back_pay.record.tax_method,
        hr_domain::pay_model::TaxMethod::None
    );
    // 补发挂在已封账的那个月上（pay_period_ids 新的在前：第 1 项是编辑中的月份、第 2 项是 2026-11）
    let ids = service.pay_period_ids().expect("月份和编号");
    assert_eq!(ids.len(), 3, "三个月份：2026-12、2026-11、2026-08");
    assert_eq!(
        back_pay.record.origin_period_id,
        Some(ids[1].1),
        "补发挂在已封账的那个月（2026-11）上"
    );
}
