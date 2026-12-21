//! 在岗状态之间的流转：哪些变动允许办、办的时候登记成哪一种变动。
//!
//! 流转表存在系统参数里，使用者可以改。默认的那张有两处来源：2026-12-19 使用者确认的部分
//! （未入职→在岗；在岗→内退、待岗、离职；待岗→在岗（复岗）、离职；内退→离职），
//! 以及 2026-12-20 终端用户评审后使用者 2026-12-21 定的两项：退休是独立状态（在岗、待岗、内退→退休），
//! 离职和退休的人可以复职（离职、退休→在岗）。

use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::model::codes;

/// 一条允许的流转。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    /// 变动前状态的编码（数据字典「在岗状态」）。
    pub from: String,
    /// 变动后状态的编码。
    pub to: String,
    /// 这种变动可以登记成哪些变动类型（数据字典「变动类型」的编码）。
    pub change_types: Vec<String>,
}

fn transition(from: &str, to: &str, change_types: &[&str]) -> Transition {
    Transition {
        from: from.to_string(),
        to: to.to_string(),
        change_types: change_types.iter().map(|kind| kind.to_string()).collect(),
    }
}

/// 默认的流转表。
pub fn default_transitions() -> Vec<Transition> {
    use codes::change_type as change;
    use codes::status;
    vec![
        transition(status::NOT_JOINED, status::ON_DUTY, &[change::ONBOARD]),
        transition(
            status::ON_DUTY,
            status::EARLY_RETIRED,
            &[change::EARLY_RETIRE],
        ),
        transition(status::ON_DUTY, status::STANDBY, &[change::STANDBY]),
        transition(status::ON_DUTY, status::LEFT, &[change::LEAVE]),
        transition(status::ON_DUTY, status::RETIRED, &[change::RETIRE]),
        transition(status::STANDBY, status::ON_DUTY, &[change::RESUME]),
        transition(status::STANDBY, status::LEFT, &[change::LEAVE]),
        transition(status::STANDBY, status::RETIRED, &[change::RETIRE]),
        transition(status::EARLY_RETIRED, status::LEFT, &[change::LEAVE]),
        transition(status::EARLY_RETIRED, status::RETIRED, &[change::RETIRE]),
        transition(status::LEFT, status::ON_DUTY, &[change::REHIRE]),
        transition(status::RETIRED, status::ON_DUTY, &[change::REHIRE]),
    ]
}

/// 升级前的默认流转表（退休还并入"离职"的那一版）。迁移脚本用它判断库里的流转表是不是没改过。
pub fn previous_transitions() -> Vec<Transition> {
    use codes::change_type as change;
    use codes::status;
    vec![
        transition(status::NOT_JOINED, status::ON_DUTY, &[change::ONBOARD]),
        transition(
            status::ON_DUTY,
            status::EARLY_RETIRED,
            &[change::EARLY_RETIRE],
        ),
        transition(status::ON_DUTY, status::STANDBY, &[change::STANDBY]),
        transition(
            status::ON_DUTY,
            status::LEFT,
            &[change::LEAVE, change::RETIRE],
        ),
        transition(status::STANDBY, status::ON_DUTY, &[change::RESUME]),
        transition(
            status::STANDBY,
            status::LEFT,
            &[change::LEAVE, change::RETIRE],
        ),
        transition(
            status::EARLY_RETIRED,
            status::LEFT,
            &[change::RETIRE, change::LEAVE],
        ),
    ]
}

/// 一张流转表。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransitionTable {
    transitions: Vec<Transition>,
}

impl TransitionTable {
    /// 默认的流转表。
    pub fn default_table() -> Self {
        Self::new(default_transitions())
    }

    /// 用给定的流转表；为空时等于什么都不允许。
    pub fn new(transitions: Vec<Transition>) -> Self {
        Self { transitions }
    }

    /// 全部允许的流转。
    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }

    /// 从 `from` 变到 `to` 时可以登记的变动类型；不允许的流转返回 `None`。
    pub fn find(&self, from: &str, to: &str) -> Option<&[String]> {
        self.transitions
            .iter()
            .find(|transition| transition.from == from && transition.to == to)
            .map(|transition| transition.change_types.as_slice())
    }

    /// 办理一次状态变动前检查：流转本身要允许，登记的变动类型要在允许的范围里。
    pub fn check(
        &self,
        from: &str,
        to: &str,
        change_type: Option<&str>,
    ) -> Result<(), DomainError> {
        let Some(allowed) = self.find(from, to) else {
            return Err(DomainError::general(format!(
                "在岗状态不能直接从「{}」变到「{}」；如需办理，请先在系统参数里调整状态流转表",
                status_label(from),
                status_label(to)
            )));
        };
        if let Some(kind) = change_type
            && !allowed.iter().any(|candidate| candidate == kind)
        {
            return Err(DomainError::general(format!(
                "从「{}」变到「{}」不能登记为「{}」，可以登记的是：{}",
                status_label(from),
                status_label(to),
                change_type_label(kind),
                allowed
                    .iter()
                    .map(|kind| change_type_label(kind))
                    .collect::<Vec<_>>()
                    .join("、")
            )));
        }
        Ok(())
    }
}

/// 离职、退休：办理这两种状态时要顺带登记离职信息（离职原因、经济补偿）。
pub fn is_departure(status: &str) -> bool {
    matches!(status, codes::status::LEFT | codes::status::RETIRED)
}

/// 从离职、退休回到在岗：这是复职，要登记本次入职日期。
pub fn is_rehire(from: &str, to: &str) -> bool {
    to == codes::status::ON_DUTY && is_departure(from)
}

/// 状态不变、只调整部门 / 职务 / 职级 / 类别：在职类的状态都可以，已离职、退休和未入职的不行。
pub fn adjustment_allowed(status: &str) -> bool {
    !matches!(
        status,
        codes::status::LEFT | codes::status::RETIRED | codes::status::NOT_JOINED
    )
}

/// 预置取值的名称，提示文字里用。使用者改过名称的，界面层会按字典重新翻译。
pub fn status_label(code: &str) -> &'static str {
    match code {
        codes::status::ON_DUTY => "在岗",
        codes::status::EARLY_RETIRED => "内退",
        codes::status::STANDBY => "待岗",
        codes::status::NOT_JOINED => "未入职",
        codes::status::LEFT => "离职",
        codes::status::RETIRED => "退休",
        _ => "未知状态",
    }
}

/// 预置变动类型的名称。
pub fn change_type_label(code: &str) -> &'static str {
    match code {
        codes::change_type::ONBOARD => "入职",
        codes::change_type::REGULARIZE => "转正",
        codes::change_type::DEPARTMENT_CHANGE => "部门调整",
        codes::change_type::POSITION_CHANGE => "职务调整",
        codes::change_type::GRADE_CHANGE => "职级调整",
        codes::change_type::CATEGORY_CHANGE => "类别调整",
        codes::change_type::EARLY_RETIRE => "内退",
        codes::change_type::STANDBY => "待岗",
        codes::change_type::RESUME => "复岗",
        codes::change_type::LEAVE => "离职",
        codes::change_type::RETIRE => "退休",
        codes::change_type::REHIRE => "复职",
        _ => "未知变动",
    }
}

/// 状态变动之后哪一种变动类型最合适：流转表允许的类型里取第一个。
pub fn preferred_change_type(table: &TransitionTable, from: &str, to: &str) -> Option<String> {
    table
        .find(from, to)
        .and_then(|kinds| kinds.first().cloned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::codes::change_type as change;
    use crate::model::codes::status;

    #[test]
    fn the_default_table_matches_what_the_user_confirmed() {
        let table = TransitionTable::default_table();
        let allowed = [
            (status::NOT_JOINED, status::ON_DUTY),
            (status::ON_DUTY, status::EARLY_RETIRED),
            (status::ON_DUTY, status::STANDBY),
            (status::ON_DUTY, status::LEFT),
            (status::ON_DUTY, status::RETIRED),
            (status::STANDBY, status::ON_DUTY),
            (status::STANDBY, status::LEFT),
            (status::STANDBY, status::RETIRED),
            (status::EARLY_RETIRED, status::LEFT),
            (status::EARLY_RETIRED, status::RETIRED),
            (status::LEFT, status::ON_DUTY),
            (status::RETIRED, status::ON_DUTY),
        ];
        assert_eq!(table.transitions().len(), allowed.len());
        for (from, to) in allowed {
            assert!(table.find(from, to).is_some(), "{from} → {to} 应该允许");
        }
    }

    #[test]
    fn the_previous_table_is_the_one_confirmed_before_retirement_became_its_own_status() {
        // 迁移脚本靠它判断库里的流转表有没有被使用者改过
        let old = previous_transitions();
        assert_eq!(old.len(), 7);
        assert_ne!(old, default_transitions());
        assert_eq!(
            old.iter()
                .find(|row| row.from == status::EARLY_RETIRED && row.to == status::LEFT)
                .map(|row| row.change_types.clone()),
            Some(vec![change::RETIRE.to_string(), change::LEAVE.to_string()])
        );
    }

    #[test]
    fn transitions_outside_the_table_are_rejected_with_a_readable_message() {
        let table = TransitionTable::default_table();
        // 内退不能直接回在岗；未入职不能直接离职、退休；退休、离职之间不能互转；待岗不能内退
        for (from, to) in [
            (status::EARLY_RETIRED, status::ON_DUTY),
            (status::NOT_JOINED, status::LEFT),
            (status::NOT_JOINED, status::RETIRED),
            (status::LEFT, status::RETIRED),
            (status::RETIRED, status::LEFT),
            (status::STANDBY, status::EARLY_RETIRED),
        ] {
            let error = table.check(from, to, None).expect_err("不应允许");
            assert!(error.message.contains("状态流转表"), "{}", error.message);
        }
        assert!(
            table
                .check(status::ON_DUTY, status::STANDBY, Some(change::STANDBY))
                .is_ok()
        );
    }

    #[test]
    fn the_change_type_must_fit_the_transition() {
        let table = TransitionTable::default_table();
        // 退休、离职各有自己的目标状态，变动类型不能再互换
        assert!(
            table
                .check(status::ON_DUTY, status::RETIRED, Some(change::RETIRE))
                .is_ok()
        );
        assert!(
            table
                .check(status::ON_DUTY, status::LEFT, Some(change::LEAVE))
                .is_ok()
        );
        // 退休、离职各有自己的目标状态，变动类型不能再互换
        let misplaced = table
            .check(status::ON_DUTY, status::RETIRED, Some(change::LEAVE))
            .expect_err("办到退休不能登记成离职");
        assert!(
            misplaced.message.contains("不能登记为「离职」"),
            "{}",
            misplaced.message
        );
        assert!(
            misplaced.message.contains("可以登记的是：退休"),
            "{}",
            misplaced.message
        );
        let swapped = table
            .check(status::ON_DUTY, status::LEFT, Some(change::RETIRE))
            .expect_err("办到离职不能登记成退休");
        assert!(
            swapped.message.contains("可以登记的是：离职"),
            "{}",
            swapped.message
        );
        let onboard = table
            .check(status::ON_DUTY, status::LEFT, Some(change::ONBOARD))
            .expect_err("离职不能登记成入职");
        assert!(onboard.message.contains("入职"), "{}", onboard.message);
        assert!(onboard.message.contains("离职"), "{}", onboard.message);
        // 复职只能登记成"复职"
        let error = table
            .check(status::LEFT, status::ON_DUTY, Some(change::ONBOARD))
            .expect_err("复职不是入职");
        assert!(error.message.contains("复职"), "{}", error.message);
        assert!(is_rehire(status::LEFT, status::ON_DUTY));
        assert!(is_rehire(status::RETIRED, status::ON_DUTY));
        assert!(!is_rehire(status::STANDBY, status::ON_DUTY));
        assert!(is_departure(status::LEFT) && is_departure(status::RETIRED));
        assert!(!is_departure(status::EARLY_RETIRED));
    }

    #[test]
    fn adjustments_are_allowed_unless_the_person_has_left_retired_or_not_joined() {
        assert!(adjustment_allowed(status::ON_DUTY));
        assert!(adjustment_allowed(status::STANDBY));
        assert!(adjustment_allowed(status::EARLY_RETIRED));
        assert!(!adjustment_allowed(status::LEFT));
        assert!(!adjustment_allowed(status::RETIRED));
        assert!(!adjustment_allowed(status::NOT_JOINED));
    }

    #[test]
    fn a_table_can_be_replaced_and_serialized() {
        let table = TransitionTable::new(vec![transition("a", "b", &["x"])]);
        assert_eq!(table.find("a", "b"), Some(&["x".to_string()][..]));
        assert!(table.find("b", "a").is_none());
        assert!(
            TransitionTable::default().find("a", "b").is_none(),
            "空表什么都不允许"
        );
        assert_eq!(
            preferred_change_type(
                &TransitionTable::default_table(),
                status::STANDBY,
                status::ON_DUTY
            ),
            Some(change::RESUME.to_string())
        );
        assert_eq!(
            preferred_change_type(
                &TransitionTable::default_table(),
                status::LEFT,
                status::ON_DUTY
            ),
            Some(change::REHIRE.to_string())
        );
        let json = serde_json::to_string(&default_transitions()).expect("流转表能转成 JSON");
        let back: Vec<Transition> = serde_json::from_str(&json).expect("也能读回来");
        assert_eq!(back, default_transitions());
    }
}
