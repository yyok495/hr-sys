//! 存储层的错误类型。界面拿到后按类型转成给使用者看的中文提示。

use std::path::PathBuf;

use thiserror::Error;

/// 存储层的错误。
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("数据库操作失败：{0}")]
    Sqlite(#[from] rusqlite::Error),
    /// 读写磁盘上的文件失败。
    #[error("读写文件失败（{path}）：{source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// 按编号去取一条记录，但没有取到（不存在，或者已经作废）。
    #[error("要操作的记录不存在（可能已经被作废）：{0}")]
    NotFound(&'static str),
    /// 程序旁边和系统给应用数据准备的目录都写不进去。
    #[error("找不到可以存放数据文件的目录：{0}")]
    NoDataDir(String),
    /// 数据文件是更新版本的程序建的。
    #[error("数据文件是用更新版本的程序建的（结构版本 {0}），请先升级程序再打开")]
    NewerSchema(i64),
    /// 备份文件没有写成。
    #[error("备份没有做成（{path}）：{source}")]
    Backup {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },
    /// 库里某一段内容和程序预期的不一样（例如存下来的 JSON 读不出来）。
    #[error("数据文件里有读不出来的内容（{0}），请用备份恢复或联系维护人员")]
    Corrupt(&'static str),
    /// 调用方传进来的数据不合理（例如把一个取值合并到它自己）。
    #[error("{0}")]
    Invalid(String),
}

impl StorageError {
    /// 读写文件失败时的错误。
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        StorageError::Io {
            path: path.into(),
            source,
        }
    }

    /// 是不是因为"已经有一条一样的"（工号、身份证号、编码重复）。
    pub fn is_unique_violation(&self) -> bool {
        self.extended_code().is_some_and(|code| {
            code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                || code == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY
        })
    }

    /// 是不是因为"引用了一条不存在的记录"（例如员工填了不存在的部门）。
    pub fn is_foreign_key_violation(&self) -> bool {
        self.extended_code() == Some(rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY)
    }

    /// 底层 SQLite 错误的扩展错误码，其他错误返回 `None`。
    fn extended_code(&self) -> Option<i32> {
        match self {
            StorageError::Sqlite(rusqlite::Error::SqliteFailure(err, _)) => {
                Some(err.extended_code.get())
            }
            _ => None,
        }
    }
}
