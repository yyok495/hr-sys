//! 备份文件的管理：起名、列表、按份数轮转。
//!
//! 备份本身就是数据库文件的完整副本，放在数据目录的 `backups` 文件夹里（或参数指定的目录）。
//! 文件名前面的一段说明它是怎么来的；只有程序自己生成的备份会按保留份数轮转，
//! 使用者手动做的备份不会被程序删掉。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::error::StorageError;

/// 以前每次启动时自动做的备份。程序已经不再每次启动都备份（使用者 2026-12-19 要求改成退出时询问），
/// 但旧数据目录里还有这类文件，列目录时要认得。
pub const PREFIX_AUTO: &str = "auto-";
/// 退出程序时，使用者同意后做的备份。
pub const PREFIX_EXIT: &str = "exit-";
/// 执行数据库迁移之前的备份。
pub const PREFIX_PRE_MIGRATE: &str = "pre-migrate-";
/// 使用者在界面上手动做的备份。
pub const PREFIX_MANUAL: &str = "manual-";
/// 恢复之前给当时的数据做的备份。
pub const PREFIX_BEFORE_RESTORE: &str = "before-restore-";
/// 导入之前给当时的数据做的备份（一次写入很多人，出错了要能回到之前）。
pub const PREFIX_BEFORE_IMPORT: &str = "before-import-";
/// 合并字典取值之前给当时的数据做的备份（会改写很多记录的引用）。
pub const PREFIX_BEFORE_MERGE: &str = "before-merge-";

/// 备份文件的扩展名。
pub const EXTENSION: &str = "db";

/// 备份是怎么来的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    /// 程序自己做的（退出时、迁移前、恢复前），会按保留份数轮转。
    System,
    /// 使用者手动做的，不会被程序删掉。
    Manual,
}

/// `backups` 文件夹里的一个备份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFile {
    pub path: PathBuf,
    /// 不带路径的文件名。
    pub name: String,
    pub size: u64,
    pub kind: BackupKind,
}

/// 备份文件名：`前缀 + YYYYMMDD-HHMMSS.db`，时间取自 `YYYY-MM-DD HH:MM:SS` 形式的时间文字。
pub fn file_name(prefix: &str, at: &str) -> String {
    let digits: Vec<char> = at
        .chars()
        .filter(|ch| ch.is_ascii_digit())
        .take(14)
        .collect();
    if digits.len() < 14 {
        return format!("{prefix}unknown-time.{EXTENSION}");
    }
    let date: String = digits[..8].iter().collect();
    let time: String = digits[8..].iter().collect();
    format!("{prefix}{date}-{time}.{EXTENSION}")
}

/// 备份文件的完整路径；同一秒里已经有一份同名备份时在后面加序号，不覆盖它。
pub fn unique_path(dir: &Path, file_name: &str) -> PathBuf {
    let first = dir.join(file_name);
    if !first.exists() {
        return first;
    }
    let stem = file_name.trim_end_matches(&format!(".{EXTENSION}"));
    (2..)
        .map(|serial| dir.join(format!("{stem}-{serial}.{EXTENSION}")))
        .find(|candidate| !candidate.exists())
        .unwrap_or(first)
}

/// 列出目录里的备份，新的在前。不是备份的文件不列。
pub fn list(dir: &Path) -> Result<Vec<BackupFile>, StorageError> {
    let mut files = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        // 还没做过备份时目录不存在，当作没有备份
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(files),
        Err(err) => return Err(StorageError::io(dir, err)),
    };
    for entry in entries {
        let entry = entry.map_err(|err| StorageError::io(dir, err))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(kind) = kind_of(&name) else {
            continue;
        };
        let size = entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        files.push(BackupFile {
            path,
            name,
            size,
            kind,
        });
    }
    // 按文件名里的时间排，新的在前。不能直接按文件名排：文件名开头是类型（manual-、exit-……），
    // 那样是先按类型再按时间，"手动备份"永远排在最上面，看不出哪一份最新
    files.sort_by_key(|file| std::cmp::Reverse(when(&file.name)));
    Ok(files)
}

/// 文件名里的时间，以及同一秒里第几份：`exit-20261219-090507-2.db` → (`20261219090507`, 2)。
/// 认不出时间时时间是空串（排在最后）。
fn when(name: &str) -> (String, u32) {
    let digits: Vec<char> = name.chars().filter(|ch| ch.is_ascii_digit()).collect();
    let stamp: String = digits.iter().take(14).collect();
    let serial: String = digits.iter().skip(14).collect();
    (stamp, serial.parse().unwrap_or(0))
}

/// 文件名像哪一种备份；都不是时返回 `None`。
fn kind_of(name: &str) -> Option<BackupKind> {
    let is_backup = name.ends_with(&format!(".{EXTENSION}"))
        && [
            PREFIX_AUTO,
            PREFIX_EXIT,
            PREFIX_PRE_MIGRATE,
            PREFIX_MANUAL,
            PREFIX_BEFORE_RESTORE,
            PREFIX_BEFORE_IMPORT,
            PREFIX_BEFORE_MERGE,
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix));
    if !is_backup {
        return None;
    }
    Some(if name.starts_with(PREFIX_MANUAL) {
        BackupKind::Manual
    } else {
        BackupKind::System
    })
}

/// 按保留份数轮转：程序自己做的备份超过 `keep` 份时，删掉最旧的，返回删掉的文件。
///
/// `keep` 是 0 表示不限制。手动做的备份不参与计数，也不会被删。
pub fn prune(dir: &Path, keep: usize) -> Result<Vec<PathBuf>, StorageError> {
    if keep == 0 {
        return Ok(Vec::new());
    }
    let mut removed = Vec::new();
    let system_backups: Vec<BackupFile> = list(dir)?
        .into_iter()
        .filter(|file| file.kind == BackupKind::System)
        .collect();
    let stale = system_backups.len().saturating_sub(keep);
    // 列表新的在前，要删的是排在最后的那些
    for file in system_backups.into_iter().rev().take(stale) {
        fs::remove_file(&file.path).map_err(|err| StorageError::io(&file.path, err))?;
        removed.push(file.path);
    }
    Ok(removed)
}

/// 文件的修改时间；取不到时按最早的时间算。
pub fn modified(path: &Path) -> SystemTime {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "hr_sys_backup_unit_{}_{}",
                std::process::id(),
                tag
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("建临时目录");
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn touch(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, b"backup").expect("写测试文件");
        path
    }

    #[test]
    fn file_names_carry_the_time_to_the_second() {
        assert_eq!(
            file_name(PREFIX_AUTO, "2026-12-19 09:05:07"),
            "auto-20261219-090507.db"
        );
        assert_eq!(
            file_name(PREFIX_PRE_MIGRATE, "2026-12-19 09:05:07"),
            "pre-migrate-20261219-090507.db"
        );
        assert_eq!(
            file_name(PREFIX_EXIT, "2026-12-19 09:05:07"),
            "exit-20261219-090507.db"
        );
        assert_eq!(
            file_name(PREFIX_MANUAL, "时间不详"),
            "manual-unknown-time.db"
        );
    }

    #[test]
    fn a_second_backup_in_the_same_second_does_not_overwrite_the_first() {
        let root = TempDir::new("unique");
        let name = file_name(PREFIX_MANUAL, "2026-12-19 09:05:07");
        assert_eq!(unique_path(&root.0, &name), root.0.join(&name));
        touch(&root.0, &name);
        assert_eq!(
            unique_path(&root.0, &name),
            root.0.join("manual-20261219-090507-2.db")
        );
    }

    #[test]
    fn listing_shows_newest_first_and_skips_other_files() {
        let root = TempDir::new("list");
        touch(&root.0, "auto-20261201-080000.db");
        touch(&root.0, "manual-20261203-080000.db");
        touch(&root.0, "auto-20261219-080000.db");
        // 以前每次启动留备份时，同一秒里的第二份带序号；它比不带序号的那份晚，不能排到前面去
        touch(&root.0, "auto-20261219-080000-2.db");
        touch(&root.0, "exit-20261218-180000.db");
        touch(&root.0, "notes.txt");
        touch(&root.0, "hr_data.db");
        let files: Vec<(String, BackupKind)> = list(&root.0)
            .expect("列目录")
            .into_iter()
            .map(|file| (file.name, file.kind))
            .collect();
        // 按时间排，手动备份不会因为文件名靠前就永远排在最上面
        assert_eq!(
            files,
            [
                ("auto-20261219-080000-2.db".to_string(), BackupKind::System),
                ("auto-20261219-080000.db".to_string(), BackupKind::System),
                ("exit-20261218-180000.db".to_string(), BackupKind::System),
                ("manual-20261203-080000.db".to_string(), BackupKind::Manual),
                ("auto-20261201-080000.db".to_string(), BackupKind::System),
            ]
        );
        // 目录不存在当作没有备份，不报错
        assert!(list(&root.0.join("missing")).expect("没有目录").is_empty());
    }

    #[test]
    fn pruning_removes_the_oldest_system_backups_only() {
        let root = TempDir::new("prune");
        let manual_old = touch(&root.0, "manual-20260101-000000.db");
        let oldest = touch(&root.0, "auto-20260102-000000.db");
        touch(&root.0, "exit-20260103-000000.db");
        touch(&root.0, "pre-migrate-20260104-000000.db");
        let removed = prune(&root.0, 2).expect("轮转");
        assert_eq!(removed, vec![oldest]);
        assert!(manual_old.exists(), "手动备份再旧也不删");
        // 份数是 0 表示不限制
        touch(&root.0, "exit-20260105-000000.db");
        assert!(prune(&root.0, 0).expect("不限制").is_empty());
        assert_eq!(list(&root.0).expect("列目录").len(), 4);
    }
}
