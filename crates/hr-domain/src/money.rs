//! 金额：文本和"分"之间的换算与显示。
//!
//! 库里和领域层里金额一律是整数"分"（规范第 5 节），解析文本时用十进制小数，不用浮点；
//! 超过两位小数时四舍五入（五也进位），不能用银行家舍入。

use rust_decimal::{Decimal, RoundingStrategy, prelude::ToPrimitive};
use thiserror::Error;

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
    let rounded = amount
        .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
        .checked_mul(Decimal::from(100));
    let cents = rounded
        .and_then(|value| value.to_i64())
        .ok_or(MoneyError::OutOfRange(text.trim().to_string()))?;
    Ok(Some(cents))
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
}
