//! 数据库结构的迁移。
//!
//! 每次结构变化写一个新的脚本，加在 [`MIGRATIONS`] 的末尾；已经发布过的脚本不再修改（规范第 5 节）。
//! SQLite 的 `user_version` 记着库现在是第几版，启动时把还没执行过的脚本按顺序执行完，
//! 全程在一个事务里，任何一步出错整个库都不会被改动。

use rusqlite::Connection;

use crate::error::StorageError;

/// 全部迁移脚本，按版本从小到大排列。
pub const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../migrations/001_init.sql")),
    (2, include_str!("../migrations/002_employee_photo.sql")),
    (3, include_str!("../migrations/003_review_fixes.sql")),
    (4, include_str!("../migrations/004_payroll.sql")),
    (5, include_str!("../migrations/005_social.sql")),
];

/// 本程序支持的最新结构版本。
pub fn latest_version() -> i64 {
    MIGRATIONS.last().map_or(0, |(version, _)| *version)
}

/// 库现在的结构版本（还没建表的空库是 0）。
pub fn current_version(conn: &Connection) -> Result<i64, StorageError> {
    let version = conn.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?;
    Ok(version)
}

/// 比 `current` 新的那些脚本。
pub fn pending(current: i64) -> impl Iterator<Item = &'static (i64, &'static str)> {
    MIGRATIONS
        .iter()
        .filter(move |(version, _)| *version > current)
}

/// 执行还没执行过的迁移，返回这次执行了的版本号。
///
/// 库的版本比本程序新时不动它，直接报错：用旧程序打开新库可能把数据弄坏。
pub fn apply(conn: &mut Connection) -> Result<Vec<i64>, StorageError> {
    let current = current_version(conn)?;
    if current > latest_version() {
        return Err(StorageError::NewerSchema(current));
    }
    let todo: Vec<(i64, &str)> = pending(current).cloned().collect();
    if todo.is_empty() {
        return Ok(Vec::new());
    }
    let tx = conn.transaction()?;
    let mut done = Vec::with_capacity(todo.len());
    for (version, sql) in todo {
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", version)?;
        done.push(version);
    }
    tx.commit()?;
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_strictly_increase_from_one() {
        assert_eq!(MIGRATIONS[0].0, 1, "第一个脚本从版本 1 开始");
        for pair in MIGRATIONS.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "版本 {} 和 {} 没有从小到大排列",
                pair[0].0,
                pair[1].0
            );
        }
        assert_eq!(latest_version(), i64::try_from(MIGRATIONS.len()).unwrap());
    }

    #[test]
    fn an_empty_database_is_brought_up_to_date_in_one_go() {
        let mut conn = Connection::open_in_memory().expect("内存库");
        assert_eq!(current_version(&conn).unwrap(), 0);
        let done = apply(&mut conn).unwrap();
        assert_eq!(done.first(), Some(&1), "第一个脚本建基础表");
        assert_eq!(done.len(), MIGRATIONS.len(), "空库一次升到最新");
        assert_eq!(current_version(&conn).unwrap(), latest_version());
        // 再执行一次没有事情可做
        assert_eq!(apply(&mut conn).unwrap(), Vec::<i64>::new());
    }

    #[test]
    fn a_newer_database_is_left_alone() {
        let mut conn = Connection::open_in_memory().expect("内存库");
        apply(&mut conn).expect("建表");
        conn.pragma_update(None, "user_version", latest_version() + 1)
            .expect("假装是更新的程序建的");
        let error = apply(&mut conn).expect_err("不能用旧程序打开新库");
        assert!(matches!(error, StorageError::NewerSchema(_)));
    }

    #[test]
    fn the_transition_table_literals_in_migration_003_match_the_domain() {
        // 迁移靠逐字比对识别"没改过的旧默认值"，两段 JSON 必须和领域层的常量一字不差
        let sql = &MIGRATIONS[2].1;
        assert!(
            sql.contains(hr_domain::params::PREVIOUS_STATUS_FLOW_JSON),
            "迁移 003 里的旧默认流转表和 hr-domain 不一致"
        );
        assert!(
            sql.contains(hr_domain::params::STATUS_FLOW_JSON),
            "迁移 003 里的新默认流转表和 hr-domain 不一致"
        );
    }
}
