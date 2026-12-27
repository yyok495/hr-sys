//! 员工详情"工资社保"年度页签的界面用例（2026-12-26）：年度下拉、逐月表、
//! 全年合计、点选月份的明细、不计发的人、换年度、空库、页签条。用编造的示例库。
//!
//! 断言"画出来的值"靠界面上带编号和无障碍名称的元素（`aria_label`）：无头窗口里
//! 主页面被 gpui fast 的视图保留，`test_support::texts` 的文字快照里没有它的文字
//! （对话框、弹层才有），这也是详情页"现行生活费"那一行的既有做法。

#![cfg(windows)]

mod common;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, ElementId, Entity, TestAppContext, Window, point, px,
};
use hr_app::{EmployeeFilter, EmployeeId, HrService};
use hr_domain::dates::{YearMonth, parse_day};
use hr_domain::model::codes;
use hr_domain::money::format_cents;
use hr_domain::pay_model::PayMonth;
use hr_ui::AppShell;
use hr_ui::pages::employees::{DetailTab, EmployeesPage, PayYearPane};

use common::{empty_service, open_shell, open_shell_with};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_year_";

/// 逐月表第 `ix` 行的元素编号（和员工列表同名的行要靠 `within` 限定范围才点得准）。
fn table_row(ix: usize) -> ElementId {
    ElementId::from(("row", ix))
}

/// 打开员工档案页的实体。
fn employees_page(shell: &Entity<AppShell>, cx: &App) -> Entity<EmployeesPage> {
    shell.read(cx).pages().employees.clone()
}

/// "工资社保"页签的实体。
fn pay_year_pane(page: &Entity<EmployeesPage>, cx: &App) -> Entity<PayYearPane> {
    page.read(cx).pay_year_pane()
}

/// 按姓名找一名示例员工的编号。
fn employee_named(shell: &Entity<AppShell>, cx: &App, name: &str) -> EmployeeId {
    shell
        .read(cx)
        .service()
        .employees(&EmployeeFilter::default())
        .expect("员工列表")
        .into_iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("示例数据里应有「{name}」"))
        .id
}

/// 某个人某一年里某个月的事实（测试对照用，取数口径和页面一致）。
fn fact_of(
    service: &HrService,
    id: EmployeeId,
    year: i32,
    month: YearMonth,
) -> hr_domain::report::MonthFacts {
    service
        .employee_pay_year(id, year)
        .expect("取年度事实")
        .into_iter()
        .find(|fact| fact.month == month)
        .unwrap_or_else(|| panic!("应有 {month:?} 的事实"))
}

/// 某个元素的无障碍名称（界面上带 `aria_label` 的值元素靠它断言画没画、画的什么）。
fn label_of(window: &Window, id: impl Into<ElementId>) -> String {
    window.find(id).label().unwrap_or_default().to_string()
}

/// `scope` 范围内某个元素的无障碍名称。
fn label_within(window: &mut Window, scope: &'static str, id: impl Into<ElementId>) -> String {
    window
        .within(scope)
        .find(id)
        .label()
        .unwrap_or_default()
        .to_string()
}

/// 把详情内容区往下滚一段（页面内容比可视区高，表格靠下的行要先滚进来才点得到）。
/// 滚动是动画：把时钟拨过去再画一帧。
fn scroll_body(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.scroll(
            "employee-detail-body",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-200.))),
            cx,
        );
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 测试月份。
fn ym(year: i16, month: i8) -> YearMonth {
    YearMonth::new(year, month).expect("测试月份有效")
}

/// 选中张三丰、切到"工资社保"页签：年度下拉、逐月表、默认选中都在。
#[gpui_kit::test]
fn pay_tab_shows_the_year_and_the_month_table(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = cx.update(|cx| employee_named(&shell, cx, "张三丰"));
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open(id, DetailTab::Pay, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("employee-tab-pay").visible(),
            "页签容器要画出来"
        );
        assert!(
            window.find("employee-pay-year").visible(),
            "年度下拉要画出来"
        );
        let pane = pay_year_pane(&page, cx);
        assert_eq!(pane.read(cx).year(), Some(2026), "示例库只有 2026 一年");
        // 逐月表画出来了：高度至少是表头加三行，第 0 行和最后一行都找得到
        let table = window.within("employee-pay-table").find("table");
        let height = table.bounds().size.height;
        assert!(
            f32::from(height) >= 36. + 3. * 44.,
            "逐月表要有表头加三行的高度：{height:?}"
        );
        assert!(
            window
                .within("employee-pay-table")
                .try_find(table_row(0))
                .is_some(),
            "第一行（2026-08）要画出来"
        );
        assert!(
            window
                .within("employee-pay-table")
                .try_find(table_row(2))
                .is_some(),
            "第三行（2026-12）要画出来"
        );
        // 示例库 2026-12 还在编辑：提醒"数字还会变"要画出来，而且画在逐月表下面——
        // 放在合计块里会在 360px 的分栏里折成两行，把月份行挤出可视区（2026-12-27 真实窗口截图）。
        // 它在滚动区的可视范围之外，`visible()` 是假，所以量位置和高度，不断言可见
        let note = window.find("employee-pay-editing-note");
        let table_bounds = window.find("employee-pay-table").bounds();
        assert!(
            f32::from(note.bounds().size.height) >= 18.,
            "提醒要有一行字的高度：{:?}",
            note.bounds()
        );
        assert!(
            note.bounds().top() >= table_bounds.bottom(),
            "提醒要画在逐月表下面：提醒 {:?}，表格 {:?}",
            note.bounds(),
            table_bounds
        );
        let pane = pane.read(cx);
        assert_eq!(
            pane.month_rows(),
            vec![ym(2026, 8), ym(2026, 11), ym(2026, 12)],
            "示例库 2026 年有三个月"
        );
        assert_eq!(
            pane.selected_month(),
            Some(ym(2026, 12)),
            "默认选中这一年最晚的一个月"
        );
    });
}

/// 全年合计对得上逐月事实：合计块里的应发工资等于各月应发相加。
#[gpui_kit::test]
fn the_year_total_matches_the_monthly_facts(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = cx.update(|cx| employee_named(&shell, cx, "张三丰"));
    let page = cx.update(|cx| employees_page(&shell, cx));
    let expected = cx.update(|cx| {
        let facts = shell
            .read(cx)
            .service()
            .employee_pay_year(id, 2026)
            .expect("取年度事实");
        assert_eq!(facts.len(), 3, "张三丰 2026 年有三个月的事实");
        facts.iter().map(|fact| fact.gross_cents()).sum::<i64>()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open(id, DetailTab::Pay, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            pay_year_pane(&page, cx).read(cx).total(),
            Some(expected),
            "全年合计等于各月应发相加"
        );
        assert_eq!(
            label_within(window, "employee-pay-total", "employee-pay-total-gross"),
            format_cents(expected),
            "合计块里要有全年应发的数"
        );
    });
}

/// 点逐月表的一行：明细换成那个月（标题、工资项目、社保都跟着换）。
#[gpui_kit::test]
fn clicking_a_row_shows_that_month(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = cx.update(|cx| employee_named(&shell, cx, "张三丰"));
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open(id, DetailTab::Pay, cx));
    });
    // 内容比可视区高，表格的第 1 行在滚动区下面：先滚进来再点（AGENTS 第 10 节）
    scroll_body(window, cx);
    // 触发事件与断言结果分开（组件事件的订阅回调要等事务结束才跑）
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.within("employee-pay-table").click(table_row(1), cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let november = ym(2026, 11);
        let pane = pay_year_pane(&page, cx);
        assert_eq!(pane.read(cx).selected_month(), Some(november));
        let title = label_of(window, "employee-pay-month-title");
        assert!(
            title.contains("2026-11") && title.contains("已封账"),
            "明细标题要写月份和状态：{title}"
        );
        // 11 月的应发工资画在工资项目里（取数口径和页面一致）
        let gross = fact_of(shell.read(cx).service(), id, 2026, november).gross_cents();
        assert_eq!(
            label_within(window, "employee-pay-items", "employee-pay-item-gross"),
            format_cents(gross),
            "工资项目里要有 11 月的应发工资"
        );
        // 社保：示例库张三丰参保，险种名称以事实里的为准
        let fact = fact_of(shell.read(cx).service(), id, 2026, november);
        assert!(!fact.social.is_empty(), "张三丰 11 月应有参保事实");
        assert_eq!(
            label_within(window, "employee-pay-social", "employee-pay-social-kind-0"),
            fact.social[0].kind_name,
            "社保第一行画的是事实里的第一个险种"
        );
    });
}

/// 社保明细是一张小表（险种 | 缴费基数 | 个人 | 单位）：每个险种的个人、单位两格和事实一致，
/// 末行的"合计"等于各险种算得出来的加起来（评审：原来每个险种占三行，五个险种要滚很久才看完）。
#[gpui_kit::test]
fn the_social_table_adds_up_to_its_total_row(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = cx.update(|cx| employee_named(&shell, cx, "张三丰"));
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open(id, DetailTab::Pay, cx));
    });
    // 内容比可视区高：先滚进来（AGENTS 第 10 节）
    scroll_body(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let pane = pay_year_pane(&page, cx);
        let (selected, fact) = {
            let pane = pane.read(cx);
            let selected = pane.selected_month().expect("默认选中一个月");
            let fact = pane
                .facts()
                .iter()
                .find(|fact| fact.month == selected)
                .expect("选中的月份有事实")
                .clone();
            (selected, fact)
        };
        assert!(
            !fact.social.is_empty(),
            "张三丰 {} 应有参保事实",
            selected.display()
        );
        let shown = |window: &mut Window, cell: &str| -> String {
            label_within(window, "employee-pay-social", cell.to_string())
        };
        let mut person_total = 0;
        let mut unit_total = 0;
        for (ix, social) in fact.social.iter().enumerate() {
            let person = social
                .person_cents
                .map_or_else(|| "—".to_string(), format_cents);
            let unit = social
                .unit_cents
                .map_or_else(|| "—".to_string(), format_cents);
            assert_eq!(
                shown(window, &format!("employee-pay-social-{ix}-person")),
                person,
                "第 {ix} 个险种的个人一格"
            );
            assert_eq!(
                shown(window, &format!("employee-pay-social-{ix}-unit")),
                unit,
                "第 {ix} 个险种的单位一格"
            );
            person_total += social.person_cents.unwrap_or(0);
            unit_total += social.unit_cents.unwrap_or(0);
        }
        assert_eq!(
            shown(window, "employee-pay-social-total-person"),
            format_cents(person_total),
            "合计行的个人 = 各险种相加"
        );
        assert_eq!(
            shown(window, "employee-pay-social-total-unit"),
            format_cents(unit_total),
            "合计行的单位 = 各险种相加"
        );
    });
}

/// 社保小表里某一格的右缘（数字右对齐，比右缘就知道在不在同一列上）。
fn right_edge(window: &mut Window, cell: String) -> f32 {
    f32::from(
        window
            .within("employee-pay-social")
            .find(cell)
            .bounds()
            .right(),
    )
}

/// 量一遍小表：表头、每个险种、合计的“个人”“单位”两格右缘相同，“缴费基数”一列表头和各险种相同
/// （合计行那一格是空的）。
fn assert_social_columns_line_up(window: &mut Window, kinds: usize, what: &str) {
    for column in ["base", "person", "unit"] {
        let expected = right_edge(window, format!("employee-pay-social-head-{column}"));
        for ix in 0..kinds {
            let found = right_edge(window, format!("employee-pay-social-{ix}-{column}"));
            assert!(
                (found - expected).abs() < 1.,
                "{what}：第 {ix} 个险种的“{column}”一格右缘在 {found}，表头在 {expected}，不在同一列上"
            );
        }
        if column == "base" {
            continue;
        }
        let found = right_edge(window, format!("employee-pay-social-total-{column}"));
        assert!(
            (found - expected).abs() < 1.,
            "{what}：合计行的“{column}”一格右缘在 {found}，表头在 {expected}，不在同一列上"
        );
    }
}

/// 社保小表的三种行（表头、每个险种、合计）数字排在同一列上，默认宽度和把分栏拖宽之后都是。
/// 2026-12-27 使用者在拖宽的窗口里看到表头和数据错开：数据行的险种名没有占满剩下的宽度，
/// 三个数跟着险种名挤到了左边，分栏越宽错得越多（只对合计数的测试发现不了）。
#[gpui_kit::test]
fn the_social_table_keeps_its_columns_on_every_row(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = cx.update(|cx| employee_named(&shell, cx, "张三丰"));
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open(id, DetailTab::Pay, cx));
    });
    let kinds = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let pane = pay_year_pane(&page, cx);
            let pane = pane.read(cx);
            let selected = pane.selected_month().expect("默认选中一个月");
            pane.facts()
                .iter()
                .find(|fact| fact.month == selected)
                .expect("选中的月份有事实")
                .social
                .len()
        })
        .unwrap();
    assert!(kinds >= 2, "张三丰默认选中的月份应有几个险种：{kinds}");

    scroll_body(window, cx);
    let _unused = cx.update_window(window, |_, window, _| {
        assert_social_columns_line_up(window, kinds, "默认宽度的分栏");
    });

    // 把分隔条往左拖 200px（详情变宽，小表到了它最宽的 440px）：分隔条是跨在分界线上的 9px 一条，
    // 从详情面板左缘往右 2px 处起拖（做法同 tests/employee_split.rs）
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..5 {
            window.render_frame(cx);
        }
        let detail = window.find("employee-detail-pane").bounds();
        let from = point(detail.left() + px(2.), detail.center().y);
        let to = point(detail.left() - px(200.), from.y);
        window.drag(from, to, cx);
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    // 分栏变宽后内容重排：重新滚进来再量
    scroll_body(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..5 {
            window.render_frame(cx);
        }
        let detail = window.find("employee-detail-pane").bounds();
        assert!(
            f32::from(detail.size.width) > 500.,
            "拖过之后详情分栏应变宽：{detail:?}"
        );
        assert_social_columns_line_up(window, kinds, "拖宽之后的分栏");
    });
}

/// 换到不计发的人（魏二十五，借调）：标题写"不计发"、合计是 0、
/// 三个月的事实都没有工资数（金额格画"—"的画法在 `pay_year.rs` 的单元测试里核对）。
#[gpui_kit::test]
fn an_excluded_employee_shows_dash_and_zero_total(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let wei = cx.update(|cx| employee_named(&shell, cx, "魏二十五"));
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open(wei, DetailTab::Pay, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let pane = pay_year_pane(&page, cx);
        assert_eq!(
            pane.read(cx).month_rows().len(),
            3,
            "不计发的人三个月也各有一条事实"
        );
        let title = label_of(window, "employee-pay-month-title");
        assert!(title.contains("不计发"), "明细标题要写不计发：{title}");
        assert_eq!(pane.read(cx).total(), Some(0), "不计发的人全年应发是 0");
        for fact in pane.read(cx).facts() {
            assert!(!fact.included, "魏二十五应整年不计发");
            assert!(fact.amounts.is_empty(), "不计发的行没有工资数");
        }
    });
}

/// 换年度：服务层建一个 2027-01 的工资月份（服务层不允许补建过去的月份）之后，
/// 备选年份多出 2027，切过去只画那一个月，合计跟着变。
#[gpui_kit::test]
fn switching_to_another_year_refetches(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = cx.update(|cx| employee_named(&shell, cx, "张三丰"));
    let page = cx.update(|cx| employees_page(&shell, cx));
    // 先在示例库上建一个 2027-01 的工资月份（名单按规则带出，张三丰在岗会进名单）
    cx.update(|cx| {
        let service = shell.read(cx).service().clone();
        let month = PayMonth::new(2027, 1).expect("测试月份有效");
        let pay_date = parse_day("2027-01-25", "date").expect("日期有效");
        service
            .create_period(month, pay_date, None)
            .expect("建 2027-01 工资月份");
    });
    let pane = cx.update(|cx| pay_year_pane(&page, cx));
    let service = cx.update(|cx| shell.read(cx).service().clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open(id, DetailTab::Pay, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            pane.read(cx).years().contains(&2027),
            "show 重新取数后备选年份要有 2027"
        );
        pane.update(cx, |pane, cx| pane.set_year(2027, service.clone(), cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            pay_year_pane(&page, cx).read(cx).month_rows(),
            vec![ym(2027, 1)],
            "2027 年只有新建的那一个月"
        );
        let expected = shell
            .read(cx)
            .service()
            .employee_pay_year(id, 2027)
            .expect("取 2027 年的事实")
            .iter()
            .map(|fact| fact.gross_cents())
            .sum::<i64>();
        assert_eq!(
            pay_year_pane(&page, cx).read(cx).total(),
            Some(expected),
            "合计跟着换到 2027 年"
        );
        assert_eq!(
            label_within(window, "employee-pay-total", "employee-pay-total-gross"),
            format_cents(expected),
            "合计块里画的是 2027 年的数"
        );
        assert!(
            window
                .within("employee-pay-table")
                .try_find(table_row(0))
                .is_some(),
            "逐月表要画出一行"
        );
    });
}

/// 空库：登记一名员工后打开页签，只有引导说明，没有表格也没有合计块。
#[gpui_kit::test]
fn an_empty_database_shows_the_placeholder(cx: &mut TestAppContext) {
    cx.update(hr_ui::init);
    let service = service_with_one_employee(empty_service("hr_sys_ui_pay_year_empty_"));
    let (window, shell) = open_shell_with(service, cx);
    let id = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .employees(&EmployeeFilter::default())
            .expect("员工列表")
            .first()
            .expect("应有一名员工")
            .id
    });
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open(id, DetailTab::Pay, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("employee-pay-empty").visible(),
            "没有工资表时要显示引导说明"
        );
        assert!(
            window.try_find("employee-pay-table").is_none(),
            "空库不出逐月表"
        );
        assert!(
            window.try_find("employee-pay-total").is_none(),
            "空库不出合计块"
        );
        assert!(
            window.try_find("employee-pay-editing-note").is_none(),
            "没有编辑中的月份就不出提醒"
        );
    });
}

/// 页签条：8 个页签都在，"工资社保"排第三个（详情分栏默认 360px 只放得下前六七个页签，
/// 排在最后的话默认宽度下看不见——2026-12-26 真实窗口截图），最后一个页签的右缘不超出详情分栏
/// （无头测试里中文字形窄，这一条只能兜底；真实窗口由主会话核对）。
#[gpui_kit::test]
fn the_tab_bar_keeps_eight_tabs_inside_the_pane(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = cx.update(|cx| employee_named(&shell, cx, "张三丰"));
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open(id, DetailTab::Basic, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let tabs = window.find_all_by_role(gpui_kit::Role::Tab);
        let labels: Vec<&str> = tabs.iter().map(|tab| tab.label().unwrap_or("")).collect();
        assert_eq!(tabs.len(), 8, "详情页签应有 8 个：{labels:?}");
        assert_eq!(
            labels,
            [
                "基本信息",
                "合同",
                "工资社保",
                "教育",
                "职称",
                "履历",
                "考核",
                "离职内退"
            ],
            "页签的顺序（枚举顺序即页签条顺序）"
        );
        let last = tabs.last().expect("至少有一个页签");
        let pane = window.find("employee-detail-pane").bounds();
        assert!(
            last.bounds().right() <= pane.right(),
            "最后一个页签的右缘不应超出详情分栏：{:?} / {:?}",
            last.bounds(),
            pane
        );
    });
}

/// 一个只有单位、部门、一名员工（编造信息）的库：空库场景里打开详情用。
fn service_with_one_employee(service: std::sync::Arc<HrService>) -> std::sync::Arc<HrService> {
    let mut unit = hr_domain::model::Unit {
        id: hr_domain::model::UnitId(0),
        code: "PYY".to_string(),
        name: "年度页签测试单位".to_string(),
        short_name: "年度测试".to_string(),
        sort_order: 0,
        status: hr_domain::model::ItemStatus::Active,
    };
    service.save_unit(&mut unit).expect("建单位");
    let mut department = hr_domain::model::Department {
        id: hr_domain::model::DepartmentId(0),
        unit_id: unit.id,
        parent_id: None,
        code: "PYY01".to_string(),
        name: "年度页签测试部".to_string(),
        sort_order: 0,
        status: hr_domain::model::ItemStatus::Active,
    };
    service.save_department(&mut department).expect("建部门");
    let category = service
        .dict_options(codes::dict::PERSON_CATEGORY)
        .expect("人员类别的取值")
        .into_iter()
        .next()
        .expect("字典里至少有一个启用的人员类别")
        .0;
    let entry = parse_day("2020-01-06", "date").expect("日期有效");
    let mut employee = hr_domain::model::Employee::new(hr_domain::model::EmployeeInput {
        employee_no: "E2026999".to_string(),
        name: "空页签测试".to_string(),
        id_number: hr_app::sample::sample_id_number("1992-03-04", "male", 88),
        company_entry_date: Some(entry),
        first_entry_date: Some(entry),
        department_id: Some(department.id),
        category_code: Some(category),
        employment_status: codes::status::ON_DUTY.to_string(),
        address: "某市某区示例路 2 号".to_string(),
        emergency_contact_name: "陈某某".to_string(),
        emergency_contact_relationship: Some("spouse".to_string()),
        emergency_contact_phone: "13800008888".to_string(),
        ..hr_domain::model::EmployeeInput::default()
    });
    service
        .save_employee(&mut employee)
        .expect("登记空库场景的员工");
    service
}
