//! 系统时钟。整个领域层只有这里读时钟，其余计算都把"今天"当参数传进来，测试里可以指定日期。

use jiff::civil::Date;

/// 今天的日期（本机时区）。
pub fn today() -> Date {
    jiff::ZonedDateTime::now().date()
}

/// 现在的时刻，`YYYY-MM-DD HH:MM:SS`，本机时区。写进创建时间、修改时间和操作日志。
pub fn now_text() -> String {
    let now = jiff::ZonedDateTime::now();
    format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.year(),
        now.month(),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_is_a_parseable_local_timestamp() {
        let text = now_text();
        assert_eq!(text.len(), 19, "{text}");
        let day = crate::dates::parse_day(&text[..10], "start_date").expect("前 10 位是日期");
        assert_eq!(day, today());
        assert!(
            text.as_bytes()[10] == b' ' && text.as_bytes()[13] == b':',
            "{text}"
        );
    }
}
