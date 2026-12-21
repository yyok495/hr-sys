//! 备份文件在界面上的说法：文件名里的时间、离现在多久。
//!
//! 备份文件名是 `类型-YYYYMMDD-HHMMSS.db`（同一秒里的第二份再带序号），时间从这里读，不另存。
//! 退出时的询问、状态栏、备份列表用的都是这两个函数，免得各处算出来不一样。

use hr_domain::civil::Date;
use hr_domain::dates;

/// 文件名里的时间：`manual-20261219-090507.db` → `2026-12-19 09:05:07`；认不出时原样返回文件名。
pub fn time_of(name: &str) -> String {
    let digits: Vec<char> = name.chars().filter(|ch| ch.is_ascii_digit()).collect();
    if digits.len() < 8 {
        return name.to_string();
    }
    let part = |from: usize, to: usize| -> String { digits[from..to].iter().collect() };
    let day = format!("{}-{}-{}", part(0, 4), part(4, 6), part(6, 8));
    if digits.len() < 14 {
        return day;
    }
    format!("{} {}:{}:{}", day, part(8, 10), part(10, 12), part(12, 14))
}

/// 离现在多久，用来看一眼就知道上次备份新不新：`今天 09:05`、`昨天 18:02`、`3 天前（2026-12-16 18:02）`。
/// 认不出文件名里的时间时是 `None`。
pub fn age_of(name: &str, today: Date) -> Option<String> {
    let time = time_of(name);
    let day_text = time.get(..10)?;
    let date = match dates::parse_date_text(day_text) {
        Some(dates::ParsedDate::Day(date)) => date,
        _ => return None,
    };
    let clock = time.get(11..16).unwrap_or_default();
    Some(match dates::days_between(date, today) {
        0 => format!("今天 {clock}"),
        1 => format!("昨天 {clock}"),
        days if days > 1 => format!("{days} 天前（{} {clock}）", dates::format_day(date)),
        // 电脑的时钟往回拨过，备份显示在"将来"：只说日期，不说负的天数
        _ => format!("{} {clock}", dates::format_day(date)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        dates::parse_day(text, "date").expect("测试日期有效")
    }

    #[test]
    fn the_time_is_read_from_the_file_name() {
        assert_eq!(time_of("manual-20261219-090507.db"), "2026-12-19 09:05:07");
        // 同一秒里的第二份带序号，序号不混进时间里
        assert_eq!(time_of("exit-20261219-090507-2.db"), "2026-12-19 09:05:07");
        assert_eq!(time_of("manual-unknown-time.db"), "manual-unknown-time.db");
    }

    #[test]
    fn the_age_says_today_yesterday_or_days_ago() {
        let today = day("2026-12-19");
        assert_eq!(
            age_of("exit-20261219-090507.db", today).as_deref(),
            Some("今天 09:05")
        );
        assert_eq!(
            age_of("manual-20261218-180200.db", today).as_deref(),
            Some("昨天 18:02")
        );
        assert_eq!(
            age_of("auto-20261216-100500.db", today).as_deref(),
            Some("3 天前（2026-12-16 10:05）")
        );
        assert_eq!(age_of("manual-unknown-time.db", today), None);
        // 时钟往回拨过：备份的日期在今天之后
        assert_eq!(
            age_of("exit-20261225-090507.db", today).as_deref(),
            Some("2026-12-25 09:05")
        );
    }
}
