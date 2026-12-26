//! 单人的工资公式：薪酬标准的分段与取值、不足月折算、固定工资、预发绩效、固定发放额、工会经费、手工项取整
//! （二期开发方案 3.3；领域分册 2.4～2.8）。
//!
//! 这里只算"一个人、一项"的数：固定工资、预发绩效、固定发放额、工会经费各自是一个纯函数，个税不在其中
//! （[`crate::tax`]），把各项串成一行工资是整月计算的事（[`crate::payroll_run`]）。参数（比例、月计薪天数、
//! 工会经费的规则）由 [`crate::pay_rule::resolve`] 按月份取好传进来，这里不查表、不读时钟。
//!
//! 金额一律是整数"分"，中间值用 [`Decimal`]，全程不用浮点（规范红线 6）。取整只发生在下面几处，别处不再取整：
//!
//! - [`apply_ratio`]、[`monthly_amount`]：先乘后除，整个公式只做一次除法，结果四舍五入到分一次（五也进位、远离零）。
//!   折算系数不单独算——分子、分母原样进这一次除法，不会像"先算出整月的数再乘系数"那样多出一次截断。
//! - [`union_fee`]：全部公式里唯一"先取整再乘"的地方，照现行表 `ROUND(T, -1) × 0.5%` 的做法——基数先按参数取整，
//!   乘比例之后直接按参数取整到元或十元，中间不取整到分。基数不大于 0（税后工资为负、没有工资）时经费是 0，
//!   不照公式算出负数（使用者 2026-12-26 定"负数时按 0"，原先是总纲补充口径 B）。
//! - [`round_item`]：手工录入的数按项目自己的取整方式取整一次，之后的合计都用取整后的数。
//!
//! 在职计薪天数（[`paid_days`]）是"周一到周五，加上节假日清单里的日子"，周末补班日不计入——和月计薪天数 21.75 的
//! 算法一致（领域分册 2.5、5.1 第 7 条）；调休放假的周末要计入，就把那天列进清单。

use jiff::civil::Date;
use rust_decimal::{Decimal, RoundingStrategy, prelude::ToPrimitive};

use crate::dates::{self, YearMonth};
use crate::error::DomainError;
use crate::money;
use crate::pay_model::{PayMethod, PayMonth, RoundMethod, Rounding, SalaryStandard};
use crate::pay_rule::{ProrationBasis, ProrationRule, UnionRule, keys};

// 出错时 `DomainError.field` 的取值（领域分册 1.4）：服务层和界面按它把提示放到对应的位置。
const FIELD_STANDARD: &str = "standard";
const FIELD_PAY_METHOD: &str = "pay_method";
const FIELD_EMPLOYED: &str = "employed";
const FIELD_UNION_FEE: &str = "union_fee";
// 十进制数或整数"分"超出能计算的范围时的说明（领域分册 1.4：走 `DomainError::general`，不针对某个字段）。
const OUT_OF_RANGE: &str = "金额超出系统能计算的范围";
// 年度薪酬摊到每个月：固定工资、预发绩效都是"年度薪酬 × 比例 ÷ 12"。
const MONTHS_PER_YEAR: i32 = 12;
// 一元是多少分：中间值是"分"，最后交给 `money::decimal_to_cents` 的是"元"，差这个倍数。
const CENTS_PER_YUAN: i64 = 100;
// 当月的第一天。
const FIRST_DAY_OF_MONTH: i8 = 1;
// 周一到周五的星期序号（周一算 0）小于它。
const WEEKDAY_COUNT: i8 = 5;

// ---------- 薪酬标准 ----------

/// 同一个人各段不重叠、金额不为负、截止月份不早于生效月份。保存薪酬标准时由服务层调用；`segments` 可以混着几个人的。
///
/// 只看没有作废的段。先按传入的顺序逐段检查金额和月份，再按人检查各段在时间上是否重叠——发法不同的两段也不能重叠：
/// 同一个人在同一个月只能按一种发法。第一条不过的就是返回的错误，`field` 都是 `standard`。
pub fn check_segments(segments: &[SalaryStandard]) -> Result<(), DomainError> {
    let mut active: Vec<&SalaryStandard> =
        segments.iter().filter(|segment| !segment.voided).collect();
    for segment in &active {
        if segment.amount_cents < 0 {
            return Err(DomainError::new(
                FIELD_STANDARD,
                format!(
                    "自 {} 起的那一段薪酬标准不能是负数，请改成 0 或正数",
                    segment.effective_from.display()
                ),
            ));
        }
        if let Some(effective_to) = segment.effective_to
            && effective_to < segment.effective_from
        {
            return Err(DomainError::new(
                FIELD_STANDARD,
                format!(
                    "自 {} 起的那一段薪酬标准的截止月份（{}）早于生效月份，请改成同一个月或更晚",
                    segment.effective_from.display(),
                    effective_to.display()
                ),
            ));
        }
    }
    // 按人、按生效月份排好之后只需要比较相邻的两段：前一段的截止月份不早于后一段的生效月份，两段就重叠
    active.sort_by(|left, right| {
        (left.employee_id, left.effective_from).cmp(&(right.employee_id, right.effective_from))
    });
    for pair in active.windows(2) {
        let (earlier, later) = (&pair[0], &pair[1]);
        if earlier.employee_id != later.employee_id {
            continue;
        }
        // 截止为空表示一直有效，和后面任何一段都重叠
        if earlier
            .effective_to
            .is_none_or(|effective_to| later.effective_from <= effective_to)
        {
            return Err(DomainError::new(
                FIELD_STANDARD,
                overlapping_message(earlier, later),
            ));
        }
    }
    Ok(())
}

/// 两段薪酬标准重叠的说明：两段从同一个月起、和先后两段，说法不同。
fn overlapping_message(earlier: &SalaryStandard, later: &SalaryStandard) -> String {
    let from = earlier.effective_from.display();
    if earlier.effective_from == later.effective_from {
        format!(
            "有两段薪酬标准都自 {from} 起生效，时间上重叠；请把其中一段改成从别的月份起，或者作废其中一段"
        )
    } else {
        format!(
            "自 {from} 起和自 {} 起的两段薪酬标准时间上重叠；请把前一段的截止月份改到 {} 的上一个月，或者作废其中一段",
            later.effective_from.display(),
            later.effective_from.display()
        )
    }
}

/// 某个月生效的那一段（生效月份 ≤ month ≤ 截止月份）；没有返回 `None`；有两段重叠返回错误。
///
/// 整月生效：生效月份的 1 日起、截止月份的最后一天止（二期方案 5.3"调薪按整月生效"）。`segments` 是**同一个人**的各段，
/// 由服务层在装配输入时调用，结果放进 `EmployeePayInput.standard`。返回的引用借自 `segments`（总纲 3.3 写的是显式的
/// `'a`；只有一个引用参数时按省略规则写，语义相同）。
///
/// 名单口径（`method`）和现行那一段的发法对不上时也报错，`field` 是 `pay_method`、提示"重新取名单"：名单口径决定这个人
/// 进哪张导出表，和实际发法必须一致，对不上通常是薪酬标准改过之后没有重新取名单（领域分册 2.4 第 4 步、5.1 第 1 条，
/// 待使用者确认的口径）。
pub fn standard_for(
    segments: &[SalaryStandard],
    method: PayMethod,
    month: PayMonth,
) -> Result<Option<&SalaryStandard>, DomainError> {
    // 候选：没有作废、生效月份不晚于这个月、截止月份不早于这个月（截止为空表示一直有效）
    let mut candidates = segments.iter().filter(|segment| {
        !segment.voided
            && segment.effective_from <= month.0
            && segment
                .effective_to
                .is_none_or(|effective_to| month.0 <= effective_to)
    });
    let Some(current) = candidates.next() else {
        return Ok(None);
    };
    if candidates.next().is_some() {
        return Err(DomainError::new(
            FIELD_STANDARD,
            format!(
                "有两段及以上的薪酬标准在 {} 都生效（时间上重叠），请到「薪酬标准」里检查这个人的各段",
                month.display()
            ),
        ));
    }
    if current.method != method {
        return Err(DomainError::new(
            FIELD_PAY_METHOD,
            format!(
                "这个月的名单口径是「{}」，但现行的薪酬标准是「{}」；请点「重新取名单」，或检查薪酬标准",
                method.label(),
                current.method.label()
            ),
        ));
    }
    Ok(Some(current))
}

// ---------- 不足月折算 ----------

/// 从 `from` 到 `to`（两头都算）之间的在职计薪天数：周一到周五，加上节假日清单里的日子（二期方案 5.3 的定义）。
///
/// `from` 晚于 `to` 时是 0。清单不用有序；落在起止日之外的日子自然不计。周五已经在工作日里，列进清单不会多算；
/// 周末列进清单才多算一天——调休放假的周末就这样计入，周末补班日不在清单里、不计入（模块说明）。
pub fn paid_days(from: Date, to: Date, holidays: &[Date]) -> u32 {
    let mut count: u32 = 0;
    let mut current = from;
    while current <= to {
        if current.weekday().to_monday_zero_offset() < WEEKDAY_COUNT || holidays.contains(&current)
        {
            count += 1;
        }
        // 日期能表示的最后一天（9999-12-31）没有下一天；这时 to 不可能比它更晚，循环到此为止
        let Some(next) = dates::add_days(current, 1) else {
            break;
        };
        current = next;
    }
    count
}

/// 不足整月的折算系数的分子和分母：分子是在职天数，分母是月计薪天数（按计薪天数折算）或当月的日历天数
/// （按日历天数折算）。
///
/// 系数本身不算出来：分子、分母原样交给 [`apply_ratio`] / [`monthly_amount`]，在各自的公式里做那唯一的一次除法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayCount {
    /// 分子：在职天数。
    pub factor_days: u32,
    /// 分母：月计薪天数，或当月的日历天数。
    pub basis_days: Decimal,
}

/// 不足整月的折算系数：整月返回 `None`（系数为 1）；`employed_from`、`employed_to` 是这个月里在职的起止日（含）。
///
/// 按折算方式（领域分册 2.5）：
/// - 在职计薪天数 ÷ 月计薪天数：分子是 [`paid_days`]，分母是参数里的月计薪天数（现值 21.75）；它不大于 0 时报错，
///   `field` 是 `pay.month_paid_days`。
/// - 在职日历天数 ÷ 当月日历天数：分子是起止日之间（两头都算）的天数，分母是当月的天数。
///
/// 起止日反了或不在同一个月都报错，`field` 是 `employed`。在职计薪天数是 0（只在职了一个周末）不是错，发薪项算出来是 0。
pub fn proration(
    employed_from: Date,
    employed_to: Date,
    rule: &ProrationRule,
    holidays: &[Date],
) -> Result<Option<DayCount>, DomainError> {
    if employed_from > employed_to {
        return Err(DomainError::new(
            FIELD_EMPLOYED,
            format!(
                "在职起始日（{}）晚于截止日（{}），算不了折算系数；请检查这个人的入职、离职日期和名单",
                dates::format_day(employed_from),
                dates::format_day(employed_to)
            ),
        ));
    }
    if YearMonth::of(employed_from) != YearMonth::of(employed_to) {
        return Err(DomainError::new(
            FIELD_EMPLOYED,
            format!(
                "在职的起止日（{}、{}）不在同一个月，算不了折算系数；请检查这个人的入职、离职日期和名单",
                dates::format_day(employed_from),
                dates::format_day(employed_to)
            ),
        ));
    }
    // 整月：当月 1 日起、当月最后一天止（两天的月份相同，按哪一天算都一样）
    if employed_from.day() == FIRST_DAY_OF_MONTH
        && employed_to.day() == employed_from.days_in_month()
    {
        return Ok(None);
    }
    let (factor_days, basis_days) = match rule.basis {
        ProrationBasis::PaidDays => {
            if rule.month_paid_days <= Decimal::ZERO {
                return Err(missing_month_paid_days());
            }
            (
                paid_days(employed_from, employed_to, holidays),
                rule.month_paid_days,
            )
        }
        ProrationBasis::CalendarDays => {
            let calendar_days = dates::days_between(employed_from, employed_to) + 1;
            let factor_days =
                u32::try_from(calendar_days).map_err(|_| DomainError::general(OUT_OF_RANGE))?;
            (factor_days, Decimal::from(employed_from.days_in_month()))
        }
    };
    Ok(Some(DayCount {
        factor_days,
        basis_days,
    }))
}

/// 月计薪天数没有设置或不大于 0 时的错误：取参数的键做 `field`，界面把提示放到"月计薪天数"那个输入框下面。
fn missing_month_paid_days() -> DomainError {
    DomainError::new(
        keys::MONTH_PAID_DAYS,
        "月计薪天数没有设置或不大于 0，请到工资规则里填入并核对",
    )
}

// ---------- 年薪制和固定月金额 ----------

/// 年度薪酬 × 比例 ÷ 12（× 折算系数），只在最后取整一次。固定工资、预发绩效都用它。
///
/// 先乘后除：分子是年度薪酬 × 比例（不足月再乘在职天数），分母是 12（不足月再乘月计薪天数或当月日历天数），
/// 整个公式只做这一次除法，结果四舍五入到分（五也进位、远离零）。预发绩效的比例是"绩效比例 × 预发比例"，由调用方
/// 先在 [`Decimal`] 里精确相乘再传进来，不在里头分两步乘。
///
/// 年度薪酬或比例为负、金额超出能计算的范围时报错。
pub fn apply_ratio(
    annual_cents: i64,
    ratio: Decimal,
    days: Option<&DayCount>,
) -> Result<i64, DomainError> {
    if annual_cents < 0 {
        return Err(DomainError::new(
            FIELD_STANDARD,
            "年度薪酬不能是负数，请到「薪酬标准」里改成 0 或正数",
        ));
    }
    if ratio < Decimal::ZERO {
        return Err(DomainError::general(
            "算固定工资、预发绩效用的比例是负数，请到工资规则里核对固定工资比例、绩效比例和预发比例",
        ));
    }
    let numerator = Decimal::from(annual_cents)
        .checked_mul(ratio)
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
    match days {
        None => divide_to_cents(numerator, Decimal::from(MONTHS_PER_YEAR)),
        Some(days) => {
            if days.basis_days <= Decimal::ZERO {
                return Err(missing_month_paid_days());
            }
            let numerator = numerator
                .checked_mul(Decimal::from(days.factor_days))
                .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
            let denominator = Decimal::from(MONTHS_PER_YEAR)
                .checked_mul(days.basis_days)
                .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
            divide_to_cents(numerator, denominator)
        }
    }
}

/// 固定月金额（× 折算系数）：月金额 × 在职天数 ÷ 月计薪天数（或当月日历天数），只在最后取整一次；整月原样返回。
/// 固定月金额为负、金额超出能计算的范围时报错。
pub fn monthly_amount(monthly_cents: i64, days: Option<&DayCount>) -> Result<i64, DomainError> {
    if monthly_cents < 0 {
        return Err(DomainError::new(
            FIELD_STANDARD,
            "固定月金额不能是负数，请到「薪酬标准」里改成 0 或正数",
        ));
    }
    let Some(days) = days else {
        return Ok(monthly_cents);
    };
    if days.basis_days <= Decimal::ZERO {
        return Err(missing_month_paid_days());
    }
    let numerator = Decimal::from(monthly_cents)
        .checked_mul(Decimal::from(days.factor_days))
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
    divide_to_cents(numerator, days.basis_days)
}

/// 分子 ÷ 分母，换成"元"之后四舍五入到分：[`apply_ratio`] 和 [`monthly_amount`] 共用的那一次除法和那一次取整。
///
/// "分换成元"的 ÷ 100 并进分母里，不再单独做一次除法；除数为 0 或结果超出 [`Decimal`]、整数"分"能表示的范围时报错。
fn divide_to_cents(numerator: Decimal, denominator: Decimal) -> Result<i64, DomainError> {
    let denominator = denominator
        .checked_mul(Decimal::from(CENTS_PER_YUAN))
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
    let yuan = numerator
        .checked_div(denominator)
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
    money::decimal_to_cents(yuan).map_err(|_| DomainError::general(OUT_OF_RANGE))
}

// ---------- 工会经费 ----------

/// 工会经费：基数先按 `round_base` 取整，乘 `ratio`，再按 `round_fee` 取整（二期方案 5.3）。
///
/// 这是全部公式里唯一一处"先取整再乘"，照现行表 `ROUND(T, -1) × 0.5%` 的做法。乘比例之后**直接**按参数取整到元或十元，
/// 不先取整到分——现行表和 Excel 的 `ROUND` 都没有这一步，比例的小数位一多两种做法会差 1 元（比例 0.0055、基数 8,090.00 元：
/// 乘积 44.495 元，直接取整到元是 44.00，先取整到分再到元是 45.00）。
///
/// 基数取哪一项（税后工资 T 还是应发工资 J）由调用方按 `rule.base` 决定，这里只拿到算好的基数。**基数不大于 0 时
/// 经费是 0**（使用者 2026-12-26 定"负数时按 0"）：现行表公式对负的税后工资会算出负的工会经费（等于退回），
/// 这样的行本来就按"实发为负"另行处理，经费不再跟着变负。
/// 比例为负、金额超出能计算的范围时报错；比例为负时 `field` 是 `union_fee`。
pub fn union_fee(base_cents: i64, rule: &UnionRule) -> Result<i64, DomainError> {
    if rule.ratio < Decimal::ZERO {
        return Err(DomainError::new(
            FIELD_UNION_FEE,
            "工会经费比例不能是负数，请到工资规则里核对",
        ));
    }
    if base_cents <= 0 {
        return Ok(0);
    }
    let base = money::round_to_multiple(
        base_cents,
        rule.round_base.unit_cents(),
        rule.round_base.method(),
    );
    // 乘积的单位还是"分"；基数是整数、比例最多 4 位小数，这一步精确
    let product = Decimal::from(base)
        .checked_mul(rule.ratio)
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
    round_decimal_to_multiple(
        product,
        rule.round_fee.unit_cents(),
        rule.round_fee.method(),
    )
}

/// 把单位是"分"的十进制数取整到某个单位的整数倍：`unit_cents` = 1 是到分，100 是到元，1000 是到十元。
///
/// 先除以单位（只是挪小数点，精确），取整到整数，再乘回单位——所以不必先取整到分。四舍五入远离零；"向下"是负无穷
/// 方向，"向上"是正无穷方向，和整数"分"上的 [`money::round_to_multiple`] 是同一套约定。结果超出整数"分"的范围时报错。
/// `pub(crate)`：社保个人部分（`social` 模块）乘出来的积是小数"分"，按项目的取整方式取整用同一个函数，
/// 两处的取整办法才不会不一样。
pub(crate) fn round_decimal_to_multiple(
    product: Decimal,
    unit_cents: i64,
    method: RoundMethod,
) -> Result<i64, DomainError> {
    let unit = Decimal::from(unit_cents);
    let scaled = product
        .checked_div(unit)
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
    let rounded = match method {
        RoundMethod::HalfUp => {
            scaled.round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero)
        }
        RoundMethod::Floor => scaled.floor(),
        RoundMethod::Ceil => scaled.ceil(),
    };
    rounded
        .checked_mul(unit)
        .and_then(|value| value.to_i64())
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))
}

// ---------- 手工项的取整 ----------

/// 按项目的取整方式取整一个手工录入的数：到分不动；到元、到十元各按项目的取整方法。
///
/// 取整发生在录入的数进入计算之前（总纲 3.3 第 4 步），之后的合计都用取整后的数。默认只有公积金是"到元、四舍五入"：
/// 录 1,234.40 元算的时候是 1,234.00，录 1,234.56 元是 1,235.00。
pub fn round_item(cents: i64, rounding: Rounding) -> i64 {
    money::round_to_multiple(cents, rounding.unit_cents(), rounding.method())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::EmployeeId;
    use crate::pay_model::{SalaryStandardId, StandardSource};
    use crate::pay_rule::{TaxParams, UnionBase, WITHHOLDING_TABLE_JSON, parse_withholding_table};
    use crate::tax::{TaxHistory, TaxPeriodAmounts, tax_for_period};

    // ---------- 夹具（全部是编造的数） ----------

    fn day(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("测试用的日期")
    }

    fn ym(year: i16, month: i8) -> YearMonth {
        YearMonth::new(year, month).expect("测试用的年月")
    }

    fn pay(year: i16, month: i8) -> PayMonth {
        PayMonth::new(year, month).expect("测试用的工资月份")
    }

    fn dec(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("测试用的十进制数")
    }

    /// 一段薪酬标准：没作废、没有说明。
    fn standard(
        id: i64,
        employee: i64,
        method: PayMethod,
        from: (i16, i8),
        to: Option<(i16, i8)>,
        amount_cents: i64,
    ) -> SalaryStandard {
        SalaryStandard {
            id: SalaryStandardId(id),
            employee_id: EmployeeId(employee),
            method,
            effective_from: ym(from.0, from.1),
            effective_to: to.map(|to| ym(to.0, to.1)),
            amount_cents,
            source: StandardSource::Manual,
            note: String::new(),
            voided: false,
        }
    }

    /// 工会经费的参考规则：比例 0.5%、基数取税后工资 T、基数到十元四舍五入、经费到元四舍五入。
    fn union() -> UnionRule {
        UnionRule {
            ratio: dec("0.005"),
            base: UnionBase::AfterTax,
            round_base: Rounding::TenYuan(RoundMethod::HalfUp),
            round_fee: Rounding::Yuan(RoundMethod::HalfUp),
        }
    }

    /// 按在职计薪天数折算，月计薪天数 21.75。
    fn paid() -> ProrationRule {
        ProrationRule {
            basis: ProrationBasis::PaidDays,
            month_paid_days: dec("21.75"),
        }
    }

    /// 按在职日历天数折算；这种折算不读月计薪天数。
    fn calendar() -> ProrationRule {
        ProrationRule {
            basis: ProrationBasis::CalendarDays,
            month_paid_days: Decimal::ZERO,
        }
    }

    /// 一组折算系数（分子是在职天数，分母写成文本）。
    fn count(factor_days: u32, basis_days: &str) -> DayCount {
        DayCount {
            factor_days,
            basis_days: dec(basis_days),
        }
    }

    /// 测试用的法定节假日清单：2027-03-17 周三（本来就是工作日）、03-20 周六、04-04 周日。
    fn holidays() -> Vec<Date> {
        vec![day(2027, 3, 17), day(2027, 3, 20), day(2027, 4, 4)]
    }

    /// 参考值的个税参数：减除费用每月 5,000.00，预扣率表七级。个税公式不在本包（`tax` 模块），
    /// "两个人手算一遍"的那几个测试要用它。
    fn reference_tax_params() -> TaxParams {
        TaxParams {
            basic_deduction_cents: 500_000,
            table: parse_withholding_table(WITHHOLDING_TABLE_JSON).expect("参考值的预扣率表"),
        }
    }

    // ---------- check_segments ----------

    #[test]
    fn overlapping_segments_are_rejected() {
        let segments = [
            standard(
                1,
                1,
                PayMethod::Annual,
                (2027, 1),
                Some((2027, 6)),
                18_000_000,
            ),
            standard(2, 1, PayMethod::Annual, (2027, 3), None, 20_000_000),
        ];
        let error = check_segments(&segments).expect_err("前一段还没截止，后一段又生效");
        assert_eq!(error.field, Some("standard"));
        assert!(error.message.contains("时间上重叠"), "{error}");
        assert!(
            error.message.contains("2027-01") && error.message.contains("2027-03"),
            "{error}"
        );
    }

    #[test]
    fn touching_segments_do_not_overlap() {
        let segments = [
            standard(
                1,
                1,
                PayMethod::Annual,
                (2027, 1),
                Some((2027, 6)),
                18_000_000,
            ),
            standard(2, 1, PayMethod::Annual, (2027, 7), None, 20_000_000),
        ];
        assert_eq!(check_segments(&segments), Ok(()));
    }

    #[test]
    fn voided_segments_are_ignored() {
        let mut segments = [
            standard(
                1,
                1,
                PayMethod::Annual,
                (2027, 1),
                Some((2027, 6)),
                18_000_000,
            ),
            standard(2, 1, PayMethod::Annual, (2027, 3), None, 20_000_000),
        ];
        segments[1].voided = true;
        assert_eq!(check_segments(&segments), Ok(()));
    }

    #[test]
    fn negative_amount_and_reversed_months_are_rejected() {
        let negative = [standard(1, 1, PayMethod::Annual, (2027, 3), None, -1)];
        let error = check_segments(&negative).expect_err("金额不能是负数");
        assert_eq!(error.field, Some("standard"));
        assert!(error.message.contains("不能是负数"), "{error}");
        assert!(error.message.contains("2027-03"), "{error}");

        let reversed = [standard(
            2,
            1,
            PayMethod::Annual,
            (2027, 3),
            Some((2027, 1)),
            1_000_000,
        )];
        let error = check_segments(&reversed).expect_err("截止月份不能早于生效月份");
        assert_eq!(error.field, Some("standard"));
        assert!(error.message.contains("早于生效月份"), "{error}");
        assert!(
            error.message.contains("2027-01") && error.message.contains("2027-03"),
            "{error}"
        );
    }

    #[test]
    fn segments_of_different_people_do_not_collide() {
        let segments = [
            standard(1, 1, PayMethod::Annual, (2027, 1), None, 18_000_000),
            standard(2, 2, PayMethod::Monthly, (2027, 1), None, 300_000),
        ];
        assert_eq!(check_segments(&segments), Ok(()));
    }

    #[test]
    fn segments_of_different_methods_still_overlap() {
        // 发法不同的两段也不能重叠：同一个人在同一个月只能按一种发法
        let segments = [
            standard(
                1,
                1,
                PayMethod::Annual,
                (2027, 1),
                Some((2027, 12)),
                18_000_000,
            ),
            standard(2, 1, PayMethod::Monthly, (2027, 3), None, 300_000),
        ];
        let error = check_segments(&segments).expect_err("发法不同也重叠");
        assert_eq!(error.field, Some("standard"));
        assert!(error.message.contains("时间上重叠"), "{error}");
    }

    #[test]
    fn segments_starting_in_the_same_month_overlap() {
        let segments = [
            standard(
                1,
                1,
                PayMethod::Annual,
                (2027, 1),
                Some((2027, 3)),
                18_000_000,
            ),
            standard(
                2,
                1,
                PayMethod::Annual,
                (2027, 1),
                Some((2027, 5)),
                18_000_000,
            ),
        ];
        let error = check_segments(&segments).expect_err("同一个月起的两段重叠");
        assert!(error.message.contains("都自 2027-01 起生效"), "{error}");
        assert!(error.message.contains("时间上重叠"), "{error}");
    }

    #[test]
    fn voided_segments_with_bad_values_are_not_reported() {
        // 作废的段根本不看：金额是负数、月份反了也不报
        let mut segments = [
            standard(1, 1, PayMethod::Annual, (2027, 3), Some((2027, 1)), -1),
            standard(2, 1, PayMethod::Annual, (2027, 1), None, 18_000_000),
        ];
        segments[0].voided = true;
        assert_eq!(check_segments(&segments), Ok(()));
    }

    #[test]
    fn segments_are_checked_whatever_order_they_come_in() {
        // 传进来的顺序不打乱结果：三段里第一段和后两段都无缝，后两段重叠，报的是后两段
        let segments = [
            standard(3, 1, PayMethod::Annual, (2027, 9), None, 2_000_000),
            standard(
                1,
                1,
                PayMethod::Annual,
                (2027, 1),
                Some((2027, 3)),
                1_800_000,
            ),
            standard(2, 1, PayMethod::Annual, (2027, 4), None, 1_900_000),
        ];
        let error = check_segments(&segments).expect_err("第二、三段重叠");
        assert!(
            error.message.contains("2027-04") && error.message.contains("2027-09"),
            "{error}"
        );
        assert!(!error.message.contains("2027-01"), "{error}");
    }

    #[test]
    fn an_empty_list_of_segments_passes() {
        assert_eq!(check_segments(&[]), Ok(()));
    }

    // ---------- standard_for ----------

    /// 同一个人的两段，无缝衔接：甲 2026-01～2026-12 年薪制 180,000.00；乙 2027-01 起没有截止、年薪制 200,000.00。
    fn seamless_segments() -> [SalaryStandard; 2] {
        [
            standard(
                1,
                7,
                PayMethod::Annual,
                (2026, 1),
                Some((2026, 12)),
                18_000_000,
            ),
            standard(2, 7, PayMethod::Annual, (2027, 1), None, 20_000_000),
        ]
    }

    #[test]
    fn standard_for_follows_the_month_inclusive() {
        let segments = seamless_segments();
        let annual = PayMethod::Annual;
        assert_eq!(
            standard_for(&segments, annual, pay(2026, 1)),
            Ok(Some(&segments[0])),
            "生效当月"
        );
        assert_eq!(
            standard_for(&segments, annual, pay(2026, 12)),
            Ok(Some(&segments[0])),
            "截止当月"
        );
        assert_eq!(
            standard_for(&segments, annual, pay(2027, 1)),
            Ok(Some(&segments[1])),
            "下一段生效当月"
        );
        assert_eq!(
            standard_for(&segments, annual, pay(2025, 12)),
            Ok(None),
            "生效之前"
        );
    }

    #[test]
    fn standard_for_ends_at_the_cutoff_month() {
        let segments = [standard(
            1,
            7,
            PayMethod::Monthly,
            (2027, 3),
            Some((2027, 5)),
            300_000,
        )];
        let monthly = PayMethod::Monthly;
        assert_eq!(
            standard_for(&segments, monthly, pay(2027, 3)),
            Ok(Some(&segments[0]))
        );
        assert_eq!(
            standard_for(&segments, monthly, pay(2027, 5)),
            Ok(Some(&segments[0]))
        );
        assert_eq!(standard_for(&segments, monthly, pay(2027, 6)), Ok(None));
    }

    #[test]
    fn standard_for_reports_overlap() {
        let segments = [
            standard(
                1,
                7,
                PayMethod::Annual,
                (2027, 1),
                Some((2027, 6)),
                18_000_000,
            ),
            standard(2, 7, PayMethod::Annual, (2027, 3), None, 20_000_000),
        ];
        let error = standard_for(&segments, PayMethod::Annual, pay(2027, 4))
            .expect_err("两段在这个月都生效");
        assert_eq!(error.field, Some("standard"));
        assert!(error.message.contains("重叠"), "{error}");
        assert!(error.message.contains("2027-04"), "{error}");
    }

    #[test]
    fn standard_for_rejects_a_method_mismatch() {
        let segments = [standard(
            1,
            7,
            PayMethod::Annual,
            (2027, 1),
            None,
            18_000_000,
        )];
        let error = standard_for(&segments, PayMethod::Monthly, pay(2027, 3))
            .expect_err("名单口径和现行标准的发法不一致");
        assert_eq!(error.field, Some("pay_method"));
        assert!(error.message.contains("重新取名单"), "{error}");
        assert!(
            error.message.contains("固定月金额") && error.message.contains("年薪制"),
            "{error}"
        );
    }

    #[test]
    fn standard_for_ignores_voided_segments() {
        let mut segments = [standard(
            1,
            7,
            PayMethod::Annual,
            (2026, 1),
            None,
            18_000_000,
        )];
        segments[0].voided = true;
        assert_eq!(
            standard_for(&segments, PayMethod::Annual, pay(2026, 6)),
            Ok(None)
        );
    }

    #[test]
    fn standard_for_matches_the_method_after_filtering_by_month() {
        // 同一个人先是固定月金额、后来改成年薪制（两段无缝）：每个月取到的是那一个月生效的那一段，发法跟着那一段走
        let segments = [
            standard(
                1,
                7,
                PayMethod::Monthly,
                (2026, 1),
                Some((2026, 6)),
                300_000,
            ),
            standard(2, 7, PayMethod::Annual, (2026, 7), None, 18_000_000),
        ];
        assert_eq!(
            standard_for(&segments, PayMethod::Monthly, pay(2026, 6)),
            Ok(Some(&segments[0]))
        );
        assert_eq!(
            standard_for(&segments, PayMethod::Annual, pay(2026, 7)),
            Ok(Some(&segments[1]))
        );
        // 名单口径还停在旧的发法上，就对不上现行的那一段
        assert!(standard_for(&segments, PayMethod::Monthly, pay(2026, 7)).is_err());
    }

    // ---------- paid_days、proration ----------

    #[test]
    fn paid_days_counts_weekdays_inclusively() {
        // 2027-03-01 是周一，3 月有 31 天：四个整周加周一到周三，共 23 个工作日
        let holidays = [];
        assert_eq!(paid_days(day(2027, 3, 1), day(2027, 3, 31), &holidays), 23);
        assert_eq!(paid_days(day(2027, 3, 15), day(2027, 3, 31), &holidays), 13);
        assert_eq!(
            paid_days(day(2027, 3, 19), day(2027, 3, 19), &holidays),
            1,
            "起止同一天"
        );
        assert_eq!(
            paid_days(day(2027, 3, 20), day(2027, 3, 21), &holidays),
            0,
            "周六、周日"
        );
        assert_eq!(
            paid_days(day(2027, 3, 20), day(2027, 3, 15), &holidays),
            0,
            "起始晚于截止"
        );
    }

    #[test]
    fn paid_days_adds_a_holiday_only_when_it_falls_on_a_weekend() {
        let holidays = holidays();
        assert_eq!(
            paid_days(day(2027, 3, 1), day(2027, 3, 31), &holidays),
            24,
            "03-17 周三本来就是工作日，不多算；03-20 周六多算一天"
        );
        assert_eq!(paid_days(day(2027, 3, 15), day(2027, 3, 31), &holidays), 14);
        assert_eq!(
            paid_days(day(2027, 3, 20), day(2027, 3, 21), &holidays),
            1,
            "列进清单的周六"
        );
        // 清单不用有序；起止日之外的日子（04-04）自然不计
        let mut unordered = holidays;
        unordered.reverse();
        assert_eq!(paid_days(day(2027, 3, 20), day(2027, 3, 21), &unordered), 1);
        assert_eq!(paid_days(day(2027, 3, 20), day(2027, 3, 21), &[]), 0);
    }

    #[test]
    fn proration_returns_none_for_a_whole_month() {
        assert_eq!(
            proration(day(2027, 3, 1), day(2027, 3, 31), &paid(), &[]),
            Ok(None)
        );
        // 二月（28 天）和闰年的二月（29 天）按各自的月末算；按日历天数折算时整月也是 None
        assert_eq!(
            proration(day(2027, 2, 1), day(2027, 2, 28), &calendar(), &[]),
            Ok(None)
        );
        assert_eq!(
            proration(day(2028, 2, 1), day(2028, 2, 29), &calendar(), &[]),
            Ok(None)
        );
        assert_eq!(
            proration(day(2028, 2, 1), day(2028, 2, 28), &calendar(), &[]),
            Ok(Some(count(28, "29"))),
            "闰年的二月少了最后一天就不是整月"
        );
    }

    #[test]
    fn proration_by_paid_days() {
        let days = proration(day(2027, 3, 15), day(2027, 3, 31), &paid(), &[])
            .expect("日期有效")
            .expect("不足月");
        assert_eq!(days, count(13, "21.75"));
    }

    #[test]
    fn proration_by_paid_days_with_holidays() {
        let days = proration(day(2027, 3, 15), day(2027, 3, 31), &paid(), &holidays())
            .expect("日期有效")
            .expect("不足月");
        assert_eq!(days, count(14, "21.75"));
    }

    #[test]
    fn proration_by_calendar_days() {
        let days = proration(day(2027, 3, 15), day(2027, 3, 31), &calendar(), &[])
            .expect("日期有效")
            .expect("不足月");
        assert_eq!(days, count(17, "31"));
        let days = proration(day(2028, 2, 10), day(2028, 2, 29), &calendar(), &[])
            .expect("日期有效")
            .expect("不足月");
        assert_eq!(days, count(20, "29"));
    }

    #[test]
    fn proration_for_someone_leaving_mid_month() {
        // 离职日 03-20 的前一天是在职的最后一天（离开当天不算在职，由服务层换算）
        let days = proration(day(2027, 3, 1), day(2027, 3, 19), &paid(), &[])
            .expect("日期有效")
            .expect("不足月");
        assert_eq!(days.factor_days, 15);
    }

    #[test]
    fn proration_rejects_reversed_and_cross_month_dates() {
        let error =
            proration(day(2027, 3, 20), day(2027, 3, 15), &paid(), &[]).expect_err("起始晚于截止");
        assert_eq!(error.field, Some("employed"));
        assert!(error.message.contains("晚于"), "{error}");
        assert!(error.message.contains("2027-03-20"), "{error}");

        let error =
            proration(day(2027, 2, 27), day(2027, 3, 5), &paid(), &[]).expect_err("不在同一个月");
        assert_eq!(error.field, Some("employed"));
        assert!(error.message.contains("不在同一个月"), "{error}");
    }

    #[test]
    fn proration_rejects_a_missing_month_paid_days() {
        let mut rule = paid();
        rule.month_paid_days = Decimal::ZERO;
        let error =
            proration(day(2027, 3, 15), day(2027, 3, 31), &rule, &[]).expect_err("月计薪天数是 0");
        assert_eq!(error.field, Some("pay.month_paid_days"));
        // 按日历天数折算时不读月计薪天数，0 也不要紧
        assert!(proration(day(2027, 3, 15), day(2027, 3, 31), &calendar(), &[]).is_ok());
    }

    #[test]
    fn proration_counts_no_paid_days_when_only_a_weekend() {
        // 只在职了一个周末：在职计薪天数是 0 不是错，发薪项算出来是 0
        let days = proration(day(2027, 3, 20), day(2027, 3, 21), &paid(), &[])
            .expect("日期有效")
            .expect("不足月");
        assert_eq!(days.factor_days, 0);
        assert_eq!(apply_ratio(18_000_000, dec("0.40"), Some(&days)), Ok(0));
        assert_eq!(monthly_amount(300_000, Some(&days)), Ok(0));
    }

    // ---------- apply_ratio ----------

    #[test]
    fn fixed_wage_is_annual_salary_times_ratio_over_twelve() {
        assert_eq!(
            apply_ratio(18_000_000, dec("0.40"), None),
            Ok(600_000),
            "180,000.00 × 40% ÷ 12 = 6,000.00"
        );
    }

    #[test]
    fn advance_performance_multiplies_both_ratios_first() {
        // 绩效比例 0.60 × 预发比例 0.30 先在 Decimal 里精确相乘，只乘一次再进来
        assert_eq!(dec("0.60") * dec("0.30"), dec("0.18"));
        assert_eq!(
            apply_ratio(18_000_000, dec("0.60") * dec("0.30"), None),
            Ok(270_000),
            "180,000.00 × 18% ÷ 12 = 2,700.00"
        );
    }

    #[test]
    fn prorated_ratio_rounds_only_at_the_end() {
        let cases = [
            (count(13, "21.75"), 358_621, 161_379),
            (count(14, "21.75"), 386_207, 173_793),
            (count(15, "21.75"), 413_793, 186_207),
            (count(17, "31"), 329_032, 148_065),
        ];
        for (days, fixed_wage, advance_performance) in cases {
            assert_eq!(
                apply_ratio(18_000_000, dec("0.40"), Some(&days)),
                Ok(fixed_wage),
                "固定工资，{days:?}"
            );
            assert_eq!(
                apply_ratio(18_000_000, dec("0.18"), Some(&days)),
                Ok(advance_performance),
                "预发绩效，{days:?}"
            );
        }
    }

    #[test]
    fn ratio_rounding_carries_at_exactly_half_a_cent() {
        assert_eq!(
            apply_ratio(12_000_015, dec("0.40"), None),
            Ok(400_001),
            "4,000.005：五也进位"
        );
        assert_eq!(apply_ratio(12_000_010, dec("0.40"), None), Ok(400_000));
        assert_eq!(apply_ratio(12_000_020, dec("0.40"), None), Ok(400_001));
        assert_eq!(apply_ratio(100, dec("0.18"), None), Ok(2), "0.015 分");
        assert_eq!(apply_ratio(100, dec("0.40"), None), Ok(3), "0.0333 分");
    }

    #[test]
    fn ratio_is_not_rounded_between_steps() {
        assert_eq!(apply_ratio(12_345_678, dec("0.40"), None), Ok(411_523));
        assert_eq!(apply_ratio(12_345_678, dec("0.18"), None), Ok(185_185));
    }

    #[test]
    fn ratio_rejects_negative_amounts() {
        let error = apply_ratio(-1, dec("0.40"), None).expect_err("年度薪酬不能是负数");
        assert_eq!(error.field, Some("standard"));
        assert!(error.message.contains("年度薪酬不能是负数"), "{error}");

        let error = apply_ratio(1_000, dec("-0.1"), None).expect_err("比例不能是负数");
        assert!(error.message.contains("负数"), "{error}");
    }

    #[test]
    fn ratio_and_monthly_amount_reject_a_zero_or_negative_basis() {
        // 折算系数的分母不大于 0 是坏数据（proration 已经拦过，这里是第二道），不去碰除法
        for basis_days in ["0", "-21.75"] {
            let days = count(13, basis_days);
            let error =
                apply_ratio(18_000_000, dec("0.40"), Some(&days)).expect_err("分母不大于 0");
            assert_eq!(error.field, Some("pay.month_paid_days"));
            let error = monthly_amount(300_000, Some(&days)).expect_err("分母不大于 0");
            assert_eq!(error.field, Some("pay.month_paid_days"));
        }
    }

    #[test]
    fn ratio_of_zero_and_zero_annual_salary_give_zero() {
        assert_eq!(apply_ratio(0, dec("0.40"), None), Ok(0));
        assert_eq!(apply_ratio(18_000_000, Decimal::ZERO, None), Ok(0));
        assert_eq!(
            apply_ratio(0, dec("0.40"), Some(&count(13, "21.75"))),
            Ok(0)
        );
    }

    #[test]
    fn amounts_beyond_what_the_system_can_hold_are_an_error_not_a_panic() {
        // 整数"分"的两头：最大的年度薪酬乘上很大的在职天数、再除以很小的月计薪天数，结果放不进能表示的范围。
        // 报"金额超出系统能计算的范围"（不针对某个字段），不绕回去变成另一个数
        let days = count(u32::MAX, "0.0001");
        let error = apply_ratio(i64::MAX, Decimal::ONE, Some(&days)).expect_err("超出能计算的范围");
        assert_eq!(error, DomainError::general(OUT_OF_RANGE));
        let error = monthly_amount(i64::MAX, Some(&days)).expect_err("超出能计算的范围");
        assert_eq!(error, DomainError::general(OUT_OF_RANGE));
    }

    // ---------- monthly_amount ----------

    #[test]
    fn monthly_amount_is_prorated_by_the_same_factor() {
        assert_eq!(monthly_amount(300_000, None), Ok(300_000));
        assert_eq!(
            monthly_amount(300_000, Some(&count(13, "21.75"))),
            Ok(179_310),
            "3,000.00 × 13 ÷ 21.75 = 1,793.10"
        );
        assert_eq!(monthly_amount(300_000, Some(&count(17, "31"))), Ok(164_516));
        assert_eq!(
            monthly_amount(300_000, Some(&count(15, "21.75"))),
            Ok(206_897)
        );
    }

    #[test]
    fn monthly_amount_rounds_only_at_the_end() {
        assert_eq!(
            monthly_amount(300_000, Some(&count(23, "21.75"))),
            Ok(317_241),
            "3,172.4138：在职计薪天数比月计薪天数多，系数大于 1，照算"
        );
        assert_eq!(
            monthly_amount(300_000, Some(&count(1, "21.75"))),
            Ok(13_793),
            "137.931"
        );
    }

    #[test]
    fn monthly_amount_rejects_negative_amounts() {
        let error = monthly_amount(-1, None).expect_err("固定月金额不能是负数");
        assert_eq!(error.field, Some("standard"));
        assert!(error.message.contains("固定月金额不能是负数"), "{error}");
        let error =
            monthly_amount(-1, Some(&count(13, "21.75"))).expect_err("不足月的负数一样拒绝");
        assert!(error.message.contains("固定月金额不能是负数"), "{error}");
    }

    // ---------- union_fee ----------

    #[test]
    fn union_fee_rounds_the_base_then_the_fee() {
        let rule = union();
        // 8,854.32 → 基数取整到十元 8,850.00 → × 0.5% = 44.25 → 到元 44.00
        assert_eq!(union_fee(885_432, &rule), Ok(4_400));
        // 8,855.00 → 8,860.00 → 44.30 → 44.00
        assert_eq!(union_fee(885_500, &rule), Ok(4_400));
        assert_eq!(union_fee(885_499, &rule), Ok(4_400));
        // 8,900.00 → 44.50，恰好一半，进位 → 45.00
        assert_eq!(union_fee(890_000, &rule), Ok(4_500));
        // 99.99 → 100.00 → 0.50 → 1.00
        assert_eq!(union_fee(9_999, &rule), Ok(100));
        // 基数取哪一项由调用方按 rule.base 决定，这里拿到什么就算什么：参数改成"应发工资 J"、
        // 传进来的基数是应发工资 17,600.00 时，17,600.00 → 88.00 → 88.00
        let mut gross_based = union();
        gross_based.base = UnionBase::Gross;
        assert_eq!(union_fee(1_760_000, &gross_based), Ok(8_800));
        assert_eq!(
            union_fee(885_432, &gross_based),
            Ok(4_400),
            "公式不随 base 变，变的只是调用方传进来的基数"
        );
    }

    #[test]
    fn union_fee_follows_both_rounding_settings() {
        let mut rule = union();
        rule.round_fee = Rounding::Yuan(RoundMethod::Floor);
        assert_eq!(
            union_fee(890_000, &rule),
            Ok(4_400),
            "经费舍去：44.50 → 44.00"
        );
        rule.round_fee = Rounding::Yuan(RoundMethod::Ceil);
        assert_eq!(
            union_fee(890_000, &rule),
            Ok(4_500),
            "经费向上：44.50 → 45.00"
        );
        assert_eq!(union_fee(889_000, &rule), Ok(4_500), "44.45 → 45.00");
        rule.round_fee = Rounding::Yuan(RoundMethod::HalfUp);
        rule.round_base = Rounding::TenYuan(RoundMethod::Floor);
        assert_eq!(
            union_fee(889_500, &rule),
            Ok(4_400),
            "基数舍去：8,895.00 → 8,890.00 → 44.45 → 44.00"
        );
        rule.round_base = Rounding::TenYuan(RoundMethod::Ceil);
        assert_eq!(
            union_fee(889_499, &rule),
            Ok(4_500),
            "基数向上：8,894.99 → 8,900.00 → 44.50 → 45.00"
        );
    }

    #[test]
    fn union_fee_does_not_round_to_cents_in_between() {
        // 比例 0.55%、基数 8,090.00：乘积 44.495 元，直接取整到元是 44.00；先取整到分（44.50）再到元会是 45.00
        let mut rule = union();
        rule.ratio = dec("0.0055");
        assert_eq!(union_fee(809_000, &rule), Ok(4_400));
    }

    #[test]
    fn union_fee_on_a_negative_base_is_zero() {
        // 使用者 2026-12-26 定"负数时按 0"：现行表公式会算出 −17.00、−3.00（等于退回），现在不收
        let rule = union();
        assert_eq!(union_fee(-345_678, &rule), Ok(0), "−3,456.78 不收");
        assert_eq!(
            union_fee(-65_500, &rule),
            Ok(0),
            "−655.00 不收（原先照公式算是 −3.00）"
        );
        assert_eq!(union_fee(-1, &rule), Ok(0), "−0.01 不收");
        assert_eq!(union_fee(0, &rule), Ok(0), "没有工资不收");
    }

    #[test]
    fn union_fee_on_a_negative_base_is_zero_whatever_the_rounding() {
        // 取整方式、比例怎么设都不改变"负数按 0"（原先按"向下""向上"各能算出 −3.00、−37.00、−36.00）
        let mut rule = union();
        rule.round_base = Rounding::TenYuan(RoundMethod::Floor);
        assert_eq!(union_fee(-65_501, &rule), Ok(0));
        assert_eq!(union_fee(-64_999, &rule), Ok(0));
        rule.round_base = Rounding::TenYuan(RoundMethod::Ceil);
        assert_eq!(union_fee(-65_599, &rule), Ok(0));
        rule.round_base = Rounding::TenYuan(RoundMethod::HalfUp);
        rule.ratio = dec("0.0055");
        rule.round_fee = Rounding::Yuan(RoundMethod::Floor);
        assert_eq!(union_fee(-660_000, &rule), Ok(0));
        rule.round_fee = Rounding::Yuan(RoundMethod::Ceil);
        assert_eq!(union_fee(-660_000, &rule), Ok(0));
    }

    #[test]
    fn union_fee_on_a_tiny_base() {
        // 基数很小：负的不收；正的取整后是 0 或者经费不到半元，也是 0
        let rule = union();
        assert_eq!(union_fee(-49, &rule), Ok(0), "−0.49 不收");
        assert_eq!(
            union_fee(-6_500, &rule),
            Ok(0),
            "−65.00 不收（原先照公式算是 −0.35 → 0）"
        );
        assert_eq!(union_fee(-50, &rule), Ok(0), "−0.50 不收");
        assert_eq!(union_fee(50, &rule), Ok(0), "0.50 到十元不够一半，是 0 → 0");
    }

    #[test]
    fn union_fee_rejects_a_negative_ratio() {
        let mut rule = union();
        rule.ratio = dec("-0.1");
        let error = union_fee(885_432, &rule).expect_err("比例不能是负数");
        assert_eq!(error.field, Some("union_fee"));
        assert!(error.message.contains("工会经费比例不能是负数"), "{error}");
    }

    #[test]
    fn union_fee_rounds_to_ten_yuan_or_cents_by_the_rule() {
        let mut rule = union();
        rule.round_fee = Rounding::TenYuan(RoundMethod::HalfUp);
        assert_eq!(
            union_fee(1_890_000, &rule),
            Ok(9_000),
            "经费到十元：18,900.00 → 94.50 → 90.00"
        );
        assert_eq!(
            union_fee(1_899_999, &rule),
            Ok(10_000),
            "19,000.00 → 95.00，恰好一半 → 100.00"
        );
        // 经费到分、基数到分：等于不取整
        rule.round_fee = Rounding::Cent;
        rule.round_base = Rounding::Cent;
        assert_eq!(
            union_fee(885_432, &rule),
            Ok(4_427),
            "8,854.32 × 0.5% = 44.2716 → 44.27"
        );
        assert_eq!(union_fee(0, &rule), Ok(0));
        rule.ratio = Decimal::ZERO;
        assert_eq!(union_fee(885_432, &rule), Ok(0), "比例是 0 时经费是 0");
    }

    // ---------- round_item ----------

    #[test]
    fn round_item_follows_the_item_setting() {
        assert_eq!(round_item(123_456, Rounding::Cent), 123_456);
        let half_up = Rounding::Yuan(RoundMethod::HalfUp);
        assert_eq!(round_item(123_456, half_up), 123_500, "1,234.56 → 1,235.00");
        assert_eq!(round_item(123_440, half_up), 123_400, "1,234.40 → 1,234.00");
        assert_eq!(
            round_item(123_450, half_up),
            123_500,
            "1,234.50 恰好一半，进位"
        );
        assert_eq!(
            round_item(123_456, Rounding::Yuan(RoundMethod::Floor)),
            123_400
        );
        assert_eq!(
            round_item(123_401, Rounding::Yuan(RoundMethod::Ceil)),
            123_500
        );
        assert_eq!(
            round_item(885_432, Rounding::TenYuan(RoundMethod::HalfUp)),
            885_000
        );
        assert_eq!(
            round_item(885_499, Rounding::TenYuan(RoundMethod::Floor)),
            885_000
        );
        assert_eq!(
            round_item(885_001, Rounding::TenYuan(RoundMethod::Ceil)),
            886_000
        );
        assert_eq!(round_item(0, half_up), 0);
    }

    // ---------- 两个人各手算一遍（数全部编造） ----------
    //
    // 这里只验证本模块的公式串起来和手算一致，不是整月计算（那是 payroll_run 的事）。个税不在本包，
    // 手算时直接用 WP5 的 tax::tax_for_period；其余每一格都由本模块的函数算出来再和手算的数比。

    #[test]
    fn annual_salary_person_matches_the_hand_calculation() {
        // 某乙，年薪制，整月，年度薪酬 360,000.00（领域分册 3.4 的样例数据）
        let segments = [standard(
            7,
            2,
            PayMethod::Annual,
            (2027, 1),
            None,
            36_000_000,
        )];
        let current_standard = standard_for(&segments, PayMethod::Annual, pay(2027, 3))
            .expect("各段不重叠")
            .expect("有现行的一段");
        assert_eq!(current_standard.amount_cents, 36_000_000);
        // 整月：没有折算系数
        assert_eq!(
            proration(day(2027, 3, 1), day(2027, 3, 31), &paid(), &[]),
            Ok(None)
        );
        // F 固定工资 = 360,000.00 × 40% ÷ 12 = 12,000.00；G 预发绩效 = 360,000.00 × 60% × 30% ÷ 12 = 5,400.00
        let fixed_wage =
            apply_ratio(current_standard.amount_cents, dec("0.40"), None).expect("算得出来");
        let advance_performance = apply_ratio(
            current_standard.amount_cents,
            dec("0.60") * dec("0.30"),
            None,
        )
        .expect("算得出来");
        assert_eq!((fixed_wage, advance_performance), (1_200_000, 540_000));
        // 手工项：公积金录 1,234.56，到元四舍五入是 1,235.00；其余到分不动
        let hpf = round_item(123_456, Rounding::Yuan(RoundMethod::HalfUp));
        assert_eq!(hpf, 123_500);
        let (pension, pension_other, unemployment, medical, critical) =
            (80_000, 10_000, 2_000, 10_000, 100);
        // J = F + G + 驻村补贴 500.00 − 考勤扣款 300.00 = 17,600.00
        let gross_pay = fixed_wage + advance_performance + 50_000 - 30_000;
        assert_eq!(gross_pay, 1_760_000);
        // Q = 800.00 + 100.00 + 20.00 + 100.00 + 1.00 + 1,235.00 = 2,256.00
        let social_total = pension + pension_other + unemployment + medical + critical + hpf;
        assert_eq!(social_total, 225_600);
        // R 个税（tax 模块的公式）：本期收入 17,600.00 + 并入当月的补发 10,000.00；专项扣除 2,156.00
        // （不含"其他单位代缴"的 100.00）；其他扣除是认领的专项附加扣除 2,000.00。累计收入 62,800.00 −
        // 专项扣除 6,468.00 − 其他扣除 6,000.00 − 减除费用 5,000.00 × 3 = 35,332.00；× 3% = 1,059.96；
        // − 已预扣 506.64 = 553.32
        let current = TaxPeriodAmounts {
            income_cents: gross_pay + 1_000_000,
            special_deduction_cents: pension + unemployment + medical + critical + hpf,
            extra_deduction_cents: 200_000,
        };
        assert_eq!(current.special_deduction_cents, 215_600);
        let history = TaxHistory {
            income_cents: 3_520_000,
            special_deduction_cents: 431_200,
            extra_deduction_cents: 400_000,
            tax_paid_cents: 50_664,
            months_employed: 2,
        };
        let tax = tax_for_period(&history, &current, 0, true, &reference_tax_params())
            .expect("个税算得出来");
        assert_eq!(tax.taxable_cents, 3_533_200);
        let income_tax = tax.this_tax_cents;
        assert_eq!(income_tax, 55_332);
        // S = Q + R = 2,809.32；T = J − S = 14,790.68
        let deduction_total = social_total + income_tax;
        let after_tax = gross_pay - deduction_total;
        assert_eq!((deduction_total, after_tax), (280_932, 1_479_068));
        // U = 工会经费：14,790.68 → 14,790.00 → 73.95 → 74.00
        let union_fee_cents = union_fee(after_tax, &union()).expect("算得出来");
        assert_eq!(union_fee_cents, 7_400);
        // V = T − U + 不计入应发的补发 10,000.00 = 24,716.68
        assert_eq!(after_tax - union_fee_cents + 1_000_000, 2_471_668);
        // 对照：参数要是改成"基数取应发工资 J"，同一个人是 17,600.00 → 88.00 → 88.00（基数的选择在整月计算第 9 步）
        assert_eq!(union_fee(gross_pay, &union()), Ok(8_800));
    }

    #[test]
    fn fixed_monthly_person_matches_the_hand_calculation() {
        // 某丙，按固定月金额 3,000.00 发，社保个人部分从生活费里扣；2027-03-20 离职，在职的最后一天是 03-19
        let segments = [standard(9, 3, PayMethod::Monthly, (2026, 6), None, 300_000)];
        let current_standard = standard_for(&segments, PayMethod::Monthly, pay(2027, 3))
            .expect("各段不重叠")
            .expect("有现行的一段");
        // 不足月：03-01 到 03-19 有 15 个计薪日，折算系数 15 ÷ 21.75
        let days = proration(day(2027, 3, 1), day(2027, 3, 19), &paid(), &[])
            .expect("日期有效")
            .expect("不足月");
        assert_eq!(days, count(15, "21.75"));
        // 固定发放额 = 3,000.00 × 15 ÷ 21.75 = 2,068.97；只有这一项发薪项，没有固定工资和预发绩效
        let fixed_amount =
            monthly_amount(current_standard.amount_cents, Some(&days)).expect("算得出来");
        assert_eq!(fixed_amount, 206_897);
        // 社保：养老 800.00、医疗基本险 100.00、大病 1.00 → Q = 901.00；J = 2,068.97
        let social_total = 80_000 + 10_000 + 100;
        let gross_pay = fixed_amount;
        // R：本纳税年度第一期、没有专项附加扣除，累计应纳税所得额 2,068.97 − 901.00 − 5,000.00 < 0，不扣
        let current = TaxPeriodAmounts {
            income_cents: gross_pay,
            special_deduction_cents: social_total,
            extra_deduction_cents: 0,
        };
        let tax = tax_for_period(
            &TaxHistory::default(),
            &current,
            0,
            true,
            &reference_tax_params(),
        )
        .expect("个税算得出来");
        assert_eq!(tax.this_tax_cents, 0);
        // S = 901.00；T = 2,068.97 − 901.00 = 1,167.97
        let deduction_total = social_total + tax.this_tax_cents;
        let after_tax = gross_pay - deduction_total;
        assert_eq!((deduction_total, after_tax), (90_100, 116_797));
        // U：1,167.97 → 1,170.00 → 5.85 → 6.00；V = 1,167.97 − 6.00 = 1,161.97
        let union_fee_cents = union_fee(after_tax, &union()).expect("算得出来");
        assert_eq!(union_fee_cents, 600);
        assert_eq!(after_tax - union_fee_cents, 116_197);
    }

    #[test]
    fn negative_net_charges_no_union_fee() {
        // 某丁，固定月金额 1,000.00，整月；社保个人部分 1,600.00 从生活费里扣，扣款超过了应发
        let fixed_amount = monthly_amount(100_000, None).expect("算得出来");
        let social_total = 160_000;
        // R = 0（1,000.00 − 1,600.00 − 5,000.00 < 0，不扣）；S = 1,600.00；T = 1,000.00 − 1,600.00 = −600.00
        let income_tax = 0;
        let after_tax = fixed_amount - (social_total + income_tax);
        assert_eq!(after_tax, -60_000);
        // 工会经费不收（使用者 2026-12-26 定"负数时按 0"；现行表公式会算出 −3.00，等于退回）
        let union_fee_cents = union_fee(after_tax, &union()).expect("算得出来");
        assert_eq!(union_fee_cents, 0);
        // V = T − U = −600.00：金额照算，这里不拦（提醒由服务层生成）
        assert_eq!(after_tax - union_fee_cents, -60_000);
    }
}
