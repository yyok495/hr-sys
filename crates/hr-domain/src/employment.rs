//! 任职段：一个人从第一次进本公司起，中间离开过几次、复职几次。
//!
//! 月末人数快照靠 [`employed_on`] 判断某个月月末这个人在不在职。复职沿用原来的档案
//! （使用者 2026-12-21 定），所以一个人的"进入本公司时间"是最近一次入职的日期，最初那次单独记着。

use jiff::civil::Date;

/// 某一天这个人是不是本公司的在职人员。
///
/// - `first_entry`：最初进入本公司的日期。在那一天之后才进来的，那天还没有这个人；不知道时按"早就进来了"算。
/// - `leaves`：历次离开（离职、退休）的日期，顺序不限。
/// - `rehires`：历次复职的生效日期，顺序不限。
///
/// 判断办法：那天之前最近的一次离开之后，有没有在那天之前复职回来。
pub fn employed_on(
    day: Date,
    first_entry: Option<Date>,
    leaves: &[Date],
    rehires: &[Date],
) -> bool {
    if first_entry.is_some_and(|entry| entry > day) {
        return false;
    }
    let Some(last_leave) = leaves.iter().copied().filter(|leave| *leave <= day).max() else {
        return true;
    };
    rehires
        .iter()
        .any(|rehire| *rehire > last_leave && *rehire <= day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("测试日期有效")
    }

    #[test]
    fn someone_who_never_left_is_employed_from_their_first_entry_on() {
        let first = Some(day(2016, 3, 1));
        assert!(
            !employed_on(day(2016, 2, 29), first, &[], &[]),
            "进来之前不算"
        );
        assert!(employed_on(day(2016, 3, 1), first, &[], &[]), "进来当天算");
        assert!(employed_on(day(2026, 11, 30), first, &[], &[]));
        assert!(
            employed_on(day(2026, 11, 30), None, &[], &[]),
            "不知道入职日期的按在职算"
        );
    }

    #[test]
    fn someone_who_left_counts_until_the_day_before_they_left() {
        let first = Some(day(2019, 4, 15));
        let leaves = [day(2026, 3, 31)];
        assert!(employed_on(day(2026, 2, 28), first, &leaves, &[]));
        // 和升级前的算法一致：离开当天（含）之后那个月末就不算这个人
        assert!(
            !employed_on(day(2026, 3, 31), first, &leaves, &[]),
            "离开当天不算"
        );
        assert!(!employed_on(day(2026, 4, 30), first, &leaves, &[]));
    }

    #[test]
    fn someone_who_came_back_counts_again_from_the_rehire() {
        // 2016 年入职，2023-06-30 辞职，2025-09-01 复职
        let first = Some(day(2016, 3, 1));
        let leaves = [day(2023, 6, 30)];
        let rehires = [day(2025, 9, 1)];
        assert!(
            employed_on(day(2023, 5, 31), first, &leaves, &rehires),
            "第一次在职期间"
        );
        assert!(
            !employed_on(day(2023, 7, 31), first, &leaves, &rehires),
            "离开之后"
        );
        assert!(
            !employed_on(day(2025, 8, 31), first, &leaves, &rehires),
            "复职之前不算"
        );
        assert!(
            employed_on(day(2025, 9, 30), first, &leaves, &rehires),
            "复职之后"
        );
        assert!(employed_on(day(2026, 11, 30), first, &leaves, &rehires));
    }

    #[test]
    fn only_the_latest_leave_before_that_day_matters() {
        // 两段：2016 入职 → 2023 离职 → 2025 复职 → 2026-10-31 再次离职
        let first = Some(day(2016, 3, 1));
        let leaves = [day(2023, 6, 30), day(2026, 10, 31)];
        let rehires = [day(2025, 9, 1)];
        assert!(
            employed_on(day(2026, 6, 30), first, &leaves, &rehires),
            "第二段在职期间：之前那次离开已经复职"
        );
        assert!(
            !employed_on(day(2026, 11, 30), first, &leaves, &rehires),
            "第二次离开之后又不在了"
        );
        // 复职日期晚于那天不算数：2023-07 时还没复职
        assert!(!employed_on(day(2023, 7, 31), first, &leaves, &rehires));
    }
}
