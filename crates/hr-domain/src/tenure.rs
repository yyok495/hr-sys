//! 年龄和工龄。
//!
//! 都是"按指定的截止日计算"的纯函数，同一天、同一截止日算出来的结果完全一样，历史报表可以复现。

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::dates::YearMonth;

/// 工龄算到哪一天为止。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TenureCutoff {
    /// 截止到上月末（现有表格的做法，使用者已确认沿用）：截止日所在的月不算。
    #[default]
    PreviousMonthEnd,
    /// 截止日当天：截止日正好是月末时才算上这个月。
    AsOf,
}

impl TenureCutoff {
    /// 系统参数里保存的键。
    pub const fn key(self) -> &'static str {
        match self {
            TenureCutoff::PreviousMonthEnd => "previous_month_end",
            TenureCutoff::AsOf => "as_of",
        }
    }

    /// 从系统参数的值读出来；认不出来时用默认规则。
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "previous_month_end" => Some(Self::PreviousMonthEnd),
            "as_of" => Some(Self::AsOf),
            _ => None,
        }
    }

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            TenureCutoff::PreviousMonthEnd => "截止到上月末",
            TenureCutoff::AsOf => "截止到当天",
        }
    }

    /// 按这个规则，截止日 `as_of` 应该算到哪个月。
    pub fn last_counted_month(self, as_of: Date) -> Option<YearMonth> {
        let month = YearMonth::of(as_of);
        match self {
            TenureCutoff::PreviousMonthEnd => month.previous(),
            TenureCutoff::AsOf => {
                if as_of.day() == as_of.days_in_month() {
                    Some(month)
                } else {
                    month.previous()
                }
            }
        }
    }
}

/// 工龄：几年零几个月。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Tenure {
    pub years: i32,
    /// 0 到 11。
    pub months: i32,
}

impl Tenure {
    /// 从整月数换算，满 12 个月进 1 年；负数按 0 算。
    pub fn from_months(total: i32) -> Self {
        let total = total.max(0);
        Self {
            years: total / 12,
            months: total % 12,
        }
    }

    /// 一共多少个整月。
    pub const fn total_months(self) -> i32 {
        self.years * 12 + self.months
    }
}

impl std::fmt::Display for Tenure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}年零{}个月", self.years, self.months)
    }
}

/// 起算月到截止日一共多少个整月。起算的当月不算，截止月算：
/// 2010 年 5 月参加工作，截止到 2026 年 11 月是 198 个月，即 16 年零 6 个月。
pub fn tenure_months(start: YearMonth, as_of: Date, cutoff: TenureCutoff) -> Tenure {
    let counted = cutoff.last_counted_month(as_of);
    match counted {
        Some(last) => Tenure::from_months(start.months_until(last)),
        None => Tenure::from_months(0),
    }
}

/// 周岁：截止日与出生日期的整年差，没过生日减 1；截止日早于出生日期时为 `None`。
pub fn age_at(birth: Date, as_of: Date) -> Option<u32> {
    if as_of < birth {
        return None;
    }
    let mut years = i32::from(as_of.year()) - i32::from(birth.year());
    if (as_of.month(), as_of.day()) < (birth.month(), birth.day()) {
        years -= 1;
    }
    Some(years as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("测试日期有效")
    }

    fn ym(year: i16, month: i8) -> YearMonth {
        YearMonth::new(year, month).expect("测试月份有效")
    }

    #[test]
    fn tenure_matches_the_examples_in_the_design() {
        let cutoff = TenureCutoff::PreviousMonthEnd;
        let as_of = date(2026, 12, 18);
        // 设计方案 5.2 节的示例：参加工作时间 2010-05，截至 2026-11-30 是 16 年零 6 个月
        assert_eq!(
            tenure_months(ym(2010, 5), as_of, cutoff),
            Tenure::from_months(198)
        );
        assert_eq!(
            tenure_months(ym(2010, 5), as_of, cutoff).to_string(),
            "16年零6个月"
        );
        // 进入上级体系时间 2014-09，体系内 12 年零 2 个月
        assert_eq!(
            tenure_months(ym(2014, 9), as_of, cutoff),
            Tenure::from_months(146)
        );
        assert_eq!(
            tenure_months(ym(2014, 9), as_of, cutoff).to_string(),
            "12年零2个月"
        );
        // 进入本公司时间 2022-03-15，本公司 4 年零 8 个月（日精度按当月 1 日算）
        assert_eq!(
            tenure_months(YearMonth::of(date(2022, 3, 15)), as_of, cutoff),
            Tenure::from_months(56)
        );
    }

    #[test]
    fn whole_years_and_month_boundaries() {
        let cutoff = TenureCutoff::PreviousMonthEnd;
        let assert_tenure = |start: YearMonth, as_of: Date, years: i32, months: i32| {
            assert_eq!(
                tenure_months(start, as_of, cutoff),
                Tenure { years, months },
                "{start:?} 到 {as_of:?}"
            );
        };
        // 整年：2016-05 到 2026-05-31 的上月是 2026-04，差 119 个月；到 2026-06-01 的上月是 2026-05，满 10 年
        assert_tenure(ym(2016, 5), date(2026, 5, 31), 9, 11);
        assert_tenure(ym(2016, 5), date(2026, 6, 1), 10, 0);
        assert_tenure(ym(2016, 5), date(2026, 6, 30), 10, 0);
        assert_tenure(ym(2016, 5), date(2027, 1, 1), 10, 7);
        // 跨年：2025-11 到 2026-01-15 的上月是 2025-12，差 1 个月
        assert_tenure(ym(2025, 11), date(2026, 1, 15), 0, 1);
        // 当月和下个月都还算不上一个月
        assert_tenure(ym(2026, 12), date(2026, 12, 31), 0, 0);
        assert_tenure(ym(2026, 11), date(2026, 12, 31), 0, 0);
        // 起算月在截止月之后按 0 算
        assert_tenure(ym(2027, 3), date(2026, 12, 31), 0, 0);
    }

    #[test]
    fn as_of_cutoff_counts_the_month_only_when_it_is_complete() {
        let start = ym(2016, 5);
        // 截止日 2026-06-29 不是月末：6 月不算，算到 5 月，共 120 个月
        assert_eq!(
            tenure_months(start, date(2026, 6, 29), TenureCutoff::AsOf),
            Tenure::from_months(120)
        );
        assert_eq!(
            tenure_months(start, date(2026, 6, 30), TenureCutoff::AsOf),
            Tenure::from_months(121)
        );
        assert_eq!(
            tenure_months(start, date(2024, 2, 29), TenureCutoff::AsOf),
            Tenure::from_months(93),
            "闰年的 2 月 29 日是月末"
        );
        assert_eq!(
            tenure_months(start, date(2023, 2, 28), TenureCutoff::AsOf),
            Tenure::from_months(81),
            "平年的 2 月 28 日也是月末"
        );
    }

    #[test]
    fn cutoff_rule_round_trips_through_its_key() {
        assert_eq!(TenureCutoff::default(), TenureCutoff::PreviousMonthEnd);
        assert_eq!(TenureCutoff::parse("as_of"), Some(TenureCutoff::AsOf));
        assert_eq!(
            TenureCutoff::parse(TenureCutoff::PreviousMonthEnd.key()),
            Some(TenureCutoff::PreviousMonthEnd)
        );
        assert_eq!(TenureCutoff::parse("随便写"), None);
    }

    #[test]
    fn tenure_formatting_and_totals() {
        assert_eq!(Tenure::from_months(0).to_string(), "0年零0个月");
        assert_eq!(Tenure::from_months(12).to_string(), "1年零0个月");
        assert_eq!(Tenure::from_months(-5), Tenure::from_months(0));
        assert_eq!(Tenure::from_months(198).total_months(), 198);
        assert!(Tenure::from_months(13) > Tenure::from_months(12));
    }

    #[test]
    fn age_counts_birthdays_not_years() {
        let birth = date(1988, 4, 12);
        assert_eq!(age_at(birth, date(2026, 4, 11)), Some(37), "生日前一天");
        assert_eq!(age_at(birth, date(2026, 4, 12)), Some(38), "生日当天");
        assert_eq!(age_at(birth, date(2026, 12, 31)), Some(38));
        assert_eq!(age_at(birth, date(1988, 4, 12)), Some(0), "出生当天");
        assert_eq!(age_at(birth, date(1988, 4, 11)), None, "还没出生");
        // 闰年生日：2 月 29 日出生，平年的 2 月 28 日还没过生日
        let leap = date(2000, 2, 29);
        assert_eq!(age_at(leap, date(2023, 2, 28)), Some(22));
        assert_eq!(age_at(leap, date(2023, 3, 1)), Some(23));
        assert_eq!(age_at(leap, date(2024, 2, 29)), Some(24));
    }
}
