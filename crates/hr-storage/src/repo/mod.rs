//! 各表的读写。
//!
//! 每个函数都是接受 `&Connection` 的自由函数，`Storage` 上的同名方法只是转调。
//! 需要把几步写入放进同一个事务时，用 `Storage::transaction()` 拿到事务，再把这些函数直接用在事务上。
//!
//! 这里的函数只做"存进去、读出来"，不做业务校验（校验在 `hr-domain`，编排在 `hr-app`）。
//! 拼进 SQL 语句的表名和列名都来自代码里的常量，使用者的输入一律通过参数绑定。

pub mod dict;
pub mod employee;
pub mod org;
pub mod pay;
pub mod records;
pub mod social;
pub mod system;

use hr_domain::civil::Date;
use hr_domain::dates::{self, ParsedDate, YearMonth};
use rusqlite::{Connection, Params, Row};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::StorageError;

/// 查出多行。
pub(crate) fn query<T, P: Params>(
    conn: &Connection,
    sql: &str,
    params: P,
    read: fn(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, StorageError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params, read)?;
    Ok(rows.collect::<rusqlite::Result<Vec<T>>>()?)
}

/// 查出一行；没有这一行时返回 `None`。
pub(crate) fn query_one<T, P: Params>(
    conn: &Connection,
    sql: &str,
    params: P,
    read: fn(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Option<T>, StorageError> {
    match conn.query_row(sql, params, read) {
        Ok(value) => Ok(Some(value)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// 改动了几行；一行都没改，说明要改的记录不存在。
pub(crate) fn ensure_affected(updated: usize, what: &'static str) -> Result<(), StorageError> {
    if updated == 0 {
        return Err(StorageError::NotFound(what));
    }
    Ok(())
}

/// 库里的 0/1 读成"是/否"。
pub(crate) fn flag(value: i64) -> bool {
    value != 0
}

/// 读一个不为负的整数列；存成了负数说明文件被改过。
pub(crate) fn unsigned(row: &Row<'_>, column: &str) -> rusqlite::Result<u32> {
    let value = row.get::<_, i64>(column)?;
    u32::try_from(value).map_err(|_| {
        rusqlite::Error::InvalidColumnType(
            usize::MAX,
            column.to_string(),
            rusqlite::types::Type::Integer,
        )
    })
}

/// 库里的日期文字读成日期；空值或认不出的文字都当作没有。
pub(crate) fn day(text: Option<String>) -> Option<Date> {
    match dates::parse_date_text(&text?) {
        Some(ParsedDate::Day(day)) => Some(day),
        _ => None,
    }
}

/// 必填的日期列；认不出时报错，不悄悄当成没有。
pub(crate) fn required_day(row: &Row<'_>, column: &str) -> rusqlite::Result<Date> {
    day(row.get(column)?).ok_or_else(|| {
        rusqlite::Error::InvalidColumnType(
            usize::MAX,
            column.to_string(),
            rusqlite::types::Type::Text,
        )
    })
}

/// 库里的年月文字读成年月。
pub(crate) fn month(text: Option<String>) -> Option<YearMonth> {
    YearMonth::parse(&text?)
}

/// 日期存成 `YYYY-MM-DD`。
pub(crate) fn day_text(date: Option<Date>) -> Option<String> {
    date.map(dates::format_day)
}

/// 年月存成 `YYYY-MM`。
pub(crate) fn month_text(month: Option<YearMonth>) -> Option<String> {
    month.map(YearMonth::display)
}

/// 存成 JSON 文本。
pub(crate) fn to_json<T: Serialize>(value: &T, what: &'static str) -> Result<String, StorageError> {
    serde_json::to_string(value).map_err(|_| StorageError::Corrupt(what))
}

/// 从 JSON 文本读回来。
pub(crate) fn from_json<T: DeserializeOwned>(
    text: &str,
    what: &'static str,
) -> Result<T, StorageError> {
    serde_json::from_str(text).map_err(|_| StorageError::Corrupt(what))
}

/// `n` 个用逗号隔开的占位符：`?, ?, ?`。
pub(crate) fn placeholders(count: usize) -> String {
    vec!["?"; count].join(", ")
}

/// 绑定到占位符上的值。
pub(crate) type Value = rusqlite::types::Value;

/// `IN (...)` 里的几个文字值。
pub(crate) fn text_values(values: &[String]) -> Vec<Value> {
    values
        .iter()
        .map(|value| Value::from(value.clone()))
        .collect()
}
