//! 数据文件放在哪里（使用者 2026-12-19 确认）：程序旁边的 `data` 文件夹；
//! 那个位置写不进去时（例如程序装在只读目录），改用系统给应用数据准备的目录 `%LOCALAPPDATA%\HR_SYS`。
//!
//! 环境变量 `HR_SYS_DATA_DIR` 可以指定别的目录。开发、测试和截图运行必须用它指到临时目录，
//! 免得把编造的数据写进真实的数据位置。

use std::path::{Path, PathBuf};

use crate::error::StorageError;

/// 程序旁边的数据文件夹名。
pub const DATA_FOLDER: &str = "data";
/// 回退目录里本程序文件夹的名字。
pub const APP_FOLDER: &str = "HR_SYS";
/// 指定数据目录的环境变量。
pub const OVERRIDE_ENV: &str = "HR_SYS_DATA_DIR";
/// 数据库文件名。
pub const DB_FILE: &str = "hr_data.db";
/// 数据目录下放备份的文件夹名。
pub const BACKUP_FOLDER: &str = "backups";

/// 决定出来的数据目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataLocation {
    pub dir: PathBuf,
    /// 程序旁边的 `data` 写不进去，改用了 `%LOCALAPPDATA%\HR_SYS`。
    pub fell_back: bool,
}

/// 按当前进程的环境决定数据目录。
pub fn from_environment() -> Result<DataLocation, StorageError> {
    let override_dir = std::env::var_os(OVERRIDE_ENV).map(PathBuf::from);
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    resolve(override_dir, exe_dir, local_app_data)
}

/// 数据目录的决定规则：环境变量优先，其次程序旁边的 `data`，最后 `%LOCALAPPDATA%\HR_SYS`。
///
/// 三个候选都写不进去时返回错误，不悄悄换到别的地方。
pub fn resolve(
    override_dir: Option<PathBuf>,
    exe_dir: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
) -> Result<DataLocation, StorageError> {
    if let Some(dir) = override_dir {
        return match ensure_writable(&dir) {
            true => Ok(DataLocation {
                dir,
                fell_back: false,
            }),
            false => Err(StorageError::NoDataDir(dir.display().to_string())),
        };
    }
    if let Some(dir) = exe_dir.map(|exe| exe.join(DATA_FOLDER))
        && ensure_writable(&dir)
    {
        return Ok(DataLocation {
            dir,
            fell_back: false,
        });
    }
    if let Some(dir) = local_app_data.map(|local| local.join(APP_FOLDER))
        && ensure_writable(&dir)
    {
        return Ok(DataLocation {
            dir,
            fell_back: true,
        });
    }
    Err(StorageError::NoDataDir(
        "程序所在的目录和 %LOCALAPPDATA% 都写不进去".to_string(),
    ))
}

/// 建好目录，并确认在里面能建文件：写一个空的探测文件，写完就删掉它。
pub fn ensure_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".write-probe-{}", std::process::id()));
    let writable = std::fs::File::create(&probe).is_ok();
    if writable {
        // 只删自己刚建的那个空文件
        let _ = std::fs::remove_file(&probe);
    }
    writable
}

/// 备份目录：参数里设了就用设的，否则是数据目录下的 `backups`。
pub fn backup_dir(configured: Option<&Path>, data_dir: &Path) -> PathBuf {
    configured.map_or_else(|| data_dir.join(BACKUP_FOLDER), Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试专用的临时目录，测完整个删掉。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "hr_sys_storage_unit_{}_{}",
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

    fn unusable(root: &Path, tag: &str) -> PathBuf {
        // 用一个普通文件当"目录"，建不出子目录，模拟写不进去的位置
        let file = root.join(format!("{tag}.file"));
        std::fs::write(&file, b"not a directory").expect("建占位文件");
        file
    }

    #[test]
    fn the_override_wins_and_must_be_writable() {
        let root = TempDir::new("override");
        let wanted = root.0.join("elsewhere");
        let found = resolve(
            Some(wanted.clone()),
            Some(root.0.clone()),
            Some(root.0.join("local")),
        )
        .expect("有可用的目录");
        assert_eq!(found.dir, wanted);
        assert!(!found.fell_back, "指定了目录就不算回退");
        let blocked = unusable(&root.0, "blocked");
        let error = resolve(Some(blocked.join("data")), None, None)
            .expect_err("指定了却写不进去时要报错，不能悄悄换地方");
        assert!(matches!(error, StorageError::NoDataDir(_)));
    }

    #[test]
    fn data_next_to_the_program_is_the_first_choice() {
        let root = TempDir::new("next_to_exe");
        let exe_dir = root.0.join("bin");
        std::fs::create_dir_all(&exe_dir).expect("建目录");
        let found =
            resolve(None, Some(exe_dir.clone()), Some(root.0.join("local"))).expect("有可用的目录");
        assert_eq!(found.dir, exe_dir.join(DATA_FOLDER));
        assert!(!found.fell_back);
        assert!(found.dir.is_dir(), "目录已经建好");
    }

    #[test]
    fn it_falls_back_to_local_app_data_when_the_program_folder_is_read_only() {
        let root = TempDir::new("fallback");
        let exe_dir = unusable(&root.0, "exe");
        let local = root.0.join("local");
        let found =
            resolve(None, Some(exe_dir.clone()), Some(local.clone())).expect("有可用的目录");
        assert_eq!(found.dir, local.join(APP_FOLDER));
        assert!(found.fell_back, "界面要据此提示使用者数据换地方了");
        // 两处都不行就报错
        let other = unusable(&root.0, "local");
        let error = resolve(None, Some(exe_dir), Some(other)).expect_err("没有可用目录");
        assert!(matches!(error, StorageError::NoDataDir(_)));
    }

    #[test]
    fn backup_dir_defaults_to_a_folder_inside_the_data_dir() {
        let data = Path::new("X:/hr/data");
        assert_eq!(backup_dir(None, data), data.join(BACKUP_FOLDER));
        assert_eq!(
            backup_dir(Some(Path::new("X:/backups")), data),
            PathBuf::from("X:/backups")
        );
    }

    #[test]
    fn the_probe_file_is_cleaned_up() {
        let root = TempDir::new("probe");
        assert!(ensure_writable(&root.0));
        let left: Vec<_> = std::fs::read_dir(&root.0)
            .expect("读目录")
            .map(|entry| entry.expect("目录项").file_name())
            .collect();
        assert!(left.is_empty(), "探测文件不该留下：{left:?}");
    }
}
