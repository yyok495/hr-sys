//! 个税累计预扣法：按累计预扣预缴应纳税所得额查表、算一笔工资的个税（同一税款所属期发几笔时合并计算）、
//! 落在同一个税款所属期的工资月份的归并、期初累计数的校验（二期开发方案 3.3；领域分册 2.9、2.11、3.1）。
//!
//! 公式出自国家税务总局公告 2018 年第 61 号第六条：累计预扣预缴应纳税所得额 = 累计收入 − 累计减除费用 −
//! 累计专项扣除 − 累计专项附加扣除 − 累计依法确定的其他扣除；本期应预扣预缴税额 = 累计预扣预缴应纳税所得额 ×
//! 预扣率 − 速算扣除数 − 累计已预扣预缴税额；为负时本期暂不扣、也不退。累计免税收入、累计减免税额第 1 步没有数据，
//! 公式里不含；"累计收入不超过 6 万元暂不预扣"的简化规定第 1 步也不做。
//!
//! 预扣率表和减除费用标准是参数（[`TaxParams`]），不写死在这里。预扣率表的三个类型定义在 [`crate::pay_rule`]
//! （`PayRuleSet` 里就有它），这里转出，`hr_domain::tax::TaxParams` 这个路径照样能用。
//!
//! 有两件事不在这里做，由服务层装配（领域分册 3.1）：`history` 是同一个纳税年度里本期之前的累计数——期初累计数 +
//! 之后各已封账的税款所属期，期初数只加一次；纳税年度的第一个税款所属期 `history` 全零、累计重新起算。
//! 累计按**税款所属期**归期，不按工资月份：次月发放的单位，12 月工资次年 1 月发放，归下一年的第一个税款所属期。
//!
//! 金额一律是整数"分"，只有查表那一步的乘法用 [`Decimal`]、最后取整到分一次；全程不用浮点（规范红线 6）。

pub use super::pay_rule::{TaxParams, WithholdingBracket, WithholdingTable};

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::money;
use crate::pay_model::{PayMonth, TaxOpening, TaxPeriod};
use crate::pay_rule::keys;

// 个税这一步算不了时 `DomainError.field` 的取值（领域分册 1.4）。
const FIELD_TAX: &str = "tax";
// 期初累计数校验不过时 `DomainError.field` 的取值。服务层保存时会把它换成那个人的工号（二期开发方案 3.6 的 save_tax_openings）。
const FIELD_TAX_OPENING: &str = "tax_opening";
// 一个纳税年度最多 12 个税款所属期，任职受雇月份数不会超过它。
const MAX_MONTHS_EMPLOYED: u64 = 12;
// 整数"分"相加减溢出时的说明（领域分册 1.4：走 `DomainError::general`，不针对某个字段）。
const OUT_OF_RANGE: &str = "金额超出系统能计算的范围";

/// 整数"分"相加；溢出时报"金额超出系统能计算的范围"。
fn add_cents(left: i64, right: i64) -> Result<i64, DomainError> {
    left.checked_add(right)
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))
}

/// 整数"分"相减；溢出时同上。
fn sub_cents(left: i64, right: i64) -> Result<i64, DomainError> {
    left.checked_sub(right)
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))
}

/// 任职受雇月份数相加；溢出时同上（正常数据到不了，防的是坏数据）。
fn add_months(left: u32, right: u32) -> Result<u32, DomainError> {
    left.checked_add(right)
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))
}

/// 累计预扣预缴应纳税所得额 = 累计收入 − 累计专项扣除 − 累计专项附加扣除和其他扣除 − 累计减除费用。
/// 整数"分"相减、不取整；可以是负数（负数不扣税，由查表那一端按 0 处理，核对时照原样显示）。
fn taxable_base(
    income_cents: i64,
    special_deduction_cents: i64,
    extra_deduction_cents: i64,
    basic_deduction_cents: i64,
) -> Result<i64, DomainError> {
    let after_special = sub_cents(income_cents, special_deduction_cents)?;
    let after_extra = sub_cents(after_special, extra_deduction_cents)?;
    sub_cents(after_extra, basic_deduction_cents)
}

/// 本纳税年度"本期之前"的累计数：不含同一税款所属期里前几笔的收入、扣除、税额（那三项走同期前几笔的合计和
/// `already_withheld_cents`）。
///
/// `months_employed` 含本期里前几笔已经认领的月份——服务层把它数进来，领域层看到 `claims_month = false` 就不再加一个月
/// （同一期的减除费用只计一次）。
/// `tax_paid_cents` 是实际扣缴的数：已按扣缴端改过的 R 按改过的数算，扣掉了税款差额（二期开发方案 3.1.7）。
/// `extra_deduction_cents` 里来自扣除记录的部分按扣除记录现行的起止月份算"应扣"，不取已封账月份当时记的数；
/// 手工填的"其他扣除"项（企业年金之类）仍取各份快照里的数。装配在服务层（领域分册 3.1），这里只提供相加的
/// [`TaxHistory::accumulated`]。
///
/// 它会整个进封账快照（`EmployeeTaxContext.history`），所以能序列化：字段名就是 Rust 的字段名，金额是整数"分"。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxHistory {
    /// 累计收入。
    pub income_cents: i64,
    /// 累计专项扣除（三险一金个人部分）。
    pub special_deduction_cents: i64,
    /// 累计专项附加扣除和其他扣除。
    pub extra_deduction_cents: i64,
    /// 累计已预扣预缴税额（实际扣缴的数）。
    pub tax_paid_cents: i64,
    /// 任职受雇月份数（减除费用按它算）。
    pub months_employed: u32,
}

impl TaxHistory {
    /// 逐项相加：服务层装配 `history` 时（期初累计数 + 之后各已封账的税款所属期）各步都走这里，不各处自己写加号——
    /// 期初数是起点、只加这一次。任何一项溢出都报"金额超出系统能计算的范围"。
    pub fn accumulated(parts: &[TaxHistory]) -> Result<TaxHistory, DomainError> {
        let mut total = TaxHistory::default();
        for part in parts {
            total.income_cents = add_cents(total.income_cents, part.income_cents)?;
            total.special_deduction_cents =
                add_cents(total.special_deduction_cents, part.special_deduction_cents)?;
            total.extra_deduction_cents =
                add_cents(total.extra_deduction_cents, part.extra_deduction_cents)?;
            total.tax_paid_cents = add_cents(total.tax_paid_cents, part.tax_paid_cents)?;
            total.months_employed = add_months(total.months_employed, part.months_employed)?;
        }
        Ok(total)
    }
}

/// 本税款所属期各笔工资合计的三项：收入（应发 + 并入当月的调整）、专项扣除（税前扣除的三险一金）、
/// 当月的专项附加扣除和其他扣除。同一期发几笔时，后面的笔把前面各笔的数并进来（领域分册 2.9）。
///
/// 它是封账快照输入的一部分（`EmployeeTaxContext.sibling`），所以能序列化。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxPeriodAmounts {
    /// 收入。
    pub income_cents: i64,
    /// 专项扣除。
    pub special_deduction_cents: i64,
    /// 专项附加扣除和其他扣除。
    pub extra_deduction_cents: i64,
}

/// 累计预扣预缴应纳税所得额 × 预扣率 − 速算扣除数（国税总局公告 2018 年第 61 号第六条）；结果为负按 0。
///
/// - 查表时上限**含**边界："不超过 36,000 元"落在 3% 那一级，多 1 分才换到下一级（速算扣除数保证换级前后连续）。
/// - 只在最后一步四舍五入到分（五也进位、远离零），和别的公式同一个取整函数。这是默认口径：公告没有写取整办法，
///   启用后头一两个月和扣缴端并行核对时确认（领域分册 5.1 第 8 条）。
/// - `taxable_cents` 不大于 0 时是 0：累计应纳税所得额为负，不扣也不退。
/// - 预扣率表是空的、或者表里没有能套上的那一级（最后一级必须不设上限）时报错，`field` 是 `tax.withholding_table`。
pub fn tax_on_cumulative(taxable_cents: i64, table: &WithholdingTable) -> Result<i64, DomainError> {
    if table.brackets.is_empty() {
        return Err(DomainError::new(
            keys::WITHHOLDING_TABLE,
            "预扣率表是空的，请到工资规则里填入并核对",
        ));
    }
    if taxable_cents <= 0 {
        return Ok(0);
    }
    // 第一级满足"没有上限，或者累计数不超过上限"的
    let Some(bracket) = table.brackets.iter().find(|bracket| {
        bracket
            .up_to_cents
            .is_none_or(|up_to_cents| taxable_cents <= up_to_cents)
    }) else {
        return Err(DomainError::new(
            keys::WITHHOLDING_TABLE,
            format!(
                "预扣率表里没有累计应纳税所得额 {} 元适用的那一级（最后一级要不设上限），请到工资规则里核对",
                money::format_cents(taxable_cents)
            ),
        ));
    };
    // 单位是分：累计数 × 预扣率，再减速算扣除数，再换成元交给 money 取整到分。预扣率最多 4 位小数
    // （`pay_rule::parse_ratio` 把关），乘法因此乘得尽、不丢精度。Decimal 的运算符在溢出时会 panic，
    // 所以都用不 panic 的 checked 版本，溢出按"超出能计算的范围"报错，不留给调用方一个崩溃。
    let exact = || -> Option<Decimal> {
        let product = Decimal::from(taxable_cents).checked_mul(bracket.rate)?;
        let tax_in_cents = product.checked_sub(Decimal::from(bracket.quick_deduction_cents))?;
        tax_in_cents.checked_div(Decimal::from(100))
    };
    let tax_in_yuan = exact().ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
    let cents =
        money::decimal_to_cents(tax_in_yuan).map_err(|_| DomainError::general(OUT_OF_RANGE))?;
    // 小于 0 按 0：只有坏表（速算扣除数填得比乘积还大）才会出现
    Ok(cents.max(0))
}

/// 一笔工资的个税：核对时每一项都要给人看，所以把中间数一起带回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxResult {
    /// 累计预扣预缴应纳税所得额；可以是负数，核对时显示"累计应纳税所得额 −456.00"。
    pub taxable_cents: i64,
    /// 这一期各笔合在一起的应预扣预缴税额。
    pub period_tax_cents: i64,
    /// 本笔 = `period_tax_cents` − 同一期里前面各笔已计提的税额；不会是负数。
    pub this_tax_cents: i64,
    /// 本期之后的累计，核对时显示用。
    pub cumulative: TaxHistory,
}

/// 算一笔工资的个税（领域分册 2.9）。
///
/// - `history`：本纳税年度"本期之前"的累计数（不含同期的前几笔；`months_employed` 含本期已被认领的月份）。
/// - `current`：本税款所属期各笔的合计（应发 + 并入当月的调整、税前扣除的三险一金、当月的专项附加扣除和其他扣除）。
/// - `already_withheld_cents`：这一期里别的工资月份已经计提（已封账）的税额。
/// - `claims_month`：本笔是否认领"这一期的减除费用和任职月份"——同一期的第一笔为 true，后面的为 false。
///
/// 顺序：累计三项各自相加 → 月份数（认领才加 1，超过 12 报错）→ 累计减除费用 = 每月标准 × 月份数 →
/// 累计应纳税所得额 → 查表、减以前各期已扣的（这一期的税额，为负按 0）→ 再减同期前几笔已计提的（本笔的税，为负按 0）。
/// 累计已预扣税额记**实际扣掉**的数：前一笔扣得比合并税额还多时，本笔被按成 0，多扣的不在这里退（年度汇算多退少补）。
///
/// 两处负数（`already_withheld_cents`、`history.tax_paid_cents`）是坏数据（登记的税款差额比实际扣的还多，服务层保存时就拦），
/// 漏进来的在这里挡住，这个人进"算不出来"。出错时 `field` 都是 `tax`（预扣率表的问题除外，见 [`tax_on_cumulative`]）。
pub fn tax_for_period(
    history: &TaxHistory,
    current: &TaxPeriodAmounts,
    already_withheld_cents: i64,
    claims_month: bool,
    params: &TaxParams,
) -> Result<TaxResult, DomainError> {
    // 1. 先判坏数据，再进入计算
    if already_withheld_cents < 0 {
        return Err(DomainError::new(
            FIELD_TAX,
            "同一期里别的工资月份已计提的税额不能是负数，请检查那个月份的税额和登记的税款差额",
        ));
    }
    if history.tax_paid_cents < 0 {
        return Err(DomainError::new(
            FIELD_TAX,
            "以前各期的累计已预扣预缴税额不能是负数，请检查期初累计数、已封账月份的税额和登记的税款差额",
        ));
    }
    // 2. 累计收入、累计专项扣除、累计专项附加扣除和其他扣除：本期的加到以前各期的上面
    let income_cents = add_cents(history.income_cents, current.income_cents)?;
    let special_deduction_cents = add_cents(
        history.special_deduction_cents,
        current.special_deduction_cents,
    )?;
    let extra_deduction_cents =
        add_cents(history.extra_deduction_cents, current.extra_deduction_cents)?;
    // 3. 任职受雇月份数：认领本期的那一笔才加一个月；在 u64 上加，月份的坏数据再大也不会绕回去
    let months = u64::from(history.months_employed) + u64::from(claims_month);
    if months > MAX_MONTHS_EMPLOYED {
        return Err(DomainError::new(
            FIELD_TAX,
            format!("任职受雇月份数（{months}）超过 12，请检查期初累计数"),
        ));
    }
    // 上面已经保证不超过 12，放回 u32 不会丢
    let months_employed = months as u32;
    // 4. 累计减除费用：每月标准 × 月份数，整数分，不取整
    let basic_deduction_cents = params
        .basic_deduction_cents
        .checked_mul(i64::from(months_employed))
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
    // 5. 累计预扣预缴应纳税所得额，可以是负数，原样带回
    let taxable_cents = taxable_base(
        income_cents,
        special_deduction_cents,
        extra_deduction_cents,
        basic_deduction_cents,
    )?;
    // 6. 这一期各笔合在一起的税额：按累计法算出来的，减掉以前各期已经扣过的；为负按 0（暂不扣，也不退）
    let period_tax_cents = sub_cents(
        tax_on_cumulative(taxable_cents, &params.table)?,
        history.tax_paid_cents,
    )?
    .max(0);
    // 7. 本笔的税：再减掉同一期里前面各笔已经计提的；本笔的税不会是负数
    let this_tax_cents = sub_cents(period_tax_cents, already_withheld_cents)?.max(0);
    // 8. 本期之后的累计。已预扣税额按实际扣掉的记：前一笔多扣的部分（上一步被按成 0 的差）不在这里退
    let tax_paid_cents = add_cents(
        add_cents(history.tax_paid_cents, already_withheld_cents)?,
        this_tax_cents,
    )?;
    Ok(TaxResult {
        taxable_cents,
        period_tax_cents,
        this_tax_cents,
        cumulative: TaxHistory {
            income_cents,
            special_deduction_cents,
            extra_deduction_cents,
            tax_paid_cents,
            months_employed,
        },
    })
}

/// 落在同一个税款所属期的几个工资月份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxPeriodGroup {
    /// 它们共同的税款所属期。
    pub tax_period: TaxPeriod,
    /// 这些工资月份，从小到大；同一个月只出现一次。
    pub months: Vec<PayMonth>,
}

/// 落在同一个税款所属期的工资月份（按税款所属期归并，月份从小到大）；只返回有两个及以上的组，组按税款所属期从小到大
/// （领域分册 2.11）。
///
/// 用它的人：服务层给页面"两个编辑中的工资月份落在同一期"的提示，以及封账顺序的检查——同一期里排在前面的月份
/// 还没封账时不能先封后一笔（补充口径 D）。退票后单独生成的那笔代发不计税，不在合并的范围里，调用方不要把它放进 `periods`。
pub fn shared_tax_periods(periods: &[(PayMonth, TaxPeriod)]) -> Vec<TaxPeriodGroup> {
    // 两种键都能排序：分组按税款所属期、组内按工资月份，顺序因此是确定的
    let mut by_period: BTreeMap<TaxPeriod, BTreeSet<PayMonth>> = BTreeMap::new();
    for (month, tax_period) in periods {
        by_period.entry(*tax_period).or_default().insert(*month);
    }
    by_period
        .into_iter()
        .filter_map(|(tax_period, months)| {
            // 同一个月写两次只算一次；只剩一个月的不成组
            (months.len() >= 2).then(|| TaxPeriodGroup {
                tax_period,
                months: months.into_iter().collect(),
            })
        })
        .collect()
}

/// 保存期初累计数时的校验（领域分册 3.1）：`Err` 是不能保存的错误，`Ok(Some(..))` 是提醒（可以保存，带给界面显示），
/// `Ok(None)` 是没有问题。
///
/// `params` 由调用方按"税款所属期 = `opening.as_of_month`"那一期取好传进来：期初数是截至那一期的累计，核对它的税额要用
/// 那一期的预扣率表和减除费用标准，不是现行的。
///
/// - 不能保存：`as_of_month` 的年份和 `tax_year` 不一致；`months_employed` 大于 `as_of_month` 的月份数（1 月最多 1、12 月最多 12）；
///   任何一项累计金额是负数。
/// - 提醒：累计已预扣预缴税额比"按期初的累计收入、扣除、月份数和那一期的参数算出来的税额"还多（以前可能单独计税过奖金，
///   或者累计收入没有录全）；任职受雇月份数是 0 而累计收入不为 0。
///
/// 提醒不拦：期初数是扣缴申报系统里的数，系统的参数、口径都可能和它对不上，以录进来的数为准。
/// 出错和提醒的 `field` 都是 `tax_opening`；服务层保存时把它换成那个人的工号，界面据此选中那一个人。
pub fn check_opening(
    opening: &TaxOpening,
    params: &TaxParams,
) -> Result<Option<DomainError>, DomainError> {
    let as_of = opening.as_of_month;
    if as_of.tax_year() != opening.tax_year {
        return Err(DomainError::new(
            FIELD_TAX_OPENING,
            format!(
                "期初累计数截至 {}，不在 {} 纳税年度里：截至月份和纳税年度要填同一年，请核对",
                as_of.display(),
                opening.tax_year
            ),
        ));
    }
    // 月份是 1 到 12（`YearMonth::new` 保证）；坏数据读出来小于 1 时当成 0，后面自然按"超过"拦住
    let months_of_year = u64::try_from(i32::from(as_of.0.month)).unwrap_or(0);
    if u64::from(opening.months_employed) > months_of_year {
        return Err(DomainError::new(
            FIELD_TAX_OPENING,
            format!(
                "任职受雇月份数（{}）超过截至月份 {} 当年过的月份数（{}），请核对",
                opening.months_employed,
                as_of.display(),
                months_of_year
            ),
        ));
    }
    let amounts = [
        opening.cumulative_income_cents,
        opening.cumulative_special_deduction_cents,
        opening.cumulative_extra_deduction_cents,
        opening.cumulative_tax_cents,
    ];
    if amounts.iter().any(|cents| *cents < 0) {
        return Err(DomainError::new(
            FIELD_TAX_OPENING,
            "期初累计数里有一项累计金额是负数，请核对",
        ));
    }
    // 提醒一：已预扣税额比按累计算出来的还多
    let basic_deduction_cents = params
        .basic_deduction_cents
        .checked_mul(i64::from(opening.months_employed))
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
    let taxable_cents = taxable_base(
        opening.cumulative_income_cents,
        opening.cumulative_special_deduction_cents,
        opening.cumulative_extra_deduction_cents,
        basic_deduction_cents,
    )?;
    let expected_cents = tax_on_cumulative(taxable_cents, &params.table)?;
    if opening.cumulative_tax_cents > expected_cents {
        return Ok(Some(DomainError::new(
            FIELD_TAX_OPENING,
            "期初的累计已预扣税额比按累计收入算出来的还多，请核对",
        )));
    }
    // 提醒二：月份数是 0 而累计收入不为 0
    if opening.months_employed == 0 && opening.cumulative_income_cents != 0 {
        return Ok(Some(DomainError::new(
            FIELD_TAX_OPENING,
            "任职受雇月份数是 0 而累计收入不为 0，请核对",
        )));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::EmployeeId;
    use crate::pay_model::TaxOpeningId;
    use jiff::civil::Date;

    // ---------- 夹具（全部编造） ----------

    fn day(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("测试用的日期")
    }

    fn pay(year: i16, month: i8) -> PayMonth {
        PayMonth::new(year, month).expect("测试用的工资月份")
    }

    fn tax(year: i16, month: i8) -> TaxPeriod {
        TaxPeriod::new(year, month).expect("测试用的税款所属期")
    }

    fn dec(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("测试用的十进制数")
    }

    fn bracket(
        up_to_cents: Option<i64>,
        rate: &str,
        quick_deduction_cents: i64,
    ) -> WithholdingBracket {
        WithholdingBracket {
            up_to_cents,
            rate: dec(rate),
            quick_deduction_cents,
        }
    }

    /// 参考值的预扣率表七级（单位分），二期方案 5.4 的预扣率表一。
    fn table() -> WithholdingTable {
        WithholdingTable {
            brackets: vec![
                bracket(Some(3_600_000), "0.03", 0),
                bracket(Some(14_400_000), "0.10", 252_000),
                bracket(Some(30_000_000), "0.20", 1_692_000),
                bracket(Some(42_000_000), "0.25", 3_192_000),
                bracket(Some(66_000_000), "0.30", 5_292_000),
                bracket(Some(96_000_000), "0.35", 8_592_000),
                bracket(None, "0.45", 18_192_000),
            ],
        }
    }

    /// 参考的个税参数：减除费用每月 5,000.00 元，预扣率表七级。
    fn params() -> TaxParams {
        TaxParams {
            basic_deduction_cents: 500_000,
            table: table(),
        }
    }

    fn hist(income: i64, special: i64, extra: i64, tax: i64, months: u32) -> TaxHistory {
        TaxHistory {
            income_cents: income,
            special_deduction_cents: special,
            extra_deduction_cents: extra,
            tax_paid_cents: tax,
            months_employed: months,
        }
    }

    /// 全零的累计数：纳税年度的第一个税款所属期就是这样。
    fn zero() -> TaxHistory {
        hist(0, 0, 0, 0, 0)
    }

    /// 本期的三项：收入、专项扣除、专项附加扣除和其他扣除。
    fn amounts(income: i64, special: i64, extra: i64) -> TaxPeriodAmounts {
        TaxPeriodAmounts {
            income_cents: income,
            special_deduction_cents: special,
            extra_deduction_cents: extra,
        }
    }

    /// 某一个普通月份进个税的三项：应发 17,600.00、专项扣除 2,156.00、专项附加扣除 2,000.00。
    const NORMAL: TaxPeriodAmounts = TaxPeriodAmounts {
        income_cents: 1_760_000,
        special_deduction_cents: 215_600,
        extra_deduction_cents: 200_000,
    };

    /// 一条期初累计数（编造的员工、编号 0 表示还没存库），纳税年度取截至月份那一年。
    fn opening(
        as_of_month: TaxPeriod,
        months_employed: u32,
        income: i64,
        special: i64,
        extra: i64,
        tax: i64,
    ) -> TaxOpening {
        TaxOpening {
            id: TaxOpeningId(0),
            employee_id: EmployeeId(0),
            tax_year: as_of_month.tax_year(),
            as_of_month,
            cumulative_income_cents: income,
            cumulative_special_deduction_cents: special,
            cumulative_extra_deduction_cents: extra,
            cumulative_tax_cents: tax,
            months_employed,
            source: "typed".to_string(),
            note: String::new(),
        }
    }

    // ---------- 收入为 0、累计为负 ----------

    #[test]
    fn no_income_means_no_tax() {
        let result = tax_for_period(&zero(), &amounts(0, 0, 0), 0, true, &params()).expect("能算");

        assert_eq!(
            result.taxable_cents, -500_000,
            "收入为 0，是一个月减除费用的负数"
        );
        assert_eq!(result.period_tax_cents, 0);
        assert_eq!(result.this_tax_cents, 0);
        assert_eq!(result.cumulative.months_employed, 1);
    }

    #[test]
    fn negative_taxable_base_is_not_taxed() {
        let result = tax_for_period(&zero(), &amounts(300_000, 122_100, 0), 0, true, &params())
            .expect("能算");

        assert_eq!(result.taxable_cents, -322_100);
        assert_eq!(result.period_tax_cents, 0, "累计为负，不扣也不退");
        assert_eq!(result.this_tax_cents, 0);
        assert_eq!(result.cumulative.tax_paid_cents, 0);
    }

    #[test]
    fn a_drop_in_income_does_not_refund_earlier_tax() {
        // 上个月扣过 25,332，这个月没有收入：按累计法算只有 10,332，比已经扣掉的少。本期不扣，也不把多扣的退回来
        let history = hist(1_760_000, 215_600, 200_000, 25_332, 1);
        let result = tax_for_period(&history, &amounts(0, 0, 0), 0, true, &params()).expect("能算");

        assert_eq!(result.taxable_cents, 344_400);
        assert_eq!(
            result.period_tax_cents, 0,
            "为负按 0：暂不扣、也不退，年度汇算多退少补"
        );
        assert_eq!(result.this_tax_cents, 0);
        assert_eq!(
            result.cumulative.tax_paid_cents, 25_332,
            "累计已预扣税额照旧"
        );
    }

    // ---------- 纳税年度第一期重新起算、跨年归期 ----------

    #[test]
    fn first_period_of_a_year_starts_from_zero() {
        let result = tax_for_period(&zero(), &NORMAL, 0, true, &params()).expect("能算");

        assert_eq!(result.taxable_cents, 844_400);
        assert_eq!(result.period_tax_cents, 25_332);
        assert_eq!(result.this_tax_cents, 25_332);
        assert_eq!(
            result.cumulative,
            hist(1_760_000, 215_600, 200_000, 25_332, 1)
        );
    }

    #[test]
    fn second_and_third_periods_subtract_earlier_tax() {
        let second = tax_for_period(
            &hist(1_760_000, 215_600, 200_000, 25_332, 1),
            &NORMAL,
            0,
            true,
            &params(),
        )
        .expect("能算");
        assert_eq!(second.taxable_cents, 1_688_800);
        assert_eq!(
            second.period_tax_cents, 25_332,
            "按累计法是 50_664，减已扣的 25_332"
        );

        let third = tax_for_period(
            &hist(3_520_000, 431_200, 400_000, 50_664, 2),
            &NORMAL,
            0,
            true,
            &params(),
        )
        .expect("能算");
        assert_eq!(third.taxable_cents, 2_533_200);
        assert_eq!(third.period_tax_cents, 25_332, "75_996 − 50_664");
    }

    #[test]
    fn december_wage_paid_in_january_belongs_to_the_new_tax_year() {
        // 12 月的工资（工资月份 2026-12）次年 1 月 15 日发放：税款所属期按发放日期归期，是新一年的 1 月
        let paid_in = TaxPeriod::of(day(2027, 1, 15));
        assert_eq!(paid_in, tax(2027, 1));
        assert_eq!(paid_in.tax_year(), 2027, "纳税年度是新的一年");
        assert!(paid_in.is_first_of_year(), "是新纳税年度的第一个税款所属期");

        // 它和上一年 12 月的税款所属期（发的是 11 月工资）不是同一期，不并成一组
        let groups =
            shared_tax_periods(&[(pay(2026, 12), paid_in), (pay(2026, 11), tax(2026, 12))]);
        assert!(
            groups.is_empty(),
            "12 月工资归下一年的 1 月，不和上一年 12 月那一期合并"
        );

        // 新年度的第一期：累计从零起算，减除费用只有一个月
        let fresh = tax_for_period(&zero(), &NORMAL, 0, true, &params()).expect("能算");
        assert_eq!(fresh.cumulative.months_employed, 1);
        assert_eq!(fresh.taxable_cents, 844_400);
        assert_eq!(fresh.this_tax_cents, 25_332);

        // 对照：错带上一年 12 月那一期的累计，就成了两个月的减除费用、累计数也翻倍——那是服务层装配时要防的，这里只说明差别
        let carried = tax_for_period(
            &hist(1_760_000, 215_600, 200_000, 25_332, 1),
            &NORMAL,
            0,
            true,
            &params(),
        )
        .expect("能算");
        assert_eq!(carried.cumulative.months_employed, 2);
        assert_eq!(carried.taxable_cents, 1_688_800);
    }

    // ---------- 税率档的分界点、取整、最高一级 ----------

    #[test]
    fn tax_bracket_boundaries_are_inclusive() {
        let table = table();
        // (累计应纳税所得额, 税额)：每级边界上的按这一级算，多 1 分换到下一级、减速算扣除数，税额不变
        let cases = [
            (3_600_000, 108_000),
            (3_600_001, 108_000),
            (14_400_000, 1_188_000),
            (14_400_001, 1_188_000),
            (30_000_000, 4_308_000),
            (30_000_001, 4_308_000),
            (42_000_000, 7_308_000),
            (42_000_001, 7_308_000),
            (66_000_000, 14_508_000),
            (66_000_001, 14_508_000),
            (96_000_000, 25_008_000),
            (96_000_001, 25_008_000),
        ];
        for (taxable_cents, expected) in cases {
            assert_eq!(
                tax_on_cumulative(taxable_cents, &table),
                Ok(expected),
                "累计应纳税所得额 {taxable_cents} 分"
            );
        }
    }

    #[test]
    fn one_more_yuan_at_the_boundary_follows_the_next_bracket() {
        // 某人前三期之后的累计；这一期恰好碰到 36,000.00 的分界
        let history = hist(5_280_000, 646_800, 600_000, 75_996, 3);
        // (本笔收入, 累计应纳税所得额, 本期税额)
        let cases = [
            (1_982_400, 3_600_000, 32_004),
            (1_982_401, 3_600_001, 32_004),
            (1_982_500, 3_600_100, 32_014),
        ];
        for (income_cents, taxable_cents, period_tax_cents) in cases {
            let result = tax_for_period(
                &history,
                &amounts(income_cents, 215_600, 200_000),
                0,
                true,
                &params(),
            )
            .expect("能算");
            assert_eq!(result.taxable_cents, taxable_cents);
            assert_eq!(
                result.period_tax_cents, period_tax_cents,
                "多 1 分还是 320.04，多 1 元才是 320.14（按累计法 1,080.10，减已扣的 759.96）"
            );
        }
    }

    #[test]
    fn tax_is_rounded_to_cents_half_away_from_zero() {
        let table = table();

        assert_eq!(
            tax_on_cumulative(10_050, &table),
            Ok(302),
            "100.50 × 3% = 3.015，恰好半分，进位"
        );
        assert_eq!(
            tax_on_cumulative(10_049, &table),
            Ok(301),
            "100.49 × 3% = 3.0147，舍去"
        );
        assert_eq!(
            tax_on_cumulative(1_234_567, &table),
            Ok(37_037),
            "12,345.67 × 3% = 370.3701"
        );
        assert_eq!(tax_on_cumulative(0, &table), Ok(0));
        assert_eq!(tax_on_cumulative(-1, &table), Ok(0), "负数不扣税");
    }

    #[test]
    fn a_negative_result_on_a_bad_table_is_clamped_to_zero() {
        // 速算扣除数填得比乘积还大（坏表）：结果为负按 0，不出负数
        let bad = WithholdingTable {
            brackets: vec![
                bracket(Some(1_000_000), "0.03", 0),
                bracket(None, "0.10", 500_000),
            ],
        };
        assert_eq!(tax_on_cumulative(1_000_001, &bad), Ok(0));
    }

    #[test]
    fn top_bracket_is_applied() {
        let result = tax_for_period(
            &hist(110_000_000, 0, 0, 25_008_000, 11),
            &amounts(0, 0, 0),
            0,
            true,
            &params(),
        )
        .expect("能算");

        assert_eq!(result.cumulative.months_employed, 12);
        assert_eq!(
            result.taxable_cents, 104_000_000,
            "1,100,000.00 − 12 × 5,000.00"
        );
        // 按累计法：1,040,000.00 × 45% − 181,920.00 = 286,080.00；以前各期已扣 250,080.00；本期 36,000.00
        assert_eq!(result.period_tax_cents, 3_600_000);
    }

    #[test]
    fn twelfth_month_counts_twelve_deductions() {
        let result = tax_for_period(
            &hist(19_360_000, 2_371_600, 2_200_000, 676_840, 11),
            &NORMAL,
            0,
            true,
            &params(),
        )
        .expect("能算");

        assert_eq!(result.cumulative.months_employed, 12);
        assert_eq!(result.taxable_cents, 10_132_800);
        assert_eq!(
            result.period_tax_cents, 84_440,
            "101,328.00 × 10% − 2,520.00 = 7,612.80，减已扣的 6,768.40"
        );
    }

    // ---------- 同一税款所属期发了几笔 ----------

    #[test]
    fn second_payment_in_the_same_period_is_merged() {
        // 第一笔认领这一期
        let first = tax_for_period(&zero(), &NORMAL, 0, true, &params()).expect("能算");
        assert_eq!(first.this_tax_cents, 25_332);

        // 第二笔：三项是两笔的合计，本期那一个月已经由第一笔认领（history 的月份数是 1，不再加）
        let second = tax_for_period(
            &hist(0, 0, 0, 0, 1),
            &amounts(3_520_000, 431_200, 200_000),
            25_332,
            false,
            &params(),
        )
        .expect("能算");

        assert_eq!(second.taxable_cents, 2_388_800);
        assert_eq!(second.period_tax_cents, 71_664, "这一期各笔合在一起的税额");
        assert_eq!(second.this_tax_cents, 46_332, "合并税额 − 第一笔已计的");
        assert_eq!(first.this_tax_cents + second.this_tax_cents, 71_664);
        assert_eq!(
            second.cumulative,
            hist(3_520_000, 431_200, 200_000, 71_664, 1)
        );
    }

    #[test]
    fn merging_counts_every_payment_social_deduction() {
        let merged = tax_for_period(
            &hist(0, 0, 0, 0, 1),
            &amounts(3_520_000, 431_200, 200_000),
            25_332,
            false,
            &params(),
        )
        .expect("能算");
        assert_eq!(merged.this_tax_cents, 46_332);

        // 专项扣除只传一份：少扣 2,156.00 的社保，多扣 3% 的 64.68
        let one_share = tax_for_period(
            &hist(0, 0, 0, 0, 1),
            &amounts(3_520_000, 215_600, 200_000),
            25_332,
            false,
            &params(),
        )
        .expect("能算");
        assert_eq!(one_share.this_tax_cents, 52_800);
        assert_eq!(one_share.this_tax_cents - merged.this_tax_cents, 6_468);
    }

    #[test]
    fn merging_claims_the_deduction_once() {
        let current = amounts(3_520_000, 431_200, 200_000);
        // 减除费用一期只计一次：减除费用是每月 5,000.00，差一个月税额差 3% 的 150.00
        let twice =
            tax_for_period(&hist(0, 0, 0, 0, 2), &current, 25_332, false, &params()).expect("能算");
        assert_eq!(twice.cumulative.months_employed, 2, "多算了一个月");
        assert_eq!(twice.this_tax_cents, 31_332, "少扣了 150.00");

        let never =
            tax_for_period(&hist(0, 0, 0, 0, 0), &current, 25_332, false, &params()).expect("能算");
        assert_eq!(never.cumulative.months_employed, 0, "漏了本期那一个月");
        assert_eq!(never.this_tax_cents, 61_332, "多扣了 150.00");

        let right =
            tax_for_period(&hist(0, 0, 0, 0, 1), &current, 25_332, false, &params()).expect("能算");
        assert_eq!(right.this_tax_cents, 46_332);
    }

    #[test]
    fn the_next_period_carries_both_social_deductions() {
        // 上面两笔之后的累计：专项扣除是两份的
        let result = tax_for_period(
            &hist(3_520_000, 431_200, 200_000, 71_664, 1),
            &NORMAL,
            0,
            true,
            &params(),
        )
        .expect("能算");

        assert_eq!(
            result.cumulative.special_deduction_cents, 646_800,
            "两份 2,156.00"
        );
        assert_eq!(result.taxable_cents, 3_233_200);
        assert_eq!(result.period_tax_cents, 25_332);
        assert_eq!(
            result.cumulative,
            hist(5_280_000, 646_800, 400_000, 96_996, 2)
        );
    }

    #[test]
    fn this_tax_never_goes_negative() {
        let result = tax_for_period(&zero(), &NORMAL, 30_000, true, &params()).expect("能算");
        assert_eq!(result.period_tax_cents, 25_332);
        assert_eq!(
            result.this_tax_cents, 0,
            "前一笔扣得比合并税额还多：本笔不扣，也不出负数"
        );
        assert_eq!(result.cumulative.tax_paid_cents, 30_000, "累计按实际扣的记");

        // 已计提的刚好等于合并税额、少 1 分：本笔分别是 0 和 1 分
        let even = tax_for_period(&zero(), &NORMAL, 25_332, true, &params()).expect("能算");
        assert_eq!(even.this_tax_cents, 0);
        let one_cent = tax_for_period(&zero(), &NORMAL, 25_331, true, &params()).expect("能算");
        assert_eq!(one_cent.this_tax_cents, 1);
    }

    #[test]
    fn a_later_payment_does_not_add_a_month() {
        // 同一期的后一笔：本期那一个月已经数在 history 里，claims_month = false 就不再加
        let later = tax_for_period(
            &hist(1_760_000, 215_600, 200_000, 25_332, 2),
            &amounts(3_520_000, 431_200, 200_000),
            25_332,
            false,
            &params(),
        )
        .expect("能算");
        assert_eq!(later.cumulative.months_employed, 2, "月份数仍是 2");
        assert_eq!(later.this_tax_cents, 46_332);

        // 对照：下一期的第一笔，月份数也是 2
        let control = tax_for_period(
            &hist(1_760_000, 215_600, 200_000, 25_332, 1),
            &NORMAL,
            0,
            true,
            &params(),
        )
        .expect("能算");
        assert_eq!(control.cumulative.months_employed, 2);
        assert_eq!(control.this_tax_cents, 25_332);
    }

    // ---------- 期初累计数、月中入职 ----------

    #[test]
    fn opening_balances_join_the_cumulative_once() {
        // 期初：收入 100,000.00、专项扣除 12,000.00、其他扣除 10,000.00、已预扣 1,200.00、5 个月
        let opening_history = hist(10_000_000, 1_200_000, 1_000_000, 120_000, 5);
        let result = tax_for_period(&opening_history, &NORMAL, 0, true, &params()).expect("能算");

        assert_eq!(
            result.cumulative.months_employed, 6,
            "期初的 5 个月加本期 1 个月"
        );
        assert_eq!(result.taxable_cents, 6_144_400);
        assert_eq!(
            result.period_tax_cents, 242_440,
            "61,444.00 × 10% − 2,520.00 = 3,624.40，减已预扣的 1,200.00"
        );

        // 期初数只加一次：服务层用 accumulated 把它装配成 history，和手写的逐项相同；
        // 之后的每一期都从上一期的 cumulative 接着算，期初数在里面只有一份
        let assembled = TaxHistory::accumulated(&[opening_history]).expect("不溢出");
        assert_eq!(assembled, opening_history);
        let next = tax_for_period(&result.cumulative, &NORMAL, 0, true, &params()).expect("能算");
        assert_eq!(next.cumulative.months_employed, 7);
        assert_eq!(
            next.cumulative.income_cents, 13_520_000,
            "100,000.00 + 两个月的 17,600.00"
        );
    }

    #[test]
    fn mid_month_joiner_claims_one_month() {
        // 入职 13 天：固定工资 3,586.21 + 预发绩效 1,613.79 = 5,200.00，没有社保和专项附加扣除
        let result =
            tax_for_period(&zero(), &amounts(520_000, 0, 0), 0, true, &params()).expect("能算");

        assert_eq!(
            result.cumulative.months_employed, 1,
            "月中入职，第一期认领一个月"
        );
        assert_eq!(result.taxable_cents, 20_000);
        // 200.00 × 3% = 6.00 元。领域分册 4.4 这一行写的是 6_000，按它自己 2.9 的步骤算是 600，以公式为准
        assert_eq!(result.this_tax_cents, 600);
    }

    // ---------- 非法输入、溢出 ----------

    #[test]
    fn invalid_inputs_are_rejected() {
        let withheld = tax_for_period(&zero(), &NORMAL, -1, true, &params())
            .expect_err("已计提的税额不能是负数");
        assert_eq!(withheld.field, Some(FIELD_TAX));
        assert!(
            withheld.message.contains("不能是负数"),
            "{}",
            withheld.message
        );

        let paid = tax_for_period(&hist(0, 0, 0, -1, 0), &NORMAL, 0, true, &params())
            .expect_err("累计已预扣税额不能是负数");
        assert_eq!(paid.field, Some(FIELD_TAX));
        assert!(paid.message.contains("不能是负数"), "{}", paid.message);

        let thirteenth = tax_for_period(&hist(0, 0, 0, 0, 12), &NORMAL, 0, true, &params())
            .expect_err("第 13 个月");
        assert_eq!(thirteenth.field, Some(FIELD_TAX));
        assert!(
            thirteenth.message.contains("超过 12"),
            "{}",
            thirteenth.message
        );
        assert!(
            thirteenth.message.contains("（13）"),
            "{}",
            thirteenth.message
        );
        // 不认领时 12 个月是合法的；期初数本身就写了 13 个月，不认领也拦
        assert!(tax_for_period(&hist(0, 0, 0, 0, 12), &NORMAL, 0, false, &params()).is_ok());
        let bad_opening = tax_for_period(&hist(0, 0, 0, 0, 13), &NORMAL, 0, false, &params())
            .expect_err("期初的月份数 13");
        assert!(
            bad_opening.message.contains("超过 12"),
            "{}",
            bad_opening.message
        );

        let empty = TaxParams {
            basic_deduction_cents: 500_000,
            table: WithholdingTable {
                brackets: Vec::new(),
            },
        };
        let no_table =
            tax_for_period(&zero(), &NORMAL, 0, true, &empty).expect_err("预扣率表是空的");
        assert_eq!(no_table.field, Some(keys::WITHHOLDING_TABLE));
        assert!(
            no_table.message.contains("预扣率表是空的"),
            "{}",
            no_table.message
        );
        // 累计数是负的也要先看表：空表照样报错
        assert!(tax_on_cumulative(-1, &empty.table).is_err());
    }

    #[test]
    fn a_table_without_an_open_ended_bracket_is_rejected() {
        // 最后一级也设了上限：超过它的累计数找不到那一级。parse_withholding_table 不会放出这样的表，这里防的是直接构造的坏表
        let closed = WithholdingTable {
            brackets: vec![bracket(Some(3_600_000), "0.03", 0)],
        };
        assert_eq!(
            tax_on_cumulative(3_600_000, &closed),
            Ok(108_000),
            "上限以内照常"
        );
        let error = tax_on_cumulative(3_600_001, &closed).expect_err("找不到那一级");
        assert_eq!(error.field, Some(keys::WITHHOLDING_TABLE));
        assert!(error.message.contains("36,000.01"), "{}", error.message);
        assert!(error.message.contains("不设上限"), "{}", error.message);
    }

    #[test]
    fn overflowing_amounts_are_an_error_not_a_panic() {
        let out_of_range = DomainError::general("金额超出系统能计算的范围");

        let huge = hist(i64::MAX, 0, 0, 0, 1);
        assert_eq!(
            tax_for_period(&huge, &NORMAL, 0, true, &params()),
            Err(out_of_range.clone()),
            "累计收入溢出"
        );
        let huge_deduction = TaxParams {
            basic_deduction_cents: i64::MAX,
            table: table(),
        };
        // 认领后是两个月：每月标准 × 2 放不进 i64
        assert_eq!(
            tax_for_period(&hist(0, 0, 0, 0, 1), &NORMAL, 0, true, &huge_deduction),
            Err(out_of_range.clone()),
            "减除费用 × 月份溢出"
        );
        // 累计数到了 i64 的上限，按 45% 算（减速算扣除数）仍然放得下：不报错
        assert_eq!(
            tax_on_cumulative(i64::MAX, &table()),
            Ok(4_150_517_416_566_457_113)
        );
        // 坏表（预扣率 200%）：乘积放得进 Decimal，换算成分放不进 i64
        let doubled = WithholdingTable {
            brackets: vec![bracket(None, "2", 0)],
        };
        assert_eq!(
            tax_on_cumulative(i64::MAX, &doubled),
            Err(out_of_range.clone())
        );
        // 坏表（预扣率大得离谱）：Decimal 的乘法本身就溢出
        let wild = WithholdingTable {
            brackets: vec![bracket(None, "79228162514264337593543950335", 0)],
        };
        assert_eq!(
            tax_on_cumulative(i64::MAX, &wild),
            Err(out_of_range.clone())
        );
        // 累计已预扣税额三项相加溢出
        let both = hist(0, 0, 0, i64::MAX, 1);
        assert_eq!(
            tax_for_period(&both, &NORMAL, 1, true, &params()),
            Err(out_of_range),
            "已预扣税额相加溢出"
        );
    }

    // ---------- 落在同一个税款所属期的工资月份 ----------

    #[test]
    fn shared_tax_periods_groups_months_paid_in_one_period() {
        let groups = shared_tax_periods(&[
            (pay(2027, 1), tax(2027, 2)),
            (pay(2027, 2), tax(2027, 2)),
            (pay(2026, 12), tax(2027, 1)),
        ]);
        assert_eq!(
            groups,
            vec![TaxPeriodGroup {
                tax_period: tax(2027, 2),
                months: vec![pay(2027, 1), pay(2027, 2)],
            }]
        );

        assert!(
            shared_tax_periods(&[(pay(2027, 1), tax(2027, 2)), (pay(2026, 12), tax(2027, 1))])
                .is_empty(),
            "各在一期，不成组"
        );
        assert!(
            shared_tax_periods(&[(pay(2027, 1), tax(2027, 2)), (pay(2027, 1), tax(2027, 2))])
                .is_empty(),
            "重复的月份只算一次，还是不到两个"
        );
        assert!(shared_tax_periods(&[]).is_empty());
    }

    #[test]
    fn shared_tax_periods_sorts_groups_and_months() {
        let groups = shared_tax_periods(&[
            (pay(2027, 5), tax(2027, 6)),
            (pay(2027, 3), tax(2027, 4)),
            (pay(2026, 12), tax(2027, 4)),
            (pay(2027, 4), tax(2027, 4)),
            (pay(2027, 4), tax(2027, 4)),
            (pay(2027, 6), tax(2027, 6)),
            (pay(2027, 7), tax(2027, 6)),
            (pay(2027, 9), tax(2027, 10)),
        ]);

        assert_eq!(groups.len(), 2, "2027-10 只有一个月，不成组");
        assert_eq!(
            groups[0],
            TaxPeriodGroup {
                tax_period: tax(2027, 4),
                months: vec![pay(2026, 12), pay(2027, 3), pay(2027, 4)],
            },
            "组内月份从小到大，跨年的排最前；重复的只算一次"
        );
        assert_eq!(
            groups[1],
            TaxPeriodGroup {
                tax_period: tax(2027, 6),
                months: vec![pay(2027, 5), pay(2027, 6), pay(2027, 7)],
            },
            "组按税款所属期从小到大"
        );
    }

    // ---------- 累计数相加、期初累计数的校验 ----------

    #[test]
    fn tax_history_sums_with_overflow_checks() {
        assert_eq!(
            TaxHistory::accumulated(&[hist(1, 2, 3, 4, 5), hist(10, 20, 30, 40, 7)]),
            Ok(hist(11, 22, 33, 44, 12))
        );
        assert_eq!(
            TaxHistory::accumulated(&[]),
            Ok(zero()),
            "没有要加的就是全零"
        );

        // 每一项各溢出一次：两头都要报错，不 panic
        let overflows = [
            (hist(i64::MAX, 0, 0, 0, 0), hist(1, 0, 0, 0, 0)),
            (hist(0, i64::MAX, 0, 0, 0), hist(0, 1, 0, 0, 0)),
            (hist(0, 0, i64::MAX, 0, 0), hist(0, 0, 1, 0, 0)),
            (hist(0, 0, 0, i64::MAX, 0), hist(0, 0, 0, 1, 0)),
            (hist(i64::MIN, 0, 0, 0, 0), hist(-1, 0, 0, 0, 0)),
            (hist(0, i64::MIN, 0, 0, 0), hist(0, -1, 0, 0, 0)),
            (hist(0, 0, i64::MIN, 0, 0), hist(0, 0, -1, 0, 0)),
            (hist(0, 0, 0, i64::MIN, 0), hist(0, 0, 0, -1, 0)),
        ];
        for (left, right) in overflows {
            assert!(TaxHistory::accumulated(&[left, right]).is_err(), "{left:?}");
        }
        assert!(
            TaxHistory::accumulated(&[hist(0, 0, 0, 0, u32::MAX), hist(0, 0, 0, 0, 1)]).is_err()
        );
    }

    #[test]
    fn opening_balances_are_checked() {
        let params = params();

        // 不能保存的三条
        let wrong_year = TaxOpening {
            tax_year: 2026,
            ..opening(tax(2027, 5), 5, 0, 0, 0, 0)
        };
        let error = check_opening(&wrong_year, &params).expect_err("截至月份不在那个纳税年度里");
        assert!(
            error.message.contains("不在 2026 纳税年度"),
            "{}",
            error.message
        );

        let error = check_opening(&opening(tax(2027, 1), 2, 0, 0, 0, 0), &params)
            .expect_err("1 月最多 1 个月");
        assert!(error.message.contains("超过"), "{}", error.message);
        assert!(
            check_opening(&opening(tax(2027, 12), 13, 0, 0, 0, 0), &params).is_err(),
            "12 月最多 12 个月"
        );
        assert_eq!(
            check_opening(&opening(tax(2027, 1), 1, 0, 0, 0, 0), &params),
            Ok(None)
        );
        assert_eq!(
            check_opening(&opening(tax(2027, 12), 12, 0, 0, 0, 0), &params),
            Ok(None)
        );

        let negatives = [
            opening(tax(2027, 5), 5, -1, 0, 0, 0),
            opening(tax(2027, 5), 5, 0, -1, 0, 0),
            opening(tax(2027, 5), 5, 0, 0, -1, 0),
            opening(tax(2027, 5), 5, 0, 0, 0, -1),
        ];
        for row in negatives {
            let error = check_opening(&row, &params).expect_err("累计金额不能是负数");
            assert!(error.message.contains("负数"), "{}", error.message);
            assert_eq!(error.field, Some(FIELD_TAX_OPENING));
        }

        // 提醒的两条：可以保存
        let warning = check_opening(
            &opening(tax(2027, 5), 5, 5_280_000, 646_800, 600_000, 60_000),
            &params,
        )
        .expect("能保存")
        .expect("已预扣的比按累计算的还多，要有提醒");
        assert!(warning.message.contains("还多"), "{}", warning.message);
        assert_eq!(warning.field, Some(FIELD_TAX_OPENING));

        let warning = check_opening(&opening(tax(2027, 5), 0, 1_760_000, 0, 0, 0), &params)
            .expect("能保存")
            .expect("月份数是 0 而收入不为 0，要有提醒");
        assert!(
            warning.message.contains("月份数是 0"),
            "{}",
            warning.message
        );

        // 没有问题：刚好等于按累计算的（15,332.00 × 3% = 459.96）；还没入职的人全零
        assert_eq!(
            check_opening(
                &opening(tax(2027, 5), 5, 5_280_000, 646_800, 600_000, 45_996),
                &params
            ),
            Ok(None)
        );
        assert_eq!(
            check_opening(&opening(tax(2027, 5), 0, 0, 0, 0, 0), &params),
            Ok(None)
        );
    }

    #[test]
    fn check_opening_uses_the_params_of_the_as_of_period() {
        // 同一条期初数，换一版参数（减除费用每月 6,000.00）按累计算出来的税就不同：提醒跟着参数走
        let row = opening(tax(2027, 5), 5, 5_280_000, 646_800, 600_000, 40_000);
        assert_eq!(
            check_opening(&row, &params()),
            Ok(None),
            "参考参数下按累计算是 45,996，不比它多"
        );
        // 减除费用提高后按累计算只有 30,996：已预扣的 40,000 比它多，要提醒
        let raised = TaxParams {
            basic_deduction_cents: 600_000,
            table: table(),
        };
        let warning = check_opening(&row, &raised)
            .expect("能保存")
            .expect("要有提醒");
        assert!(warning.message.contains("还多"), "{}", warning.message);
    }

    // ---------- 进快照、确定性 ----------

    #[test]
    fn history_and_amounts_round_trip_through_json() {
        // 封账快照里带着它们：字段名就是 Rust 的字段名，金额是整数"分"
        let history = hist(1_760_000, 215_600, 200_000, 25_332, 1);
        let json = serde_json::to_string(&history).expect("能序列化");
        assert_eq!(
            json,
            r#"{"income_cents":1760000,"special_deduction_cents":215600,"extra_deduction_cents":200000,"tax_paid_cents":25332,"months_employed":1}"#
        );
        assert_eq!(
            serde_json::from_str::<TaxHistory>(&json).expect("能读回来"),
            history
        );

        let json = serde_json::to_string(&NORMAL).expect("能序列化");
        assert_eq!(
            json,
            r#"{"income_cents":1760000,"special_deduction_cents":215600,"extra_deduction_cents":200000}"#
        );
        assert_eq!(
            serde_json::from_str::<TaxPeriodAmounts>(&json).expect("能读回来"),
            NORMAL
        );
    }

    #[test]
    fn the_same_input_always_gives_the_same_result() {
        let history = hist(3_520_000, 431_200, 400_000, 50_664, 2);
        let first = tax_for_period(&history, &NORMAL, 0, true, &params());
        let second = tax_for_period(&history, &NORMAL, 0, true, &params());
        assert_eq!(first, second);
        assert_eq!(first.expect("能算").this_tax_cents, 25_332);
    }

    #[test]
    fn the_tax_params_are_the_same_type_as_in_pay_rule() {
        // `tax::TaxParams` 是从 `pay_rule` 转出来的同一个类型：resolve 取到的参数可以原样交给这里
        let resolved: super::TaxParams = params();
        let same: crate::pay_rule::TaxParams = resolved;
        assert_eq!(same.table.brackets.len(), 7);
    }
}
