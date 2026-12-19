//! 劳动合同：现行合同是哪一份、到期情况、到期提醒、无固定期限的提示。

use jiff::civil::Date;

use crate::dates;
use crate::error::DomainError;
use crate::model::{Contract, codes};

/// 合同到期情况。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expiry {
    /// 还没有登记开始日不晚于今天的合同。
    NotRecorded,
    OpenEnded,
    /// 固定期限合同，`end` 是到期日。
    Fixed {
        end: Date,
    },
    /// 固定期限合同只知道开始日：从离职花名册导入的历史合同只有"首次签订合同时间"。
    EndUnknown,
}

/// 现行合同：开始日不晚于今天的合同里最晚开始的一份。还没开始的不算，作废的不算。
pub fn current_contract(contracts: &[Contract], today: Date) -> Option<&Contract> {
    contracts
        .iter()
        .filter(|contract| !contract.voided && contract.start_date <= today)
        .max_by_key(|contract| (contract.start_date, contract.seq))
}

/// 从今天到 `end` 的天数，当天是 0，过了是负数。
pub fn days_until(end: Date, today: Date) -> i64 {
    dates::days_between(today, end)
}

/// 到期情况。
pub fn expiry(contracts: &[Contract], today: Date) -> Expiry {
    match current_contract(contracts, today) {
        None => Expiry::NotRecorded,
        Some(contract) => match contract.end_date {
            Some(end) => Expiry::Fixed { end },
            None if contract.is_open_ended() => Expiry::OpenEnded,
            None => Expiry::EndUnknown,
        },
    }
}

impl Expiry {
    /// 列表"合同到期"一列显示的文字：到期日、无固定期限或未登记。
    pub fn date_text(self) -> String {
        match self {
            Expiry::NotRecorded => "未登记".to_string(),
            Expiry::OpenEnded => "无固定期限".to_string(),
            Expiry::Fixed { end } => dates::format_day(end),
            Expiry::EndUnknown => "结束日期未登记".to_string(),
        }
    }

    /// 还有几天到期；无固定期限、没登记合同、没登记结束日的没有天数。
    pub fn days_left(self, today: Date) -> Option<i64> {
        match self {
            Expiry::Fixed { end } => Some(days_until(end, today)),
            Expiry::NotRecorded | Expiry::OpenEnded | Expiry::EndUnknown => None,
        }
    }

    /// 提醒里用的说法：还有多久到期，或者已经过期多久。
    pub fn countdown_text(self, today: Date) -> String {
        match self.days_left(today) {
            None => self.date_text(),
            Some(0) => "今天到期".to_string(),
            Some(days) if days > 0 => format!("{days} 天后到期"),
            Some(days) => format!("已到期 {} 天", -days),
        }
    }
}

/// 保存一份合同前检查它的日期：无固定期限不填结束日期，固定期限必须填，结束不能早于开始。
pub fn validate_contract(
    contract_type: &str,
    start: Date,
    end: Option<Date>,
) -> Result<(), DomainError> {
    match (contract_type, end) {
        (codes::contract_type::OPEN_ENDED, Some(_)) => {
            return Err(DomainError::new(
                "contract_end",
                "无固定期限合同没有结束日期，请把结束日期清空",
            ));
        }
        (codes::contract_type::FIXED | codes::contract_type::TASK_BASED, None) => {
            return Err(DomainError::new(
                "contract_end",
                "固定期限合同必须填结束日期；如果是不约定终止日的，请把合同类型改成无固定期限",
            ));
        }
        _ => {}
    }
    if end.is_some_and(|end| end < start) {
        return Err(DomainError::new(
            "contract_end",
            "合同结束日期早于开始日期，请检查这两个日期",
        ));
    }
    Ok(())
}

/// 到期提醒的缓急。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderLevel {
    /// 已经过了到期日还没续签。
    Expired,
    /// 落在最小的那档提前天数以内。
    Urgent,
    /// 落在提前天数的范围里。
    Upcoming,
}

/// 这份到期情况要不要进到期提醒列表，缓急如何。`thresholds` 是系统参数里的提前天数
///（例如 60 和 30）；提前天数没设置时不提醒，但已经到期的固定期限合同一律提醒。
pub fn reminder_level(expiry: Expiry, today: Date, thresholds: &[i64]) -> Option<ReminderLevel> {
    level_of(expiry.days_left(today)?, thresholds)
}

/// 和 [`reminder_level`] 同样的缓急判断，直接按剩余天数算（资格证到期、临近退休用）。
/// 和合同不同，提前天数没设置时连已过期的也不提醒。
pub fn reminder_level_for_days(days_left: i64, thresholds: &[i64]) -> Option<ReminderLevel> {
    if thresholds.is_empty() {
        return None;
    }
    level_of(days_left, thresholds)
}

fn level_of(days_left: i64, thresholds: &[i64]) -> Option<ReminderLevel> {
    if days_left < 0 {
        return Some(ReminderLevel::Expired);
    }
    let nearest = thresholds.iter().min().copied();
    let farthest = thresholds.iter().max().copied()?;
    if days_left > farthest {
        None
    } else if nearest.is_some_and(|nearest| days_left <= nearest) {
        Some(ReminderLevel::Urgent)
    } else {
        Some(ReminderLevel::Upcoming)
    }
}

/// 到现在为止连续签了几次固定期限合同（从最近一次往前数，碰到无固定期限为止）。
pub fn consecutive_fixed_terms(contracts: &[Contract], today: Date) -> usize {
    let mut started: Vec<&Contract> = contracts
        .iter()
        .filter(|contract| !contract.voided && contract.start_date <= today)
        .collect();
    started.sort_by_key(|contract| (contract.start_date, contract.seq));
    started
        .iter()
        .rev()
        .take_while(|contract| !contract.is_open_ended())
        .count()
}

/// 已经连续订立两次固定期限劳动合同（设计方案第 7 节：只提示，不强制）。
pub fn needs_open_ended_hint(contracts: &[Contract], today: Date) -> bool {
    consecutive_fixed_terms(contracts, today) >= 2
}

/// 下一份合同的序号：现有最大序号加 1。
pub fn next_seq(contracts: &[Contract]) -> u32 {
    contracts
        .iter()
        .map(|contract| contract.seq)
        .max()
        .map_or(0, |seq| seq + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::EmployeeId;

    fn date(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("测试日期有效")
    }

    fn contract(seq: u32, start: Date, end: Option<Date>) -> Contract {
        Contract {
            id: crate::model::RecordId(0),
            employee_id: EmployeeId(1),
            seq,
            contract_type: if end.is_none() {
                codes::contract_type::OPEN_ENDED.to_string()
            } else {
                codes::contract_type::FIXED.to_string()
            },
            start_date: start,
            end_date: end,
            voided: false,
        }
    }

    #[test]
    fn the_latest_started_contract_is_the_current_one() {
        let today = date(2026, 12, 18);
        let contracts = vec![
            contract(0, date(2020, 1, 1), Some(date(2022, 12, 31))),
            contract(1, date(2023, 1, 1), Some(date(2027, 1, 31))),
            contract(2, date(2027, 2, 1), Some(date(2032, 1, 31))),
        ];
        assert_eq!(
            current_contract(&contracts, today).unwrap().seq,
            1,
            "还没开始的不算"
        );
        let current = expiry(&contracts, today);
        assert_eq!(
            current,
            Expiry::Fixed {
                end: date(2027, 1, 31)
            }
        );
        assert_eq!(current.days_left(today), Some(44));
        assert_eq!(current.date_text(), "2027-01-31");
        assert_eq!(current.countdown_text(today), "44 天后到期");
    }

    #[test]
    fn expiry_covers_every_case() {
        let today = date(2026, 12, 18);
        let none = expiry(&[], today);
        assert_eq!(none, Expiry::NotRecorded);
        assert_eq!(none.date_text(), "未登记");
        assert_eq!(none.days_left(today), None);

        let open = expiry(&[contract(0, date(2020, 1, 1), None)], today);
        assert_eq!(open, Expiry::OpenEnded);
        assert_eq!(open.date_text(), "无固定期限");

        let ends_today = expiry(&[contract(0, date(2024, 1, 1), Some(today))], today);
        assert_eq!(ends_today.days_left(today), Some(0));
        assert_eq!(ends_today.countdown_text(today), "今天到期");

        let expired = expiry(
            &[contract(0, date(2022, 1, 1), Some(date(2026, 11, 30)))],
            today,
        );
        assert_eq!(expired.days_left(today), Some(-18));
        assert_eq!(expired.countdown_text(today), "已到期 18 天");

        let mut voided = contract(0, date(2024, 1, 1), Some(today));
        voided.voided = true;
        assert_eq!(expiry(&[voided], today), Expiry::NotRecorded, "作废的不算");
        assert_eq!(days_until(date(2026, 12, 31), today), 13);
    }

    #[test]
    fn a_fixed_term_contract_without_an_end_date_is_not_open_ended() {
        let today = date(2026, 12, 18);
        // 离职花名册只登记了首次签订合同的时间
        let mut imported = contract(0, date(2018, 3, 1), Some(date(2021, 2, 28)));
        imported.contract_type = codes::contract_type::FIXED.to_string();
        imported.end_date = None;
        assert!(!imported.is_open_ended());
        let unknown = expiry(&[imported], today);
        assert_eq!(unknown, Expiry::EndUnknown);
        assert_eq!(unknown.date_text(), "结束日期未登记");
        assert_eq!(unknown.days_left(today), None);
        assert_eq!(unknown.countdown_text(today), "结束日期未登记");
        assert_eq!(
            reminder_level(unknown, today, &[60, 30]),
            None,
            "没有到期日就不提醒"
        );
        // 无固定期限合同还是按原样认
        assert!(contract(0, date(2024, 1, 1), None).is_open_ended());
    }

    #[test]
    fn reminder_levels_follow_the_thresholds() {
        let today = date(2026, 12, 18);
        let at = |days: i64| {
            expiry(
                &[contract(
                    0,
                    date(2024, 1, 1),
                    dates::add_days(today, days as i32),
                )],
                today,
            )
        };
        let thresholds = [60, 30];
        assert_eq!(reminder_level(at(100), today, &thresholds), None);
        assert_eq!(
            reminder_level(at(60), today, &thresholds),
            Some(ReminderLevel::Upcoming)
        );
        assert_eq!(
            reminder_level(at(31), today, &thresholds),
            Some(ReminderLevel::Upcoming)
        );
        assert_eq!(
            reminder_level(at(30), today, &thresholds),
            Some(ReminderLevel::Urgent)
        );
        assert_eq!(
            reminder_level(at(0), today, &thresholds),
            Some(ReminderLevel::Urgent)
        );
        assert_eq!(
            reminder_level(at(-3), today, &thresholds),
            Some(ReminderLevel::Expired)
        );
        assert_eq!(
            reminder_level(at(-3), today, &[]),
            Some(ReminderLevel::Expired)
        );
        assert_eq!(
            reminder_level(at(3), today, &[]),
            None,
            "提前天数没设置就不提醒"
        );
        assert_eq!(reminder_level(Expiry::OpenEnded, today, &thresholds), None);
        assert_eq!(
            reminder_level(Expiry::NotRecorded, today, &thresholds),
            None
        );
        assert_eq!(
            reminder_level(at(5), today, &[90]),
            Some(ReminderLevel::Urgent),
            "只有一档时落在档内就是紧急"
        );
    }

    #[test]
    fn day_based_levels_follow_the_thresholds_and_stay_silent_without_them() {
        assert_eq!(
            reminder_level_for_days(10, &[90, 30]),
            Some(ReminderLevel::Urgent)
        );
        assert_eq!(
            reminder_level_for_days(45, &[90, 30]),
            Some(ReminderLevel::Upcoming)
        );
        assert_eq!(
            reminder_level_for_days(-2, &[90]),
            Some(ReminderLevel::Expired)
        );
        assert_eq!(reminder_level_for_days(100, &[90]), None);
        assert_eq!(
            reminder_level_for_days(-2, &[]),
            None,
            "没设提前天数就不提醒，过期的也不提醒"
        );
    }

    #[test]
    fn contract_dates_are_validated() {
        let fixed = codes::contract_type::FIXED;
        let open = codes::contract_type::OPEN_ENDED;
        let task = codes::contract_type::TASK_BASED;
        assert!(validate_contract(fixed, date(2024, 1, 1), Some(date(2026, 12, 31))).is_ok());
        assert!(validate_contract(open, date(2024, 1, 1), None).is_ok());
        assert_eq!(
            validate_contract(fixed, date(2024, 1, 1), None)
                .unwrap_err()
                .field,
            Some("contract_end")
        );
        assert_eq!(
            validate_contract(task, date(2024, 1, 1), None)
                .unwrap_err()
                .field,
            Some("contract_end")
        );
        assert_eq!(
            validate_contract(open, date(2024, 1, 1), Some(date(2026, 12, 31)))
                .unwrap_err()
                .field,
            Some("contract_end")
        );
        assert!(validate_contract(fixed, date(2026, 1, 1), Some(date(2025, 12, 31))).is_err());
        assert!(
            validate_contract(fixed, date(2026, 1, 1), Some(date(2026, 1, 1))).is_ok(),
            "同一天开始结束可以"
        );
        // 使用者自己加的合同类型只检查日期先后
        assert!(validate_contract("custom", date(2024, 1, 1), None).is_ok());
    }

    #[test]
    fn two_consecutive_fixed_term_contracts_trigger_the_hint() {
        let today = date(2026, 12, 18);
        let one = vec![contract(0, date(2024, 1, 1), Some(date(2026, 12, 31)))];
        assert!(!needs_open_ended_hint(&one, today));
        assert_eq!(consecutive_fixed_terms(&one, today), 1);

        let two = vec![
            contract(0, date(2022, 1, 1), Some(date(2023, 12, 31))),
            contract(1, date(2024, 1, 1), Some(date(2026, 12, 31))),
        ];
        assert!(needs_open_ended_hint(&two, today));
        assert_eq!(consecutive_fixed_terms(&two, today), 2);

        let then_open = vec![
            two[0].clone(),
            contract(1, date(2024, 1, 1), None),
            contract(2, date(2027, 1, 1), Some(date(2029, 12, 31))),
        ];
        assert!(
            !needs_open_ended_hint(&then_open, today),
            "中间有无固定期限的就不连续"
        );
        assert_eq!(consecutive_fixed_terms(&then_open, today), 0);

        let future = vec![
            two[0].clone(),
            contract(1, date(2026, 1, 1), Some(date(2026, 12, 31))),
            contract(2, date(2027, 1, 1), Some(date(2029, 12, 31))),
        ];
        assert_eq!(consecutive_fixed_terms(&future, today), 2, "还没开始的不数");
        assert_eq!(next_seq(&future), 3);
        assert_eq!(next_seq(&[]), 0);
    }
}
