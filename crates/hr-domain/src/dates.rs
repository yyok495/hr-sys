//! 日期：按月登记的年月、各种日期写法的解析、显示格式。
//!
//! 库里的日期一律存 `YYYY-MM-DD` 文本；按月登记的日期（参加工作时间、进入上级体系时间）
//! 存当月 1 日并另外记下精度。现有表格里的日期至少有 6 种写法，导入时都走这里的 [`parse_date_text`]。

use jiff::civil::Date;

use crate::error::DomainError;

/// 只有年月的日期。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct YearMonth {
    pub year: i16,
    /// 1 到 12。
    pub month: i8,
}

impl YearMonth {
    /// 月份不在 1 到 12 之间时返回 `None`。
    pub const fn new(year: i16, month: i8) -> Option<Self> {
        if month < 1 || month > 12 {
            return None;
        }
        Some(Self { year, month })
    }

    /// 某一天所在的月。
    pub fn of(date: Date) -> Self {
        Self {
            year: date.year(),
            month: date.month(),
        }
    }

    /// 从公元 1 年 1 月数起是第几个月（从 0 数），用来做月份加减。
    pub const fn index(self) -> i32 {
        self.year as i32 * 12 + (self.month as i32 - 1)
    }

    /// [`Self::index`] 的逆运算；超出年份范围时返回 `None`。
    pub fn from_index(index: i32) -> Option<Self> {
        let year = index.div_euclid(12);
        let month = index.rem_euclid(12) + 1;
        let year = i16::try_from(year).ok()?;
        Self::new(year, month as i8)
    }

    /// 这个月的 1 日。
    pub fn first_day(self) -> Option<Date> {
        Date::new(self.year, self.month, 1).ok()
    }

    /// 这个月的最后一天。
    pub fn last_day(self) -> Option<Date> {
        add_days(Self::from_index(self.index() + 1)?.first_day()?, -1)
    }

    /// 上一个月。
    pub fn previous(self) -> Option<Self> {
        Self::from_index(self.index() - 1)
    }

    /// 从本月到 `later` 一共隔了几个月（`later` 在前时为负数）。不含本月。
    pub fn months_until(self, later: Self) -> i32 {
        later.index() - self.index()
    }

    /// 显示成 `YYYY-MM`。
    pub fn display(self) -> String {
        format!("{}-{:02}", self.year, self.month)
    }

    /// 显示成 `YYYY.MM`，现有表格里"年.月"的写法。
    pub fn display_dot(self) -> String {
        format!("{}.{:02}", self.year, self.month)
    }

    /// 解析 `YYYY-MM`、`YYYY.MM`、`YYYY年M月`、`YYYYMM` 这几种只到月的写法。
    pub fn parse(text: &str) -> Option<Self> {
        match parse_date_text(text)? {
            ParsedDate::Month(month) => Some(month),
            ParsedDate::Day(_) => None,
        }
    }
}

/// 一个按各种写法写下来的日期：有的只精确到月。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParsedDate {
    Day(Date),
    Month(YearMonth),
}

/// 把全角数字、全角标点换成半角。
fn normalize(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '０'..='９' => (ch as u32 - '０' as u32 + '0' as u32) as u8 as char,
            '．' | '。' => '.',
            '－' | '—' | '–' => '-',
            '／' => '/',
            '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}

/// 解析常见的中英文日期写法，返回 `None` 表示认不出来。
///
/// 认得这些：`1990-05-12`、`1990/5/12`、`1990.5.12`、`1990年5月12日`、`1990 5 12`、`19900512`；
/// 只到月的：`2010.05`、`2010-05`、`2010年5月`、`201005`。分隔符混用、月日前补不补零都可以。
pub fn parse_date_text(text: &str) -> Option<ParsedDate> {
    let text = normalize(text);
    // 掩码过的值、带"X"的身份证号这类不是日期
    if text.is_empty() || text.contains('*') || text.to_ascii_uppercase().contains('X') {
        return None;
    }
    // 不带分隔符的 8 位（年月日）、6 位（年月）纯数字；带空格的写法（如 1990 5 12）按分隔符拆
    let digits = text.chars().all(|ch| ch.is_ascii_digit()) && matches!(text.len(), 6 | 8);
    let groups: Vec<&str> = if digits {
        match text.len() {
            8 => vec![&text[..4], &text[4..6], &text[6..]],
            _ => vec![&text[..4], &text[4..]],
        }
    } else {
        text.split(|ch: char| !ch.is_ascii_digit())
            .filter(|part| !part.is_empty())
            .collect()
    };
    let number = |part: &str| -> Option<i32> { part.parse::<i32>().ok() };
    let narrow = |value: i32| -> Option<i8> { i8::try_from(value).ok() };
    let year = |value: i32| -> Option<i16> {
        // 只认四位数的年份，`12/5/2020` 这种日月在前的写法不当成日期
        (1000..=9999)
            .contains(&value)
            .then_some(value)
            .and_then(|value| i16::try_from(value).ok())
    };

    match groups.as_slice() {
        [y, m, d] => {
            let day =
                Date::new(year(number(y)?)?, narrow(number(m)?)?, narrow(number(d)?)?).ok()?;
            Some(ParsedDate::Day(day))
        }
        [y, m] => {
            let month = YearMonth::new(year(number(y)?)?, narrow(number(m)?)?)?;
            Some(ParsedDate::Month(month))
        }
        _ => None,
    }
}

/// 加上（减去用负数）几天；超出系统能表示的日期范围时返回 `None`。
pub fn add_days(date: Date, days: i32) -> Option<Date> {
    date.checked_add(jiff::Span::new().days(i64::from(days)))
        .ok()
}

/// 从 `from` 到 `to` 一共多少天，`to` 在后时为正，同一天是 0。
pub fn days_between(from: Date, to: Date) -> i64 {
    from.duration_until(to).as_secs() / 86_400
}

/// Excel 里把日期存成一个数字（从 1899-12-30 起的天数，小数部分是时刻），换算成日期。
pub fn date_from_excel_serial(serial: f64) -> Option<Date> {
    // 下限是 1920-01-01：像 2010.05 这样"年.月"被存成数字的小数会落在 1905 年，不是合理的日期
    if !serial.is_finite() || serial < 7_306. || serial > 3_000_000. {
        return None;
    }
    let origin = Date::new(1899, 12, 30).ok()?;
    add_days(origin, serial.floor() as i32)
}

/// 解析一个精确到日的日期，认不出来时报错。
pub fn parse_day(text: &str, field: &'static str) -> Result<Date, DomainError> {
    match parse_date_text(text.trim()) {
        Some(ParsedDate::Day(day)) => Ok(day),
        Some(ParsedDate::Month(_)) => Err(DomainError::new(
            field,
            format!(
                "「{}」只写到月，{}需要完整的日期",
                text.trim(),
                field_name(field)
            ),
        )),
        None => Err(DomainError::new(
            field,
            format!(
                "「{}」认不出是日期，请写成 1990-05-12 这样的形式",
                text.trim()
            ),
        )),
    }
}

/// 字段名换成给使用者看的中文。
pub fn field_name(field: &str) -> &'static str {
    match field {
        "birth_date" => "出生日期",
        "company_entry_date" => "进入本公司时间",
        "contract_start" => "合同开始日期",
        "contract_end" => "合同结束日期",
        "leave_date" => "解除合同时间",
        "start_date" => "开始日期",
        "effective_date" => "变动日期",
        _ => "日期",
    }
}

/// `YYYY-MM-DD`。
pub fn format_day(date: Date) -> String {
    format!("{}-{:02}-{:02}", date.year(), date.month(), date.day())
}

/// `YYYY年M月D日`，月日不补零，报表标题用。
pub fn format_day_chinese(date: Date) -> String {
    format!("{}年{}月{}日", date.year(), date.month(), date.day())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Option<Date> {
        match parse_date_text(text) {
            Some(ParsedDate::Day(day)) => Some(day),
            _ => None,
        }
    }

    fn month(text: &str) -> Option<YearMonth> {
        match parse_date_text(text) {
            Some(ParsedDate::Month(month)) => Some(month),
            _ => None,
        }
    }

    fn ym(year: i16, value: i8) -> YearMonth {
        YearMonth::new(year, value).expect("测试用的月份有效")
    }

    #[test]
    fn day_writings_are_all_recognized() {
        for text in [
            "1990-05-12",
            "1990/5/12",
            "1990.5.12",
            "1990年5月12日",
            "1990 5 12",
            "1990 年 5 月 12 日",
            "19900512",
            "１９９０-０５-１２",
        ] {
            assert_eq!(day(text), Date::new(1990, 5, 12).ok(), "{text}");
        }
    }

    #[test]
    fn month_only_writings_are_recognized() {
        for text in [
            "2010.05",
            "2010-05",
            "2010年5月",
            "201005",
            "2010.5",
            "２０１０．０５",
        ] {
            assert_eq!(month(text), Some(ym(2010, 5)), "{text}");
        }
    }

    #[test]
    fn impossible_dates_are_rejected() {
        assert_eq!(day("2023-02-29"), None);
        assert_eq!(day("1990-13-01"), None);
        assert_eq!(day("1990-00-10"), None);
        assert_eq!(month("2010.13"), None);
        assert_eq!(day("12/5/2020"), None, "日月在前的写法不当成日期");
        assert_eq!(day("1990051"), None);
    }

    #[test]
    fn masked_or_non_date_text_is_rejected() {
        assert_eq!(day("3201**********0018"), None);
        assert_eq!(day("无固定期限"), None);
        assert_eq!(day("—"), None);
        assert_eq!(day(""), None);
        assert_eq!(month("2010"), None);
    }

    #[test]
    fn month_arithmetic_wraps_at_year_boundaries() {
        let december = ym(2026, 12);
        assert_eq!(december.previous(), Some(ym(2026, 11)));
        assert_eq!(ym(2026, 1).previous(), Some(ym(2025, 12)));
        assert_eq!(ym(2010, 5).months_until(ym(2026, 11)), 198);
        assert_eq!(ym(2026, 11).months_until(ym(2010, 5)), -198);
        assert_eq!(ym(2026, 3).first_day(), Date::new(2026, 3, 1).ok());
        assert_eq!(YearMonth::new(2026, 0), None);
        assert_eq!(YearMonth::of(Date::new(2024, 2, 29).unwrap()), ym(2024, 2));
        assert_eq!(ym(2026, 5).display(), "2026-05");
        assert_eq!(ym(2026, 5).display_dot(), "2026.05");
    }

    #[test]
    fn excel_serial_numbers_map_to_dates() {
        assert_eq!(
            date_from_excel_serial(7_305.),
            None,
            "1920 年以前的不算日期"
        );
        assert_eq!(date_from_excel_serial(7_306.), Date::new(1920, 1, 1).ok());
        assert_eq!(date_from_excel_serial(44_000.), Date::new(2020, 6, 18).ok());
        assert_eq!(
            date_from_excel_serial(44_000.75),
            Date::new(2020, 6, 18).ok()
        );
        assert_eq!(
            date_from_excel_serial(2010.05),
            None,
            "不是日期序列号的小数"
        );
        assert_eq!(date_from_excel_serial(f64::NAN), None);
    }

    #[test]
    fn day_arithmetic_crosses_month_and_year_boundaries() {
        let start = Date::new(2026, 12, 18).unwrap();
        assert_eq!(add_days(start, 13), Date::new(2026, 12, 31).ok());
        assert_eq!(add_days(start, 14), Date::new(2027, 1, 1).ok());
        assert_eq!(add_days(start, -1), Date::new(2026, 12, 17).ok());
        assert_eq!(add_days(start, 0), Some(start));
        // 闰年：2028-02-28 的下一天
        assert_eq!(
            add_days(Date::new(2028, 2, 28).unwrap(), 1),
            Date::new(2028, 2, 29).ok()
        );
        assert_eq!(days_between(start, Date::new(2026, 12, 31).unwrap()), 13);
        assert_eq!(days_between(start, start), 0);
        assert_eq!(days_between(Date::new(2027, 1, 1).unwrap(), start), -14);
        // 2024-03-01 到 2025-03-01：365 天；2024-01-01 到 2025-01-01 经过闰日，366 天
        assert_eq!(
            days_between(
                Date::new(2024, 3, 1).unwrap(),
                Date::new(2025, 3, 1).unwrap()
            ),
            365
        );
        assert_eq!(
            days_between(
                Date::new(2024, 1, 1).unwrap(),
                Date::new(2025, 1, 1).unwrap()
            ),
            366
        );
    }

    #[test]
    fn parse_day_explains_what_is_wrong() {
        let error = parse_day("2010-05", "birth_date").expect_err("只到月");
        assert!(error.message.contains("出生日期"), "{}", error.message);
        let error = parse_day("abc", "contract_end").expect_err("认不出");
        assert_eq!(error.field, Some("contract_end"));
        assert_eq!(
            parse_day(" 2020-01-02 ", "contract_end"),
            Ok(Date::new(2020, 1, 2).unwrap())
        );
    }

    #[test]
    fn display_formats() {
        let date = Date::new(2026, 12, 5).unwrap();
        assert_eq!(format_day(date), "2026-12-05");
        assert_eq!(format_day_chinese(date), "2026年12月5日");
        assert_eq!(
            format_day_chinese(Date::new(2026, 2, 5).unwrap()),
            "2026年2月5日"
        );
    }

    #[test]
    fn last_day_handles_short_and_leap_months() {
        let day = |y, m, d| Some(Date::new(y, m, d).unwrap());
        assert_eq!(ym(2026, 2).last_day(), day(2026, 2, 28));
        assert_eq!(ym(2024, 2).last_day(), day(2024, 2, 29), "闰年");
        assert_eq!(
            ym(2026, 12).last_day(),
            day(2026, 12, 31),
            "年底不跨到下一年"
        );
        assert_eq!(ym(2026, 4).last_day(), day(2026, 4, 30));
    }
}
