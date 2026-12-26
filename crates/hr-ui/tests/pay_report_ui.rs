//! "工资及社保报表"页的界面测试：默认按部门出汇总、合计能和工资表逐月相加对上、
//! 逐人维度多"部门"列并能跳到档案、分月模式摆月份列、只看已封账、起止颠倒要报错、
//! 组织范围收窄结果、导出写文件、空库给引导；评审后补的：点表头排序（合计留在最后）、
//! 逐人表的"计发月数"、缺月份的格、口径说明对话框。
//!
//! 每个用例在自己的临时目录里建服务（编造示例库或空库），导出的文件也写在临时目录里。

#![cfg(windows)]

use std::collections::HashSet;
use std::path::PathBuf;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, Entity, Role, TestAppContext};
use hr_app::HrService;
use hr_domain::dates::YearMonth;
use hr_domain::pay_model::{PayMonth, codes::pay_item};
use hr_domain::report::{ReportCell, ReportDimension, ReportTable, col, sort_rows};
use hr_ui::pages::pay_report::PayReportPage;
use hr_ui::{AppShell, Page};

mod common;

use common::{empty_service, open_shell, open_shell_with};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_report_";

/// 表格画出来的最低高度：表头 + 两行（数据行至少要有地方画）。
const MIN_TABLE_HEIGHT: f32 = 36. + 2. * 44.;

/// 本用例的临时目录（放导出的文件），测完留给下一次运行清。
fn temp_dir() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "{PREFIX}{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

/// 打开外壳并切到报表页，返回窗口、外壳和页面实体。
fn open_report(
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<AppShell>, Entity<PayReportPage>) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| shell.read(cx).pages().pay_report.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::PayReport, cx));
        window.render_frame(cx);
    });
    cx.executor().run_until_parked();
    (window, shell, page)
}

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn state<T>(
    page: &Entity<PayReportPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&PayReportPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

/// 在窗口里改一次页面状态，再把事件跑完、画几帧（"触发"与"断言"分开）。
fn act(
    window: AnyWindowHandle,
    page: &Entity<PayReportPage>,
    cx: &mut TestAppContext,
    change: impl FnOnce(
        &mut PayReportPage,
        &mut gpui_kit::Window,
        &mut gpui_kit::Context<PayReportPage>,
    ),
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| change(page, window, cx));
        window.render_frame(cx);
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
}

/// 合计行里某一列的格（按列编码找，不按位置猜）。
fn total_cell(page: &PayReportPage, key: &str, _: &App) -> ReportCell {
    let table = page.table().expect("应有结果表");
    let ix = table
        .columns
        .iter()
        .position(|column| column.key == key)
        .expect("结果表里应有这一列");
    table
        .rows
        .iter()
        .find(|row| row.is_total)
        .expect("应有合计行")
        .cells[ix]
        .clone()
}

/// 示例库的三个工资月份（2026-08、2026-11 已封账，2026-12 编辑中）。
fn sample_month(year: i16, month: i8) -> PayMonth {
    PayMonth(YearMonth::new(year, month).expect("测试月份有效"))
}

/// 结果表各行第一格的文字（看行序用；合计行是"合计"）。
fn labels_of(table: &ReportTable) -> Vec<String> {
    table
        .rows
        .iter()
        .map(|row| match row.cells.first() {
            Some(ReportCell::Text(text)) => text.clone(),
            _ => String::new(),
        })
        .collect()
}

/// 结果表里某一列的下标（按列编码找）。
fn column_ix(page: &Entity<PayReportPage>, cx: &mut TestAppContext, key: &str) -> usize {
    state(page, cx, |page, _| {
        page.table()
            .expect("应有结果表")
            .columns
            .iter()
            .position(|column| column.key == key)
            .unwrap_or_else(|| panic!("结果表里应有 {key} 列"))
    })
}

/// 点一下某一列表头右端的排序图标。组件库只把点击挂在图标上（编号 `("icon-sort", 列号)`），
/// 点表头的文字不排序——所以按图标点，和真人一样。
fn click_sort_icon(
    window: AnyWindowHandle,
    page: &Entity<PayReportPage>,
    cx: &mut TestAppContext,
    key: &str,
) {
    let ix = column_ix(page, cx, key);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(ElementId::from(("icon-sort", ix)), cx);
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
}

/// 三个示例月份里，`included` 行某工资项目的金额之和（测试独立算一份，和页面合计对）。
fn sum_over_sample_months(service: &HrService, code: &str) -> i64 {
    [(2026, 8), (2026, 11), (2026, 12)]
        .iter()
        .map(|(year, month)| {
            let view = service
                .payroll(sample_month(*year, *month))
                .expect("示例库里这个月有工资表");
            view.lines
                .iter()
                .filter(|line| line.included)
                .filter_map(|line| line.amounts.get(code).copied().flatten())
                .sum::<i64>()
        })
        .sum()
}

// ---------------------------------------------------------------------------
// 用例
// ---------------------------------------------------------------------------

/// 默认打开：按部门出汇总，表格画出来了，行数和标题都来自服务层。
#[gpui_kit::test]
fn default_view_shows_the_department_summary(cx: &mut TestAppContext) {
    let (window, shell, page) = open_report(cx);
    let service = cx.update(|cx| shell.read(cx).service().clone());

    // 表格真的画出来了：有高度、第 0 行找得到
    cx.update_window(window, |_, window, _| {
        let tables = window.find_all("table");
        assert!(!tables.is_empty(), "应画出报表表格");
        for table in &tables {
            let height = f32::from(table.bounds().size.height);
            assert!(height >= MIN_TABLE_HEIGHT, "表格只有 {height}px 高");
        }
        assert!(
            !window.find_all(ElementId::from(("row", 0usize))).is_empty(),
            "第 0 行没有画出来"
        );
        // 说明行也画出来了
        assert!(
            window.try_find("pay-report-summary").is_some(),
            "说明行应画出来"
        );
    })
    .expect("读界面");

    // 行数 = 服务层结果的行数 − 1（合计行不算）
    let expected = state(&page, cx, |page, _| {
        let filter = page.filter();
        let table = service
            .pay_report(filter, ReportDimension::Department, None)
            .expect("服务层能出这张表");
        (table.rows.len() - 1, table.caption.clone())
    });
    let rows = state(&page, cx, |page, _| page.row_count());
    assert_eq!(rows, expected.0, "数据行数应等于服务层结果的行数 − 1");

    // 结果行的短标题来自服务层（"汇总（2026-08 至 2026-12，按部门）"）
    let caption = state(&page, cx, |page, _| {
        page.table().expect("应有结果表").caption.clone()
    });
    assert_eq!(caption, expected.1, "结果行的短标题应是服务层给的");
    assert!(
        caption.starts_with("汇总（2026-08 至 2026-12，按部门）"),
        "短标题应带期间和维度：{caption}"
    );

    // 期间里有编辑中的月份（示例库的 2026-12）：结果行带标签；"只看已封账"和"口径说明"也在这一行
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("pay-report-open-months").is_some(),
            "有编辑中的月份时应画出标签"
        );
        assert!(
            window.try_find("pay-report-closed-only").is_some(),
            "'只看已封账的月份'应在结果行"
        );
        assert!(
            window.try_find("pay-report-notes").is_some(),
            "'口径说明'按钮应画出来"
        );
        assert!(
            window.try_find("pay-report-note").is_some(),
            "缺月份的说明应画出来"
        );
    })
    .expect("读界面");
    let missing = state(&page, cx, |page, _| page.missing_months_text());
    assert_eq!(
        missing.as_deref(),
        Some("2026-09、2026-10 没有工资表，表里画“—”。"),
        "示例库 9、10 月没有工资表"
    );

    // 导出按钮可用（有结果）
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let button = window.find("pay-report-export");
        assert!(button.disabled() != Some(true), "有结果时导出按钮应可用");
    })
    .expect("读界面");
}

/// 合计行的应发工资、实发工资，等于把三个示例月份的工资表逐月相加（测试独立算一份）。
#[gpui_kit::test]
fn total_row_matches_the_payroll_sums(cx: &mut TestAppContext) {
    let (window, shell, page) = open_report(cx);
    let service = cx.update(|cx| shell.read(cx).service().clone());

    let gross = sum_over_sample_months(&service, pay_item::GROSS_PAY);
    let net = sum_over_sample_months(&service, pay_item::NET_PAY);
    assert_ne!(gross, 0, "示例数据里应有应发工资");

    let (page_gross, page_net) = state(&page, cx, |page, cx| {
        (
            total_cell(page, col::GROSS, cx),
            total_cell(page, col::NET, cx),
        )
    });
    assert_eq!(
        page_gross,
        ReportCell::Money(gross),
        "合计行的应发工资应对得上"
    );
    assert_eq!(page_net, ReportCell::Money(net), "合计行的实发工资应对得上");
    let _unused = window;
}

/// 换了统计维度，第一列的表头要跟着换：按部门 / 按人员类别 / 按职级的列编码一模一样，
/// 只有表头不同。2026-12-26 真实窗口截图里，换成按人员类别之后第一列还写着"部门"。
#[gpui_kit::test]
fn switching_the_dimension_renames_the_first_header(cx: &mut TestAppContext) {
    let (window, _shell, page) = open_report(cx);
    let first_header = |window: AnyWindowHandle, cx: &mut TestAppContext| -> String {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window
                .find_all_by_role(Role::ColumnHeader)
                .first()
                .and_then(|header| header.label())
                .map(|label| label.to_string())
                .unwrap_or_default()
        })
        .expect("读界面")
    };
    assert_eq!(first_header(window, cx), "部门", "默认按部门");

    act(window, &page, cx, |page, window, cx| {
        page.pick_dimension("category", window, cx)
    });
    assert_eq!(
        first_header(window, cx),
        "人员类别",
        "换成按人员类别后第一列的表头"
    );

    act(window, &page, cx, |page, window, cx| {
        page.pick_dimension("grade", window, cx)
    });
    assert_eq!(first_header(window, cx), "职级", "换成按职级后第一列的表头");
}

/// 切到"按人员（逐人）"：多出"部门"列，行数是期间里出现在工资表里的人数；
/// 选中第 0 行出现"查看这个人"按钮，点了到档案的"工资社保"页签。
#[gpui_kit::test]
fn employee_dimension_adds_the_department_column_and_jumps(cx: &mut TestAppContext) {
    let (window, shell, page) = open_report(cx);
    let service = cx.update(|cx| shell.read(cx).service().clone());

    act(window, &page, cx, |page, window, cx| {
        page.pick_dimension("employee", window, cx)
    });

    let expected = state(&page, cx, |page, _| {
        let filter = page.filter();
        let facts = service
            .pay_facts(
                filter.from.expect("有起始月份"),
                filter.to.expect("有结束月份"),
            )
            .expect("能取到事实");
        let people = facts
            .iter()
            .map(|fact| fact.employee)
            .collect::<HashSet<_>>();
        let has_department_column = page
            .table()
            .expect("应有结果表")
            .columns
            .iter()
            .any(|column| column.key == col::DEPARTMENT);
        (people.len(), has_department_column)
    });
    let rows = state(&page, cx, |page, _| page.row_count());
    assert_eq!(rows, expected.0, "逐人一行，行数应是期间里出现过的人数");
    assert!(expected.1, "逐人维度应多出'部门'列");

    // 选中第 0 行：说明行右边出现"查看这个人"的按钮
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click(ElementId::from(("row", 0usize)), cx);
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("pay-report-open-employee").is_some(),
            "选中一行后应出现'查看这个人'按钮"
        );
        window.click("pay-report-open-employee", cx);
    });
    cx.executor().run_until_parked();

    // 到了员工档案，停在"工资社保"页签（那一页的画面对着 `pay-year-pane`）
    assert_eq!(cx.update(|cx| shell.read(cx).page()), Page::Employees);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("pay-year-pane").is_some(),
            "应停在'工资社保'页签"
        );
    });
}

/// 切到"分月"：列里摆着期间内每个月（编辑中的带注）和"合计"。
#[gpui_kit::test]
fn monthly_mode_lists_the_months_and_the_total(cx: &mut TestAppContext) {
    let (_window, _shell, page) = open_report(cx);

    act(_window, &page, cx, |page, window, cx| {
        page.pick_mode("monthly", window, cx)
    });

    let labels = state(&page, cx, |page, _| {
        page.table()
            .expect("应有结果表")
            .columns
            .iter()
            .map(|column| column.label.clone())
            .collect::<Vec<_>>()
    });
    for wanted in ["2026-08", "2026-11", "2026-12（编辑中）", "合计"] {
        assert!(
            labels.iter().any(|label| label == wanted),
            "分月的列里应有 {wanted}（现在有：{labels:?}）"
        );
    }
    // 期间 2026-08 至 2026-12：维度值 + 五个月 + 合计
    assert_eq!(labels.len(), 7, "列应是 维度值 + 五个月 + 合计：{labels:?}");
}

/// 勾"只看已封账的月份"：编辑中的 2026-12 列注消失，合计行等于带 `closed_only` 的服务层结果。
#[gpui_kit::test]
fn closed_only_drops_the_open_month_column(cx: &mut TestAppContext) {
    let (window, shell, page) = open_report(cx);
    let service = cx.update(|cx| shell.read(cx).service().clone());

    act(window, &page, cx, |page, window, cx| {
        page.pick_mode("monthly", window, cx)
    });
    let before = state(&page, cx, |page, _| {
        page.table()
            .expect("应有结果表")
            .columns
            .iter()
            .any(|column| column.label == "2026-12（编辑中）")
    });
    assert!(before, "勾选前应有'2026-12（编辑中）'这一列");

    act(window, &page, cx, |page, window, cx| {
        page.set_closed_only(true, window, cx)
    });

    let (still_has_month, total) = state(&page, cx, |page, cx| {
        let columns = &page.table().expect("应有结果表").columns;
        let open = columns
            .iter()
            .any(|column| column.label == "2026-12（编辑中）");
        (open, total_cell(page, col::TOTAL, cx))
    });
    assert!(!still_has_month, "勾选后不应再有'2026-12（编辑中）'这一列");

    let expected = state(&page, cx, |page, _| {
        let mut filter = page.filter();
        filter.closed_only = true;
        let table = service
            .pay_report(
                filter,
                ReportDimension::Department,
                Some(hr_domain::report::ReportMeasure::Headcount),
            )
            .expect("服务层能出这张表");
        let ix = table
            .columns
            .iter()
            .position(|column| column.key == col::TOTAL)
            .expect("应有合计列");
        table
            .rows
            .iter()
            .find(|row| row.is_total)
            .expect("应有合计行")
            .cells[ix]
            .clone()
    });
    assert_eq!(total, expected, "合计列应等于只看已封账的服务层结果");
}

/// 起始月份填成晚于结束的月份：出错条出现（服务层原话），表格不画。
#[gpui_kit::test]
fn a_reversed_range_shows_the_error(cx: &mut TestAppContext) {
    let (window, _shell, page) = open_report(cx);
    let rows_before = state(&page, cx, |page, _| page.row_count());
    assert!(rows_before > 0, "示例库里默认期间应有数据");

    act(window, &page, cx, |page, window, cx| {
        page.set_from("2027-01", window, cx)
    });

    let _unused = cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("pay-report-error").is_some(),
            "出错条应画出来"
        );
        assert!(window.try_find("table").is_none(), "出错时不画表格");
    });
    let problem = state(&page, cx, |page, _| {
        page.problem().unwrap_or_default().to_string()
    });
    assert!(
        problem.contains("起始月份不能晚于结束月份"),
        "出错说明应是服务层的原话：{problem}"
    );
}

/// 组织范围选一个部门：行数不比全部时多，合计行等于带展开后部门集合的服务层结果。
#[gpui_kit::test]
fn department_scope_narrows_the_rows(cx: &mut TestAppContext) {
    let (window, shell, page) = open_report(cx);
    let service = cx.update(|cx| shell.read(cx).service().clone());

    let rows_before = state(&page, cx, |page, _| page.row_count());
    // 组织范围下拉：0 是"全部部门"，1 是第一个部门（示例库的部门都是平的，"含下级"展开就是它自己）
    act(window, &page, cx, |page, window, cx| {
        page.pick_department(1, window, cx)
    });

    let (rows, total) = state(&page, cx, |page, cx| {
        (page.row_count(), total_cell(page, col::COST, cx))
    });
    assert!(rows <= rows_before, "选了部门后行数不应变多");

    let expected = state(&page, cx, |page, _| {
        let mut filter = page.filter();
        let option = service
            .department_options()
            .into_iter()
            .next()
            .expect("示例库里有部门");
        let ids: HashSet<_> = service.expand_department(option.id).into_iter().collect();
        filter.department_ids = Some(ids);
        let table = service
            .pay_report(filter, ReportDimension::Department, None)
            .expect("服务层能出这张表");
        let ix = table
            .columns
            .iter()
            .position(|column| column.key == col::COST)
            .expect("应有费用合计列");
        table
            .rows
            .iter()
            .find(|row| row.is_total)
            .expect("应有合计行")
            .cells[ix]
            .clone()
    });
    assert_eq!(total, expected, "合计行应等于带部门范围的服务层结果");
}

/// 导出：直接写文件（测试跳过"另存为"），写完文件存在、忙碌标记归零。
#[gpui_kit::test]
fn export_writes_the_file(cx: &mut TestAppContext) {
    let (window, _shell, page) = open_report(cx);
    let target = temp_dir().join("工资及社保报表_按部门_202608-202612.xlsx");

    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.export_to(target.clone(), window, cx));
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!page.read(cx).busy(), "导出完成后不该还在忙");
    });
    assert!(target.exists(), "导出的文件应存在：{}", target.display());
}

/// 点表头排序（评审：逐人表三十多行原来不能排）：点"应发工资"表头一次从大到小、
/// 再点一次从小到大、第三次回到默认顺序；合计行始终在最后；行序和领域层的 `sort_rows` 一致。
#[gpui_kit::test]
fn clicking_a_header_sorts_the_rows_and_keeps_the_total_last(cx: &mut TestAppContext) {
    let (window, shell, page) = open_report(cx);
    let service = cx.update(|cx| shell.read(cx).service().clone());
    act(window, &page, cx, |page, window, cx| {
        page.pick_dimension("employee", window, cx)
    });

    // 期望值：服务层的结果按领域层的排序规则排
    let (default_order, descending, ascending) = state(&page, cx, |page, _| {
        let table = service
            .pay_report(page.filter(), ReportDimension::Employee, None)
            .expect("服务层能出这张表");
        let ix = table
            .columns
            .iter()
            .position(|column| column.key == col::GROSS)
            .expect("应有应发工资列");
        let default_order = labels_of(&table);
        let mut sorted = table.clone();
        sort_rows(&mut sorted, ix, true);
        let descending = labels_of(&sorted);
        sort_rows(&mut sorted, ix, false);
        let ascending = labels_of(&sorted);
        (default_order, descending, ascending)
    });
    assert!(default_order.len() > 3, "逐人表应有不少行");
    assert!(
        default_order.last().is_some_and(|label| label == "合计"),
        "合计行在最后"
    );
    assert_ne!(descending, default_order, "按应发工资排序应改变行序");

    let shown = state(&page, cx, |page, cx| page.displayed_labels(cx));
    assert_eq!(shown, default_order, "默认按工号排");

    click_sort_icon(window, &page, cx, col::GROSS);
    let shown = state(&page, cx, |page, cx| page.displayed_labels(cx));
    assert_eq!(shown, descending, "点一次排序图标应按应发工资从大到小");

    click_sort_icon(window, &page, cx, col::GROSS);
    let shown = state(&page, cx, |page, cx| page.displayed_labels(cx));
    assert_eq!(shown, ascending, "再点一次应从小到大");

    click_sort_icon(window, &page, cx, col::GROSS);
    let shown = state(&page, cx, |page, cx| page.displayed_labels(cx));
    assert_eq!(shown, default_order, "第三次应回到默认顺序");
}

/// 按列编码读画出来的表头文字。
fn header_of(
    window: AnyWindowHandle,
    page: &Entity<PayReportPage>,
    cx: &mut TestAppContext,
    key: &str,
) -> String {
    let ix = column_ix(page, cx, key);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(Role::ColumnHeader)
            .get(ix)
            .and_then(|header| header.label())
            .map(|label| label.to_string())
            .unwrap_or_default()
    })
    .expect("读界面")
}

/// 逐人表的第三列是"计发月数"（评审：原来每人恒为 1 的"人数"没有信息量），合计是人月数；
/// 按部门汇总时这一列仍是"人数"。
#[gpui_kit::test]
fn employee_rows_show_paid_months_instead_of_headcount(cx: &mut TestAppContext) {
    let (window, _shell, page) = open_report(cx);
    assert_eq!(
        header_of(window, &page, cx, col::HEADCOUNT),
        "人数",
        "按部门时是人数"
    );

    act(window, &page, cx, |page, window, cx| {
        page.pick_dimension("employee", window, cx)
    });
    assert_eq!(
        header_of(window, &page, cx, col::HEADCOUNT),
        "计发月数",
        "逐人时是计发月数"
    );

    let (rows, months) = state(&page, cx, |page, cx| {
        let months = match total_cell(page, col::HEADCOUNT, cx) {
            ReportCell::Count(count) => count,
            other => panic!("计发月数的合计应是人数格：{other:?}"),
        };
        (page.row_count(), months)
    });
    assert!(
        months > rows as u32,
        "合计行是人月数（{months}），示例库有三个工资月份，应大于人数 {rows}"
    );
}

/// 分月表里没有工资表的月份（示例库的 2026-09、2026-10）：格是空的（表格里画成"—"，
/// 规则的单元测试在页面文件里），不是 0；有工资表的月份是金额。
#[gpui_kit::test]
fn months_without_payroll_are_blank_not_zero(cx: &mut TestAppContext) {
    let (window, _shell, page) = open_report(cx);
    act(window, &page, cx, |page, window, cx| {
        page.pick_mode("monthly", window, cx)
    });

    let (missing, blank_rows, filled_rows) = state(&page, cx, |page, _| {
        let table = page.table().expect("应有结果表");
        let column = |label: &str| {
            table
                .columns
                .iter()
                .position(|column| column.label == label)
                .unwrap_or_else(|| panic!("应有 {label} 列"))
        };
        let (absent, present) = (column("2026-09"), column("2026-08"));
        let data_rows = table.rows.iter().filter(|row| !row.is_total);
        let blank_rows = data_rows
            .clone()
            .filter(|row| row.cells[absent] == ReportCell::Text(String::new()))
            .count();
        // 有工资表的月份：指标默认是人数，格是人数；换成金额也是同一个道理（不是空文字）
        let filled_rows = data_rows
            .filter(|row| !matches!(row.cells[present], ReportCell::Text(_)))
            .count();
        (table.months_without_facts.clone(), blank_rows, filled_rows)
    });
    assert_eq!(missing.len(), 2, "缺的月份是 9、10 月：{missing:?}");
    assert_eq!(
        blank_rows, filled_rows,
        "每个数据行在缺的月份都是空格、在 8 月有数"
    );
    assert!(blank_rows > 0);
}

/// "口径说明"按钮：打开对话框，内容是各个口径的大白话解释；"关闭"能关掉，关闭按钮在窗口之内。
#[gpui_kit::test]
fn the_notes_button_opens_the_definitions_dialog(cx: &mut TestAppContext) {
    let (window, _shell, _page) = open_report(cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("pay-report-notes", cx);
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let body = window.find("pay-report-notes-body");
        let text = body
            .label()
            .map(|label| label.to_string())
            .unwrap_or_default();
        for wanted in [
            "费用合计：应发工资 + 社保公积金（单位）。",
            "计发月数",
            "不是 0",
        ] {
            assert!(text.contains(wanted), "口径说明里应有「{wanted}」");
        }
        let close = window.find("pay-report-notes-close").bounds();
        assert!(
            f32::from(close.bottom()) <= f32::from(window.bounds().size.height),
            "关闭按钮应在窗口之内"
        );
        assert!(
            f32::from(body.bounds().bottom()) <= f32::from(close.top()) + 1.,
            "内容区不应压到关闭按钮"
        );
        window.click("pay-report-notes-close", cx);
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("pay-report-notes-body").is_none(),
            "点关闭后对话框应消失"
        );
    });
}

/// 空库：一个工资月份都没有时给引导，不画表格。
#[gpui_kit::test]
fn an_empty_database_shows_the_guidance(cx: &mut TestAppContext) {
    cx.update(hr_ui::init);
    let service = empty_service(PREFIX);
    let (window, shell) = open_shell_with(service, cx);
    let page = cx.update(|cx| shell.read(cx).pages().pay_report.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::PayReport, cx));
        window.render_frame(cx);
    });
    cx.executor().run_until_parked();

    let _unused = cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("pay-report-empty").is_some(),
            "空状态应画出来"
        );
        assert!(window.try_find("table").is_none(), "没有工资表时不画表格");
    });
    let (rows, table, has_months) = state(&page, cx, |page, _| {
        (page.row_count(), page.table().is_none(), page.has_months())
    });
    assert_eq!(rows, 0, "空库里没有数据行");
    assert!(table, "空库里没有结果表");
    assert!(!has_months, "空库里没有工资月份");
}
