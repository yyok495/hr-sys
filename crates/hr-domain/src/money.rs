//! 金额：文本和"分"之间的换算与显示、取整工具。
//!
//! 库里和领域层里金额一律是整数"分"（规范第 5 节），解析文本时用十进制小数，不用浮点；
//! 超过两位小数时四舍五入（五也进位），不能用银行家舍入。
//!
//! 二期的两个取整函数（二期开发方案 3.3、领域分册 2.2）：算薪公式的中间值是 [`Decimal`]，每个公式只在
//! 最后一步用 [`decimal_to_cents`] 取整到分一次；到元、到十元的取整在整数"分"上用 [`round_to_multiple`] 做。

use rust_decimal::{Decimal, RoundingStrategy, prelude::ToPrimitive};
use thiserror::Error;

use crate::pay_model::RoundMethod;

/// 金额文本不合格的原因。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MoneyError {
    #[error("「{0}」不是金额，请写成 1234.56 这样的数字")]
    NotANumber(String),
    #[error("金额「{0}」超出系统能保存的范围")]
    OutOfRange(String),
}

/// 把金额文本换算成"分"。空白表示没填，返回 `None`。
///
/// 认得千分位逗号、人民币符号和"元"字：`12,345.60`、`¥12345.6`、`12345.6元`。
pub fn parse_cents(text: &str) -> Result<Option<i64>, MoneyError> {
    let cleaned: String = text
        .chars()
        .filter(|ch| !ch.is_whitespace() && !matches!(ch, ',' | '，' | '¥' | '￥' | '元'))
        .collect();
    if cleaned.is_empty() || cleaned == "-" {
        return Ok(None);
    }
    let amount = Decimal::from_str_exact(&cleaned)
        .map_err(|_| MoneyError::NotANumber(text.trim().to_string()))?;
    let cents = exact_cents(amount).ok_or(MoneyError::OutOfRange(text.trim().to_string()))?;
    Ok(Some(cents))
}

/// 以"元"为单位的十进制数四舍五入到分（五也进位），再换算成整数"分"；超出能表示的范围时是 `None`。
///
/// [`parse_cents`]（文本 → 分）和 [`decimal_to_cents`]（公式的中间值 → 分）共用这一段：
/// 两个入口的取整办法只写一处，不会改了一处漏了一处。
fn exact_cents(amount: Decimal) -> Option<i64> {
    amount
        .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
        .checked_mul(Decimal::from(100))
        .and_then(|value| value.to_i64())
}

/// 十进制的元取整成整数"分"：四舍五入，五也进位（远离零）。每个公式只在最后一步调用一次。
///
/// `value` 是以"元"为单位的十进制数（公式的中间值），超过两位小数的部分四舍五入：
/// `1.005` → `101`、`-1.005` → `-101`、`-0.004` → `0`（没有负零）。
/// 取整后乘 100 超出 [`Decimal`] 的范围，或者超出了整数"分"能表示的范围，报 [`MoneyError::OutOfRange`]。
pub fn decimal_to_cents(value: Decimal) -> Result<i64, MoneyError> {
    exact_cents(value).ok_or(MoneyError::OutOfRange(value.to_string()))
}

/// 整数"分"取整到某个单位的整数倍：`unit_cents` = 1 是到分（等于不取整），100 是到元，1000 是到十元。
///
/// 对负数的约定（领域分册 2.2）：四舍五入远离零（`-65_500` 到十元是 `-66_000`）；"向下"是负无穷方向，
/// "向上"是正无穷方向。金额非负时，"向下"就是平时的"舍去角分"，"向上"就是"见角进元"。
/// `unit_cents` 小于 1 是调用处的错（只会传 1、100、1000）：原样返回，调试版里断言失败。
pub fn round_to_multiple(cents: i64, unit_cents: i64, method: RoundMethod) -> i64 {
    debug_assert!(unit_cents > 0, "取整的单位（多少分）必须是正数");
    if unit_cents <= 0 {
        return cents;
    }
    // 全在 i128 上算：负数向远离零的方向取整时，结果比原数离零更远，`i64::MIN` 那一头在 i64 里会算溢出
    let value = i128::from(cents);
    let unit = i128::from(unit_cents);
    let rounded = match method {
        // 取绝对值来算，再把符号套回去：负数就在远离零的方向进位。value 来自 i64，在 i128 上取绝对值不会溢出
        RoundMethod::HalfUp => {
            let magnitude = value.abs();
            let (quotient, remainder) = (magnitude / unit, magnitude % unit);
            // 余数恰好一半也进位；两倍余数在 i128 上比，不会溢出
            let quotient = if 2 * remainder >= unit {
                quotient + 1
            } else {
                quotient
            };
            quotient * unit * value.signum()
        }
        RoundMethod::Floor => value.div_euclid(unit) * unit,
        RoundMethod::Ceil => -((-value).div_euclid(unit)) * unit,
    };
    match i64::try_from(rounded) {
        Ok(cents) => cents,
        // 真到了整数"分"的两头：取整只会把数再推远不到一个单位，贴着边界给，不让它绕回去变成另一个符号的数
        Err(_) if rounded < 0 => i64::MIN,
        Err(_) => i64::MAX,
    }
}

/// "分"显示成带千分位的元，保留两位小数：`1234560` → `12,345.60`。
pub fn format_cents(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let absolute = cents.unsigned_abs();
    format!(
        "{sign}{}.{:02}",
        group_thousands(absolute / 100),
        absolute % 100
    )
}

/// 没有小数的整数也按千分位分开：`1234567` → `1,234,567`。
pub fn group_thousands(number: u64) -> String {
    let digits = number.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (ix, ch) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    grouped
}

/// "分"换算成十进制小数的元，写 Excel 数值单元格时用。
pub fn cents_to_yuan(cents: i64) -> Decimal {
    Decimal::from(cents) / Decimal::from(100)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cents(text: &str) -> i64 {
        parse_cents(text).expect("金额文本有效").expect("不是空白")
    }

    #[test]
    fn amounts_are_parsed_as_exact_cents() {
        assert_eq!(cents("1234.56"), 123_456);
        assert_eq!(cents("0.1"), 10);
        assert_eq!(cents("8500.50"), 850_050);
        assert_eq!(cents("-12.3"), -1_230);
        assert_eq!(cents("12,345.60"), 1_234_560);
        assert_eq!(cents("¥12345.6"), 1_234_560);
        assert_eq!(cents("12345.6元"), 1_234_560);
        assert_eq!(cents(" 100 "), 10_000);
    }

    #[test]
    fn more_than_two_decimals_round_half_away_from_zero() {
        assert_eq!(cents("1.005"), 101, "五要进位，不是银行家舍入");
        assert_eq!(cents("1.015"), 102);
        assert_eq!(cents("1.025"), 103);
        assert_eq!(cents("1.004"), 100);
        assert_eq!(cents("-1.005"), -101);
    }

    #[test]
    fn blank_is_none_and_garbage_is_an_error() {
        assert_eq!(parse_cents("").unwrap(), None);
        assert_eq!(parse_cents("  ").unwrap(), None);
        assert_eq!(parse_cents("-").unwrap(), None);
        assert_eq!(
            parse_cents("三千元"),
            Err(MoneyError::NotANumber("三千元".to_string()))
        );
        assert_eq!(
            parse_cents("1e400"),
            Err(MoneyError::NotANumber("1e400".to_string()))
        );
        assert!(matches!(
            parse_cents("99999999999999999999.99"),
            Err(MoneyError::OutOfRange(_))
        ));
    }

    #[test]
    fn cents_are_displayed_with_thousands_and_two_decimals() {
        assert_eq!(format_cents(1_234_560), "12,345.60");
        assert_eq!(format_cents(5), "0.05");
        assert_eq!(format_cents(0), "0.00");
        assert_eq!(format_cents(100), "1.00");
        assert_eq!(format_cents(-1_230), "-12.30");
        assert_eq!(format_cents(123_456_789_012), "1,234,567,890.12");
        assert_eq!(group_thousands(1_234_567), "1,234,567");
        assert_eq!(group_thousands(999), "999");
    }

    #[test]
    fn cents_convert_back_to_decimal_yuan() {
        assert_eq!(cents_to_yuan(123_456).to_string(), "1234.56");
        assert_eq!(cents_to_yuan(5).to_string(), "0.05");
    }

    fn dec(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("测试用的十进制数")
    }

    #[test]
    fn decimal_cents_round_half_away_from_zero() {
        assert_eq!(decimal_to_cents(dec("1.005")), Ok(101), "五要进位");
        assert_eq!(decimal_to_cents(dec("-1.005")), Ok(-101), "负数远离零");
        assert_eq!(decimal_to_cents(dec("0.004")), Ok(0));
        assert_eq!(decimal_to_cents(dec("-0.004")), Ok(0), "没有负零");
        assert_eq!(decimal_to_cents(dec("2.5")), Ok(250));
        assert_eq!(
            decimal_to_cents(dec("123456789012.345")),
            Ok(12_345_678_901_235)
        );
        // 已经是整分的数原样过去，中间值多出来的尾零不影响结果
        assert_eq!(decimal_to_cents(dec("1234.5600")), Ok(123_456));
        assert_eq!(decimal_to_cents(Decimal::ZERO), Ok(0));
    }

    #[test]
    fn decimal_cents_refuse_values_beyond_i64() {
        assert!(matches!(
            decimal_to_cents(Decimal::MAX),
            Err(MoneyError::OutOfRange(_))
        ));
        // 整数"分"的边界：i64::MAX 分刚好放得下，再多一分就不行；负的那一头同理
        assert_eq!(decimal_to_cents(dec("92233720368547758.07")), Ok(i64::MAX));
        assert!(matches!(
            decimal_to_cents(dec("92233720368547758.08")),
            Err(MoneyError::OutOfRange(_))
        ));
        assert_eq!(decimal_to_cents(dec("-92233720368547758.08")), Ok(i64::MIN));
        assert!(matches!(
            decimal_to_cents(dec("-92233720368547758.09")),
            Err(MoneyError::OutOfRange(_))
        ));
    }

    #[test]
    fn round_to_multiple_half_up_to_ten_yuan() {
        assert_eq!(
            round_to_multiple(885_432, 1000, RoundMethod::HalfUp),
            885_000
        );
        assert_eq!(
            round_to_multiple(885_500, 1000, RoundMethod::HalfUp),
            886_000
        );
        assert_eq!(
            round_to_multiple(885_499, 1000, RoundMethod::HalfUp),
            885_000
        );
        assert_eq!(
            round_to_multiple(12_450, 1000, RoundMethod::HalfUp),
            12_000,
            "124.50 元离 120 近"
        );
        assert_eq!(
            round_to_multiple(12_500, 1000, RoundMethod::HalfUp),
            13_000,
            "125.00 元恰好一半，进位"
        );
    }

    #[test]
    fn round_to_multiple_half_up_to_yuan() {
        assert_eq!(
            round_to_multiple(123_456, 100, RoundMethod::HalfUp),
            123_500
        );
        assert_eq!(
            round_to_multiple(123_449, 100, RoundMethod::HalfUp),
            123_400
        );
        assert_eq!(
            round_to_multiple(123_450, 100, RoundMethod::HalfUp),
            123_500,
            "1234.50 元恰好一半，进位"
        );
    }

    #[test]
    fn round_to_multiple_floor_goes_to_negative_infinity() {
        assert_eq!(
            round_to_multiple(885_499, 1000, RoundMethod::Floor),
            885_000
        );
        assert_eq!(
            round_to_multiple(886_001, 1000, RoundMethod::Floor),
            886_000
        );
        assert_eq!(
            round_to_multiple(-885_001, 1000, RoundMethod::Floor),
            -886_000,
            "负数向负无穷"
        );
        assert_eq!(round_to_multiple(123_401, 100, RoundMethod::Floor), 123_400);
    }

    #[test]
    fn round_to_multiple_ceil_goes_to_positive_infinity() {
        assert_eq!(round_to_multiple(885_001, 1000, RoundMethod::Ceil), 886_000);
        assert_eq!(round_to_multiple(885_000, 1000, RoundMethod::Ceil), 885_000);
        assert_eq!(
            round_to_multiple(-885_999, 1000, RoundMethod::Ceil),
            -885_000,
            "负数向正无穷"
        );
        assert_eq!(round_to_multiple(123_401, 100, RoundMethod::Ceil), 123_500);
    }

    #[test]
    fn round_to_multiple_half_up_on_negative_numbers() {
        assert_eq!(
            round_to_multiple(-885_500, 1000, RoundMethod::HalfUp),
            -886_000,
            "远离零"
        );
        assert_eq!(
            round_to_multiple(-885_432, 1000, RoundMethod::HalfUp),
            -885_000
        );
        assert_eq!(
            round_to_multiple(-65_500, 1000, RoundMethod::HalfUp),
            -66_000,
            "−655.00 元恰好一半，远离零"
        );
    }

    #[test]
    fn round_to_multiple_with_unit_one_or_zero_amount() {
        assert_eq!(round_to_multiple(123_456, 1, RoundMethod::HalfUp), 123_456);
        assert_eq!(round_to_multiple(123_456, 1, RoundMethod::Floor), 123_456);
        assert_eq!(round_to_multiple(123_456, 1, RoundMethod::Ceil), 123_456);
        assert_eq!(round_to_multiple(0, 1000, RoundMethod::HalfUp), 0);
        assert_eq!(round_to_multiple(0, 1000, RoundMethod::Floor), 0);
        assert_eq!(
            round_to_multiple(-1, 1000, RoundMethod::HalfUp),
            0,
            "-0.01 元到十元是 0，不是负零"
        );
    }

    #[test]
    fn round_to_multiple_never_overflows_at_the_edges_of_i64() {
        // 整数"分"的两头：向两头取整的结果放不进 i64 时贴着边界给，不会绕回去变成另一个符号的数
        assert_eq!(
            round_to_multiple(i64::MIN, 1000, RoundMethod::Floor),
            i64::MIN
        );
        assert_eq!(
            round_to_multiple(i64::MAX, 100, RoundMethod::Ceil),
            i64::MAX
        );
        // i64::MAX 分是 …7_580.07 元，到十元余数过半、远离零进位成 …7_600.00，放不下 → 贴着 i64::MAX 给
        assert_eq!(
            round_to_multiple(i64::MAX, 1000, RoundMethod::HalfUp),
            i64::MAX
        );
        // 到元就没问题：…57.58 进位成 …58.00，还在范围内
        assert_eq!(
            round_to_multiple(i64::MAX - 49, 100, RoundMethod::HalfUp),
            9_223_372_036_854_775_800
        );
        // 负的那一头同理：i64::MIN + 1 分的绝对值是 …7_580.07 元的十元取整，进位后放不下；余数不过半的放得下
        assert_eq!(
            round_to_multiple(i64::MIN + 1, 1000, RoundMethod::HalfUp),
            i64::MIN
        );
        assert_eq!(
            round_to_multiple(i64::MIN + 400, 1000, RoundMethod::HalfUp),
            -9_223_372_036_854_775_000
        );
        // 离边界还有余量的照常算：…57.07 元向上到元是 …58.00；i64::MIN 向上到十元是 −…75.00 元
        assert_eq!(
            round_to_multiple(i64::MAX - 100, 100, RoundMethod::Ceil),
            9_223_372_036_854_775_800
        );
        assert_eq!(
            round_to_multiple(i64::MIN, 1000, RoundMethod::Ceil),
            -9_223_372_036_854_775_000
        );
    }
}
