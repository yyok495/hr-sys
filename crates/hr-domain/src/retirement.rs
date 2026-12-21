//! 法定退休日期和弹性退休计划。
//!
//! 现行的法定退休年龄 = 改革前的年龄 + 渐进式延迟：从"政策起始年月往前推改革前的法定年龄"那个出生月份起，
//! 每 `delay_step` 个月出生的人推迟 1 个月，最多推迟 `max_delay` 个月（2024 年 9 月 13 日全国人大常委会
//! 《关于实施渐进式延迟法定退休年龄的决定》，2025 年 1 月 1 日起施行）。在那之前出生的人不延迟。
//! 弹性退休：最早不低于改革前的法定退休年龄、最多提前 3 年；最多延迟 3 年。
//!
//! 年龄表、政策起始年月都是系统参数，由使用者维护，这里只做计算。"按现行政策填入"给的是一份
//! **待使用者确认的数据**（[`current_policy_rules`]），不是写死的规则。

use crate::dates::YearMonth;
use crate::roster::RetirementRule;
use jiff::civil::Date;

/// 弹性提前最多几年，而且不能低于改革前的法定退休年龄。
pub const MAX_EARLY_YEARS: i32 = 3;
/// 弹性延迟最多几年。
pub const MAX_LATE_YEARS: i32 = 3;

/// 现行政策的起始年月。
pub const CURRENT_POLICY_START: YearMonth = YearMonth {
    year: 2025,
    month: 1,
};

/// 日期往后推几个月，日不变；当月没有这一天时取当月最后一天（1 月 31 日往后推一个月是 2 月 28 日）。
pub fn add_months(date: Date, months: i32) -> Option<Date> {
    if months == 0 {
        return Some(date);
    }
    let first = YearMonth::from_index(YearMonth::of(date).index() + months)?.first_day()?;
    let day = i32::from(date.day()).min(i32::from(first.days_in_month()));
    crate::dates::add_days(first, day - 1)
}

/// 改革前的法定退休日期：出生日期加上这一类的年龄。
pub fn original_date(birth: Date, rule: &RetirementRule) -> Option<Date> {
    add_months(birth, rule.original_months())
}

/// 渐进式延迟推迟的月数。不延迟的规则、政策施行前就到龄的人都是 0。
pub fn delay_months(birth: Date, rule: &RetirementRule, policy_start: YearMonth) -> i32 {
    if rule.delay_step <= 0 || rule.max_delay <= 0 {
        return 0;
    }
    // 受影响的第一批人：在"政策起始年月往前推改革前的法定年龄"那个月份出生。
    // 再往前出生的人到龄时政策还没施行，不延迟。
    let Some(first_birth) = YearMonth::from_index(policy_start.index() - rule.original_months())
    else {
        return 0;
    };
    let elapsed = YearMonth::of(birth).index() - first_birth.index();
    if elapsed < 0 {
        return 0;
    }
    (elapsed / rule.delay_step + 1).min(rule.max_delay)
}

/// 一个人按某一类退休年龄算出来的两个日期。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetirementDates {
    /// 改革前的法定退休日期（弹性提前最早到这里）。
    pub original_on: Date,
    /// 现行的法定退休日期（含渐进式延迟）。
    pub statutory_on: Date,
}

/// 按某一类算改革前和现行的法定退休日期。
pub fn dates(
    birth: Date,
    rule: &RetirementRule,
    policy_start: YearMonth,
) -> Option<RetirementDates> {
    let original_on = original_date(birth, rule)?;
    // 从出生日期一次推到位，不要在改革前的日期上再加：月末出生的人两次推会差几天
    let statutory_on = add_months(
        birth,
        rule.original_months() + delay_months(birth, rule, policy_start),
    )?;
    Some(RetirementDates {
        original_on,
        statutory_on,
    })
}

/// 计划退休日期和法定退休日期的关系。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanKind {
    /// 比现行法定退休日期早（弹性提前）。
    Early,
    /// 正好在现行法定退休日期。
    Statutory,
    /// 比现行法定退休日期晚（弹性延迟）。
    Late,
}

impl PlanKind {
    pub fn label(self) -> &'static str {
        match self {
            PlanKind::Early => "弹性提前",
            PlanKind::Statutory => "按法定",
            PlanKind::Late => "弹性延迟",
        }
    }
}

/// 一个日期相对法定退休日期属于提前、按法定还是延迟。
pub fn plan_kind(planned: Date, dates: RetirementDates) -> PlanKind {
    use std::cmp::Ordering;
    match planned.cmp(&dates.statutory_on) {
        Ordering::Less => PlanKind::Early,
        Ordering::Equal => PlanKind::Statutory,
        Ordering::Greater => PlanKind::Late,
    }
}

/// 计划退休日期的允许范围（含两端）：不早于改革前的法定退休日期，不晚于现行法定退休日期往后 3 年。
pub fn plan_range(dates: RetirementDates) -> Option<(Date, Date)> {
    Some((
        dates.original_on,
        add_months(dates.statutory_on, MAX_LATE_YEARS * 12)?,
    ))
}

/// 检查计划退休日期在不在允许范围里；不在时返回写给使用者看的原因。
pub fn check_planned(planned: Date, dates: RetirementDates) -> Result<PlanKind, String> {
    let (earliest, latest) = plan_range(dates).unwrap_or((dates.original_on, dates.statutory_on));
    if planned < earliest {
        return Err(format!(
            "计划退休日期不能早于 {}：弹性提前最多 {} 年，而且不能低于改革前的法定退休年龄",
            crate::dates::format_day(earliest),
            MAX_EARLY_YEARS
        ));
    }
    if planned > latest {
        return Err(format!(
            "计划退休日期不能晚于 {}：弹性延迟最多 {} 年",
            crate::dates::format_day(latest),
            MAX_LATE_YEARS
        ));
    }
    Ok(plan_kind(planned, dates))
}

/// 按退休年龄类别找年龄表里的那一行；类别没设置或表里没有这一行时按性别挑。
///
/// 同性别只有一行就直接用它；有几行时（女职工"原 50 岁""原 55 岁"两行都在）取按这个人的出生日期
/// 算出来退休最早的那一行**估算**，第二个返回值标明是估算——各地对女职工按哪一行认定口径不同，
/// 系统不推断，由使用者核对后明确设置。
pub fn resolve_rule<'a>(
    category: Option<&str>,
    birth: Date,
    gender: Option<&str>,
    rules: &'a [RetirementRule],
    policy_start: YearMonth,
) -> Option<(&'a RetirementRule, bool)> {
    // 按这一行的标识找：有编码的按编码，旧格式的行按"性别-岁-月"
    let by_key = category
        .filter(|key| !key.trim().is_empty())
        .and_then(|key| rules.iter().find(|rule| rule.key() == key.trim()));
    if let Some(rule) = by_key {
        return Some((rule, false));
    }
    let gender = gender?;
    let same_gender: Vec<&'a RetirementRule> =
        rules.iter().filter(|rule| rule.gender == gender).collect();
    let estimated = same_gender.len() > 1;
    let mut best: Option<(&RetirementRule, RetirementDates)> = None;
    for rule in same_gender {
        if let Some(found) = dates(birth, rule, policy_start)
            && best.is_none_or(|(_, dates_so_far)| found.statutory_on < dates_so_far.statutory_on)
        {
            best = Some((rule, found));
        }
    }
    best.map(|(rule, _)| (rule, estimated))
}

/// "按现行政策填入"填进年龄表的三行（男 60→63 岁每 4 个月出生延迟 1 个月；原 55 岁的女职工 55→58 岁
/// 每 4 个月延迟 1 个月；原 50 岁的女职工 50→55 岁，每 2 个月延迟 1 个月）。保存前由使用者确认。
pub fn current_policy_rules() -> Vec<RetirementRule> {
    vec![
        RetirementRule {
            code: "male".to_string(),
            name: "男职工".to_string(),
            gender: "male".to_string(),
            years: 60,
            months: 0,
            delay_step: 4,
            max_delay: 36,
        },
        RetirementRule {
            code: "female_55".to_string(),
            name: "女职工（原法定 55 岁）".to_string(),
            gender: "female".to_string(),
            years: 55,
            months: 0,
            delay_step: 4,
            max_delay: 36,
        },
        RetirementRule {
            code: "female_50".to_string(),
            name: "女职工（原法定 50 岁）".to_string(),
            gender: "female".to_string(),
            years: 50,
            months: 0,
            delay_step: 2,
            max_delay: 60,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("测试日期有效")
    }

    fn policy() -> Vec<RetirementRule> {
        current_policy_rules()
    }

    fn rule(code: &str) -> RetirementRule {
        policy()
            .into_iter()
            .find(|rule| rule.code == code)
            .expect("现行政策里有这一行")
    }

    fn statutory(birth: Date, code: &str) -> Date {
        dates(birth, &rule(code), CURRENT_POLICY_START)
            .expect("算得出来")
            .statutory_on
    }

    /// 现行法定退休日期离出生日期有多少个月（岁数折成月）。
    fn age_in_months(birth: Date, retire: Date) -> i32 {
        YearMonth::of(birth).months_until(YearMonth::of(retire))
    }

    #[test]
    fn months_are_added_keeping_the_day_and_clamping_to_the_month_end() {
        assert_eq!(add_months(day(2000, 1, 31), 1), Some(day(2000, 2, 29)));
        assert_eq!(add_months(day(2001, 1, 31), 1), Some(day(2001, 2, 28)));
        assert_eq!(add_months(day(2000, 1, 31), 49), Some(day(2004, 2, 29)));
        assert_eq!(add_months(day(2000, 1, 31), 13), Some(day(2001, 2, 28)));
        assert_eq!(add_months(day(2000, 5, 15), 0), Some(day(2000, 5, 15)));
        assert_eq!(add_months(day(2000, 12, 15), 1), Some(day(2001, 1, 15)));
    }

    #[test]
    fn men_born_in_january_to_april_1965_retire_one_month_later_than_sixty() {
        // 官方对照表：男职工 1965 年 1–4 月出生，60 岁 1 个月
        for month in [1, 2, 3, 4] {
            let birth = day(1965, month, 15);
            assert_eq!(
                age_in_months(birth, statutory(birth, "male")),
                60 * 12 + 1,
                "{birth}"
            );
        }
        // 每 4 个月出生推迟 1 个月：5–8 月是 2 个月，9–12 月是 3 个月
        assert_eq!(
            age_in_months(day(1965, 5, 15), statutory(day(1965, 5, 15), "male")),
            60 * 12 + 2
        );
        assert_eq!(
            age_in_months(day(1965, 8, 15), statutory(day(1965, 8, 15), "male")),
            60 * 12 + 2
        );
        assert_eq!(
            age_in_months(day(1965, 9, 15), statutory(day(1965, 9, 15), "male")),
            60 * 12 + 3
        );
    }

    #[test]
    fn men_born_before_1965_are_not_delayed_and_the_delay_is_capped_at_three_years() {
        // 1964 年 12 月出生的人 2024 年 12 月就到 60 岁，政策还没施行
        assert_eq!(
            age_in_months(day(1964, 12, 15), statutory(day(1964, 12, 15), "male")),
            60 * 12
        );
        // 官方对照表：1976 年 9 月及以后出生的男职工都是 63 岁；8 月出生的是 62 岁 11 个月
        assert_eq!(
            age_in_months(day(1976, 8, 15), statutory(day(1976, 8, 15), "male")),
            62 * 12 + 11
        );
        assert_eq!(
            age_in_months(day(1976, 9, 15), statutory(day(1976, 9, 15), "male")),
            63 * 12
        );
        assert_eq!(
            age_in_months(day(1976, 12, 15), statutory(day(1976, 12, 15), "male")),
            63 * 12
        );
        assert_eq!(
            age_in_months(day(1990, 6, 15), statutory(day(1990, 6, 15), "male")),
            63 * 12
        );
    }

    #[test]
    fn women_whose_original_age_was_fifty_five_are_delayed_one_month_every_four_months() {
        // 官方对照表：原 55 岁的女职工 1970 年 1–4 月出生，55 岁 1 个月；1981 年 9–12 月起 58 岁
        assert_eq!(
            age_in_months(day(1970, 1, 15), statutory(day(1970, 1, 15), "female_55")),
            55 * 12 + 1
        );
        assert_eq!(
            age_in_months(day(1970, 4, 15), statutory(day(1970, 4, 15), "female_55")),
            55 * 12 + 1
        );
        assert_eq!(
            age_in_months(day(1970, 5, 15), statutory(day(1970, 5, 15), "female_55")),
            55 * 12 + 2
        );
        assert_eq!(
            age_in_months(day(1981, 8, 15), statutory(day(1981, 8, 15), "female_55")),
            57 * 12 + 11
        );
        assert_eq!(
            age_in_months(day(1981, 9, 15), statutory(day(1981, 9, 15), "female_55")),
            58 * 12
        );
        assert_eq!(
            age_in_months(day(1969, 12, 15), statutory(day(1969, 12, 15), "female_55")),
            55 * 12
        );
    }

    #[test]
    fn women_whose_original_age_was_fifty_are_delayed_one_month_every_two_months() {
        // 官方对照表：原 50 岁的女职工 1975 年 1–2 月出生，50 岁 1 个月；1984 年 11–12 月起 55 岁
        assert_eq!(
            age_in_months(day(1975, 1, 15), statutory(day(1975, 1, 15), "female_50")),
            50 * 12 + 1
        );
        assert_eq!(
            age_in_months(day(1975, 2, 15), statutory(day(1975, 2, 15), "female_50")),
            50 * 12 + 1
        );
        assert_eq!(
            age_in_months(day(1975, 3, 15), statutory(day(1975, 3, 15), "female_50")),
            50 * 12 + 2
        );
        assert_eq!(
            age_in_months(day(1984, 10, 15), statutory(day(1984, 10, 15), "female_50")),
            54 * 12 + 11
        );
        assert_eq!(
            age_in_months(day(1984, 11, 15), statutory(day(1984, 11, 15), "female_50")),
            55 * 12
        );
        assert_eq!(
            age_in_months(day(1974, 12, 15), statutory(day(1974, 12, 15), "female_50")),
            50 * 12
        );
    }

    #[test]
    fn a_rule_without_a_delay_step_keeps_the_original_age() {
        // 升级前录入的表只有性别和岁数：读出来就是不延迟
        let old = RetirementRule {
            gender: "male".to_string(),
            years: 60,
            ..RetirementRule::default()
        };
        let birth = day(1980, 6, 15);
        let found = dates(birth, &old, CURRENT_POLICY_START).expect("算得出来");
        assert_eq!(found.original_on, found.statutory_on);
        assert_eq!(found.statutory_on, day(2040, 6, 15));
    }

    #[test]
    fn the_original_date_stays_put_while_the_statutory_date_moves() {
        let birth = day(1970, 1, 31);
        let found = dates(birth, &rule("female_55"), CURRENT_POLICY_START).expect("算得出来");
        assert_eq!(found.original_on, day(2025, 1, 31));
        // 延迟 1 个月：1 月 31 日往后一个月是 2 月 28 日
        assert_eq!(found.statutory_on, day(2025, 2, 28));
    }

    #[test]
    fn a_plan_may_come_forward_to_the_original_age_and_go_back_three_years() {
        let birth = day(1970, 1, 15);
        let found = dates(birth, &rule("female_55"), CURRENT_POLICY_START).expect("算得出来");
        // 55 岁 1 个月：2025-02-15
        assert_eq!(found.statutory_on, day(2025, 2, 15));
        let (earliest, latest) = plan_range(found).expect("算得出来");
        assert_eq!(earliest, day(2025, 1, 15), "最早到改革前的法定退休日期");
        assert_eq!(latest, day(2028, 2, 15), "最晚现行法定日期往后 3 年");

        assert_eq!(
            check_planned(day(2024, 12, 31), found),
            Err("计划退休日期不能早于 2025-01-15：弹性提前最多 3 年，而且不能低于改革前的法定退休年龄".to_string())
        );
        assert_eq!(check_planned(day(2025, 1, 15), found), Ok(PlanKind::Early));
        assert_eq!(check_planned(day(2025, 2, 14), found), Ok(PlanKind::Early));
        assert_eq!(
            check_planned(day(2025, 2, 15), found),
            Ok(PlanKind::Statutory)
        );
        assert_eq!(check_planned(day(2028, 2, 15), found), Ok(PlanKind::Late));
        assert_eq!(
            check_planned(day(2028, 2, 16), found),
            Err("计划退休日期不能晚于 2028-02-15：弹性延迟最多 3 年".to_string())
        );
        assert_eq!(PlanKind::Early.label(), "弹性提前");
        assert_eq!(PlanKind::Statutory.label(), "按法定");
        assert_eq!(PlanKind::Late.label(), "弹性延迟");
    }

    #[test]
    fn a_set_category_wins_and_an_unset_one_is_an_estimate() {
        let rules = policy();
        let birth = day(1976, 6, 15);
        // 设置了类别：就用那一行，不算估算
        let (found, estimated) = resolve_rule(
            Some("female_50"),
            birth,
            Some("female"),
            &rules,
            CURRENT_POLICY_START,
        )
        .expect("找得到");
        assert_eq!(found.code, "female_50");
        assert!(!estimated);
        // 没设置：女职工有两行，按退休最早的那一行（原 50 岁）估算，并标明是估算
        let (found, estimated) =
            resolve_rule(None, birth, Some("female"), &rules, CURRENT_POLICY_START)
                .expect("找得到");
        assert_eq!(found.code, "female_50");
        assert!(estimated);
        // 男职工只有一行：不算估算
        let (found, estimated) =
            resolve_rule(None, birth, Some("male"), &rules, CURRENT_POLICY_START).expect("找得到");
        assert_eq!(found.code, "male");
        assert!(!estimated);
        // 类别写了表里没有的编码：退回按性别挑
        let (found, _) = resolve_rule(
            Some("no_such"),
            birth,
            Some("male"),
            &rules,
            CURRENT_POLICY_START,
        )
        .expect("找得到");
        assert_eq!(found.code, "male");
        // 表是空的、性别没填：算不出
        assert!(resolve_rule(None, birth, Some("male"), &[], CURRENT_POLICY_START).is_none());
        assert!(resolve_rule(None, birth, None, &rules, CURRENT_POLICY_START).is_none());
    }

    #[test]
    fn old_rows_get_a_key_and_a_label_from_gender_and_age() {
        let old = RetirementRule {
            gender: "female".to_string(),
            years: 55,
            months: 6,
            ..RetirementRule::default()
        };
        assert_eq!(old.key(), "female-55-6m");
        assert_eq!(old.label(), "女 55 岁 6 个月");
        let plain = RetirementRule {
            gender: "male".to_string(),
            years: 60,
            ..RetirementRule::default()
        };
        assert_eq!(plain.key(), "male-60");
        assert_eq!(plain.label(), "男 60 岁");
        assert_eq!(rule("female_55").key(), "female_55");
        assert_eq!(rule("female_55").label(), "女职工（原法定 55 岁）");
    }

    #[test]
    fn old_format_rows_still_parse() {
        let parsed: Vec<RetirementRule> = serde_json::from_str(
            r#"[{"gender":"male","years":60},{"gender":"female","years":55,"months":3}]"#,
        )
        .expect("旧格式");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].delay_step, 0);
        assert_eq!(parsed[0].max_delay, 0);
        assert!(parsed[0].code.is_empty());
        assert_eq!(parsed[1].months, 3);
        // 写回去再读，新字段不丢
        let text = serde_json::to_string(&current_policy_rules()).expect("写成 JSON");
        let back: Vec<RetirementRule> = serde_json::from_str(&text).expect("读回来");
        assert_eq!(back, current_policy_rules());
    }
}
