//! 服务层的错误类型：把存储层、领域层的错误汇成一种，界面统一转成中文提示。

use hr_domain::DomainError;
use hr_storage::StorageError;
use thiserror::Error;

/// 用例没有完成的原因。
#[derive(Debug, Error)]
pub enum AppError {
    /// 存储层的问题（数据库、文件）。
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// 一条业务规则没有满足。
    #[error(transparent)]
    Domain(#[from] DomainError),
    /// 多个字段的问题：界面按字段名就地提示；作为一句话显示时是第一条问题。
    #[error(transparent)]
    Issues(#[from] hr_domain::Issues),
    /// 其他情况，直接给使用者看的一句话。
    #[error("{0}")]
    Message(String),
}

impl From<rusqlite::Error> for AppError {
    fn from(error: rusqlite::Error) -> Self {
        AppError::Storage(error.into())
    }
}

impl AppError {
    /// 一句给使用者看的话。
    pub fn message(text: impl Into<String>) -> Self {
        AppError::Message(text.into())
    }

    /// 存储层报的"记录不存在"。
    pub fn is_not_found(&self) -> bool {
        matches!(self, AppError::Storage(StorageError::NotFound(_)))
    }
}
