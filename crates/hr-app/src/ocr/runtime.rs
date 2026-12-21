//! 识别功能要用的运行库和模型：都编在程序里，第一次识别时把运行库释放到本机再加载。
//!
//! 为什么不把 dll 和模型放在 exe 旁边：发版只有一个 exe，少带一个文件识别就悄悄不能用。
//! 释放到本机之后，使用者不用知道有这些文件；模型直接从内存加载，不产生任何文件。
//! 文件的来源、版本和许可见仓库 `assets/ocr/README.md`。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::error::AppError;

/// 释放出来的运行库文件名。带上版本号：程序以后换了运行库的版本，也不会和正在被使用的旧文件撞名。
pub const RUNTIME_FILE_NAME: &str = "onnxruntime-1.22.1.dll";

const RUNTIME: &[u8] = include_bytes!("../../../../assets/ocr/onnxruntime.dll");
/// 检测模型：找出图上哪里有字。
pub(super) const DET_MODEL: &[u8] =
    include_bytes!("../../../../assets/ocr/ch_PP-OCRv5_det_mobile.onnx");
/// 识别模型：一块里写的是什么。文件里自带字符表。
pub(super) const REC_MODEL: &[u8] =
    include_bytes!("../../../../assets/ocr/ch_PP-OCRv5_rec_mobile.onnx");

/// 运行库加载结果的一次性登记（成功，或失败的说明）。一个进程只能加载一次，先加载的说了算。
static LOADED: OnceLock<Result<(), String>> = OnceLock::new();

/// 运行库的存放目录：`%LOCALAPPDATA%\HR_SYS\ocr`；取不到这个环境变量时退到系统临时目录。
///
/// 数据文件所在的目录不做这个用途：它可能被拷走、被备份，不该混进程序自己的二进制文件。
pub fn runtime_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("HR_SYS")
        .join("ocr")
}

/// 把内嵌的运行库写到 `dir` 下；那里已经有大小一致的文件就不再写。返回文件的路径。
///
/// 先写成临时文件、写完再改名：写到一半断电或被安全软件拦住，不会留下半个文件被下一次当成完整的。
pub fn ensure_runtime_file(dir: &Path) -> Result<PathBuf, AppError> {
    let target = dir.join(RUNTIME_FILE_NAME);
    if file_is_complete(&target) {
        return Ok(target);
    }
    std::fs::create_dir_all(dir).map_err(|error| {
        AppError::message(format!(
            "识别组件释放失败：建不了目录 {}（{error}）",
            dir.display()
        ))
    })?;
    let partial = dir.join(format!("{RUNTIME_FILE_NAME}.{}.tmp", std::process::id()));
    std::fs::write(&partial, RUNTIME).map_err(|error| {
        AppError::message(format!(
            "识别组件释放失败：写不了 {}（{error}）",
            partial.display()
        ))
    })?;
    // 改名失败而目标已经完整（比如另一个进程抢先写完了、或正被使用着）：照样算成功
    if let Err(error) = std::fs::rename(&partial, &target)
        && !file_is_complete(&target)
    {
        let _ = std::fs::remove_file(&partial);
        return Err(AppError::message(format!(
            "识别组件释放失败：放不到 {}（{error}）",
            target.display()
        )));
    }
    Ok(target)
}

/// `path` 是不是一份完整的运行库（存在、且大小和内嵌的一致）。
fn file_is_complete(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|info| info.len() == RUNTIME.len() as u64)
}

/// 按路径加载运行库，并关掉它的遥测（识别要完全离线）。一个进程只加载一次；
/// 之后再调用（不管给什么路径）都不再动。
pub fn load_runtime(path: &Path) -> Result<(), AppError> {
    let outcome = LOADED.get_or_init(|| {
        ort::init_from(path.to_string_lossy().into_owned())
            .with_telemetry(false)
            .commit()
            .map(|_| ())
            .map_err(|error| format!("识别组件（{RUNTIME_FILE_NAME}）加载失败：{error}"))
    });
    outcome.clone().map_err(AppError::message)
}

/// 正式运行时的入口：释放到本机，再加载。
pub fn init_runtime() -> Result<(), AppError> {
    if !is_loaded() {
        load_runtime(&ensure_runtime_file(&runtime_dir())?)?;
    }
    Ok(())
}

/// 运行库是不是已经加载好。没加载就建识别会话，`ort` 会去随便找一个同名的 dll，所以要先问一句。
pub(super) fn is_loaded() -> bool {
    LOADED.get().is_some_and(Result::is_ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 释放出来的文件和内嵌的一致；已经有完整文件时不再重写。
    #[test]
    fn the_runtime_is_extracted_once_into_the_given_directory() {
        let dir = std::env::temp_dir().join(format!("hr_sys_ocr_runtime_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = ensure_runtime_file(&dir).expect("释放运行库");
        assert_eq!(first, dir.join(RUNTIME_FILE_NAME));
        let written = std::fs::read(&first).expect("读回");
        assert!(written == RUNTIME, "释放出来的文件应与内嵌的一致");
        // 第二次：改一下目标文件再调用，它应当被当成不完整而重写
        std::fs::write(&first, b"broken").expect("弄坏文件");
        let again = ensure_runtime_file(&dir).expect("再次释放");
        assert_eq!(again, first);
        assert!(
            std::fs::read(&again).expect("读回") == RUNTIME,
            "坏文件应被换成完整的"
        );
        std::fs::remove_dir_all(&dir).expect("清理");
    }
}
