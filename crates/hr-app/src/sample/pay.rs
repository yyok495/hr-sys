//! 编造的工资示例数据（二期开发方案 WP39）：薪酬标准、个税资料、工资规则和三个月份的工资表，
//! 内容以交付分册第三章（`docs/phase2-dev/delivery.md` 3.3～3.8）为准，数值全部编造。
//!
//! 写入走和服务层一模一样的路径（存储与服务分册 6.2）：[`pay_demo_in`] 在调用方的事务里按顺序调各用例的
//! `_in` 主体——新建月份、录手工项、计算、录扣缴端税额、封账——所以快照是真正的封账代码写出来的，
//! 每一步各有操作日志，计算时间和日志时间都取调用方传进来的 `at`、不读时钟（领域层不读时钟的同一规矩）。
//!
//! 幂等（交付分册 3.11）：编辑中和已封账的演示月份都在就什么都不补；规则、薪酬标准、扣除记录、期初累计数只在
//! 库里一样都没有时才写，使用者自己登记过的一律不动。月份跟着传入的时间走（交付分册 3.1）：
//! 已封账的是 `at` 所在月的上一个月，编辑中的是 `at` 所在的月；最早的一个是已封账月的上三个月——
//! 它在社保 2026-09 换挡之前（换挡前的基数上下限和之后不同），给"同一人同一项目两个月代扣不同"的演示。
//! 09、10 两个月没有演示月份，个税引擎按月份静默跳过、不做连续性校验；已经有两个演示月份的库
//! （使用者的演示库、测试版）不再回插更早的月份——已封账月份不可修改，回插会改变它的累计数。

use hr_domain::civil::Date;
use hr_domain::dates::{self, YearMonth};
use hr_domain::model::EmployeeId;
use hr_domain::money;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, NoTaxCategory, PayAdjustment, PayAdjustmentId, PayMethod, PayMonth,
    PayPeriodId, SalaryStandard, SalaryStandardId, StandardSource, TaxDeduction, TaxDeductionId,
    TaxMethod, TaxOpening, TaxOpeningId, TaxPeriod,
};
use hr_domain::pay_rule::{self, keys};
use hr_domain::payroll;
use hr_domain::tax::tax_on_cumulative;
use hr_storage::StorageError;
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rusqlite::Connection;
use rusqlite::Transaction;
use rust_decimal::Decimal;

use crate::error::AppError;
use crate::pay::adjustments::save_adjustment_in;
use crate::pay::closing::close_period_in;
use crate::pay::entries::{calculate_in, set_entries_in};
use crate::pay::periods::{Actor, create_period_in, set_included_in};
use crate::pay::rules::save_pay_rule_in;
use crate::pay::standards::{from_early_retirement_in, save_salary_standard_in};
use crate::pay::tax_check::{AgentTaxSource, apply_agent_tax_in, set_agent_tax_in};
use crate::pay::tax_data::{save_tax_deduction_in, save_tax_openings_in};
use crate::pay::view::{EntryChange, EntrySource};
use crate::service::Context;

use super::SeedAfter;

/// 补工资示例的结果：补了哪几个月、跳过的原因、填了哪些参数键、社保自动计算的启用情况
/// （进 [`super::TopUp`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct PayDemoOutcome {
    /// 这次补上的月份，"YYYY-MM（已封账）""YYYY-MM（编辑中）"。
    pub months: Vec<String>,
    /// 跳过工资示例的原因；补上了时是空。
    pub skipped: Option<String>,
    /// 库里原来没有、这次填上的参数键（工资规则的键，含社保的十个）。
    pub filled_parameters: Vec<&'static str>,
    /// 这次启用了社保公积金自动计算（建演示月份之前会先启用；库里已经启用过就不重复）。
    pub social_enabled: bool,
    /// 没有启用自动计算的说明（库里已经有工资月份、演示月份没补时给一句带去路的话）。
    pub social_note: Option<String>,
}

// ---------- 编造的数值（交付分册 3.4～3.8；单位一律是"分"） ----------

/// 按职级的年度薪酬（税前、含年终部分、不含单位缴费）。R5 取 180,000.00 和总纲 WP6 的手算例子一样。
fn annual_cents(grade: &str) -> Option<i64> {
    const TABLE: &[(&str, i64)] = &[
        ("R11", 48_000_000),
        ("R9", 40_000_000),
        ("R7", 30_000_000),
        ("R5", 18_000_000),
        ("R4", 16_000_000),
        ("R3", 15_000_000),
        ("R2", 12_000_000),
        ("R1", 12_000_000),
    ];
    TABLE
        .iter()
        .find(|(found, _)| *found == grade)
        .map(|(_, cents)| *cents)
}

/// 一档"六项代扣"里本单位的五项（养老 K、失业 M、医疗基本险、大病、公积金 P）。
/// S10 起示例库启用了社保自动计算，K～P 按基数和比例算出来，这一档只剩一个用处：
/// 推期初累计数（[`demo_openings`]）里的"三险一金"合计——期初累计数是录入的历史数据，
/// 口径是启用自动计算之前手工录的那套数（见交付分册 3.5），不再跟着现在的计算走。
#[derive(Debug, Clone, Copy)]
struct Tier {
    pension: i64,
    unemployment: i64,
    medical: i64,
    critical: i64,
    hpf: i64,
}

/// 高管档（R9、R11）。
const TIER_HIGH: Tier = Tier {
    pension: 120_000,
    unemployment: 3_000,
    medical: 30_000,
    critical: 100,
    hpf: 240_000,
};
/// 中层档（R7）。
const TIER_MIDDLE: Tier = Tier {
    pension: 80_000,
    unemployment: 2_000,
    medical: 20_000,
    critical: 100,
    hpf: 150_000,
};
/// 标准档（R3～R5）。
const TIER_STANDARD: Tier = Tier {
    pension: 64_000,
    unemployment: 1_600,
    medical: 16_000,
    critical: 100,
    hpf: 120_000,
};
/// 助理档（R1、R2）。
const TIER_ASSISTANT: Tier = Tier {
    pension: 48_000,
    unemployment: 1_200,
    medical: 12_000,
    critical: 100,
    hpf: 90_000,
};
/// 内退档（陶二十六、姜二十七）。
const TIER_EARLY_RETIRED: Tier = Tier {
    pension: 30_000,
    unemployment: 800,
    medical: 8_000,
    critical: 100,
    hpf: 30_000,
};
/// 待岗档（戚二十八的待岗那个月）。
const TIER_STANDBY: Tier = Tier {
    pension: 16_000,
    unemployment: 400,
    medical: 4_000,
    critical: 100,
    hpf: 12_000,
};

impl Tier {
    /// 这个人的"三险一金"合计（本单位五项；其他单位代缴的 L、N 不算，交付分册 3.5）。
    fn total(self) -> i64 {
        self.pension + self.unemployment + self.medical + self.critical + self.hpf
    }
}

/// 按身份和职级取代扣档：内退、待岗按身份，其余按职级。
fn tier_of(grade: &str, after: Option<&SeedAfter>) -> Tier {
    match after {
        Some(SeedAfter::EarlyRetired(..)) => TIER_EARLY_RETIRED,
        Some(SeedAfter::StandbyFromLastMonth) => TIER_STANDBY,
        _ => match grade {
            "R9" | "R11" => TIER_HIGH,
            "R7" => TIER_MIDDLE,
            "R1" | "R2" => TIER_ASSISTANT,
            _ => TIER_STANDARD,
        },
    }
}

/// 内退记录的税前生活费（分）。只在**新建**示例库时填进内退记录（补缺不改使用者已有的记录），
/// 工资示例再用它走"办内退时自动生成薪酬标准"的路径（交付分册 3.4）。
pub(super) fn early_retirement_before_tax(name: &str) -> Option<i64> {
    match name {
        "陶二十六" => Some(380_000),
        "姜二十七" => Some(320_000),
        _ => None,
    }
}

/// 有驻村补贴的人（交付分册 3.3、3.7）：（工号，每月金额）。
const VILLAGE_ALLOWANCE: &[(&str, i64)] = &[("E2022019", 100_000), ("E2017019", 80_000)];

/// 有考勤扣款的人（交付分册 3.3、3.7、3.8）：（工号，上月金额，本月金额）。
/// 戚二十八（E2020031）是 S10 加的：编辑中的那个月考勤扣款 2,600.00，比生活费 2,000.00 还多——
/// 他的"实发为负"是**考勤扣款造成的**（扣掉社保个人部分之前就已经是负的），不是社保压出来的，
/// 所以不自动记欠款、封账时照旧要填处理说明（封账演练第 ⑧ 步的前提）。
const ATTENDANCE: &[(&str, i64, i64)] = &[
    ("E2023005", 15_000, 15_000),
    ("E2024011", 0, 30_000),
    ("E2020031", 0, 260_000),
];

/// 备注给两个人各写一句编造的话（截图用；交付分册 3.7）。
const REMARKS: &[(&str, &str)] = &[
    ("E2018001", "本月起薪级调整，具体见人事通知（示例数据）"),
    ("E2022019", "驻村补贴按派驻地的文件标准执行（示例数据）"),
];

/// 张三丰编辑中那个月的一次性发放（交付分册 3.8）：36,000.00，并入当月计税、不计应发。
const ZHANG_ONE_OFF_CENTS: i64 = 3_600_000;
/// 吴十编辑中那个月的不计税补发（交付分册 3.8）：5,000.00，退票重发，挂在已封账的那个月上。
const WU_BACK_PAY_CENTS: i64 = 500_000;
/// 王小五的扣缴端数和系统数的差（交付分册 3.8）：系统数 − 12.34。
const WANG_AGENT_TAX_DIFFERENCE: i64 = 1_234;
/// 魏二十五编辑中那个月不计发的原因（字典「不计发原因」里"借调"的编码）和补充说明。
const WEI_OFF_REASON: &str = "secondment";

// ---------- 工资示例里跟着月份走的种子信息 ----------

/// 示例员工的工号和档案上的入职日期。月中入职的那位（邹三十）跟着示例月份走：
/// 工号是 `E` + 入职年份 + `0033`（一期"入职年份 + 流水号"的规则），入职日期是这个月的 10 日；
/// 其余人和一期一样，用种子里的静态值。
pub(super) fn seed_identity(
    seed: &super::Seed,
    after: Option<&SeedAfter>,
    this_month: PayMonth,
) -> (String, Date) {
    match after {
        Some(SeedAfter::JoinsThisMonth) => {
            let entry = demo_day(this_month, 10);
            (format!("E{}0033", entry.year()), entry)
        }
        _ => (seed.no.to_string(), static_day(seed.joined)),
    }
}

// ---------- 手工项（两个月的手填数，交付分册 3.7、3.8） ----------

/// 卜四八的其他单位代缴两项（交付分册 3.7）：养老 L 640.00、失业 N 16.00。
/// 他的养老、失业参保是"其他单位缴"（S10），本单位对应的 K / M 不出数；L / N 两项还是手工项，
/// 按老样子手工给数——正好演示"其他单位代缴的人本单位不扣、L / N 照旧手工录"（答复③的口径）。
const BU_OTHER_UNITS: [(&str, i64); 2] = [
    (pay_item::SOCIAL_PENSION_OTHER, 64_000),
    (pay_item::SOCIAL_UNEMPLOYMENT_OTHER, 1_600),
];

/// 一个人某个月手填的格子：其他单位代缴的 L / N、驻村补贴、考勤扣款，加一条备注（文字项）。
/// K / M / O / 大病 / P 五格不是手工项了（示例库先启用自动计算再建月份，S10）：它们由计算
/// 按参保、基数和比例写出来，这里不再给数。
struct ManualRow {
    employee_no: String,
    /// （项目编码，金额"分"）。
    cells: Vec<(&'static str, i64)>,
    /// 备注的文字项内容。
    remark: Option<&'static str>,
}

/// 某个月每个人手填的数（交付分册 3.7、3.8 改按 S10 的口径）：卜四八的其他单位两项；驻村补贴、
/// 考勤扣款、备注按人（戚二十八编辑中的那个月考勤扣款 2,600.00——实发为负的那一行，
/// 负的原因在考勤扣款，不在社保）。名单：已封账的那个月除月中入职的人都在；编辑中的那个月人人都进名单。
fn manual_rows(month: PayMonth, this_month: PayMonth) -> Vec<ManualRow> {
    let is_current = month == this_month;
    let mut rows = Vec::new();
    for (seed, after) in super::everyone() {
        match after {
            // 退休、离职、已作废的人不进名单
            Some(SeedAfter::Retired(_)) | Some(SeedAfter::Left(_)) | Some(SeedAfter::Voided) => {
                continue;
            }
            // 月中入职的人只在编辑中的那个月
            Some(SeedAfter::JoinsThisMonth) if !is_current => continue,
            _ => {}
        }
        let (employee_no, _) = seed_identity(seed, after, this_month);
        let mut cells = Vec::new();
        if employee_no == "E2020028" {
            cells.extend_from_slice(&BU_OTHER_UNITS);
        }
        if let Some((_, cents)) = VILLAGE_ALLOWANCE.iter().find(|(no, _)| *no == employee_no) {
            cells.push((pay_item::VILLAGE_ALLOWANCE, *cents));
        }
        if let Some((_, last, current)) = ATTENDANCE.iter().find(|(no, ..)| *no == employee_no) {
            let cents = if is_current { *current } else { *last };
            if cents > 0 {
                cells.push((pay_item::ATTENDANCE_DEDUCTION, cents));
            }
        }
        let remark = REMARKS
            .iter()
            .find(|(no, _)| *no == employee_no)
            .map(|(_, text)| *text);
        rows.push(ManualRow {
            employee_no,
            cells,
            remark,
        });
    }
    rows
}

/// 把手填数装配成 [`EntryChange`]（金额是原文文字，由服务层解析——和界面录入同一段代码）。
fn entry_changes(
    tx: &Transaction<'_>,
    rows: &[ManualRow],
) -> Result<Vec<EntryChange>, StorageError> {
    let mut changes = Vec::new();
    for row in rows {
        let employee = employee_id_by_no(tx, &row.employee_no)?;
        for (item_code, cents) in &row.cells {
            changes.push(EntryChange {
                employee,
                item_code: (*item_code).to_string(),
                amount_text: Some(money::format_cents(*cents)),
                text: None,
            });
        }
        if let Some(remark) = row.remark {
            changes.push(EntryChange {
                employee,
                item_code: pay_item::REMARK.to_string(),
                amount_text: None,
                text: Some(remark.to_string()),
            });
        }
    }
    Ok(changes)
}

// ---------- 入口 ----------

/// 演示用的工资数据。在调用方的事务里（`fill` 的那个），参数写完之后调；`only_missing` 只是
/// 对齐 [`super::fill`] 的模式——幂等由下面的检查和各写入的"库里一样都没有才写"保证。
///
/// 月份从 `this_month`（编辑中的月份）推出（交付分册 3.1）：已封账的是它的上一个月。顺序照
/// 存储与服务分册 6.2：写规则（幂等）→ 写薪酬标准、扣除记录、期初累计数 → 新建月份 → 录手工项
/// → 计算 → 录扣缴端税额 → 封账（上月）；新建月份 → 录手工项 → 关一处计发 → 登记一次性发放和
/// 补发 → 计算 → 录扣缴端税额 → 按扣缴端的数改 R（本月）。`_in` 主体返回的 `AppError` 折成
/// `StorageError`（存储错误原样取出，其余变成 `Invalid(文字)`），和 `fill` 的返回类型接上。
pub(super) fn pay_demo_in(
    tx: &Transaction<'_>,
    this_month: PayMonth,
    at: &str,
    by: &str,
    only_missing: bool,
) -> Result<PayDemoOutcome, StorageError> {
    let _ = only_missing;
    let last_month = this_month
        .previous()
        .ok_or_else(|| StorageError::Invalid("示例月份太早，上一个月放不下".to_string()))?;
    // 最早的演示月份：已封账月的上三个月（2026-11 往回三个月是 2026-08）。它在社保 2026-09 换挡
    // 之前，正好演示换挡前后基数上下限不同、同一人同一项目代扣不同（运行时从 `at` 推出，不写死月份）
    let first_month = last_month
        .previous()
        .and_then(|month| month.previous())
        .and_then(|month| month.previous())
        .ok_or_else(|| StorageError::Invalid("示例月份太早，最早的演示月份放不下".to_string()))?;
    let mut outcome = PayDemoOutcome::default();

    // 幂等（存储与服务分册 6.3 第 4 步 a、d）：编辑中和已封账的两个演示月份都已存在 → 工资数据什么都不补。
    // 已经有两个月份的库（使用者的演示库、测试版）不能回插更早的月份——已封账月份不可修改，回插会改变
    // 已封账月份的累计数；提前返回必须保留
    let existing = repo::pay::pay_periods(tx)?;
    let latest = existing.iter().map(|period| period.month).max();
    let this_built = existing.iter().any(|period| period.month == this_month);
    let last_built = existing.iter().any(|period| period.month == last_month);
    if this_built && last_built {
        return Ok(outcome);
    }
    // 库里一个演示月份都没有、而且库里最晚的月份（含已作废）早于最早的演示月份才建；否则跳过工资表
    // （`create_period_in` 只许往最后一个月的后面建，所以要按最早 → 次早 → 编辑中的顺序建）
    let build_months = !this_built
        && !last_built
        && !existing.iter().any(|period| period.month == first_month)
        && latest.is_none_or(|latest| latest < first_month);

    // 发薪规则是"每月 15 日发上个月的工资"（交付分册 3.2）：已封账的那个月本月 15 日发、税款所属期本月；
    // 最早的那个月是它下一个月的 15 日发、税款所属期发放日所在的月；编辑中的那个月下月 15 日发、税款所属期下月
    let last_pay_day = demo_day(this_month, 15);
    let last_tax_period = TaxPeriod::of(last_pay_day);
    let year_start = TaxPeriod::new(last_tax_period.tax_year(), 1)
        .ok_or_else(|| StorageError::Invalid("纳税年度的 1 月放不下".to_string()))?;
    let next_month = this_month
        .next()
        .ok_or_else(|| StorageError::Invalid("示例月份太晚，下一个月放不下".to_string()))?;
    let this_pay_day = demo_day(next_month, 15);
    let this_tax_period = TaxPeriod::of(this_pay_day);
    let first_pay_day = demo_day(
        first_month
            .next()
            .ok_or_else(|| StorageError::Invalid("示例月份太晚，下一个月放不下".to_string()))?,
        15,
    );
    let first_tax_period = TaxPeriod::of(first_pay_day);

    let ctx = Context::load(tx).map_err(fold)?;
    let actor = Actor { at, operator: by };

    // b. 规则参数（使用者设过的不动）：工资规则在 demo_rules，社保的十个键（费率、上下限两版、
    //    大病、档位）在示例的社保模块（S10）
    outcome.filled_parameters = demo_rules(tx, &actor, this_month)?;
    outcome
        .filled_parameters
        .extend(super::social::demo_rules_in(tx, &actor, this_month)?);
    // c. 薪酬标准、扣除记录（跳过工资表时这几项也照补）
    demo_standards(tx, &actor, this_month)?;
    demo_deductions(
        tx,
        &ctx,
        &actor,
        year_start,
        last_tax_period,
        this_tax_period,
    )?;
    // c'. 参保信息和缴费基数（S10）：示例员工每人六个险种各一段；跳过工资表时也照补——
    //     这是示例员工的档案数据，跟启用不启用自动计算无关
    super::social::demo_members_in(tx, &actor, this_month)?;

    // d. 三个月份
    if !build_months {
        outcome.skipped = Some(format!(
            "库里已经有 {} 的工资表，演示用的月份没有补",
            latest
                .map(|month| month.display())
                .unwrap_or_else(|| this_month.display())
        ));
        // 库里已经有工资月份时不启用自动计算（开发方案第三章）：五个项目保持手工项，K～P 照旧手工录；
        // 话里带去路，输出里写明
        outcome.social_note = Some(
            "没有启用社保公积金自动计算，因为库里已经有工资月份；要启用请到「社保 → 缴费参数」页办理（先把各人的参保信息和缴费基数录齐）"
                .to_string(),
        );
        return Ok(outcome);
    }

    // d'. 先启用再建月份（开发方案第三章）：启用之后建出来的演示月份里，K～P 才是按基数和比例
    //     算出来的计算列。这时候还没有任何月份，不存在"手工格转覆盖值"
    super::social::enable_auto_in(tx, &ctx, &actor)?;
    outcome.social_enabled = true;

    // 期初累计数给最早的演示月（税款所属期的上一期，截至 2026-08、n=8）——只在新建月份的路径上写；
    // 跳过和提前返回的路径不碰它（三个月份都按 2026-08 的口径起算，缺的月份引擎静默跳过）
    demo_openings(tx, &actor, first_month, first_tax_period)?;

    // 最早的演示月（2026-08）：也是封账流程，欠款在这一个月就开始记账；返回的编号没有用（补发挂在
    // 2026-11 上，不用改）
    build_closed_month(
        tx,
        &ctx,
        &actor,
        first_month,
        first_pay_day,
        first_tax_period,
        this_month,
    )?;
    outcome
        .months
        .push(format!("{}（已封账）", first_month.display()));
    let closed_id = build_closed_month(
        tx,
        &ctx,
        &actor,
        last_month,
        last_pay_day,
        last_tax_period,
        this_month,
    )?;
    outcome
        .months
        .push(format!("{}（已封账）", last_month.display()));
    build_open_month(
        tx,
        &ctx,
        &actor,
        this_month,
        this_pay_day,
        this_tax_period,
        closed_id,
        this_month,
    )?;
    outcome
        .months
        .push(format!("{}（编辑中）", this_month.display()));
    Ok(outcome)
}

/// 已封账的那个月（交付分册 3.7 改按 S10 口径）：新建月份 → 录手工项 → 关一处计发（借调，
/// 魏二十五）→ 计算（K～P 由计算按基数比例写出；欠款、补扣由计算自动记账）→ 录入扣缴端税额
/// （计发的人人等于系统数）→ 封账（带快照、说明"示例数据"）。
/// 封账前的每项检查都过得去：内退的两位实发为负但已自动记欠款（不拦，确认框里注明垫付）、
/// 扣缴端税额都录了、税额核对没有差异。返回月份记录的编号（编辑中那个月的补发要挂在它上面）。
fn build_closed_month(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    month: PayMonth,
    pay_day: Date,
    tax_period: TaxPeriod,
    this_month: PayMonth,
) -> Result<PayPeriodId, StorageError> {
    let period =
        create_period_in(tx, ctx, actor, month, pay_day, Some(tax_period)).map_err(fold)?;
    let changes = entry_changes(tx, &manual_rows(month, this_month))?;
    set_entries_in(tx, ctx, actor, &period, &changes, EntrySource::Single).map_err(fold)?;

    // 一处不计发：魏二十五，原因"借调"（S10 起各演示月都不计发：参保照缴，每月全额记欠款，
    // 余额逐月增长、没有一笔补扣——开发方案第三章第 6 条）
    let wei = employee_id_by_no(tx, "E2011031")?;
    set_included_in(tx, ctx, actor, &period, wei, false, (WEI_OFF_REASON, "")).map_err(fold)?;

    calculate_in(tx, ctx, actor, &period).map_err(fold)?;

    // 计算刚写进了月份记录（计算时间、参数版本）；封账的检查用的是传入的这份副本，重读一次
    let period = crate::pay::period_by_month(tx, month).map_err(fold)?;

    // 扣缴端税额人人都有，等于系统算出来的数（示例里填的就是系统数；交付分册 3.7）
    let view = crate::pay::entries::payroll_view_in(tx, ctx, month).map_err(fold)?;
    let figures: Vec<(EmployeeId, i64)> = view
        .lines
        .iter()
        .filter(|line| line.included)
        .filter_map(|line| {
            line.amounts
                .get(pay_item::INCOME_TAX)
                .copied()
                .flatten()
                .map(|cents| (line.employee_id, cents))
        })
        .collect();
    set_agent_tax_in(tx, actor, &period, &figures, AgentTaxSource::Typed).map_err(fold)?;
    close_period_in(tx, ctx, actor, &period, pay_day, "示例数据").map_err(fold)?;
    Ok(period.id)
}

/// 编辑中的那个月（交付分册 3.8）：新建月份 → 录手工项 → 关一处计发（借调）→ 登记一笔一次性发放
/// （并入当月）和一笔不计税的补发（退票重发，挂已封账的那个月）→ 计算 → 录入扣缴端税额
/// （王小五 = 系统数 − 12.34，其余等于系统数）→ 按扣缴端的数改王小五的 R。
/// 里头故意留着一处实发为负没处理（直接点封账会被拦住，正好留给封账演练）。
#[allow(clippy::too_many_arguments)]
fn build_open_month(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    month: PayMonth,
    pay_day: Date,
    tax_period: TaxPeriod,
    closed_period_id: PayPeriodId,
    this_month: PayMonth,
) -> Result<(), StorageError> {
    let period =
        create_period_in(tx, ctx, actor, month, pay_day, Some(tax_period)).map_err(fold)?;
    let changes = entry_changes(tx, &manual_rows(month, this_month))?;
    set_entries_in(tx, ctx, actor, &period, &changes, EntrySource::Single).map_err(fold)?;

    // 一处不计发：魏二十五，原因"借调"（关掉计发会在同一个事务里重算一遍）
    let wei = employee_id_by_no(tx, "E2011031")?;
    set_included_in(tx, ctx, actor, &period, wei, false, (WEI_OFF_REASON, "")).map_err(fold)?;

    // 一笔一次性发放：张三丰 36,000.00，并入当月计税、不计应发也不计工会经费基数（默认的勾选）
    let zhang = employee_id_by_no(tx, "E2018001")?;
    let mut one_off = PayAdjustment {
        id: PayAdjustmentId(0),
        period_id: period.id,
        employee_id: zhang,
        kind: AdjustmentKind::OneOff,
        amount_cents: ZHANG_ONE_OFF_CENTS,
        tax_method: TaxMethod::Merged,
        category: None,
        in_gross: false,
        in_union_base: false,
        reason: String::from("年终部分（示例）"),
        origin_period_id: None,
        auto: false,
        voided: false,
    };
    save_adjustment_in(tx, ctx, actor, &period, &mut one_off).map_err(fold)?;

    // 一笔补发：吴十 5,000.00，不计税、名目"退票重发"，关联已封账的那个月
    let wu = employee_id_by_no(tx, "E2023022")?;
    let mut back_pay = PayAdjustment {
        id: PayAdjustmentId(0),
        period_id: period.id,
        employee_id: wu,
        kind: AdjustmentKind::BackPay,
        amount_cents: WU_BACK_PAY_CENTS,
        tax_method: TaxMethod::None,
        category: Some(NoTaxCategory::Reissue),
        in_gross: false,
        in_union_base: false,
        reason: String::from("银行退票后重发（示例）"),
        origin_period_id: Some(closed_period_id),
        auto: false,
        voided: false,
    };
    save_adjustment_in(tx, ctx, actor, &period, &mut back_pay).map_err(fold)?;

    calculate_in(tx, ctx, actor, &period).map_err(fold)?;

    // 一处覆盖（S10 的例子，开发方案第三章第 8 条）：李四方的公积金 P 在编辑中的这个月"改为手工数"
    // （编造的原因：补缴分摊）。格子的角上从此带着"改过"的记号，原因记进操作日志；
    // 覆盖只动这一格，Q、个税、实发随重算跟着覆盖值走
    let li = employee_id_by_no(tx, "E2019007")?;
    crate::pay::social_payroll::override_social_in(
        tx,
        ctx,
        actor,
        &period,
        li,
        pay_item::SOCIAL_HPF,
        Some(180_000),
        "公积金补缴分摊，按经办机构核定的数（示例数据）",
    )
    .map_err(fold)?;

    // 扣缴端税额人人都有：王小五的扣缴端数 = 系统数 − 12.34，其余人等于系统数（交付分册 3.8）
    // （在覆盖之后取：K～P 的覆盖值已经进了个税）
    let view = crate::pay::entries::payroll_view_in(tx, ctx, month).map_err(fold)?;
    let wang = employee_id_by_no(tx, "E2021012")?;
    let mut overridden = false;
    let figures: Vec<(EmployeeId, i64)> = view
        .lines
        .iter()
        .filter(|line| line.included)
        .filter_map(|line| {
            let system = line.amounts.get(pay_item::INCOME_TAX).copied().flatten()?;
            let cents = if line.employee_id == wang {
                overridden = true;
                system - WANG_AGENT_TAX_DIFFERENCE
            } else {
                system
            };
            Some((line.employee_id, cents))
        })
        .collect();
    if !overridden {
        return Err(StorageError::Invalid(
            "编辑中的月份没有算出王小五的个税，示例数据配不上".to_string(),
        ));
    }
    set_agent_tax_in(tx, actor, &period, &figures, AgentTaxSource::Typed).map_err(fold)?;

    // 一处按扣缴端的数改过的 R：王小五（格的角上有记号）
    apply_agent_tax_in(tx, ctx, actor, &period, &[wang]).map_err(fold)?;
    Ok(())
}

/// 从 `at`（`YYYY-MM-DD HH:MM:SS` 的前 10 个字符是日期）推出编辑中的月份（交付分册 3.1）。
pub(super) fn demo_month_of(at: &str) -> Result<PayMonth, StorageError> {
    let day = at
        .get(..10)
        .and_then(|text| dates::parse_day(text, "company_entry_date").ok())
        .ok_or_else(|| {
            StorageError::Invalid(format!(
                "示例数据的时间「{at}」认不出是日期，补不了工资示例"
            ))
        })?;
    Ok(PayMonth::of(day))
}

/// 示例月份的某一日（1～31；示例只取 1、10、15 日）。月份超出日历范围是示例数据本身的问题，直接失败。
pub(super) fn demo_day(month: PayMonth, day: u8) -> Date {
    dates::parse_day(
        &format!("{}-{day:02}", month.display()),
        "company_entry_date",
    )
    .expect("示例月份在日历范围内")
}

/// 按 `YYYY-MM-DD` 解析示例数据里的静态日期。
fn static_day(text: &str) -> Date {
    dates::parse_day(text, "company_entry_date").expect("示例数据的日期有效")
}

/// `AppError` 折成 `StorageError`（交付分册 3.10）：存储错误原样取出，其余变成 `Invalid(文字)`，
/// 和 `fill` 的返回类型接上。示例的社保模块（`super::social`）也用它。
pub(super) fn fold(error: AppError) -> StorageError {
    match error {
        AppError::Storage(inner) => inner,
        other => StorageError::Invalid(other.to_string()),
    }
}

/// 按工号找示例员工的编号（含已作废的也找得到，报错更清楚）。示例的社保模块（`super::social`）也用它。
pub(super) fn employee_id_by_no(
    conn: &Connection,
    employee_no: &str,
) -> Result<EmployeeId, StorageError> {
    repo::employee::employees(
        conn,
        &EmployeeQuery {
            include_voided: true,
            ..EmployeeQuery::default()
        },
    )?
    .into_iter()
    .find(|employee| employee.input.employee_no == employee_no)
    .map(|employee| employee.id)
    .ok_or_else(|| {
        StorageError::Invalid(format!("示例员工 {employee_no} 不在库里，补不了工资示例"))
    })
}

// ---------- 参数、薪酬标准、扣除记录、期初累计数（各自的幂等规则见交付分册 3.11） ----------

/// 写演示用的规则参数（交付分册 3.6）。对演示要用的每个键，库里这个键一条未作废的都没有才写
/// 参考值那一版；使用者已经设置过的（哪怕值不一样）一律不动。返回这次填上的键。
///
/// 工资规则（含发薪日两项）从编辑中的月份往前两年生效；个税参数从上一个纳税年度的 1 月生效。
/// 发薪日两项没有参考值，演示用"每月 15 日发上个月的工资"（交付分册 3.2）；法定节假日是政策数据，
/// 系统不预置，演示里写一份空清单（折算只数工作日）。
/// **社保的十个键不在这里**（S10）：它们的生效月份要分换挡前后两版，由示例的社保模块
/// （[`super::social`]）自己写。
fn demo_rules(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    this_month: PayMonth,
) -> Result<Vec<&'static str>, StorageError> {
    let stored = repo::pay::pay_rules(tx)?;
    // 工资规则从编辑中的月份往前两年生效（交付分册 3.6）
    let rules_from = YearMonth::from_index(this_month.0.index() - 24).ok_or_else(|| {
        StorageError::Invalid("示例月份太早，工资规则的生效月份放不下".to_string())
    })?;
    let tax_year_start = YearMonth::new(this_month.0.year - 1, 1)
        .ok_or_else(|| StorageError::Invalid("示例月份的年份放不下个税参数".to_string()))?;
    let mut filled = Vec::new();
    for spec in pay_rule::RULES {
        // 社保键由示例的社保模块写（见上）；库里这个键还有没作废的就不动（哪怕生效月份、值都不一样）
        if spec.key.starts_with(keys::SOCIAL_PREFIX)
            || stored
                .iter()
                .any(|rule| rule.rule_key == spec.key && !rule.voided)
        {
            continue;
        }
        let effective_from = match spec.scope {
            pay_rule::RuleScope::PayMonth => rules_from,
            pay_rule::RuleScope::TaxPeriod => tax_year_start,
            pay_rule::RuleScope::Contribution => rules_from,
        };
        // 没有参考值的键给演示值；法定节假日给空清单
        let value = match spec.key {
            keys::PAY_DAY => "15".to_string(),
            keys::PAY_MONTH_LAG => "1".to_string(),
            keys::HOLIDAYS => "[]".to_string(),
            _ => pay_rule::default_value(spec.key)
                .ok_or_else(|| {
                    StorageError::Invalid(format!(
                        "参数「{}」没有参考值，示例数据不知道填什么",
                        spec.label
                    ))
                })?
                .to_string(),
        };
        save_pay_rule_in(tx, actor, spec.key, effective_from, &value, "示例数据").map_err(fold)?;
        filled.push(spec.key);
    }
    Ok(filled)
}

/// 写演示用的薪酬标准（交付分册 3.4）：在岗的按年薪制、生效月份是入职月份，金额按职级；
/// 赵六和戚二十八另有生效月份更晚的第二段；内退的两个人按固定月金额、来源记成"办内退时生成"
/// （WP33 还没有实施，这一段由示例数据直接写、日志摘要照生成时该有的样子）。
/// 幂等：这个人一条薪酬标准都没有才写演示的那几段；使用者自己登记过的不动。
fn demo_standards(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    this_month: PayMonth,
) -> Result<(), StorageError> {
    let last_month = this_month
        .previous()
        .ok_or_else(|| StorageError::Invalid("示例月份太早，第二段薪酬标准放不下".to_string()))?;
    for (seed, after) in super::everyone() {
        match after {
            // 退休、离职、已作废的人不进工资表，不给薪酬标准
            Some(SeedAfter::Retired(_)) | Some(SeedAfter::Left(_)) | Some(SeedAfter::Voided) => {
                continue;
            }
            _ => {}
        }
        let (employee_no, joined) = seed_identity(seed, after, this_month);
        let employee_id = employee_id_by_no(tx, &employee_no)?;
        // 幂等：一条都没有才写
        if !repo::pay::salary_standards(tx, Some(employee_id), false)?.is_empty() {
            continue;
        }
        let standard_for = |method: PayMethod, from: YearMonth, cents: i64| SalaryStandard {
            id: SalaryStandardId(0),
            employee_id,
            method,
            effective_from: from,
            effective_to: None,
            amount_cents: cents,
            source: StandardSource::Manual,
            note: String::from("示例数据"),
            voided: false,
        };
        match after {
            // 内退：固定月金额，来源 early_retirement（交付分册 3.4）。WP33 实施后走和服务层一模一样的
            // 路径——办内退时用税前数生成（from_early_retirement_in），日志、备注都和服务层一样。
            // 姜二十七另有一段从编辑中的月份起上调到 4,600.00（S10）：她上月（已封账）的生活费不够扣
            // 社保记了欠款，这个月标准调高之后实发为正——计算自动补扣上月的欠款，还剩一部分没还完
            //（开发方案第三章第 5 条：编辑中的月份能看到自动补扣和未还余额）
            Some(SeedAfter::EarlyRetired(since, _)) => {
                let since = static_day(since);
                let amount = early_retirement_before_tax(seed.name).ok_or_else(|| {
                    StorageError::Invalid(format!("示例员工 {} 没有内退生活费", seed.name))
                })?;
                from_early_retirement_in(tx, actor, employee_id, since, amount).map_err(fold)?;
                if seed.no == "E2002018" {
                    let mut raised = standard_for(PayMethod::Monthly, this_month.0, 460_000);
                    save_salary_standard_in(tx, actor, &mut raised).map_err(fold)?;
                }
            }
            _ => {
                // 赵六的旧段是调薪前的 150,000.00（交付分册 3.4）；其余人按职级的年度薪酬
                let annual = if seed.no == "E2021015" {
                    15_000_000
                } else {
                    annual_cents(seed.grade).ok_or_else(|| {
                        StorageError::Invalid(format!(
                            "示例员工 {} 的职级 {} 没有对应的年度薪酬",
                            seed.name, seed.grade
                        ))
                    })?
                };
                let mut standard = standard_for(PayMethod::Annual, YearMonth::of(joined), annual);
                save_salary_standard_in(tx, actor, &mut standard).map_err(fold)?;
                // 第二段（生效月份更晚，走服务层的衔接规则，前一段自动截止）
                let second = match seed.no {
                    // 赵六：上月起调薪到 180,000.00（交付分册 3.4）
                    "E2021015" => Some((PayMethod::Annual, last_month, 18_000_000)),
                    // 戚二十八：上月起待岗，固定月金额 2,000.00（交付分册 3.4、3.7）
                    "E2020031" => Some((PayMethod::Monthly, last_month, 200_000)),
                    _ => None,
                };
                if let Some((method, from, cents)) = second {
                    let mut standard = standard_for(method, from.0, cents);
                    save_salary_standard_in(tx, actor, &mut standard).map_err(fold)?;
                }
            }
        }
    }
    Ok(())
}

/// 写演示用的扣除记录（交付分册 3.5）。起止月份是税款所属期；"年初"是已封账那个月的税款所属期
/// 所在纳税年度的 1 月。幂等：这个人一条扣除记录都没有才写演示的那几条。
fn demo_deductions(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    year_start: TaxPeriod,
    last_tax_period: TaxPeriod,
    this_tax_period: TaxPeriod,
) -> Result<(), StorageError> {
    // （工号，扣除项目，每月金额，起始的税款所属期，往后的期数——空表示一直有效）
    let plan: &[(&str, &str, i64, TaxPeriod, Option<usize>)] = &[
        // 子女教育 2,000.00：张三丰、王小五、钱七、杨十六（年初起）
        ("E2018001", "child_education", 200_000, year_start, None),
        ("E2021012", "child_education", 200_000, year_start, None),
        ("E2022003", "child_education", 200_000, year_start, None),
        ("E2019033", "child_education", 200_000, year_start, None),
        // 3 岁以下婴幼儿照护 1,000.00（父母各 50%）：孙八
        ("E2022019", "infant_care", 100_000, year_start, None),
        // 住房贷款利息 1,000.00：赵六、陈三七、卜四八
        ("E2021015", "housing_loan", 100_000, year_start, None),
        ("E2017012", "housing_loan", 100_000, year_start, None),
        ("E2020028", "housing_loan", 100_000, year_start, None),
        // 住房租金 1,500.00：周九、郑一一、何二二、施二十
        ("E2023005", "housing_rent", 150_000, year_start, None),
        ("E2024011", "housing_rent", 150_000, year_start, None),
        ("E2024030", "housing_rent", 150_000, year_start, None),
        ("E2017019", "housing_rent", 150_000, year_start, None),
        // 赡养老人（独生子女）3,000.00：张三丰、冯十一
        ("E2018001", "elderly_support", 300_000, year_start, None),
        ("E2005005", "elderly_support", 300_000, year_start, None),
        // 赡养老人（非独生，分摊）1,500.00：李四方、秦十八
        ("E2019007", "elderly_support", 150_000, year_start, None),
        ("E2013024", "elderly_support", 150_000, year_start, None),
        // 继续教育（学历）400.00：韩十五，从编辑中那个月的税款所属期起 48 期
        (
            "E2016018",
            "continuing_education",
            40_000,
            this_tax_period,
            Some(48),
        ),
        // 子女教育 2,000.00：孔二十一，从已封账那个月的税款所属期起（追溯的例子）
        (
            "E2015014",
            "child_education",
            200_000,
            last_tax_period,
            None,
        ),
        // 子女教育 2,500.00（超过参考标准 2,000.00，只提醒不拦）：华二十三
        ("E2014026", "child_education", 250_000, year_start, None),
    ];
    let mut by_no: Vec<(String, Vec<TaxDeduction>)> = Vec::new();
    for &(no, kind, monthly, start, span) in plan {
        let months = match span {
            None => None,
            Some(count) => {
                let mut end = start;
                for _ in 1..count {
                    end = end.next().ok_or_else(|| {
                        StorageError::Invalid("示例数据的扣除止期算不出来".to_string())
                    })?;
                }
                Some(end)
            }
        };
        let entry = by_no
            .iter_mut()
            .find(|(found, _)| *found == no)
            .map(|(_, rows)| rows);
        let rows = match entry {
            Some(rows) => rows,
            None => {
                by_no.push((no.to_string(), Vec::new()));
                let (_, rows) = by_no.last_mut().expect("刚放进去的");
                rows
            }
        };
        rows.push(TaxDeduction {
            id: TaxDeductionId(0),
            employee_id: EmployeeId(0),
            kind: kind.to_string(),
            amount_cents: monthly,
            start_month: start,
            end_month: months,
            note: String::from("示例数据"),
            voided: false,
        });
    }
    for (no, rows) in by_no {
        let employee_id = employee_id_by_no(tx, &no)?;
        // 幂等：一条都没有才写
        if !repo::pay::tax_deductions(tx, Some(employee_id), false)?.is_empty() {
            continue;
        }
        for mut record in rows {
            record.employee_id = employee_id;
            save_tax_deduction_in(tx, ctx, actor, &mut record).map_err(fold)?;
        }
    }
    Ok(())
}

/// 这个纳税年度的期初累计数（交付分册 3.5）：给最早的演示月的税款所属期的上一期
/// （`at` 固定时是截至 2026-08、n=8）；最早的演示月的税款所属期正好是 1 月时不写（累计全零，不用录）。
/// 每个人的数按"每月金额不变"推出来：月应发按最早的演示月生效的那段薪酬标准
/// （赵六那会儿还是调薪前的旧年薪、戚二十八那会儿还在岗按年薪制——三个月份里生效标准不同的人，
/// 期初就按最早那个月的段推，之后月份的累计由引擎用快照接着算），
/// 三险一金按代扣档（其他单位代缴的两项不算）、扣除按扣除记录里这一期应扣的月合计，
/// 已预扣税额按累计预扣法对累计数算出（负数按 0）。幂等：那一年一行都没有才写。
fn demo_openings(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    first_month: PayMonth,
    first_tax_period: TaxPeriod,
) -> Result<(), StorageError> {
    // 1 月是纳税年度第一期：没有"上一期"，不写
    if first_tax_period.is_first_of_year() {
        return Ok(());
    }
    let as_of = first_tax_period
        .previous()
        .ok_or_else(|| StorageError::Invalid("示例月份太早，期初累计数放不下".to_string()))?;
    let tax_year = first_tax_period.tax_year();
    // 幂等：那一年一行都没有才写
    if !repo::pay::tax_openings(tx, tax_year)?.is_empty() {
        return Ok(());
    }
    let rules = repo::pay::pay_rules(tx)?;
    let rule_cents = |key: &'static str| -> Result<i64, StorageError> {
        let rule = pay_rule::effective(&rules, key, as_of.0).ok_or_else(|| {
            StorageError::Invalid(format!("推期初累计数要用参数「{key}」，库里还没有"))
        })?;
        money::parse_cents(rule.value_text.trim())
            .map_err(|error| StorageError::Invalid(format!("参数「{key}」认不出来：{error}")))?
            .ok_or_else(|| StorageError::Invalid(format!("参数「{key}」是空的")))
    };
    let rule_ratio = |key: &'static str| -> Result<Decimal, StorageError> {
        let rule = pay_rule::effective(&rules, key, first_month.0).ok_or_else(|| {
            StorageError::Invalid(format!("推期初累计数要用参数「{key}」，库里还没有"))
        })?;
        pay_rule::parse_ratio(rule.value_text.trim()).map_err(|error| {
            StorageError::Invalid(format!("参数「{key}」认不出来：{}", error.message))
        })
    };
    let basic = rule_cents(keys::BASIC_DEDUCTION)?;
    let table = {
        let rule =
            pay_rule::effective(&rules, keys::WITHHOLDING_TABLE, as_of.0).ok_or_else(|| {
                StorageError::Invalid("推期初累计数要用预扣率表，库里还没有".to_string())
            })?;
        pay_rule::parse_withholding_table(rule.value_text.trim()).map_err(|error| {
            StorageError::Invalid(format!("预扣率表认不出来：{}", error.message))
        })?
    };
    let fixed_ratio = rule_ratio(keys::FIXED_RATIO)?;
    let advance_ratio = rule_ratio(keys::PERFORMANCE_RATIO)?
        .checked_mul(rule_ratio(keys::ADVANCE_RATIO)?)
        .ok_or_else(|| StorageError::Invalid("比例相乘溢出".to_string()))?;

    // 已过月数 n：as_of 是纳税年度的第几期；任职晚的从任职那期算（示例里最晚的入职也在年初之前）
    let n = i64::from(as_of.0.month);
    let mut rows = Vec::new();
    for (seed, after) in super::everyone() {
        match after {
            // 退休、离职、已作废的人不进工资表；月中入职的那位已封账的那个月还没入职
            Some(SeedAfter::Retired(_))
            | Some(SeedAfter::Left(_))
            | Some(SeedAfter::Voided)
            | Some(SeedAfter::JoinsThisMonth) => continue,
            _ => {}
        }
        let (employee_no, _) = seed_identity(seed, after, first_month);
        let employee_id = employee_id_by_no(tx, &employee_no)?;
        // 月应发：最早的演示月生效的那段标准（交付分册 3.5 的推法）
        let segments = repo::pay::salary_standards(tx, Some(employee_id), false)?;
        payroll::check_segments(&segments).map_err(|error| StorageError::Invalid(error.message))?;
        let gross = segments
            .iter()
            .find(|segment| {
                segment.effective_from <= first_month.0
                    && segment.effective_to.is_none_or(|end| first_month.0 <= end)
            })
            .map(|segment| match segment.method {
                PayMethod::Annual => {
                    let fixed = payroll::apply_ratio(segment.amount_cents, fixed_ratio, None)?;
                    let advance = payroll::apply_ratio(segment.amount_cents, advance_ratio, None)?;
                    Ok(fixed + advance)
                }
                PayMethod::Monthly => payroll::monthly_amount(segment.amount_cents, None),
            })
            .transpose()
            .map_err(|error: hr_domain::DomainError| StorageError::Invalid(error.message))?
            .ok_or_else(|| {
                StorageError::Invalid(format!(
                    "示例员工 {}（{employee_no}）推不出最早演示月份生效的薪酬标准",
                    seed.name
                ))
            })?;
        // 三险一金：代扣档里本单位的部分（L、N 不算，交付分册 3.5）
        let tier = tier_of(seed.grade, after);
        let special = tier.total();
        // 扣除：这一期应扣的月合计
        let extra = repo::pay::tax_deductions(tx, Some(employee_id), false)?
            .into_iter()
            .filter(|record| {
                record.start_month <= as_of && record.end_month.is_none_or(|end| as_of <= end)
            })
            .map(|record| record.amount_cents)
            .sum::<i64>();
        let income = n
            .checked_mul(gross)
            .ok_or_else(|| StorageError::Invalid("期初累计收入溢出".to_string()))?;
        let taxable = income - n * basic - n * special - n * extra;
        let tax = tax_on_cumulative(taxable, &table)
            .map_err(|error| StorageError::Invalid(error.message))?;
        rows.push(TaxOpening {
            id: TaxOpeningId(0),
            employee_id,
            tax_year,
            as_of_month: as_of,
            cumulative_income_cents: income,
            cumulative_special_deduction_cents: n * special,
            cumulative_extra_deduction_cents: n * extra,
            cumulative_tax_cents: tax,
            months_employed: n as u32,
            source: String::from("typed"),
            note: String::from("示例数据"),
        });
    }
    save_tax_openings_in(tx, actor, tax_year, rows).map_err(fold)?;
    Ok(())
}
