//! 领域层的错误：文字直接可以给使用者看。

use thiserror::Error;

/// 一条规则不满足时的提示。
///
/// `field` 是出问题的项目（字段名或规则名），界面据此把提示放到对应的输入框旁；
/// 没有具体字段时为空。`message` 说清"哪一项、为什么、怎么改"。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct DomainError {
    /// 出问题的字段或规则名，例如 `name`、`id_number`、`contract`。
    pub field: Option<&'static str>,
    /// 给使用者看的说明。
    pub message: String,
}

impl DomainError {
    /// 出问题的字段是 `field` 的错误。
    pub fn new(field: &'static str, message: impl Into<String>) -> Self {
        Self {
            field: Some(field),
            message: message.into(),
        }
    }

    /// 不针对某个字段的错误。
    pub fn general(message: impl Into<String>) -> Self {
        Self {
            field: None,
            message: message.into(),
        }
    }

    /// 带上"第几行"这类前缀，导入校验时用。
    pub fn prefixed(self, prefix: impl std::fmt::Display) -> Self {
        Self {
            field: self.field,
            message: format!("{prefix}：{}", self.message),
        }
    }
}

/// 一次校验的结果：错误必须解决，提醒可以带着继续。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Issues {
    /// 必须解决才能保存或导入的问题。
    pub errors: Vec<DomainError>,
    /// 提请使用者留意、但可以继续的问题。
    pub warnings: Vec<DomainError>,
}

impl Issues {
    /// 空的结果。
    pub fn new() -> Self {
        Self::default()
    }

    /// 记一条错误。
    pub fn error(&mut self, field: &'static str, message: impl Into<String>) {
        self.errors.push(DomainError::new(field, message));
    }

    /// 记一条提醒。
    pub fn warn(&mut self, field: &'static str, message: impl Into<String>) {
        self.warnings.push(DomainError::new(field, message));
    }

    /// 把另一份结果并进来。
    pub fn extend(&mut self, other: Issues) {
        self.errors.extend(other.errors);
        self.warnings.extend(other.warnings);
    }

    /// 有错误时给出这份结果，否则是 `None`。
    pub fn check(self) -> Option<Self> {
        if self.errors.is_empty() && self.warnings.is_empty() {
            return None;
        }
        Some(self)
    }

    /// 有没有必须解决的问题（只有提醒不算）。
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    /// 第一条错误的字段名；没有错误时是 `None`。
    pub fn first_field(&self) -> Option<&'static str> {
        self.errors.iter().find_map(|error| error.field)
    }
}

/// 给使用者看的一句话：第一条错误（还有别的错误时带上"等 N 项"），没有错误时是第一条提醒。
impl std::fmt::Display for Issues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (first, total) = match (self.errors.first(), self.warnings.first()) {
            (Some(error), _) => (error, self.errors.len()),
            (None, Some(warning)) => (warning, self.warnings.len()),
            (None, None) => return write!(f, "填写的内容有问题"),
        };
        write!(f, "{first}")?;
        if total > 1 {
            write!(f, "（等 {total} 项）")?;
        }
        Ok(())
    }
}

impl std::error::Error for Issues {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issues_display_the_first_problem_and_count_the_rest() {
        let mut issues = Issues::new();
        issues.error("name", "请填写姓名");
        issues.error("id_number", "身份证号不对");
        assert_eq!(issues.to_string(), "请填写姓名（等 2 项）");
        assert_eq!(issues.first_field(), Some("name"));

        let mut warnings = Issues::new();
        warnings.warn("contact", "紧急联系人没有填关系");
        assert_eq!(warnings.to_string(), "紧急联系人没有填关系");
        assert_eq!(warnings.first_field(), None);

        assert!(Issues::new().check().is_none());
    }
}
