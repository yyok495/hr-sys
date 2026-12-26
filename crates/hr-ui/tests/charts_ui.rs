//! "分析图表"页的界面测试：首屏的人员结构图、滚动后工资 / 社保组的合计对得上底座、
//! "只看已封账"和人员范围两个筛选、起始晚于结束的报错、空库的空状态。
//!
//! 每个用例在自己的临时目录里建服务（编造的示例数据或空库）。图表本身没有登记进测试
//! 登记表，找的是外面带编号的容器（`chart-*`）和说明行（`chart-*-caption`）。

#![cfg(windows)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, Entity, ScrollDelta, TestAppContext, point, px};
use hr_app::HrService;
use hr_domain::model::codes::status;
use hr_domain::money::format_cents;
use hr_domain::report::{
    HeadcountDimension, ReportCell, ReportDimension, SocialSide, count_by, social_by_kind,
    summarize,
};
use hr_ui::pages::charts::ChartsPage;
use hr_ui::{AppShell, Page};

use common::{empty_service, open_shell_with, sample_service};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_charts_";

/// 滚动动画走完要等多久（照 `pay_closing_ui` 的口径）。
const SCROLL_SETTLE: Duration = Duration::from_millis(600);

fn page(shell: &Entity<AppShell>, cx: &App) -> Entity<ChartsPage> {
    shell.read(cx).pages().charts.clone()
}

fn service(shell: &Entity<AppShell>, cx: &App) -> Arc<HrService> {
    shell.read(cx).service().clone()
}

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn state<T>(
    page: &Entity<ChartsPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&ChartsPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 导航到分析图表页并画一帧。
fn navigate(window: AnyWindowHandle, shell: &Entity<AppShell>, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::Charts, cx));
        window.render_frame(cx);
    });
    cx.executor().run_until_parked();
    frame(window, cx);
}

/// 滚动区的滚动条容器在动画里，滚完把时钟拨过去再画一帧。
fn scroll_to_bottom(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.scroll(
            "charts-scroll",
            ScrollDelta::Pixels(point(px(0.), px(-4000.))),
            cx,
        );
    });
    cx.executor().advance_clock(SCROLL_SETTLE);
    frame(window, cx);
}

/// 在一个输入框里打字改内容：点进去、全选、打上新文字（照 `pay_rules_ui` 的写法，
/// 走真实键盘输入，输入框的 Change 事件照常发出）。
fn type_into(
    window: &mut gpui_kit::Window,
    target: impl Into<gpui_kit::ElementId>,
    text: &str,
    cx: &mut App,
) {
    window.click(target, cx);
    window.press("ctrl-a", cx);
    window.input(text, cx);
}

/// 打开带编造示例数据的外壳（先初始化界面，主题等全局状态才在）。
fn open_sample_shell(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AppShell>) {
    cx.update(hr_ui::init);
    open_shell_with(sample_service(PREFIX), cx)
}

/// "在岗"状态编码的筛选项（和页面"在职"范围用的同一个编码）。
fn on_duty_statuses() -> Vec<String> {
    vec![status::ON_DUTY.to_string()]
}

/// 人员在某个分桶口径下的总人数（测试里独立算出来对照页面的说明行）。
fn headcount_total(
    service: &HrService,
    dimension: HeadcountDimension,
    statuses: Option<&[String]>,
) -> u32 {
    let rows = service.person_stats().expect("人员统计");
    count_by(&rows, dimension, statuses)
        .iter()
        .map(|bucket| bucket.count)
        .sum()
}

/// 汇总表合计行指定金额列的"分"。
fn total_cents(service: &HrService, filter: &hr_domain::report::ReportFilter, key: &str) -> i64 {
    let facts = service
        .pay_facts(
            filter.from.expect("有起始月份"),
            filter.to.expect("有结束月份"),
        )
        .expect("取工资社保事实");
    let table = summarize(&facts, ReportDimension::Department, filter).expect("汇总");
    let index = table
        .columns
        .iter()
        .position(|column| column.key == key)
        .unwrap_or_else(|| panic!("汇总表里应有 {key} 列"));
    let total = table.rows.iter().find(|row| row.is_total).expect("合计行");
    match &total.cells[index] {
        ReportCell::Money(cents) => *cents,
        other => panic!("{key} 列的合计应是金额，实际是 {other:?}"),
    }
}

/// 首屏：人员结构那组的两张图容器在、有尺寸，说明行的人数和独立算出来的一致（默认"在职"范围）。
#[gpui_kit::test]
fn the_first_screen_shows_headcount_charts_with_the_right_totals(cx: &mut TestAppContext) {
    let (window, shell) = open_sample_shell(cx);
    navigate(window, &shell, cx);
    let page = cx.update(|cx| page(&shell, cx));

    // 首屏两张图的容器：有真正的高度和宽度（图表容器是显式 260px 高）
    let _unused = cx.update_window(window, |_, window, _| {
        let bars = window.find("chart-department-headcount");
        assert!(bars.bounds().size.height >= px(200.), "条形图容器有高度");
        assert!(bars.bounds().size.width >= px(300.), "条形图容器有宽度");
        let pie = window.find("chart-category-pie");
        assert!(pie.bounds().size.height >= px(200.), "饼图容器有高度");
        assert!(pie.bounds().size.width >= px(300.), "饼图容器有宽度");
    });

    // 说明行"共 N 人"：默认范围是"在职"，人数等于独立算出来的在岗人数
    assert!(!state(&page, cx, |page, _| page.scope_all()));
    let expected = cx.update(|cx| {
        headcount_total(
            &service(&shell, cx),
            HeadcountDimension::Department,
            Some(&on_duty_statuses()),
        )
    });
    assert_eq!(
        state(&page, cx, |page, _| page
            .caption("chart-department-headcount")),
        Some(format!("共 {expected} 人")),
    );
    assert!(expected > 0, "示例库里应有在岗的人");
}

/// 滚动到底：社保组的图容器在、有高度；逐月单位缴纳、逐月应发工资的合计和底座算出来的一致。
#[gpui_kit::test]
fn the_scrolled_groups_match_the_service_totals(cx: &mut TestAppContext) {
    let (window, shell) = open_sample_shell(cx);
    navigate(window, &shell, cx);
    let page = cx.update(|cx| page(&shell, cx));

    scroll_to_bottom(window, cx);
    let _unused = cx.update_window(window, |_, window, _| {
        let unit = window.find("chart-monthly-social-unit");
        assert!(
            unit.bounds().size.height >= px(100.),
            "逐月单位缴纳的容器有高度"
        );
        assert!(
            unit.bounds().size.width >= px(200.),
            "逐月单位缴纳的容器有宽度"
        );
        assert!(
            window.try_find("chart-social-unit-by-kind").is_some(),
            "险种构成的饼图也在"
        );
    });

    // 逐月单位缴纳的合计 = 按险种构成（单位）各险种金额之和（同参保口径）
    let filter = state(&page, cx, |page, _| page.filter());
    let expected_unit = cx.update(|cx| {
        let facts = service(&shell, cx)
            .pay_facts(
                filter.from.expect("有起始月份"),
                filter.to.expect("有结束月份"),
            )
            .expect("取事实");
        let total: i64 = social_by_kind(&facts, &filter, SocialSide::Unit)
            .expect("按险种汇总")
            .iter()
            .map(|(_, _, cents)| cents)
            .sum();
        format!("合计 {} 元", format_cents(total))
    });
    assert_eq!(
        state(&page, cx, |page, _| page
            .caption("chart-monthly-social-unit")),
        Some(expected_unit),
    );

    // 逐月应发工资的合计 = 汇总表（按部门）合计行的应发工资
    let expected_gross = cx.update(|cx| {
        format!(
            "合计 {} 元",
            format_cents(total_cents(&service(&shell, cx), &filter, "gross"))
        )
    });
    assert_eq!(
        state(&page, cx, |page, _| page.caption("chart-monthly-gross")),
        Some(expected_gross),
    );
}

/// 勾上"只看已封账的月份"：应发合计变小或不变、和底座按 closed_only 算的一致，说明不再提"编辑中"。
#[gpui_kit::test]
fn the_closed_only_switch_narrows_the_pay_totals(cx: &mut TestAppContext) {
    let (window, shell) = open_sample_shell(cx);
    navigate(window, &shell, cx);
    let page = cx.update(|cx| page(&shell, cx));

    // 示例库有一个编辑中的月份：一开始说明里提"编辑中"，合计按全部月份算
    assert!(state(&page, cx, |page, _| page
        .summary_text()
        .contains("编辑中")));
    let filter_before = state(&page, cx, |page, _| page.filter());
    let before = cx.update(|cx| total_cents(&service(&shell, cx), &filter_before, "gross"));

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("charts-closed-only", cx);
    });
    cx.executor().run_until_parked();
    frame(window, cx);

    // 筛选生效；合计和底座按 closed_only 算出来的一致，且不超过之前的
    let filter_after = state(&page, cx, |page, _| page.filter());
    assert!(filter_after.closed_only, "勾选后筛选要带上 closed_only");
    let after = cx.update(|cx| {
        let mut closed = filter_after.clone();
        closed.closed_only = true;
        total_cents(&service(&shell, cx), &closed, "gross")
    });
    assert!(
        after <= before,
        "只看已封账后合计不应变大：{after} <= {before}"
    );
    assert_eq!(
        state(&page, cx, |page, _| page.caption("chart-monthly-gross")),
        Some(format!("合计 {} 元", format_cents(after))),
    );
    assert!(
        !state(&page, cx, |page, _| page.summary_text().contains("编辑中")),
        "只看已封账后期间说明不再提编辑中的月份",
    );
}

/// 人员范围切到"全部"：各部门人数图的合计从在岗人数变成未作废人数。
#[gpui_kit::test]
fn the_scope_switch_changes_the_headcount_total(cx: &mut TestAppContext) {
    let (window, shell) = open_sample_shell(cx);
    navigate(window, &shell, cx);
    let page = cx.update(|cx| page(&shell, cx));

    let on_duty = cx.update(|cx| {
        headcount_total(
            &service(&shell, cx),
            HeadcountDimension::Department,
            Some(&on_duty_statuses()),
        )
    });
    assert_eq!(
        state(&page, cx, |page, _| page
            .caption("chart-department-headcount")),
        Some(format!("共 {on_duty} 人")),
    );

    // Choice::select 不发 Confirm 事件（程序改选中不发事件），这里和真实回调一样显式重算
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.scope.select("all", window, cx);
            page.recompute(cx);
        });
    });
    cx.executor().run_until_parked();
    frame(window, cx);

    let listed = hr_app::sample::listed_count();
    assert!(
        listed > on_duty as usize,
        "示例库里未作废的人应多于在岗的：{listed} > {on_duty}"
    );
    assert!(state(&page, cx, |page, _| page.scope_all()));
    assert_eq!(
        state(&page, cx, |page, _| page
            .caption("chart-department-headcount")),
        Some(format!("共 {listed} 人")),
    );
}

/// 起始月份填成晚于结束月份：出错横幅出现，工资、社保两组变空状态，人员结构那组照常。
#[gpui_kit::test]
fn a_reversed_range_shows_the_error_but_keeps_the_headcount(cx: &mut TestAppContext) {
    let (window, shell) = open_sample_shell(cx);
    navigate(window, &shell, cx);
    let page = cx.update(|cx| page(&shell, cx));

    // 起始月份改成 2027-01，晚于默认的结束月份
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        type_into(window, "charts-from", "2027-01", cx);
    });
    cx.executor().run_until_parked();
    frame(window, cx);

    assert!(
        state(&page, cx, |page, _| page.problem().is_some()),
        "起始晚于结束要记下问题",
    );
    let _unused = cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("charts-error").is_some(),
            "筛选卡片下面要有出错横幅"
        );
        // 人员结构那组照常
        assert!(
            window
                .find("chart-department-headcount")
                .bounds()
                .size
                .height
                >= px(200.)
        );
    });
    assert!(
        !state(&page, cx, |page, _| page.has_chart("chart-monthly-gross")),
        "工资组要变空状态",
    );
    assert!(
        !state(&page, cx, |page, _| page
            .has_chart("chart-monthly-social-unit")),
        "社保组要变空状态",
    );

    // 滚到底确认工资、社保的卡片上放的是空状态说明，不是 260px 的图容器
    scroll_to_bottom(window, cx);
    let _unused = cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("chart-social-unit-by-kind-empty").is_some(),
            "险种构成是空状态"
        );
        assert!(
            window
                .try_find("chart-department-social-unit-empty")
                .is_some(),
            "部门单位缴纳是空状态"
        );
        assert!(
            window.try_find("chart-department-social-unit").is_none(),
            "不该有图表容器"
        );
    });
}

/// 逐月图的时间轴给没有工资表的月份留着位置（示例库 9、10 月没有工资表）：类目是连续的
/// 五个月，那两个月没有数、说明里点名；编辑中的 12 月带星。原来跳过这两个月，
/// 8 月和 11 月在图上挨在一起，看上去像相邻的两个月。
#[gpui_kit::test]
fn monthly_charts_keep_the_months_without_payroll(cx: &mut TestAppContext) {
    let (window, shell) = open_sample_shell(cx);
    navigate(window, &shell, cx);
    let page = cx.update(|cx| page(&shell, cx));

    let (points, shown, notes) = state(&page, cx, |page, _| {
        (
            page.points("chart-monthly-gross"),
            page.shown_labels("chart-monthly-gross"),
            page.notes("chart-monthly-gross"),
        )
    });
    let labels: Vec<&str> = points.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(
        labels,
        ["2026-08", "2026-09", "2026-10", "2026-11", "2026-12"]
    );
    assert!(
        points[0].1 > 0 && points[3].1 > 0 && points[4].1 > 0,
        "有工资表的月份有数"
    );
    assert_eq!((points[1].1, points[2].1), (0, 0), "没有工资表的月份没有数");
    assert_eq!(shown[4], "2026-12*", "编辑中的月份带星");
    assert_eq!(shown[0], "2026-08", "已封账的月份不带星");
    assert_eq!(
        notes,
        [
            "2026-09、2026-10 没有工资表，柱位留空",
            "* 2026-12 还在编辑，数字还会变",
        ]
    );

    // 勾上"只看已封账的月份"：编辑中的 12 月不在图里，星号和那条说明都没有
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("charts-closed-only", cx);
    });
    cx.executor().run_until_parked();
    frame(window, cx);
    let (labels, notes) = state(&page, cx, |page, _| {
        (
            page.shown_labels("chart-monthly-gross"),
            page.notes("chart-monthly-gross"),
        )
    });
    assert_eq!(labels[4], "2026-12*", "编辑中的 12 月还留着位置、带星");
    assert_eq!(
        notes,
        [
            "2026-09、2026-10 没有工资表，柱位留空",
            "* 2026-12 还在编辑，按“只看已封账的月份”没有计入",
        ],
        "只看已封账时说明改成“没有计入”"
    );
    let december = state(&page, cx, |page, _| page.points("chart-monthly-gross"))[4].1;
    assert_eq!(december, 0, "被筛掉的月份不画柱");
}

/// "在岗状态分布"统计全部未作废的档案，不跟着"人员范围"走（评审：默认"在职"范围下
/// 原来只有一根柱子，看不出人员是怎么分布的）。
#[gpui_kit::test]
fn the_status_chart_counts_everyone_whatever_the_scope(cx: &mut TestAppContext) {
    let (window, shell) = open_sample_shell(cx);
    navigate(window, &shell, cx);
    let page = cx.update(|cx| page(&shell, cx));
    assert!(
        !state(&page, cx, |page, _| page.scope_all()),
        "默认范围是在职"
    );

    let listed = hr_app::sample::listed_count();
    assert_eq!(
        state(&page, cx, |page, _| page.caption("chart-status")),
        Some(format!("共 {listed} 人")),
        "在岗状态分布的人数是全部未作废的人"
    );
    let statuses = state(&page, cx, |page, _| page.points("chart-status"));
    assert!(
        statuses.len() >= 2,
        "应画出两种以上的在岗状态：{statuses:?}"
    );
    assert!(
        statuses.iter().all(|(_, count)| *count > 0),
        "只画有人数的状态：{statuses:?}"
    );

    // 别的人数图照旧跟着人员范围走
    let on_duty = cx.update(|cx| {
        headcount_total(
            &service(&shell, cx),
            HeadcountDimension::Department,
            Some(&on_duty_statuses()),
        )
    });
    assert!(
        (on_duty as usize) < listed,
        "示例库里在岗的人应少于未作废的人"
    );
    assert_eq!(
        state(&page, cx, |page, _| page
            .caption("chart-department-headcount")),
        Some(format!("共 {on_duty} 人")),
    );
    let _unused = window;
}

/// 饼图扇区旁边的文字带占比（评审：原来要悬停才看得到），占比按整数"分"算、合计 100% 左右；
///按部门的图跟着组织架构的顺序（和「工资及社保报表」一致）。
#[gpui_kit::test]
fn pie_slices_show_their_share_and_departments_follow_the_org_order(cx: &mut TestAppContext) {
    let (window, shell) = open_sample_shell(cx);
    navigate(window, &shell, cx);
    let page = cx.update(|cx| page(&shell, cx));

    let (slices, values) = state(&page, cx, |page, _| {
        (
            page.shown_labels("chart-category-pie"),
            page.points("chart-category-pie"),
        )
    });
    assert_eq!(slices.len(), values.len());
    assert!(slices.len() >= 2, "示例库里应有两类以上的人：{slices:?}");
    let total: i64 = values.iter().map(|(_, value)| value).sum();
    for ((label, value), shown) in values.iter().zip(&slices) {
        // 占比按 0.1% 四舍五入（整数算，和页面一个口径）
        let tenths = (value * 1000 + total / 2) / total;
        assert_eq!(
            shown,
            &format!("{label} {}.{:01}%", tenths / 10, tenths % 10),
            "扇区旁边应是“类目 + 占比”"
        );
    }

    let order: Vec<String> = cx.update(|cx| {
        service(&shell, cx)
            .department_options()
            .into_iter()
            // 下拉里的文字带层级缩进，表里和图上是部门名本身
            .map(|option| option.label.trim().to_string())
            .collect()
    });
    let drawn: Vec<String> = state(&page, cx, |page, _| {
        page.points("chart-department-net")
            .into_iter()
            .map(|(label, _)| label)
            .collect()
    });
    let expected: Vec<String> = order
        .iter()
        .filter(|label| drawn.contains(label))
        .cloned()
        .collect();
    assert_eq!(drawn, expected, "各部门实发工资按组织架构的先后排");

    // 人员结构的"各部门人数"也是同一个顺序（领域层按名称排，页面按组织顺序重排）
    let headcount: Vec<String> = state(&page, cx, |page, _| {
        page.points("chart-department-headcount")
            .into_iter()
            .map(|(label, _)| label)
            .collect()
    });
    let expected: Vec<String> = order
        .iter()
        .filter(|label| headcount.contains(label))
        .cloned()
        .collect();
    assert_eq!(headcount, expected, "各部门人数按组织架构的先后排");
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 空库：人员结构的图是空状态，工资、社保两组全部是空状态，没有任何图表容器。
#[gpui_kit::test]
fn an_empty_database_shows_only_empty_states(cx: &mut TestAppContext) {
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(empty_service(PREFIX), cx);
    navigate(window, &shell, cx);
    let page = cx.update(|cx| page(&shell, cx));

    // 一个图表容器都没有
    let drawn: Vec<String> = state(&page, cx, |page, _| {
        CHART_IDS
            .iter()
            .filter(|id| page.has_chart(id))
            .map(|id| id.to_string())
            .collect()
    });
    assert!(drawn.is_empty(), "空库一张图都不画，画了：{drawn:?}");
    let _unused = cx.update_window(window, |_, window, _| {
        assert!(window.try_find("chart-department-headcount").is_none());
        // 人员结构的空状态在首屏就能看到
        assert!(
            window
                .try_find("chart-department-headcount-empty")
                .is_some()
        );
        assert!(window.try_find("chart-category-pie-empty").is_some());
    });

    // 工资、社保组在滚动区下面：滚到底看它们的空状态
    scroll_to_bottom(window, cx);
    let _unused = cx.update_window(window, |_, window, _| {
        assert!(window.try_find("chart-monthly-gross-empty").is_some());
        assert!(window.try_find("chart-monthly-social-unit-empty").is_some());
        assert!(window.try_find("chart-department-headcount").is_none());
    });
    assert!(
        state(&page, cx, |page, _| page
            .summary_text()
            .contains("还没有工资表")),
        "空库的期间说明要说还没有工资表",
    );
}

/// 全部图表的编号（空库用例用它断言"一张图都没有"）。
const CHART_IDS: [&str; 17] = [
    "chart-department-headcount",
    "chart-category-pie",
    "chart-age-bands",
    "chart-gender-pie",
    "chart-education",
    "chart-status",
    "chart-monthly-gross",
    "chart-monthly-net",
    "chart-monthly-tax",
    "chart-monthly-cost",
    "chart-department-gross-pie",
    "chart-department-net",
    "chart-monthly-social-unit",
    "chart-monthly-social-person",
    "chart-social-unit-by-kind",
    "chart-social-person-by-kind",
    "chart-department-social-unit",
];
