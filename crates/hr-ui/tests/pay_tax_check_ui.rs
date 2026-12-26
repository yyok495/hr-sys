//! WP25 的验收：工资表页面的税额核对（`hr_ui::pages::pay::tax_check`）——核对表、手工录入扣缴端税额、从文件导入的预览、
//! 按扣缴端的数改 R、恢复系统数（界面分册 5.5、6.2）。
//!
//! 每个用例在自己的临时目录里建一个带编造示例数据的服务（`common::sample_service`）；示例库里没有工资数据，所以每个用例
//! 自己造：月份、薪酬标准、工资规则、（从页面上做之外的）扣缴端税额都经服务层的公开方法写进去，录入、改 R、恢复、导入从
//! 页面上做。登记的标准、导入文件里的工号姓名和金额、录入的金额都是编造的；人数、金额、月份都不写死在断言里，一律拿
//! 服务层 `tax_check` / `payroll` 给的数来比。
//!
//! 界面上"画出来了什么"：本包自己画的文字（汇总行、说明行、表格格子里的数字和状态、提醒）在 `tax_check.rs` 里用
//! `test_text` 登记给了测试框架，这里从测试框架记下的文字快照里读（`gpui_kit::base::test_support::texts`）——每段文字
//! 带着包着它的带编号元素的路径，表格的行带着组件库定的编号 `("row", 行号)`，按它取就是"这一行的格子里画出来的文字"。
//! 现成组件画的（按钮停上去的提示、确认框里的话、通知条的文字）读不到：编号在、灰不灰查得出，句子本身由本包的单元测试
//! 盯着；橙色警示、差额的警示色这类颜色无头测试看不到，要靠真实窗口截图核对。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，所以"触发"和"断言"分成两次窗口操作；
//! 关掉的对话框走完退场动画之前还画在窗口里，马上再开一个会出现两份同样的编号；表格的根节点编号写死成 `table`，
//! 查它要限定在外面的容器里（`window.within("taxcheck-table")`）。

#![cfg(windows)]

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, TestAppContext, px};
use hr_app::HrService;
use hr_app::pay::tax_check::AgentTaxSource;
use hr_app::pay::tax_import::{AgentTaxImportRow, write_agent_tax_workbook};
use hr_app::pay::view::{PayLineView, TaxCheckRow, TaxCheckView};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput};
use hr_domain::money::format_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    PayMethod, PayMonth, PeriodStatus, SalaryStandard, SalaryStandardId, StandardSource,
};
use hr_domain::pay_rule;
use hr_ui::pages::pay::payroll::PayrollPage;
use hr_ui::pages::pay::tax_check::{
    AgentTaxForm, AgentTaxImportForm, RowStatus, TaxCheckForm, is_difference, is_uncompared,
    status_label, status_of, uncompared_count,
};
use hr_ui::{AppShell, Page};

use common::{open_shell_with, pay_service};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_taxcheck_";
/// 导入文件（夹具）目录名的前缀，在系统临时目录下。
const FILES_PREFIX: &str = "hr_sys_ui_taxcheck_files_";
/// 等动画走完的时间：对话框的退场（同一期 `tests/employee_editing.rs` 拨 600 毫秒的做法）。
const SCROLL_SETTLE: Duration = Duration::from_millis(600);
/// 表格表头的高和数据行的高（`hr_ui::metrics` 里是一样的数；表要真的画出来时按它算下限）。
const HEADER: f32 = 36.;
const ROW: f32 = 44.;
/// 各列铺满表格时留的余量（`hr_ui::table_fit` 里的 `FILL_SLACK`，那边是模块私有的，这里照着写一份）。
const FILL_SLACK: f32 = 2.;

type Opened = (
    AnyWindowHandle,
    Arc<HrService>,
    gpui_kit::Entity<AppShell>,
    gpui_kit::Entity<PayrollPage>,
);

type PayPage = gpui_kit::Entity<PayrollPage>;

// ---------------------------------------------------------------------------
// 通用的小工具（写法同一期的 `tests/pay_closing_ui.rs`）
// ---------------------------------------------------------------------------

/// 用"手工录工资"的空库（S10：社保自动计算没启用，K～P 还是手工列）打开外壳，切到工资表页。
/// 服务的句柄从外壳上拿（和外壳用的是同一个服务）。
fn open_payroll(cx: &mut TestAppContext) -> Opened {
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(pay_service(PREFIX), cx);
    let (service, page) = cx.update(|cx| {
        let shell = shell.read(cx);
        (Arc::clone(shell.service()), shell.pages().payroll.clone())
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::Payroll, cx));
        window.render_frame(cx);
    });
    (window, service, shell, page)
}

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn state<T>(
    page: &PayPage,
    cx: &mut TestAppContext,
    get: impl FnOnce(&PayrollPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

/// 提醒两条以上时画面上只画一行"提醒 N 条，点开看"（2026-12-26 起默认收起）：
/// 要在某条横幅里找元素、点它的按钮，先像使用者那样点"展开"。
fn expand_notices(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, _, cx| {
        page.update(cx, |page, cx| page.expand_notices(cx))
    });
    frame(window, cx);
}

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 把后台的事跑完，再画两帧（对话框、横幅、表格跟着新数据重画）。
fn settle(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    cx.executor().run_until_parked();
    for _ in 0..2 {
        frame(window, cx);
    }
    assert!(
        !state(page, cx, |page, _| page.busy()),
        "后台的事跑完之后不该还在忙"
    );
}

/// 点页面（或开着的对话框）上的一个按钮。
fn click(window: AnyWindowHandle, id: impl Into<ElementId>, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.click(id, cx));
}

fn day(text: &str) -> hr_domain::civil::Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

/// 让数据变更登记处通知各页面（测试里经服务层改了库之后用它）。
fn touch_hub(shell: &gpui_kit::Entity<AppShell>, cx: &mut TestAppContext) {
    cx.update(|cx| {
        shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx))
    });
}

/// 测试里经服务层改了库之后，让页面重新取数、把后台的事跑完。
fn sync_page(
    window: AnyWindowHandle,
    shell: &gpui_kit::Entity<AppShell>,
    page: &PayPage,
    cx: &mut TestAppContext,
) {
    touch_hub(shell, cx);
    settle(window, page, cx);
}

/// 页面切到某个月份。
fn show_month(window: AnyWindowHandle, page: &PayPage, month: PayMonth, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.show_month(month, window, cx));
    });
    settle(window, page, cx);
    assert_eq!(
        state(page, cx, |page, _| page.displayed_month()),
        Some(month),
        "页面切到这个月份"
    );
}

/// 某个编号的元素里画出来的文字（按画的先后，不管此刻在不在可见范围里）。读的是测试框架在最近一帧里记下的
/// 文字快照：每段文字带着包着它的带编号元素的路径，路径里有这个编号的就算。
fn texts_in(window: &gpui_kit::Window, id: impl Into<ElementId>) -> Vec<String> {
    let id = id.into();
    texts_under(window, &[id])
}

/// 路径里同时带着这几个编号的元素里画出来的文字（表格的行编号是组件库定死的，要连同外面的容器一起认）。
fn texts_under(window: &gpui_kit::Window, ids: &[ElementId]) -> Vec<String> {
    gpui_kit::base::test_support::texts(window)
        .iter()
        .filter(|text| ids.iter().all(|id| text.path().contains(id)))
        .map(|text| text.text().to_string())
        .collect()
}

/// 某个编号的元素里画出来的那一句（正好一段文字；多了少了都报出来）。
fn text_of(window: &gpui_kit::Window, id: impl Into<ElementId>) -> String {
    let id = id.into();
    let texts = texts_in(window, id.clone());
    assert_eq!(texts.len(), 1, "{id:?} 里应正好画着一段文字：{texts:?}");
    texts[0].clone()
}

/// 操作日志里某种操作、某类对象的记录，新的在前。
fn audits(service: &HrService, action: &str, entity_type: &str) -> Vec<AuditEntry> {
    service
        .audit_log(None, 1000)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| entry.action == action && entry.entity_type == entity_type)
        .collect()
}

/// 服务层此刻会给出的"下一个月份"（库里最后一个月的下一个月；一个月都没有时是本月）。
fn next_month(service: &HrService) -> PayMonth {
    service
        .next_period_defaults()
        .map(|defaults| defaults.month)
        .unwrap_or_else(|_| {
            service
                .pay_periods()
                .expect("工资月份的清单")
                .first()
                .map(|period| period.month.next().expect("下一个月"))
                .unwrap_or_else(|| PayMonth::of(hr_domain::clock::today()))
        })
}

/// 场景用的头一个月份：服务层给的"下一个月份"再往后推三个月（示例库以后补了月份也不受影响），并且挪到 3–10 月——
/// 这个月和它后面两个月的计划发放日期都放在次月，税款所属期才落在同一个纳税年度里。
fn first_month(service: &HrService) -> PayMonth {
    let mut month = next_month(service);
    for _ in 0..3 {
        month = month.next().expect("月份推得下去");
    }
    while !(3..=10).contains(&i32::from(month.0.month)) {
        month = month.next().expect("月份推得下去");
    }
    month
}

/// 这个月的 10 号（计划发放日期；税款所属期就是当月）。
fn tenth(month: PayMonth) -> hr_domain::civil::Date {
    day(&format!("{}-10", month.display()))
}

/// 经服务层新建一个月份（税款所属期按计划发放日期带出），不计算。
fn create_month(service: &HrService, month: PayMonth, pay_date: hr_domain::civil::Date) {
    service
        .create_period(month, pay_date, None)
        .expect("新建工资月份");
}

/// 把计算要用的参数按参考值填上，从 2020-01 起生效（发薪日两项没有参考值，不填）。
fn fill_rules(service: &HrService) {
    let from = YearMonth::parse("2020-01").expect("生效月份");
    for spec in pay_rule::RULES {
        if let Some(default) = pay_rule::default_value(spec.key) {
            service
                .save_pay_rule(spec.key, from, default, "测试：按参考值填入")
                .expect("保存工资规则");
        }
    }
}

/// 给一个人登记一段年薪制标准（金额是编造的数），从 2020-01 起一直有效；他已经有一段的就不重复登记。
fn annual_standard(service: &HrService, employee: EmployeeId, annual: &str) {
    save_standard(service, employee, PayMethod::Annual, annual);
}

/// 给一个还没算过的月份里的某人登记一段薪酬标准，发法同他名单行上的口径（编造的数：年薪制一年 180000.00、
/// 月薪制一个月 15000.00）。
///
/// 名单行的口径是新建月份时按在岗状态带出来的（`refresh_members` 之后才跟着标准走），而重新取名单会把整月算一遍——
/// 要的正是"还没算过"时不能调它。发法和名单口径不一致的人装配时会被跳过（算不出来），所以按名单行上的发法登记。
fn standard_like_the_member(service: &HrService, month: PayMonth, employee: EmployeeId) {
    let method = line_of(service, month, employee).pay_method;
    let amount = match method {
        PayMethod::Annual => "180000.00",
        PayMethod::Monthly => "15000.00",
    };
    save_standard(service, employee, method, amount);
}

/// 给一个人登记一段薪酬标准（金额是编造的数），从 2020-01 起一直有效；他已经有一段的就不重复登记。
/// 只登记、不重算任何月份（服务层的 `save_salary_standard` 不针对工资月份）。
fn save_standard(service: &HrService, employee: EmployeeId, method: PayMethod, amount: &str) {
    if !service
        .salary_standards(Some(employee))
        .expect("取薪酬标准")
        .is_empty()
    {
        return;
    }
    let cents = hr_domain::money::parse_cents(amount)
        .expect("金额写法有效")
        .expect("不是空金额");
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: employee,
        method,
        effective_from: YearMonth::parse("2020-01").expect("生效月份"),
        effective_to: None,
        amount_cents: cents,
        source: StandardSource::Manual,
        note: String::from("测试：编造的标准"),
        voided: false,
    };
    service
        .save_salary_standard(&mut standard)
        .expect("保存薪酬标准");
}

/// 让这个月"算过、每个计发的人都有数"：给名单里前几个计发的人登记年薪制的薪酬标准（编造的数；工资规则要先用
/// [`fill_rules`] 填好），重新取名单让口径跟着标准走，算一遍；算不出来的人关掉计发（原因"其他"），再算一遍。
/// 给四个人标准（S10 前示例员工人人都有标准，给前三个人就够）：场景要把名单里最后一个人关掉计发，
/// 关完还得剩三个计发的，核对表、录入表单的用例才够用。
fn calculate_everyone(service: &HrService, month: PayMonth) {
    let view = service.payroll(month).expect("这个月的工资表");
    for line in view.lines.iter().filter(|line| line.included).take(4) {
        annual_standard(service, line.employee_id, "180000.00");
    }
    service.refresh_members(month).expect("重新取名单");
    service.calculate_payroll(month).expect("计算");
    let view = service.payroll(month).expect("这个月的工资表");
    let other = service
        .dict_options(codes::dict::PAY_OFF_REASON)
        .expect("不计发原因的取值")
        .into_iter()
        .find(|(code, _)| code == "other")
        .map(|(code, _)| code)
        .expect("字典里有\"其他\"");
    for problem in &view.problems {
        service
            .set_included(month, problem.employee, false, &other, "")
            .expect("算不出来的人不计发");
    }
    // 示例库的员工都有薪酬标准（WP39）之后，"算不出来的人"不再自然出现；
    // 明确关掉名单里最后一个人的本月计发，场景里才一直有一个被关掉计发的人
    let view = service.payroll(month).expect("这个月的工资表");
    if let Some(last) = view.lines.iter().rev().find(|line| line.included) {
        service
            .set_included(month, last.employee_id, false, &other, "")
            .expect("关掉本月计发");
    }
    service.calculate_payroll(month).expect("重算");
    let view = service.payroll(month).expect("这个月的工资表");
    assert!(
        view.problems.is_empty(),
        "算完之后没有人算不出来：{:?}",
        view.problems
            .iter()
            .map(|problem| problem.message.clone())
            .collect::<Vec<_>>()
    );
}

// S10 前有个 `close_the_demo_month`：示例库的编辑中月份和场景月份同一个税款所属期，
// 要先封掉才不拦场景的封账。场景换到 `pay_service` 的空库之后没有先前的月份，这一步不再需要。

/// 给每个计发的人把系统数原样录成扣缴端税额（同一期服务层测试的做法）：录完之后"没有扣缴端税额"不再拦。
fn enter_system_numbers(service: &HrService, month: PayMonth) {
    let rows = service.tax_check(month).expect("取税额核对的数据");
    let figures: Vec<(EmployeeId, i64)> = rows
        .rows
        .iter()
        .filter_map(|row| row.system_cents.map(|cents| (row.employee_id, cents)))
        .collect();
    service
        .set_agent_tax(month, &figures, AgentTaxSource::Typed)
        .expect("录入扣缴端税额");
}

/// 金额写成输入框里认得的写法（不带千分位）。
fn plain(cents: i64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// 几个按钮都在窗口里够得着（对话框的内容区限高滚动，按钮不跟着滚出去）。
fn assert_inside_window(window: &gpui_kit::Window, ids: &[&'static str], what: &str) {
    let window_height = f32::from(window.bounds().size.height);
    for id in ids {
        let bounds = window.find(*id).bounds();
        let bottom = f32::from(bounds.origin.y + bounds.size.height);
        assert!(
            bottom <= window_height,
            "{what}：{id} 跑到窗口外面够不着：底边 {bottom}，窗口高 {window_height}"
        );
    }
}

/// 出错说明要真的画出来、紧挨着画在控件下面（只查表单内部的状态发现不了"记下了却没画出来"）。
fn assert_problem_under(
    window: &gpui_kit::Window,
    problem: &'static str,
    control: &'static str,
    what: &str,
) {
    let line = window.find(problem).bounds();
    let input = window.find(control).bounds();
    assert!(
        line.top() >= input.bottom() && line.top() - input.bottom() <= px(12.),
        "{what}：出错说明应紧挨着画在控件下面：控件 {input:?}，说明 {line:?}"
    );
    assert!(
        line.left() >= input.left() && line.left() - input.left() <= px(4.),
        "{what}：出错说明应和控件左缘对齐：控件 {input:?}，说明 {line:?}"
    );
}

/// 等关掉的对话框走完退场动画：动画没走完它还画在窗口里，这时再开一个同类对话框，同一个编号会出现两份。
fn wait_dialog_gone(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.executor().advance_clock(SCROLL_SETTLE);
    for _ in 0..3 {
        frame(window, cx);
    }
}

/// 此刻挂在窗口上的通知条数。通知的文字读不到，只能数条数——"弹没弹"在这里查，措辞由本包的单元测试盯着。
fn notification_count(window: AnyWindowHandle, cx: &mut TestAppContext) -> usize {
    cx.update_window(window, |_, window, cx| window.notifications(cx).len())
        .expect("窗口还在")
}

/// 激活无障碍之后画几帧；有重复编号时引擎里会 panic。
fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
}

// ---------------------------------------------------------------------------
// 税额核对专用的小工具
// ---------------------------------------------------------------------------

/// 服务层此刻给的核对数据。
fn tax_check(service: &HrService, month: PayMonth) -> TaxCheckView {
    service.tax_check(month).expect("取税额核对的数据")
}

/// 这个人这个月在工资表里的那一行。
fn line_of(service: &HrService, month: PayMonth, employee: EmployeeId) -> PayLineView {
    service
        .payroll(month)
        .expect("这个月的工资表")
        .lines
        .into_iter()
        .find(|line| line.employee_id == employee)
        .expect("这个人在名单里")
}

/// 这个人某一格的数（"分"）；没数是 `None`。
fn cents_of(line: &PayLineView, key: &str) -> Option<i64> {
    line.amounts.get(key).copied().flatten()
}

/// 这个月还没算过（没有计算时间）。"没计算就录扣缴端税额"的场景靠它守住前提：中途哪一步悄悄重算了，系统数就有了，
/// 再断言"未计算"就已经不是"没比过"的那种情况。
fn assert_never_calculated(service: &HrService, month: PayMonth) {
    let view = service.payroll(month).expect("这个月的工资表");
    assert!(
        view.period.calculated_at.is_none(),
        "场景本身：这个月还没算过（计算时间 {:?}）",
        view.period.calculated_at
    );
}

/// 页面上某条横幅此刻的文字。
fn banner(page: &PayPage, id: &'static str, cx: &mut TestAppContext) -> String {
    state(page, cx, |page, _| {
        page.banner_texts()
            .into_iter()
            .find(|(found, _)| *found == id)
            .map(|(_, text)| text)
            .unwrap_or_else(|| panic!("应有横幅 {id}"))
    })
}

/// 建好一个算过、有人算出数的月份（工资规则按参考值填好），页面停在它上面。
fn ready_month(
    window: AnyWindowHandle,
    service: &HrService,
    page: &PayPage,
    cx: &mut TestAppContext,
) -> PayMonth {
    fill_rules(service);
    let month = first_month(service);
    create_month(service, month, tenth(month));
    calculate_everyone(service, month);
    show_month(window, page, month, cx);
    month
}

/// 给一个人录扣缴端税额（经服务层），录完让页面重新取数。服务从外壳上拿（和页面用的是同一个）。
fn enter_agent_tax(
    window: AnyWindowHandle,
    shell: &gpui_kit::Entity<AppShell>,
    page: &PayPage,
    month: PayMonth,
    employee: EmployeeId,
    cents: i64,
    cx: &mut TestAppContext,
) {
    let service = cx.update(|cx| Arc::clone(shell.read(cx).service()));
    service
        .set_agent_tax(month, &[(employee, cents)], AgentTaxSource::Typed)
        .expect("录入扣缴端税额");
    sync_page(window, shell, page, cx);
}

/// 核对表对话框此刻开着的那一份。
fn check_form(page: &PayPage, cx: &mut TestAppContext) -> gpui_kit::Entity<TaxCheckForm> {
    state(page, cx, |page, _| {
        page.tax_check_form().expect("核对表开着").clone()
    })
}

/// 从标题行点"税额核对…"打开核对表。
fn open_check(
    window: AnyWindowHandle,
    page: &PayPage,
    cx: &mut TestAppContext,
) -> gpui_kit::Entity<TaxCheckForm> {
    click(window, "payroll-tax-check", cx);
    settle(window, page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "核对表开着");
        assert!(window.find("taxcheck-form").visible(), "核对表画出来");
    });
    check_form(page, cx)
}

/// 点核对表的"关闭"，等它走完退场动画。
fn close_check(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    click(window, "dialog-close", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "\"关闭\"关掉核对表");
        assert!(page.read(cx).tax_check_form().is_none(), "页面不再记着它");
    });
    wait_dialog_gone(window, cx);
}

/// 某个人此刻在核对表里排第几行（勾了"只看有差异的行"时只有有差异的行）。
fn shown_ix(form: &TaxCheckForm, employee: EmployeeId) -> usize {
    form.view()
        .rows
        .iter()
        .filter(|row| !form.only_diff() || is_difference(row))
        .position(|row| row.employee_id == employee)
        .expect("这个人在核对表里")
}

/// 这个人在核对数据里的那一行。
fn row_of(view: &TaxCheckView, employee: EmployeeId) -> &TaxCheckRow {
    view.rows
        .iter()
        .find(|row| row.employee_id == employee)
        .expect("这个人在核对表里")
}

/// 勾上（或去掉）核对表里的一行：点那一行最左边的勾选框。`ix` 是这一行此刻在表里的行号。
fn click_tick(window: AnyWindowHandle, page: &PayPage, ix: usize, cx: &mut TestAppContext) {
    click(window, ElementId::from(("taxcheck-tick", ix)), cx);
    settle(window, page, cx);
}

/// 核对表此刻画着的行（勾了"只看有差异的行"时只有有差异的）。
fn shown_rows(form: &TaxCheckForm) -> Vec<&TaxCheckRow> {
    form.view()
        .rows
        .iter()
        .filter(|row| !form.only_diff() || is_difference(row))
        .collect()
}

/// 核对表里某一行的格子里画出来的文字，按列的先后：工号、姓名、系统数、生效的 R、扣缴端数、差额、状态。
/// 没录扣缴端数的两格画的是"—"（组件库的文字组件之外，不登记给测试框架），所以这里没有。
fn shown_row_texts(window: &gpui_kit::Window, ix: usize) -> Vec<String> {
    texts_under(
        window,
        &["taxcheck-table".into(), ElementId::from(("row", ix))],
    )
}

/// 这个月算不出来的人（服务层的 `problems`）：核对表里他们录了扣缴端数也没有系统数可比，状态写"算不出来"。
fn uncomputable(service: &HrService, month: PayMonth) -> BTreeSet<EmployeeId> {
    service
        .payroll(month)
        .expect("这个月的工资表")
        .problems
        .into_iter()
        .map(|problem| problem.employee)
        .collect()
}

/// 这一行照服务层的数据该画出来的文字（状态标签上的字见 `status_label`）。
fn expected_row_texts(row: &TaxCheckRow, uncomputable: &BTreeSet<EmployeeId>) -> Vec<String> {
    let mut texts = vec![row.employee_no.clone(), row.name.clone()];
    for cents in [
        row.system_cents,
        row.stored_cents,
        row.agent_cents,
        row.diff_cents,
    ]
    .into_iter()
    .flatten()
    {
        texts.push(format_cents(cents));
    }
    texts.push(status_label(row, uncomputable).to_string());
    texts
}

/// 核对表画着的每一行都和服务层的数据对得上：行数同该画的行数、每行的格子里的文字一样、表真的画出来了
/// （表头加一屏的行的高）；核对表记的"算不出来的人"同服务层给的一样。
///
/// 表格只画看得见的行（没算过的月份人都在名单里，一屏放不下）：先滚回最上面，再一段一段滚着核对，每一行都要核到，
/// 核完仍滚回最上面（刚打开时的样子，后面点第几行的勾选框才点得到）。一行都不画时（空状态）不要调它。
fn assert_check_rows(
    window: &mut gpui_kit::Window,
    form: &gpui_kit::Entity<TaxCheckForm>,
    service: &HrService,
    cx: &mut gpui_kit::App,
) {
    let (month, recorded, shown) = {
        let form = form.read(cx);
        (
            form.view().month,
            form.uncomputable().clone(),
            shown_rows(form).into_iter().cloned().collect::<Vec<_>>(),
        )
    };
    assert_eq!(
        recorded,
        uncomputable(service, month),
        "核对表记的算不出来的人同服务层给的一样"
    );
    assert!(!shown.is_empty(), "场景本身：核对表里有行");

    let top = scroll_check_to(window, form, 0, cx);
    assert_eq!(top.start, 0, "从第一行画起");
    let mut checked = 0;
    while checked < shown.len() {
        let visible = scroll_check_to(window, form, checked, cx);
        assert!(
            visible.start <= checked && checked < visible.end,
            "滚到了第 {checked} 行，画着的却是 {visible:?}"
        );
        for ix in visible.clone() {
            assert_eq!(
                shown_row_texts(window, ix),
                expected_row_texts(&shown[ix], &recorded),
                "核对表第 {ix} 行的格子"
            );
            window
                .within("taxcheck-table")
                .find(ElementId::from(("row", ix)));
        }
        // 这一屏核完了：下一屏从这一屏的下一行开始（可见范围盖住了 `checked`，所以至少往前走一行，不会原地打转）
        checked = visible.end;
    }
    assert!(
        window
            .within("taxcheck-table")
            .try_find(ElementId::from(("row", shown.len())))
            .is_none(),
        "没有多出来的行"
    );
    let drawn = window.within("taxcheck-table").find("table");
    let height = f32::from(drawn.bounds().size.height);
    assert!(
        height >= HEADER + ROW * top.len() as f32,
        "核对表没有画出来：表格只有 {height} 高，一屏该画的行数 {}",
        top.len()
    );
    scroll_check_to(window, form, 0, cx);
}

/// 把核对表滚到第 `row` 行在最上面，画几帧让表格按新的位置重画；返回此刻画着的行号范围（左闭右开）。
fn scroll_check_to(
    window: &mut gpui_kit::Window,
    form: &gpui_kit::Entity<TaxCheckForm>,
    row: usize,
    cx: &mut gpui_kit::App,
) -> std::ops::Range<usize> {
    form.update(cx, |form, cx| form.scroll_to_row(row, cx));
    for _ in 0..3 {
        window.render_frame(cx);
    }
    form.read(cx).visible_rows(cx)
}

/// 汇总行那句话同服务层的数据对得上：税款所属期、共几人、已录入几人；后面几句按数据该有才有——有没处理的差异
/// （服务层的数）、有人录了却没有系统数可比（都还没计算写"先点「计算」"，都是算不出来的人写"算不出来"）、
/// 每一行都对得上（都录了、差额都是 0）才写"全部一致"。
fn assert_summary(window: &gpui_kit::Window, view: &TaxCheckView, service: &HrService) {
    let text = text_of(window, "taxcheck-summary");
    let uncomputable = uncomputable(service, view.month);
    let entered = view
        .rows
        .iter()
        .filter(|row| row.agent_cents.is_some())
        .count();
    let mut expected = format!(
        "税款所属期 {} · 共 {} 人 · 已录入扣缴端税额 {entered} 人",
        view.tax_period.display(),
        view.rows.len()
    );
    if view.unresolved > 0 {
        expected.push_str(&format!(" · 还有 {} 处差异没处理", view.unresolved));
    }
    let uncompared: Vec<&TaxCheckRow> = view.rows.iter().filter(|row| is_uncompared(row)).collect();
    if !uncompared.is_empty() {
        let all_uncomputable = uncompared
            .iter()
            .all(|row| uncomputable.contains(&row.employee_id));
        expected.push_str(&format!(
            " · 其中 {} 人{}",
            uncompared.len(),
            if all_uncomputable {
                "算不出来，没有系统数可比"
            } else {
                "没有系统数，先点「计算」"
            }
        ));
    }
    if !view.rows.is_empty() && view.rows.iter().all(|row| row.diff_cents == Some(0)) {
        expected.push_str(" · 全部一致");
    }
    assert_eq!(text, expected, "汇总行");
}

/// 各列的基准宽度合计不超过表格的宽度（超了表底会多出一条横向滚动条）：基准宽度读表单的状态，宽度量画出来的表。
fn assert_columns_fit(window: &mut gpui_kit::Window, container: &'static str, bases: &[f32]) {
    let table_width = f32::from(window.within(container).find("table").bounds().size.width);
    let base_sum: f32 = bases.iter().sum();
    assert!(
        base_sum <= table_width - FILL_SLACK,
        "各列的基准宽度合计 {base_sum} 超过表格的宽度 {table_width}（留 2px 的铺满余量）：{bases:?}"
    );
}

/// 工资表里某个人的某一格上有没有记号（铅笔记号之类的；记号的编号是"行号 ×128 + 列号 ×4 + 第几个"）。
/// 右边的列在 1366 宽的窗口里要先把那一列滚进可见范围才画得出来、查得到；这一格必须真的在可见范围里
/// （不在的话"没有记号"什么都不说明），所以先确认找得到这一格。
fn has_cell_mark(
    window: AnyWindowHandle,
    page: &PayPage,
    name: &str,
    key: &str,
    cx: &mut TestAppContext,
) -> bool {
    let (grid, row, col) = state(page, cx, |page, _| {
        let row = page.row_of(name).expect("这个人在表格里");
        let col = page
            .column_keys()
            .iter()
            .position(|found| found == key)
            .unwrap_or_else(|| panic!("表格里有「{key}」这一列"));
        (page.grid().clone(), row, col)
    });
    cx.update(|cx| grid.update(cx, |grid, cx| grid.scroll_to_column(col, cx)));
    cx.executor().advance_clock(SCROLL_SETTLE);
    for _ in 0..3 {
        frame(window, cx);
    }
    cx.update_window(window, |_, window, _cx| {
        // 单元格的编号是组件库定的：行号和列号拼成一个数
        window
            .try_find(ElementId::from(("table-cell", (row << 32) | col)))
            .expect("这一格在表格的可见范围里");
        window
            .try_find(ElementId::from(("payroll-mark", row * 128 + col * 4)))
            .is_some()
    })
    .expect("窗口还在")
}

/// 手工录入的对话框此刻开着的那一份。
fn entry_form(page: &PayPage, cx: &mut TestAppContext) -> gpui_kit::Entity<AgentTaxForm> {
    state(page, cx, |page, _| {
        page.agent_tax_form().expect("手工录入的对话框开着").clone()
    })
}

/// 点核对表的"手工录入…"，叠着打开录入的对话框。
fn open_entry(
    window: AnyWindowHandle,
    page: &PayPage,
    cx: &mut TestAppContext,
) -> gpui_kit::Entity<AgentTaxForm> {
    click(window, "taxcheck-enter", cx);
    settle(window, page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("agenttax-form").visible(),
            "手工录入的对话框开着"
        );
        assert_inside_window(
            window,
            &["agenttax-cancel", "agenttax-save-close", "agenttax-save"],
            "手工录入",
        );
    });
    entry_form(page, cx)
}

/// 在录入的对话框里选人、填金额。
fn fill_entry(
    window: AnyWindowHandle,
    form: &gpui_kit::Entity<AgentTaxForm>,
    employee: EmployeeId,
    amount: &str,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        form.update(cx, |form, cx| {
            form.select(employee, window, cx);
            form.set_amount(amount, window, cx);
        });
    });
    frame(window, cx);
}

/// 点一个要先确认的按钮（核对表的"按扣缴端的数改 R…"、"恢复系统数"），确认框弹出来：最上面有没有那条红色警示
/// 由 `danger` 定，两个按钮都在窗口里。
fn ask(
    window: AnyWindowHandle,
    page: &PayPage,
    id: &'static str,
    danger: bool,
    cx: &mut TestAppContext,
) {
    click(window, id, cx);
    settle(window, page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("confirm-warning").is_some() == danger,
            "{id}：最上面{}红色警示",
            if danger { "应有" } else { "不该有" }
        );
        assert_inside_window(window, &["ok", "cancel"], "确认框");
    });
}

/// 点确认框的"取消"，等它走完退场动画。
fn cancel_confirm(window: AnyWindowHandle, cx: &mut TestAppContext) {
    click(window, "cancel", cx);
    wait_dialog_gone(window, cx);
}

/// 点确认框的确认键，把（后台的）事跑完。关掉的确认框走完退场动画之前再开一个会出现两份同样的编号，
/// 要再开先 [`wait_dialog_gone`]。
fn confirm(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    click(window, "ok", cx);
    settle(window, page, cx);
}

/// 导入预览的表里，不写入的行"结果"一栏的话（界面分册 5.5）。
const UNMATCHED_NOTE: &str = "工号不在名单里，或这个人本月不计发：跳过，不算错误";
const DUPLICATE_NOTE: &str = "工号重复，取第一次出现的那一行；这一行不写入";

/// 导入文件里的一行（编造的数据）。
fn agent_row(employee_no: &str, name: &str, cents: i64) -> AgentTaxImportRow {
    AgentTaxImportRow {
        employee_no: employee_no.to_string(),
        name: name.to_string(),
        agent_cents: cents,
    }
}

/// 写一个扣缴端税额的导入文件（编造的数据）到系统临时目录下本用例专属的目录里，返回路径。
fn write_import(what: &str, rows: &[AgentTaxImportRow]) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("{FILES_PREFIX}{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("建夹具目录");
    let path = dir.join(format!(
        "agent-tax-{what}-{}.xlsx",
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    write_agent_tax_workbook(&path, rows).expect("写出导入文件");
    path
}

/// 读指定的文件取导入的预览（不弹系统的"打开"对话框，直接调页面的方法），等后台读完。
fn preview_import(
    window: AnyWindowHandle,
    page: &PayPage,
    path: &std::path::Path,
    cx: &mut TestAppContext,
) -> gpui_kit::Entity<AgentTaxImportForm> {
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.import_agent_tax_from(path.to_path_buf(), window, cx)
        });
    });
    settle(window, page, cx);
    state(page, cx, |page, _| {
        page.agent_tax_import_form()
            .expect("导入的预览开着")
            .clone()
    })
}

/// 导入预览表里某一行的格子里画出来的文字（行号、工号、姓名、本期税额、结果；画成"—"的格子不登记）。
fn import_row_texts(window: &gpui_kit::Window, ix: usize) -> Vec<String> {
    texts_under(
        window,
        &["agenttax-import-rows".into(), ElementId::from(("row", ix))],
    )
}

/// 点预览的"取消"，等它走完退场动画（核对表还开着）。
fn cancel_import(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    click(window, "agenttax-import-cancel", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            page.read(cx).agent_tax_import_form().is_none(),
            "预览关掉了"
        );
        assert!(window.has_active_dialog(cx), "核对表还开着");
    });
    wait_dialog_gone(window, cx);
}

/// 页面（或开着的对话框）上某个按钮此刻灰不灰：能点是 `None`。
fn disabled(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) -> Option<bool> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).disabled()
    })
    .expect("窗口还在")
}

/// 核对表第 `ix` 行最左边的勾选框画成勾上没有。
fn tick_checked(window: AnyWindowHandle, ix: usize, cx: &mut TestAppContext) -> Option<bool> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .find(ElementId::from(("taxcheck-tick", ix)))
            .checked()
    })
    .expect("窗口还在")
}

/// 操作日志里某句话出现在几条记录里。
fn count_summary(entries: &[AuditEntry], summary: &str) -> usize {
    entries
        .iter()
        .filter(|entry| entry.summary == summary)
        .count()
}

// ---------------------------------------------------------------------------
// 逐人核对：录入后三项都显示（界面分册 6.2）
// ---------------------------------------------------------------------------

/// 标题行的"税额核对…"打开核对表，点"手工录入…"录一个人的扣缴端税额：核对表里这个人的系统数、生效的 R、扣缴端数
/// 三格都画出来，差额和状态跟着变；汇总行、页面的横幅、操作日志、通知都对得上。"保存"关掉录入的对话框，核对表还开着。
#[gpui_kit::test]
fn entered_agent_tax_shows_all_three_figures(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let before = tax_check(&service, month);
    assert!(
        !before.rows.is_empty()
            && before
                .rows
                .iter()
                .all(|row| row.agent_cents.is_none() && row.system_cents.is_some()),
        "场景本身：有计发的人，都算出了税，还没录扣缴端的数"
    );
    let target = before.rows[0].clone();
    let system = target.system_cents.expect("系统数");
    let agent = system + 22_200;
    let logs = audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD);
    let entered_log = format!("录入 {} 的扣缴端税额：1 人（手工录入）", month.display());
    assert_eq!(count_summary(&logs, &entered_log), 0, "场景本身：还没录过");
    let notes = notification_count(window, cx);

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("payroll-tax-check").label(), Some("税额核对…"));
    });
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        "还没有录入扣缴端算出的税额。"
    );

    let form = open_check(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        let form = form.read(cx);
        assert!(form.editable(), "编辑中的月份");
        assert_eq!(form.base_widths(cx).len(), 8, "编辑中的月份多一列\"选中\"");
        assert_summary(window, &before, &service);
        assert_columns_fit(window, "taxcheck-table", &form.base_widths(cx));
        assert!(
            window.try_find("taxcheck-siblings").is_none(),
            "只有这一份工资表，没有说明条"
        );
        let note = text_of(window, "taxcheck-note");
        assert!(
            note.starts_with("有差异的：先到「个税资料」补录扣除等输入")
                && note.contains("「按扣缴端的数改 R」（要确认、记日志）"),
            "{note}"
        );
        assert_ne!(
            window.find("taxcheck-enter").disabled(),
            Some(true),
            "编辑中的月份能录入"
        );
        assert_eq!(
            window.find("taxcheck-apply").disabled(),
            Some(true),
            "没勾上有差异的行，改 R 灰着"
        );
        assert_eq!(
            window.find("taxcheck-restore").disabled(),
            Some(true),
            "没勾上改过的人，恢复灰着"
        );
        assert_inside_window(
            window,
            &[
                "taxcheck-enter",
                "taxcheck-import",
                "taxcheck-apply",
                "taxcheck-restore",
                "taxcheck-go-taxdata",
                "dialog-close",
            ],
            "核对表",
        );
    });

    // 手工录入：没勾人时停在"请选择"；选人、填金额，"保存"
    let entry = open_entry(window, &page, cx);
    assert_eq!(cx.update(|cx| entry.read(cx).selected(cx)), None);
    fill_entry(window, &entry, target.employee_id, &plain(agent), cx);
    click(window, "agenttax-save-close", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            page.read(cx).agent_tax_form().is_none(),
            "\"保存\"之后录入的对话框关掉"
        );
        assert!(window.has_active_dialog(cx), "核对表还开着");
    });
    wait_dialog_gone(window, cx);

    let after = tax_check(&service, month);
    let row = row_of(&after, target.employee_id);
    assert_eq!(row.agent_cents, Some(agent));
    assert_eq!(
        row.stored_cents,
        Some(system),
        "没按扣缴端的数改，R 还是系统数"
    );
    assert_eq!(
        row.diff_cents,
        Some(agent - system),
        "差额 = 扣缴端数 − 生效的 R"
    );
    assert!(!row.overridden);
    assert_eq!(after.unresolved, 1);
    assert_eq!(notification_count(window, cx), notes + 1, "弹了通知");
    let logs_now = audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD);
    assert_eq!(logs_now.len(), logs.len() + 1, "操作日志多一条");
    assert_eq!(logs_now[0].entity_id, month.display());
    assert_eq!(logs_now[0].actor, "界面测试");
    assert_eq!(logs_now[0].summary, entered_log);
    assert!(
        !logs_now[0].summary.contains(&format_cents(agent)),
        "录入的日志不写金额"
    );

    // 核对表没重开，已经是最新的数：三格都画出来
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        let form = form.read(cx);
        assert_eq!(form.view(), &after);
        assert_summary(window, &after, &service);
    });
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        format!("税额核对：还有 {} 处差异没处理。", after.unresolved)
    );
    close_check(window, &page, cx);
}

// ---------------------------------------------------------------------------
// 有差异的行（界面分册 6.2）
// ---------------------------------------------------------------------------

/// 差额不为零的行：状态一栏写"有差异"，差额那一格是扣缴端数减生效的 R；汇总行"还有 N 处差异没处理"的 N、页面横幅上的 N
/// 都同服务层的数；横幅上的"去核对"也打开核对表。勾"只看有差异的行"表里只剩这几行，去掉勾全回来。
/// 差额和"有差异"标签的警示色无头测试看不到，要靠真实窗口截图核对。
#[gpui_kit::test]
fn rows_with_a_difference_are_flagged(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let rows = tax_check(&service, month).rows;
    assert!(rows.len() >= 2, "场景本身：至少两个计发的人");
    let (first, second) = (rows[0].clone(), rows[1].clone());
    let system = |row: &TaxCheckRow| row.system_cents.expect("系统数");
    // 一个录成不一样的数（有差异），一个照系统数录（一致），其余不录（未录入）
    enter_agent_tax(
        window,
        &shell,
        &page,
        month,
        first.employee_id,
        system(&first) + 7_36,
        cx,
    );
    enter_agent_tax(
        window,
        &shell,
        &page,
        month,
        second.employee_id,
        system(&second),
        cx,
    );
    let view = tax_check(&service, month);
    assert_eq!(view.unresolved, 1, "场景本身：一处差异");
    assert_eq!(status_of(&view.rows[0]), RowStatus::Difference);
    assert_eq!(status_of(&view.rows[1]), RowStatus::Matched);
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        format!("税额核对：还有 {} 处差异没处理。", view.unresolved)
    );

    // 横幅上的"去核对"（提醒两条以上时默认收成一行，先展开）
    expand_notices(window, &page, cx);
    click(window, "payroll-tax-check-open", cx);
    settle(window, &page, cx);
    let form = check_form(&page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(window.has_active_dialog(cx), "\"去核对\"打开核对表");
        assert!(window.find("taxcheck-form").visible());
        assert_check_rows(window, &form, &service, cx);
        assert_summary(window, &view, &service);
    });

    // 只看有差异的行：表里只剩有差异的
    click(window, "taxcheck-only-diff", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        let form = form.read(cx);
        assert!(form.only_diff());
        assert_eq!(shown_rows(form).len(), view.unresolved);
    });
    // 去掉勾：全回来
    click(window, "taxcheck-only-diff", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        let form = form.read(cx);
        assert!(!form.only_diff());
        assert_eq!(shown_rows(form).len(), view.rows.len());
    });
    close_check(window, &page, cx);
}

// ---------------------------------------------------------------------------
// 按扣缴端的数改 R（界面分册 6.2）
// ---------------------------------------------------------------------------

/// "按扣缴端的数改 R…"：勾上有差异的行才能点（没勾、勾的没差异都灰着）；点了对的框（最上面是红色警示），取消什么都不改；
/// 确认后这个人的个税变成扣缴端的数、实发跟着变少，系统数留着，核对表里状态变"已按扣缴端改"、勾选清掉、差异数归零，
/// 操作日志多一条（写明哪个月、改了谁，不写金额），弹通知。关掉核对表，工资表里那一格有铅笔记号，没改过的人没有。
#[gpui_kit::test]
fn applying_the_agent_tax_changes_r_marks_the_cell_and_is_logged(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    // 改工资表里排在前面的两个计发的人（在表格的可见范围里，格子上的记号查得到）
    let (target, other) = state(&page, cx, |page, _| {
        let mut included = page.lines().iter().filter(|line| line.included);
        let first = included.next().expect("场景本身：至少两个计发的人").clone();
        let second = included.next().expect("场景本身：至少两个计发的人").clone();
        (first, second)
    });
    let system = target
        .system
        .get(pay_item::INCOME_TAX)
        .copied()
        .flatten()
        .expect("系统数");
    let agent = system + 11_10;
    enter_agent_tax(window, &shell, &page, month, target.employee_id, agent, cx);
    let net_before = cents_of(
        &line_of(&service, month, target.employee_id),
        pay_item::NET_PAY,
    )
    .expect("实发");
    let applied_log = format!(
        "{} 按扣缴端的数修改了 1 人的代扣个人所得税（{}）",
        month.display(),
        target.name
    );
    let logs = audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY);
    assert_eq!(count_summary(&logs, &applied_log), 0, "场景本身：还没改过");
    let notes = notification_count(window, cx);

    let form = open_check(window, &page, cx);
    let target_ix = cx.update(|cx| shown_ix(form.read(cx), target.employee_id));
    let other_ix = cx.update(|cx| shown_ix(form.read(cx), other.employee_id));
    assert_eq!(
        disabled(window, "taxcheck-apply", cx),
        Some(true),
        "没勾人：灰着"
    );
    assert_eq!(
        disabled(window, "taxcheck-restore", cx),
        Some(true),
        "没勾改过的人：灰着"
    );
    // 勾上没差异的人：改 R 还是灰着
    click_tick(window, &page, other_ix, cx);
    assert_eq!(
        tick_checked(window, other_ix, cx),
        Some(true),
        "勾选框画成勾上"
    );
    assert_eq!(
        disabled(window, "taxcheck-apply", cx),
        Some(true),
        "勾上的人里没有有差异的：灰着"
    );
    click_tick(window, &page, other_ix, cx);
    assert_eq!(
        tick_checked(window, other_ix, cx),
        Some(false),
        "再点一下去掉"
    );
    // 勾上有差异的人：能点了
    click_tick(window, &page, target_ix, cx);
    assert_eq!(
        disabled(window, "taxcheck-apply", cx),
        None,
        "勾上有差异的行：能点"
    );

    // 确认框（最上面是红色警示）：取消什么都不改
    ask(window, &page, "taxcheck-apply", true, cx);
    cancel_confirm(window, cx);
    let unchanged = tax_check(&service, month);
    assert!(
        !row_of(&unchanged, target.employee_id).overridden,
        "取消什么都不改"
    );
    assert_eq!(unchanged.unresolved, 1);
    assert_eq!(
        audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY).len(),
        logs.len()
    );
    assert_eq!(notification_count(window, cx), notes);

    // 确认
    ask(window, &page, "taxcheck-apply", true, cx);
    confirm(window, &page, cx);
    wait_dialog_gone(window, cx);
    let after = tax_check(&service, month);
    let row = row_of(&after, target.employee_id);
    assert!(row.overridden, "记成按扣缴端的数改过");
    assert_eq!(row.stored_cents, Some(agent), "生效的 R 变成扣缴端的数");
    assert_eq!(row.diff_cents, Some(0));
    assert_eq!(row.system_cents, Some(system), "系统数留着");
    assert_eq!(after.unresolved, 0, "没处理的差异数归零");
    let line = line_of(&service, month, target.employee_id);
    assert!(
        line.overrides
            .iter()
            .any(|code| code == pay_item::INCOME_TAX),
        "工资表里这一格记成改过"
    );
    assert_eq!(cents_of(&line, pay_item::INCOME_TAX), Some(agent));
    assert_eq!(
        line.system.get(pay_item::INCOME_TAX).copied().flatten(),
        Some(system)
    );
    let net_after = cents_of(&line, pay_item::NET_PAY).expect("实发");
    assert!(
        net_after < net_before,
        "多扣了税，实发变少：{net_before} → {net_after}"
    );
    assert_eq!(notification_count(window, cx), notes + 1, "弹了通知");
    let logs_now = audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY);
    assert_eq!(logs_now.len(), logs.len() + 1, "操作日志多一条");
    assert_eq!(logs_now[0].entity_id, month.display());
    assert_eq!(logs_now[0].summary, applied_log);
    assert!(
        !logs_now[0].summary.contains(&format_cents(agent)),
        "日志不写金额"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        let form = form.read(cx);
        assert!(form.ticked().is_empty(), "做成之后勾选清掉");
        assert_eq!(form.view(), &after);
        assert_summary(window, &after, &service);
        assert_eq!(
            status_of(row_of(form.view(), target.employee_id)).label(),
            "已按扣缴端改",
            "状态一栏的字"
        );
        assert_eq!(
            window.find("taxcheck-apply").disabled(),
            Some(true),
            "勾选清掉了，改 R 又灰着"
        );
    });
    // 只录了改过的这一个人（场景里至少两个计发的人）：横幅不能说"一致（N 人）"，写已录入几人、还有几人没有录入
    let entered = after
        .rows
        .iter()
        .filter(|row| row.agent_cents.is_some())
        .count();
    assert!(
        entered < after.rows.len(),
        "场景本身：还有没录扣缴端税额的人"
    );
    let text = banner(&page, "payroll-banner-tax-check", cx);
    assert_eq!(
        text,
        format!(
            "税额核对：已录入 {entered} 人，还有 {} 人没有录入扣缴端税额。",
            after.rows.len() - entered
        )
    );
    assert!(!text.contains("一致"), "{text}");

    // 其余的人也录了、都对得上（经服务层，照现在的数录；页面重新取数，开着的核对表跟着换）：才是"一致（N 人）"
    let rest: Vec<(EmployeeId, i64)> = after
        .rows
        .iter()
        .filter(|row| row.agent_cents.is_none())
        .filter_map(|row| row.stored_cents.map(|cents| (row.employee_id, cents)))
        .collect();
    assert_eq!(
        rest.len(),
        after.rows.len() - entered,
        "场景本身：没录的都算得出数"
    );
    service
        .set_agent_tax(month, &rest, AgentTaxSource::Typed)
        .expect("录入扣缴端税额");
    sync_page(window, &shell, &page, cx);
    let all_entered = tax_check(&service, month);
    assert_eq!(all_entered.unresolved, 0);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        assert_summary(window, &all_entered, &service);
    });
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        format!("税额核对一致（{} 人）。", all_entered.rows.len())
    );

    // 工资表里那一格有铅笔记号，没改过的人没有
    close_check(window, &page, cx);
    assert!(
        has_cell_mark(window, &page, &target.name, pay_item::INCOME_TAX, cx),
        "改过的格有记号"
    );
    assert!(
        !has_cell_mark(window, &page, &other.name, pay_item::INCOME_TAX, cx),
        "没改过的格没有记号"
    );
}

/// 没处理的差异数归零：两个人有差异——一个人的扣缴端数在录入框里改成和系统数一样（没按扣缴端的数改，差异自己消失），
/// 另一个人按扣缴端的数改 R。之后汇总行不再写"还有几处"；只录了这两个人时页面横幅写"已录入 X 人，还有 Y 人没有录入"，
/// 不说"一致"；所有人都录了、都对得上时汇总行末尾写"全部一致"，横幅才是"税额核对一致（N 人）"；
/// 这时勾"只看有差异的行"一行都没有，写一句话。
#[gpui_kit::test]
fn the_unresolved_count_drops_to_zero(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let rows = tax_check(&service, month).rows;
    assert!(rows.len() >= 2, "场景本身：至少两个计发的人");
    let (first, second) = (rows[0].clone(), rows[1].clone());
    let system = |row: &TaxCheckRow| row.system_cents.expect("系统数");
    enter_agent_tax(
        window,
        &shell,
        &page,
        month,
        first.employee_id,
        system(&first) + 3_00,
        cx,
    );
    enter_agent_tax(
        window,
        &shell,
        &page,
        month,
        second.employee_id,
        system(&second) + 5_00,
        cx,
    );
    let view = tax_check(&service, month);
    assert_eq!(view.unresolved, 2, "场景本身：两处差异");
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        format!("税额核对：还有 {} 处差异没处理。", view.unresolved)
    );

    let form = open_check(window, &page, cx);
    // 第一个人：录入框里改成和系统数一样的数
    let entry = open_entry(window, &page, cx);
    fill_entry(
        window,
        &entry,
        first.employee_id,
        &plain(system(&first)),
        cx,
    );
    click(window, "agenttax-save-close", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    let midway = tax_check(&service, month);
    assert_eq!(midway.unresolved, 1, "差异少了一处");
    assert!(!midway.rows[0].overridden, "没有按扣缴端的数改");
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(page.read(cx).agent_tax_form().is_none());
        assert_check_rows(window, &form, &service, cx);
        assert_summary(window, &midway, &service);
    });

    // 第二个人：按扣缴端的数改 R
    let ix = cx.update(|cx| shown_ix(form.read(cx), second.employee_id));
    click_tick(window, &page, ix, cx);
    ask(window, &page, "taxcheck-apply", true, cx);
    confirm(window, &page, cx);
    wait_dialog_gone(window, cx);
    let after = tax_check(&service, month);
    assert_eq!(after.unresolved, 0, "没处理的差异数归零");
    assert!(after.rows[1].overridden);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        assert_summary(window, &after, &service);
    });
    // 差异都处理了，但只录了这两个人：横幅不说"一致（N 人）"（N 是计发的人数），写已录入几人、还有几人没有录入；
    // 这个月只有这两个人的话才是"一致（2 人）"
    let entered = after
        .rows
        .iter()
        .filter(|row| row.agent_cents.is_some())
        .count();
    let text = banner(&page, "payroll-banner-tax-check", cx);
    if entered < after.rows.len() {
        assert_eq!(
            text,
            format!(
                "税额核对：已录入 {entered} 人，还有 {} 人没有录入扣缴端税额。",
                after.rows.len() - entered
            )
        );
        assert!(!text.contains("一致"), "{text}");
    } else {
        assert_eq!(text, format!("税额核对一致（{} 人）。", after.rows.len()));
    }

    // 其余没录的人也录成系统数（经服务层；页面重新取数，开着的核对表跟着换）：全部一致，横幅才是"一致（N 人）"
    let rest: Vec<(EmployeeId, i64)> = after
        .rows
        .iter()
        .filter(|row| row.agent_cents.is_none())
        .filter_map(|row| row.system_cents.map(|cents| (row.employee_id, cents)))
        .collect();
    if !rest.is_empty() {
        service
            .set_agent_tax(month, &rest, AgentTaxSource::Typed)
            .expect("录入扣缴端税额");
        sync_page(window, &shell, &page, cx);
    }
    let all_entered = tax_check(&service, month);
    assert_eq!(all_entered.unresolved, 0);
    assert!(all_entered.rows.iter().all(|row| row.agent_cents.is_some()));
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        assert_summary(window, &all_entered, &service);
        assert!(
            text_of(window, "taxcheck-summary").ends_with(" · 全部一致"),
            "都录了、都对得上：全部一致"
        );
    });
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        format!("税额核对一致（{} 人）。", all_entered.rows.len())
    );

    // 只看有差异的行：一行都没有，写一句话
    click(window, "taxcheck-only-diff", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(form.read(cx).only_diff());
        assert!(
            window.try_find("taxcheck-table").is_none(),
            "没有行，不画表格"
        );
        assert_eq!(text_of(window, "taxcheck-empty"), "没有带差异的行。");
    });
    close_check(window, &page, cx);
}

// ---------------------------------------------------------------------------
// 没有系统数可比、没有人计发（评审提出：没比过不能报"一致"，只录了一部分人不能报"一致"）
// ---------------------------------------------------------------------------

/// 新建的月份还没点"计算"就录扣缴端税额（页面上手工录一个、再从文件导入一个）：服务层给的系统数、生效的 R、差额都是空，
/// 这两行不能画成"一致"——状态是中性的"未计算"，汇总行写"其中 N 人没有系统数，先点「计算」"、不写"全部一致"，页面横幅
/// 是提示色的那句、不是成功色的"一致"；勾上这种行，"按扣缴端的数改 R"也灰着（没有差异可改）。点了"计算"之后有了系统数，
/// 才按差额判。
#[gpui_kit::test]
fn a_person_without_a_system_number_is_not_shown_as_matching(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    fill_rules(&service);
    let month = first_month(&service);
    create_month(&service, month, tenth(month));
    // 前两个人登记薪酬标准（发法同名单行上的口径），他们算得出来；不点"计算"，也不重新取名单（重新取名单会把整月算一遍）。
    // 其余没有标准的人读视图时干跑就在"算不出来"里，但他们没录扣缴端税额，和下面的断言不相干
    let before = tax_check(&service, month);
    assert!(before.rows.len() >= 2, "场景本身：名单里至少两个计发的人");
    let (first, second) = (before.rows[0].clone(), before.rows[1].clone());
    for employee in [first.employee_id, second.employee_id] {
        standard_like_the_member(&service, month, employee);
    }
    show_month(window, &page, month, cx);
    assert!(
        before.rows.iter().all(|row| {
            row.system_cents.is_none() && row.stored_cents.is_none() && row.diff_cents.is_none()
        }),
        "场景本身：还没计算，没有系统数"
    );
    assert_never_calculated(&service, month);
    let stuck = uncomputable(&service, month);
    assert!(
        !stuck.contains(&first.employee_id) && !stuck.contains(&second.employee_id),
        "场景本身：这两个人算得出来，只是还没计算（算不出来的：{stuck:?}）"
    );
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        "还没有录入扣缴端算出的税额。"
    );

    let form = open_check(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        // 没算过的月份人都在名单里，核对表比一屏长：一屏放不下的行也要一行一行核到（`assert_check_rows` 滚着核）
        let form = form.read(cx);
        assert!(
            form.visible_rows(cx).end < form.view().rows.len(),
            "场景本身：核对表比一屏长（一屏画到第 {} 行，共 {} 行）",
            form.visible_rows(cx).end,
            form.view().rows.len()
        );
        assert_summary(window, &before, &service);
    });

    // 手工录入第一个人（录扣缴端税额不重算整月，这个月还是没算过）
    let entry = open_entry(window, &page, cx);
    fill_entry(window, &entry, first.employee_id, "88.00", cx);
    click(window, "agenttax-save-close", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    assert_never_calculated(&service, month);
    let typed = tax_check(&service, month);
    let row = row_of(&typed, first.employee_id);
    assert_eq!(
        (
            row.system_cents,
            row.stored_cents,
            row.agent_cents,
            row.diff_cents
        ),
        (None, None, Some(8_800), None),
        "服务层：录了，但没有系统数可比"
    );
    assert_eq!(typed.unresolved, 0, "服务层不计入未处理的差异");
    assert_eq!(status_of(row), RowStatus::Uncompared, "不是一致");
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(form.read(cx).label_of(row), "未计算", "标签上的字");
        assert_check_rows(window, &form, &service, cx);
        assert_summary(window, &typed, &service);
        let summary = text_of(window, "taxcheck-summary");
        assert!(
            summary.ends_with(" · 其中 1 人没有系统数，先点「计算」"),
            "{summary}"
        );
        assert!(!summary.contains("一致"), "{summary}");
    });
    let text = banner(&page, "payroll-banner-tax-check", cx);
    assert_eq!(
        text,
        "税额核对：已录入 1 人的扣缴端税额，其中 1 人没有系统数，先点「计算」。"
    );
    assert!(!text.contains("一致"), "{text}");

    // 从文件导入第二个人（也没计算）
    let path = write_import(
        "uncomputed",
        &[agent_row(&second.employee_no, &second.name, 66_00)],
    );
    let _import = preview_import(window, &page, &path, cx);
    click(window, "agenttax-import-confirm", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    let imported = tax_check(&service, month);
    assert_eq!(
        row_of(&imported, second.employee_id).agent_cents,
        Some(6_600),
        "导入写进去了"
    );
    assert_eq!(uncompared_count(&imported), 2, "两个人都没有系统数可比");
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(
            form.read(cx)
                .label_of(row_of(&imported, second.employee_id)),
            "未计算"
        );
        assert_check_rows(window, &form, &service, cx);
        assert_summary(window, &imported, &service);
    });
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        "税额核对：已录入 2 人的扣缴端税额，其中 2 人没有系统数，先点「计算」。"
    );

    // 勾上这种行：没有差异可改，"按扣缴端的数改 R"灰着
    click_tick(window, &page, 0, cx);
    assert_eq!(
        disabled(window, "taxcheck-apply", cx),
        Some(true),
        "没有差异可改"
    );
    close_check(window, &page, cx);

    // 点了"计算"（这里经服务层算）：有了系统数，按差额判——88.00、66.00 都和系统数对不上。
    // 前两个人已经有标准了，这一步只是再给第三个人登记、把其余算不出来的人关掉计发
    assert_never_calculated(&service, month);
    calculate_everyone(&service, month);
    sync_page(window, &shell, &page, cx);
    let computed = tax_check(&service, month);
    assert_eq!(uncompared_count(&computed), 0, "算完都有系统数了");
    for employee in [first.employee_id, second.employee_id] {
        let row = row_of(&computed, employee);
        assert!(
            is_difference(row) && status_of(row) == RowStatus::Difference,
            "{} 和系统数对不上：{:?}",
            row.name,
            row.diff_cents
        );
    }
    assert_eq!(computed.unresolved, 2);
    let form = open_check(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        assert_summary(window, &computed, &service);
        assert!(
            text_of(window, "taxcheck-summary").ends_with(" · 还有 2 处差异没处理"),
            "{}",
            text_of(window, "taxcheck-summary")
        );
    });
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        "税额核对：还有 2 处差异没处理。"
    );
    close_check(window, &page, cx);
}

/// 这个月算过、有人仍然算不出来（没有薪酬标准，又勾着计发）：他录了扣缴端税额也没有系统数可比，核对表里状态写
/// "算不出来"（不是"未计算"，更不是"一致"），汇总行和横幅的那一句也不叫人去点"计算"。
#[gpui_kit::test]
fn a_person_who_cannot_be_computed_is_labelled_so(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    // 一个算不出来、被关掉计发的人。示例库的员工都有薪酬标准（WP39），"算不出来的人"要再造一个：
    // 登记一个新员工、重新取名单（他没有标准，算不出来），把他关掉计发
    let new_hire = {
        let department = service
            .departments()
            .expect("部门的清单")
            .into_iter()
            .next()
            .expect("示例库里至少有一个部门")
            .id;
        let category = service
            .dict_options(codes::dict::PERSON_CATEGORY)
            .expect("人员类别的取值")
            .into_iter()
            .next()
            .expect("字典里至少有一个启用的人员类别")
            .0;
        let input = EmployeeInput {
            employee_no: "E2099042".to_string(),
            name: "测试编乙".to_string(),
            id_number: "000000199001010018".to_string(),
            company_entry_date: Some(day("2027-01-05")),
            first_entry_date: Some(day("2027-01-05")),
            department_id: Some(department),
            category_code: Some(category),
            employment_status: codes::status::ON_DUTY.to_string(),
            ..EmployeeInput::default()
        };
        let mut employee = Employee::new(input);
        service.save_employee(&mut employee).expect("登记员工");
        employee.id
    };
    service.refresh_members(month).expect("重新取名单");
    let other = service
        .dict_options(codes::dict::PAY_OFF_REASON)
        .expect("不计发原因的取值")
        .into_iter()
        .find(|(code, _)| code == "other")
        .map(|(code, _)| code)
        .expect("字典里有\"其他\"");
    service
        .set_included(month, new_hire, false, &other, "")
        .expect("关掉他的本月计发");
    // 重新勾上计发（他没有薪酬标准），重算，他还在"算不出来"里
    let stuck = new_hire;
    service
        .set_included(month, stuck, true, "", "")
        .expect("恢复计发");
    service.calculate_payroll(month).expect("重算");
    assert!(
        service
            .payroll(month)
            .expect("这个月的工资表")
            .problems
            .iter()
            .any(|problem| problem.employee == stuck),
        "场景本身：他算不出来"
    );
    let broken = BTreeSet::from([stuck]);
    assert_eq!(uncomputable(&service, month), broken);

    // 录他的扣缴端税额（经服务层）
    enter_agent_tax(window, &shell, &page, month, stuck, 5_000, cx);
    let tax = tax_check(&service, month);
    let row = row_of(&tax, stuck);
    assert!(is_uncompared(row), "录了、没有系统数可比");
    assert_eq!((tax.unresolved, uncompared_count(&tax)), (0, 1));
    assert_eq!(status_label(row, &broken), "算不出来");
    let form = open_check(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        let form = form.read(cx);
        assert_eq!(form.uncomputable(), &broken, "核对表记着他算不出来");
        assert_eq!(form.label_of(row), "算不出来", "标签上的字");
        assert_summary(window, &tax, &service);
        let summary = text_of(window, "taxcheck-summary");
        assert!(
            summary.ends_with(" · 其中 1 人算不出来，没有系统数可比"),
            "{summary}"
        );
        assert!(!summary.contains("一致"), "{summary}");
    });
    let text = banner(&page, "payroll-banner-tax-check", cx);
    assert_eq!(
        text,
        "税额核对：已录入 1 人的扣缴端税额，其中 1 人算不出来，没有系统数可比。"
    );
    assert!(!text.contains("税额核对一致"), "{text}");
    // 页面自己那条横幅也说着他算不出来
    assert!(
        state(&page, cx, |page, _| {
            page.banner_texts().iter().any(|(id, text)| {
                *id == "payroll-banner-problems" && text.starts_with("有 1 人算不出来")
            })
        }),
        "页面横幅：{:?}",
        state(&page, cx, |page, _| page.banner_texts())
    );
    close_check(window, &page, cx);
}

/// 这个月一个人都不计发：没有税额要核对，页面不画税额核对的横幅；核对表里没有表，写一句话。
#[gpui_kit::test]
fn a_month_with_nobody_paid_has_no_tax_check_banner(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let reason = service
        .dict_options(codes::dict::PAY_OFF_REASON)
        .expect("不计发原因的取值")
        .into_iter()
        .find(|(code, _)| code == "other")
        .map(|(code, _)| code)
        .expect("字典里有\"其他\"");
    let included: Vec<EmployeeId> = service
        .payroll(month)
        .expect("这个月的工资表")
        .lines
        .iter()
        .filter(|line| line.included)
        .map(|line| line.employee_id)
        .collect();
    assert!(!included.is_empty(), "场景本身：原先有计发的人");
    for employee in included {
        service
            .set_included(month, employee, false, &reason, "")
            .expect("关掉计发");
    }
    sync_page(window, &shell, &page, cx);
    let tax = tax_check(&service, month);
    assert!(tax.rows.is_empty(), "场景本身：没有人计发");

    let shown: Vec<&'static str> = state(&page, cx, |page, _| {
        page.banner_texts().into_iter().map(|(id, _)| id).collect()
    });
    assert!(
        !shown.contains(&"payroll-banner-tax-check"),
        "没有计发的人，不画税额核对的横幅：{shown:?}"
    );
    let form = open_check(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(
            window.try_find("taxcheck-table").is_none(),
            "没有行，不画表格"
        );
        assert_eq!(
            text_of(window, "taxcheck-empty"),
            "这个月没有计发的人，没有税额可以核对。"
        );
        assert_eq!(
            text_of(window, "taxcheck-summary"),
            format!(
                "税款所属期 {} · 共 0 人 · 已录入扣缴端税额 0 人",
                tax.tax_period.display()
            )
        );
        assert!(form.read(cx).ticked().is_empty());
    });
    close_check(window, &page, cx);
}

// ---------------------------------------------------------------------------
// 恢复系统数（界面分册 6.2）
// ---------------------------------------------------------------------------

/// 恢复系统数：按扣缴端的数改过的人，勾上后"恢复系统数"能点；确认框不用红色（没有那条警示），取消什么都不改；确认后
/// 个税回到系统数、实发回到改之前的数，工资表里那一格的铅笔记号没了；扣缴端的数还留着，所以核对表里这一行变回"有差异"；
/// 操作日志多一条、弹通知。
#[gpui_kit::test]
fn restoring_the_system_value_clears_the_mark(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    // 改工资表里排在前面的两个计发的人（在表格的可见范围里，格子上的记号查得到）
    let (target, other) = state(&page, cx, |page, _| {
        let mut included = page.lines().iter().filter(|line| line.included);
        let first = included.next().expect("场景本身：至少两个计发的人").clone();
        let second = included.next().expect("场景本身：至少两个计发的人").clone();
        (first, second)
    });
    let system = target
        .system
        .get(pay_item::INCOME_TAX)
        .copied()
        .flatten()
        .expect("系统数");
    let agent = system + 11_10;
    enter_agent_tax(window, &shell, &page, month, target.employee_id, agent, cx);
    let net_before = cents_of(
        &line_of(&service, month, target.employee_id),
        pay_item::NET_PAY,
    )
    .expect("实发");
    let restored_log = format!(
        "{} 把 {}（{}）的「代扣个人所得税」恢复成系统计算的数",
        month.display(),
        target.name,
        target.employee_no
    );

    // 先按扣缴端的数改 R（从页面上）
    let form = open_check(window, &page, cx);
    let target_ix = cx.update(|cx| shown_ix(form.read(cx), target.employee_id));
    let other_ix = cx.update(|cx| shown_ix(form.read(cx), other.employee_id));
    click_tick(window, &page, target_ix, cx);
    ask(window, &page, "taxcheck-apply", true, cx);
    confirm(window, &page, cx);
    wait_dialog_gone(window, cx);
    let overridden = tax_check(&service, month);
    assert!(
        row_of(&overridden, target.employee_id).overridden,
        "场景本身：改过了"
    );
    let logs = audits(&service, codes::audit::MODIFY, codes::entity::PAY_ENTRY);
    assert_eq!(count_summary(&logs, &restored_log), 0);
    let notes = notification_count(window, cx);

    // 勾上没改过的人：恢复灰着；勾上改过的人：能点
    click_tick(window, &page, other_ix, cx);
    assert_eq!(
        disabled(window, "taxcheck-restore", cx),
        Some(true),
        "勾上的人里没有改过的：灰着"
    );
    click_tick(window, &page, other_ix, cx);
    click_tick(window, &page, target_ix, cx);
    assert_eq!(
        disabled(window, "taxcheck-restore", cx),
        None,
        "勾上改过的人：能点"
    );

    // 确认框不用红色：取消什么都不改
    ask(window, &page, "taxcheck-restore", false, cx);
    cancel_confirm(window, cx);
    assert!(
        tax_check(&service, month).rows[0].overridden,
        "取消什么都不改"
    );
    assert_eq!(
        audits(&service, codes::audit::MODIFY, codes::entity::PAY_ENTRY).len(),
        logs.len()
    );

    // 确认
    ask(window, &page, "taxcheck-restore", false, cx);
    confirm(window, &page, cx);
    wait_dialog_gone(window, cx);
    let after = tax_check(&service, month);
    let row = row_of(&after, target.employee_id);
    assert!(!row.overridden, "不再记成改过");
    assert_eq!(row.stored_cents, Some(system), "R 回到系统数");
    assert_eq!(row.agent_cents, Some(agent), "扣缴端的数还留着");
    assert_eq!(row.diff_cents, Some(agent - system));
    assert_eq!(after.unresolved, 1, "对不上，又是一处没处理的差异");
    let line = line_of(&service, month, target.employee_id);
    assert!(
        !line
            .overrides
            .iter()
            .any(|code| code == pay_item::INCOME_TAX),
        "工资表里这一格不再记成改过"
    );
    assert_eq!(cents_of(&line, pay_item::INCOME_TAX), Some(system));
    assert_eq!(
        cents_of(&line, pay_item::NET_PAY),
        Some(net_before),
        "实发回到改之前的数"
    );
    assert_eq!(notification_count(window, cx), notes + 1, "弹了通知");
    let logs_now = audits(&service, codes::audit::MODIFY, codes::entity::PAY_ENTRY);
    assert_eq!(
        count_summary(&logs_now, &restored_log),
        1,
        "操作日志多这一条"
    );
    assert_eq!(logs_now[0].summary, restored_log, "最新的一条就是它");
    assert_eq!(logs_now[0].actor, "界面测试");
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        let form = form.read(cx);
        assert!(form.ticked().is_empty(), "做成之后勾选清掉");
        assert_eq!(
            status_of(row_of(form.view(), target.employee_id)),
            RowStatus::Difference
        );
        assert_summary(window, &after, &service);
    });

    // 工资表里那一格的记号没了
    close_check(window, &page, cx);
    assert!(
        !has_cell_mark(window, &page, &target.name, pay_item::INCOME_TAX, cx),
        "恢复之后记号没了"
    );
}

// ---------------------------------------------------------------------------
// 同一税款所属期有几份工资表（界面分册 6.2）
// ---------------------------------------------------------------------------

/// 同一税款所属期有两份工资表（前一个月次月 5 号发、后一个月当月 20 号发）：前一个月的横幅写"录在后一笔上，本月不用录"，
/// "去核对"照样能看，但说明条里写明数录在后一笔上，手工录入、从文件导入、按扣缴端的数改 R 都灰着、点了也没反应；
/// 绕过按钮直接让页面去改，服务层拒绝的那句话写在核对表里。后一个月能录入；但前一个月没封账，改 R 灰着、按钮下面写着
/// 服务层的那句；封了账，说明条换成"几份合并计税"，勾上有差异的行就能改。
#[gpui_kit::test]
fn agent_tax_cannot_be_entered_when_a_later_month_shares_the_tax_period(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    fill_rules(&service);
    // 这个库是 `pay_service` 的空库，没有先前的月份占税款所属期（S10 前要先封示例的编辑中月份）
    let first = next_month(&service);
    let second = first.next().expect("下一个月");
    // 两个月的税款所属期都是 second：first 次月 5 号发放，second 当月 20 号发放
    create_month(&service, first, day(&format!("{}-05", second.display())));
    create_month(&service, second, day(&format!("{}-20", second.display())));
    calculate_everyone(&service, first);
    calculate_everyone(&service, second);
    let first_view = service.payroll(first).expect("前一个月的工资表");
    let second_view = service.payroll(second).expect("后一个月的工资表");
    assert_eq!(
        first_view.period.tax_period, second_view.period.tax_period,
        "场景本身：同一个税款所属期"
    );
    assert_eq!(first_view.period.status, PeriodStatus::Open);
    assert_eq!(second_view.period.status, PeriodStatus::Open);

    // 后一个月造一处差异；前一个月连录都录不进去（服务层也拦）
    let second_rows = tax_check(&service, second);
    assert!(
        second_rows.rows.len() >= 2,
        "场景本身：后一个月至少两个计发的人"
    );
    let target = second_rows.rows[0].clone();
    enter_agent_tax(
        window,
        &shell,
        &page,
        second,
        target.employee_id,
        target.system_cents.expect("系统数") + 9_00,
        cx,
    );
    // 录完之后的数（下面拿它比）
    let second_rows = tax_check(&service, second);
    assert_eq!(second_rows.unresolved, 1, "场景本身：后一个月有一处差异");
    let first_rows = tax_check(&service, first);
    assert!(
        service
            .set_agent_tax(
                first,
                &[(first_rows.rows[0].employee_id, 1)],
                AgentTaxSource::Typed
            )
            .is_err(),
        "服务层不让录在前一个月上"
    );

    // 前一个月：只看自己的数
    show_month(window, &page, first, cx);
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        format!(
            "扣缴端的税额录在后一笔 {} 月上，本月不用录。",
            second.display()
        )
    );
    // 提醒两条以上时默认收成一行，先展开才看得到横幅上的按钮
    expand_notices(window, &page, cx);
    click(window, "payroll-tax-check-open", cx);
    settle(window, &page, cx);
    let form = check_form(&page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(window.has_active_dialog(cx), "\"去核对\"打开核对表");
        assert_eq!(
            text_of(window, "taxcheck-siblings"),
            format!(
                "扣缴端的数录在后一笔（{}）上，本月只看自己的数，不能录入、也不能按扣缴端的数改 R。",
                second.display()
            )
        );
        assert_check_rows(window, &form, &service, cx);
        assert_summary(window, &first_rows, &service);
        assert!(
            window.try_find("taxcheck-apply-blocked").is_none(),
            "前一个月没封账的那句不写在这里"
        );
    });
    for id in [
        "taxcheck-enter",
        "taxcheck-import",
        "taxcheck-apply",
        "taxcheck-restore",
    ] {
        assert_eq!(disabled(window, id, cx), Some(true), "{id} 灰着");
    }
    click_tick(window, &page, 0, cx);
    for id in ["taxcheck-enter", "taxcheck-import", "taxcheck-apply"] {
        assert_eq!(
            disabled(window, id, cx),
            Some(true),
            "勾了行，{id} 还是灰着"
        );
    }
    click(window, "taxcheck-enter", cx);
    settle(window, &page, cx);
    assert!(
        state(&page, cx, |page, _| page.agent_tax_form().is_none()),
        "灰着的按钮点了没反应"
    );
    // 绕过按钮直接让页面改：服务层拒绝的那句话写在核对表里
    let employee = first_rows.rows[0].employee_id;
    let refused = service
        .apply_agent_tax(first, &[employee])
        .expect_err("前一个月不能按扣缴端的数改 R")
        .to_string();
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.apply_agent_tax(&[employee], window, cx));
    });
    settle(window, &page, cx);
    assert_eq!(
        cx.update(|cx| form.read(cx).problem().map(str::to_string)),
        Some(refused.clone())
    );
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(text_of(window, "taxcheck-problem").starts_with(&refused));
    });
    assert!(
        tax_check(&service, first)
            .rows
            .iter()
            .all(|row| !row.overridden),
        "什么都没改"
    );
    close_check(window, &page, cx);

    // 后一个月：能录入；前一个月没封账，不能改 R
    show_month(window, &page, second, cx);
    let form = open_check(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(
            window.try_find("taxcheck-siblings").is_none(),
            "前一个月还没封账，不进本月的三列"
        );
        assert_eq!(
            text_of(window, "taxcheck-apply-blocked"),
            format!(
                "同一税款所属期的 {} 还没有封账，先封账它，再按扣缴端的数改 R",
                first.display()
            )
        );
        assert_summary(window, &second_rows, &service);
    });
    assert_eq!(
        disabled(window, "taxcheck-enter", cx),
        None,
        "最后一笔能录入"
    );
    assert_eq!(
        disabled(window, "taxcheck-import", cx),
        None,
        "最后一笔能导入"
    );
    assert_eq!(
        disabled(window, "taxcheck-apply", cx),
        Some(true),
        "前一个月没封账，不能改 R"
    );
    let ix = cx.update(|cx| shown_ix(form.read(cx), target.employee_id));
    click_tick(window, &page, ix, cx);
    assert_eq!(
        disabled(window, "taxcheck-apply", cx),
        Some(true),
        "勾上有差异的行也还不能改"
    );
    let refused = service
        .apply_agent_tax(second, &[target.employee_id])
        .expect_err("前一个月没封账，不能改 R")
        .to_string();
    assert!(refused.contains("还没有封账"), "{refused}");
    // 录入能做
    let another = second_rows.rows[1].clone();
    let entry = open_entry(window, &page, cx);
    fill_entry(
        window,
        &entry,
        another.employee_id,
        &plain(another.system_cents.expect("系统数")),
        cx,
    );
    click(window, "agenttax-save-close", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    assert_eq!(
        tax_check(&service, second).rows[1].agent_cents,
        another.system_cents,
        "最后一笔能录入"
    );
    close_check(window, &page, cx);

    // 封了前一个月：说明条换成"几份合并计税"，改 R 能点了。前一个月录不了扣缴端的数（数录在后一笔上），
    // 封账时说明拿不到扣缴端的数
    let planned = service
        .payroll(first)
        .expect("前一个月的工资表")
        .period
        .planned_pay_date;
    service
        .close_period(first, planned, "测试：扣缴端的数录在后一笔上")
        .expect("封账");
    sync_page(window, &shell, &page, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(second),
        "还停在后一个月上"
    );
    let merged = tax_check(&service, second);
    assert_eq!(
        merged.siblings,
        vec![first],
        "前一个月封了账，合进本月的三列"
    );
    let form = open_check(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(
            text_of(window, "taxcheck-siblings"),
            format!(
                "这个税款所属期里还有 {} 工资表：几份合并计税，本月的三列是这几份合起来的数。",
                first.display()
            )
        );
        assert!(
            window.try_find("taxcheck-apply-blocked").is_none(),
            "没有没封账的前几个月了"
        );
        assert_check_rows(window, &form, &service, cx);
        assert_summary(window, &merged, &service);
    });
    // 勾上一个有差异的行：能改了
    if let Some(row) = merged.rows.iter().find(|row| is_difference(row)) {
        let ix = cx.update(|cx| shown_ix(form.read(cx), row.employee_id));
        click_tick(window, &page, ix, cx);
        assert_eq!(
            disabled(window, "taxcheck-apply", cx),
            None,
            "封了账，勾上有差异的行就能改"
        );
    }
    close_check(window, &page, cx);
}

// ---------------------------------------------------------------------------
// 从文件导入的预览（界面分册 6.2）
// ---------------------------------------------------------------------------

/// 导入的预览：对得上的行、姓名和档案对不上的行"可写入"；工号不在名单里、本月不计发、工号重复的行只是提醒（橙色），
/// **不算错误**——没有红字，"确认导入"能点，写入时跳过它们；表先列可写入的行、再按行号列不写入的，提醒的行姓名和税额
/// 画成"—"。有税额不是数字或为负的行才有红字、确认导入灰着、点了也没反应、一行都不写；一个能写入的人都没有时也灰着。
/// 读文件的那一会儿录入类的按钮灰着；读文件的那一会儿核对表关掉了，预览不弹、提醒一句。
#[gpui_kit::test]
fn unmatched_rows_in_the_import_preview_are_reminders_not_errors(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let rows = tax_check(&service, month).rows;
    assert!(rows.len() >= 3, "场景本身：至少三个计发的人");
    let (first, second, third) = (rows[0].clone(), rows[1].clone(), rows[2].clone());
    let system = |row: &TaxCheckRow| row.system_cents.expect("系统数");
    // 本月不计发的人（算不出来被关掉计发的）；一个都没有时文件里不放这种行
    let off: Option<String> = service
        .payroll(month)
        .expect("这个月的工资表")
        .lines
        .into_iter()
        .find(|line| !line.included)
        .map(|line| line.employee_no);
    let off_rows = usize::from(off.is_some());
    let mut file = vec![
        agent_row(&first.employee_no, &first.name, system(&first) + 5_00),
        agent_row(&second.employee_no, "测试写错了", system(&second)),
        agent_row("ZZ-NOT-EMPLOYED", "查无此人", 1_00),
        agent_row(&third.employee_no, &third.name, system(&third) + 7_00),
        agent_row(&third.employee_no, &third.name, system(&third)),
    ];
    file.extend(off.iter().map(|no| agent_row(no, "本月不计发的人", 1_00)));
    // 服务层日志里的"跳过几人"只数不在名单里或本月不计发的；工号重复的那行也算跳过的行
    let skipped_rows = 2 + off_rows;
    let skipped_people = 1 + off_rows;
    let path = write_import("mixed", &file);
    let file_name = path
        .file_name()
        .expect("有文件名")
        .to_string_lossy()
        .into_owned();
    let notes = notification_count(window, cx);

    let form = open_check(window, &page, cx);
    // 读文件的那一会儿录入类的按钮灰着
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.import_agent_tax_from(path.clone(), window, cx)
        });
        window.render_frame(cx);
        assert!(page.read(cx).importing_agent_tax(), "正在读文件");
        for id in ["taxcheck-enter", "taxcheck-import"] {
            assert_eq!(window.find(id).disabled(), Some(true), "{id}：读文件时灰着");
        }
    });
    settle(window, &page, cx);
    let import = state(&page, cx, |page, _| {
        page.agent_tax_import_form().expect("预览开着").clone()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(window.find("agenttax-import").visible(), "预览画出来");
        assert!(page.read(cx).tax_check_form().is_some(), "核对表还开在下面");
        assert!(!page.read(cx).importing_agent_tax(), "读完不再忙");
        assert_eq!(window.find("taxcheck-enter").disabled(), None);
        let preview = import.read(cx);
        assert_eq!(preview.bad_amounts(), 0);
        assert_eq!(preview.nothing_text(), None);
        assert_eq!(
            text_of(window, "agenttax-import-summary"),
            format!(
                "可写入 3 人 · 跳过 {skipped_rows} 行（提醒）· 税额不是数字或为负 0 行（错误）"
            )
        );
        assert!(
            window.try_find("agenttax-import-errors").is_none(),
            "没有错误的行，不画红字"
        );
        assert!(
            window.try_find("agenttax-import-nothing").is_none(),
            "有能写入的人，不画那句"
        );
        assert!(
            text_of(window, "agenttax-import-file").contains(&format!("文件：{file_name}")),
            "写明是哪个文件"
        );
        assert_ne!(
            window.find("agenttax-import-confirm").disabled(),
            Some(true),
            "提醒不拦导入：确认导入能点"
        );
        assert_inside_window(
            window,
            &["agenttax-import-cancel", "agenttax-import-confirm"],
            "导入的预览",
        );
        // 表：可写入的在前，不写入的按行号排；提醒的行姓名、税额两格"—"（不登记），只有行号、工号和结果
        let mut expected: Vec<Vec<String>> = vec![
            vec![
                "2".into(),
                first.employee_no.clone(),
                first.name.clone(),
                format_cents(system(&first) + 5_00),
                "可写入".into(),
            ],
            vec![
                "3".into(),
                second.employee_no.clone(),
                second.name.clone(),
                format_cents(system(&second)),
                "可写入；文件里的姓名是「测试写错了」，和档案不一致，以工号为准".into(),
            ],
            vec![
                "5".into(),
                third.employee_no.clone(),
                third.name.clone(),
                format_cents(system(&third) + 7_00),
                "可写入".into(),
            ],
            vec!["4".into(), "ZZ-NOT-EMPLOYED".into(), UNMATCHED_NOTE.into()],
            vec!["6".into(), third.employee_no.clone(), DUPLICATE_NOTE.into()],
        ];
        if let Some(no) = &off {
            expected.push(vec!["7".into(), no.clone(), UNMATCHED_NOTE.into()]);
        }
        assert_eq!(preview.rows().len(), expected.len());
        for (ix, want) in expected.iter().enumerate() {
            assert_eq!(import_row_texts(window, ix), *want, "预览表第 {ix} 行");
        }
        assert!(
            window
                .within("agenttax-import-rows")
                .try_find(ElementId::from(("row", expected.len())))
                .is_none(),
            "没有多出来的行"
        );
        let drawn = window.within("agenttax-import-rows").find("table");
        assert!(
            f32::from(drawn.bounds().size.height) >= HEADER + ROW * expected.len() as f32,
            "预览表没有画出来：只有 {:?} 高",
            drawn.bounds().size.height
        );
        assert_columns_fit(window, "agenttax-import-rows", &preview.base_widths(cx));
    });

    // 确认导入：只写可写入的三行
    click(window, "agenttax-import-confirm", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            page.read(cx).agent_tax_import_form().is_none(),
            "导入之后预览关掉了"
        );
        assert!(page.read(cx).tax_check_form().is_some(), "核对表还开着");
    });
    wait_dialog_gone(window, cx);
    let after = tax_check(&service, month);
    assert_eq!(after.rows[0].agent_cents, Some(system(&first) + 5_00));
    assert_eq!(
        after.rows[1].agent_cents,
        Some(system(&second)),
        "姓名对不上也写，以工号为准"
    );
    assert_eq!(
        after.rows[2].agent_cents,
        Some(system(&third) + 7_00),
        "工号重复取第一次出现的那一行"
    );
    assert_eq!(
        after.unresolved, 2,
        "两个人对不上（另一个人照系统数录，对得上）：都不按扣缴端的数改"
    );
    assert_eq!(notification_count(window, cx), notes + 1, "弹了通知");
    let imported_log = format!(
        "录入 {} 的扣缴端税额：3 人（从文件 {file_name} 导入；跳过 {skipped_people} 人：不在名单里或本月不计发）",
        month.display()
    );
    let logs = audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD);
    assert_eq!(
        logs[0].summary, imported_log,
        "日志写明从哪个文件导入、跳过几人"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        assert_summary(window, &after, &service);
    });

    // 有错误的行：整批不写。确认导入灰着、点了也没反应
    let bad_path = write_import(
        "bad",
        &[
            agent_row(&third.employee_no, &third.name, system(&third) + 9_00),
            agent_row(&first.employee_no, &first.name, -1_00),
        ],
    );
    let import = preview_import(window, &page, &bad_path, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        let preview = import.read(cx);
        assert_eq!(preview.bad_amounts(), 1);
        assert_eq!(
            text_of(window, "agenttax-import-errors"),
            "有 1 行的税额不是数字或为负，这一批不会写入。先在文件里改好，再导入一次。"
        );
        assert_eq!(
            text_of(window, "agenttax-import-summary"),
            "可写入 1 人 · 跳过 0 行（提醒）· 税额不是数字或为负 1 行（错误）"
        );
        assert_eq!(
            window.find("agenttax-import-confirm").disabled(),
            Some(true),
            "有错误的行，确认导入灰着"
        );
        // 错误的那行在表里：行号和原文（写法由服务层给）
        let texts = import_row_texts(window, 1);
        assert_eq!(texts.len(), 2, "错误的行只有行号和结果：{texts:?}");
        assert_eq!(texts[0], "3");
        assert!(texts[1].contains("不是数字或为负"), "{}", texts[1]);
    });
    click(window, "agenttax-import-confirm", cx);
    settle(window, &page, cx);
    assert!(
        state(&page, cx, |page, _| page.agent_tax_import_form().is_some()),
        "灰着的按钮点了没反应，预览还在"
    );
    assert_eq!(
        tax_check(&service, month).rows[2].agent_cents,
        Some(system(&third) + 7_00),
        "一行都没写"
    );
    cancel_import(window, &page, cx);
    assert_eq!(notification_count(window, cx), notes + 1, "取消不弹通知");

    // 一个能写入的人都没有：也灰着
    let none_path = write_import("none", &[agent_row("ZZ-NOT-EMPLOYED", "查无此人", 1_00)]);
    let import = preview_import(window, &page, &none_path, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(import.read(cx).nothing_text(), Some("文件里没有可以写入的人：对得上的工号一个都没有。请核对文件里的工号，改好再导入一次。"));
        assert_eq!(text_of(window, "agenttax-import-nothing"), "文件里没有可以写入的人：对得上的工号一个都没有。请核对文件里的工号，改好再导入一次。");
        assert_eq!(window.find("agenttax-import-confirm").disabled(), Some(true));
    });
    cancel_import(window, &page, cx);

    // 读文件的那一会儿核对表关掉了：预览不弹，提醒一句
    let late_path = write_import(
        "late",
        &[agent_row(&first.employee_no, &first.name, system(&first))],
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.import_agent_tax_from(late_path.clone(), window, cx)
        });
        window.click("dialog-close", cx);
    });
    settle(window, &page, cx);
    assert!(
        state(&page, cx, |page, _| {
            page.agent_tax_import_form().is_none() && page.tax_check_form().is_none()
        }),
        "预览没有打开"
    );
    assert_eq!(notification_count(window, cx), notes + 2, "提醒一句");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
    });
}

// ---------------------------------------------------------------------------
// 手工录入的表单（界面分册 5.5）
// ---------------------------------------------------------------------------

/// 手工录入的表单：打开时人员停在核对表里头一个勾上的人上；什么都没填就保存，人员和金额下面各画一句（不写库、对话框不关）；
/// 金额认不出、是负数各有一句，填对了提示消失。"保存并录下一人"保存后跳到下一个还没录的人、金额框清空；金额框里打字、
/// 按回车也是它；都录完了对话框自己关掉。
#[gpui_kit::test]
fn the_entry_form_shows_problems_under_the_fields_and_moves_on_to_the_next_person(
    cx: &mut TestAppContext,
) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let rows = tax_check(&service, month).rows;
    assert!(rows.len() >= 2, "场景本身：至少两个计发的人");
    let (first, second) = (rows[0].clone(), rows[1].clone());
    let system = |row: &TaxCheckRow| row.system_cents.expect("系统数");

    let form = open_check(window, &page, cx);

    // 什么都没填就保存（核对表里没勾人：人员停在"请选择"）
    let logs = audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD).len();
    let notes = notification_count(window, cx);
    let entry = open_entry(window, &page, cx);
    assert_eq!(cx.update(|cx| entry.read(cx).selected(cx)), None);
    click(window, "agenttax-save-close", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(
            page.read(cx).agent_tax_form().is_some(),
            "有问题时对话框不关"
        );
        let entry = entry.read(cx);
        assert_eq!(entry.person_problem(), Some("请选择人员"));
        assert_eq!(entry.amount_problem(), Some("请填写扣缴端算出的本期税额"));
        assert_problem_under(
            window,
            "agenttax-person-problem",
            "agenttax-person",
            "手工录入",
        );
        assert_problem_under(
            window,
            "agenttax-amount-problem",
            "agenttax-amount",
            "手工录入",
        );
    });
    assert!(
        tax_check(&service, month)
            .rows
            .iter()
            .all(|row| row.agent_cents.is_none()),
        "什么都没写"
    );
    assert_eq!(
        audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD).len(),
        logs
    );
    assert_eq!(notification_count(window, cx), notes);

    // 金额认不出：金额下面一句；选了人，人员下面的提示清掉
    fill_entry(window, &entry, first.employee_id, "三百二十五", cx);
    click(window, "agenttax-save-close", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        let entry = entry.read(cx);
        assert_eq!(entry.person_problem(), None);
        assert_eq!(entry.amount_problem(), Some("金额要填数字，例如 325.00"));
        assert!(window.try_find("agenttax-person-problem").is_none());
        assert_problem_under(
            window,
            "agenttax-amount-problem",
            "agenttax-amount",
            "手工录入",
        );
    });
    // 负数
    fill_entry(window, &entry, first.employee_id, "-5", cx);
    click(window, "agenttax-save-close", cx);
    settle(window, &page, cx);
    assert_eq!(
        cx.update(|cx| entry.read(cx).amount_problem().map(str::to_string)),
        Some("税额不能是负数".to_string())
    );
    assert!(
        tax_check(&service, month)
            .rows
            .iter()
            .all(|row| row.agent_cents.is_none()),
        "还是什么都没写"
    );
    // 取消，什么都不写；核对表里勾上第三个人（有的话）再打开：人员默认停在头一个勾上的人上
    click(window, "agenttax-cancel", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    assert!(
        state(&page, cx, |page, _| page.agent_tax_form().is_none()),
        "\"取消\"关掉录入的对话框"
    );
    let ticked = rows.get(2).cloned();
    if let Some(third) = &ticked {
        let ix = cx.update(|cx| shown_ix(form.read(cx), third.employee_id));
        click_tick(window, &page, ix, cx);
    }
    let entry = open_entry(window, &page, cx);
    assert_eq!(
        cx.update(|cx| entry.read(cx).selected(cx)),
        ticked.as_ref().map(|row| row.employee_id),
        "人员默认停在核对表里头一个勾上的人上"
    );
    // 重新打开的录入框是干净的（上次的问题不带着）
    cx.update(|cx| {
        let entry = entry.read(cx);
        assert_eq!(entry.person_problem(), None);
        assert_eq!(entry.amount_problem(), None);
    });

    // 填对了：提示消失；"保存并录下一人"
    let first_agent = system(&first) + 1_00;
    fill_entry(window, &entry, first.employee_id, &plain(first_agent), cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(entry.read(cx).amount_problem(), None);
        assert!(
            window.try_find("agenttax-amount-problem").is_none(),
            "提示不再画"
        );
    });
    click(window, "agenttax-save", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, _window, cx| {
        assert!(
            page.read(cx).agent_tax_form().is_some(),
            "还有没录的人，对话框不关"
        );
        let entry = entry.read(cx);
        assert_eq!(
            entry.selected(cx),
            Some(second.employee_id),
            "跳到下一个还没录的人"
        );
        assert_eq!(entry.amount_text(cx), "", "金额框清空");
    });
    let midway = tax_check(&service, month);
    assert_eq!(midway.rows[0].agent_cents, Some(first_agent));
    assert_eq!(notification_count(window, cx), notes + 1);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
    });

    // 金额框里打字、回车：等于"保存并录下一人"（对话框的确认落在主按钮上，对话框不会被回车直接关掉）
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("agenttax-amount", cx);
        window.input(&plain(system(&second)), cx);
    });
    settle(window, &page, cx);
    assert_eq!(
        cx.update(|cx| entry.read(cx).amount_text(cx)),
        plain(system(&second)),
        "打进去的字在金额框里"
    );
    let _unused = cx.update_window(window, |_, window, cx| window.press("enter", cx));
    settle(window, &page, cx);
    let after_enter = tax_check(&service, month);
    assert_eq!(
        after_enter.rows[1].agent_cents,
        Some(system(&second)),
        "回车也保存了"
    );
    assert_eq!(notification_count(window, cx), notes + 2);
    let still_open = state(&page, cx, |page, _| page.agent_tax_form().is_some());
    if still_open {
        // 还有没录的人：停到下一个没录的人上
        let next = cx.update(|cx| entry.read(cx).selected(cx));
        assert_ne!(next, Some(second.employee_id));
        assert!(matches!(
            next,
            Some(employee) if after_enter.rows.iter().any(|row| row.employee_id == employee && row.agent_cents.is_none())
        ));
        click(window, "agenttax-cancel", cx);
        settle(window, &page, cx);
        wait_dialog_gone(window, cx);
    } else {
        // 都录完了：对话框自己关掉，多一条通知
        wait_dialog_gone(window, cx);
        assert_eq!(notification_count(window, cx), notes + 3);
    }
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(page.read(cx).agent_tax_form().is_none());
        assert!(window.has_active_dialog(cx), "核对表还开着");
    });
    close_check(window, &page, cx);
}

// ---------------------------------------------------------------------------
// 已封账的月份只读、跳转
// ---------------------------------------------------------------------------

/// 已封账的月份：标题行的按钮写"查看税额核对"，核对表只读——录入、导入、改 R、恢复四个按钮和"去个税资料"都不画，
/// 没有"选中"一列，表是七列，底部说明换成只读的那句；数照常画。
#[gpui_kit::test]
fn a_closed_month_shows_the_tax_check_read_only(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    // 这个库是 `pay_service` 的空库，没有先前的月份占税款所属期（S10 前要先封示例的编辑中月份）
    let month = ready_month(window, &service, &page, cx);
    enter_system_numbers(&service, month);
    service.close_period(month, tenth(month), "").expect("封账");
    sync_page(window, &shell, &page, cx);
    assert_eq!(
        state(&page, cx, |page, _| page
            .view()
            .expect("工资表")
            .period
            .status),
        PeriodStatus::Closed,
        "页面显示的是已封账的月份"
    );
    let view = tax_check(&service, month);
    assert!(
        view.rows
            .iter()
            .all(|row| status_of(row) == RowStatus::Matched),
        "场景本身：都照系统数录了，都一致"
    );

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("payroll-tax-check").label(),
            Some("查看税额核对")
        );
    });
    let form = open_check(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_check_rows(window, &form, &service, cx);
        let form = form.read(cx);
        assert!(!form.editable(), "已封账的月份只读");
        for id in [
            "taxcheck-enter",
            "taxcheck-import",
            "taxcheck-apply",
            "taxcheck-restore",
            "taxcheck-go-taxdata",
        ] {
            assert!(window.try_find(id).is_none(), "{id} 不画");
        }
        assert!(
            window
                .try_find(ElementId::from(("taxcheck-tick", 0usize)))
                .is_none(),
            "没有\"选中\"一列"
        );
        let bases = form.base_widths(cx);
        assert_eq!(bases.len(), 7, "只读的核对表是界面分册 5.5 的七列");
        assert_summary(window, &view, &service);
        assert_columns_fit(window, "taxcheck-table", &bases);
        assert!(
            text_of(window, "taxcheck-note").starts_with("已封账的月份只读查看"),
            "底部说明换成只读的那句"
        );
        assert_inside_window(window, &["dialog-close"], "只读的核对表");
    });
    close_check(window, &page, cx);
}

/// 核对表里的"去个税资料"：对话框都关掉，切到个税资料页（补录扣除等输入的地方）。
#[gpui_kit::test]
fn going_to_the_tax_data_page_closes_the_dialogs(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    ready_month(window, &service, &page, cx);
    assert_eq!(cx.update(|cx| shell.read(cx).page()), Page::Payroll);
    let _form = open_check(window, &page, cx);
    // 上面还叠着录入的对话框时先关掉它（它挡着下面的按钮）
    let _entry = open_entry(window, &page, cx);
    click(window, "agenttax-cancel", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);

    click(window, "taxcheck-go-taxdata", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "对话框都关掉");
        assert!(page.read(cx).tax_check_form().is_none());
        assert!(page.read(cx).agent_tax_form().is_none());
    });
    assert_eq!(
        cx.update(|cx| shell.read(cx).page()),
        Page::TaxData,
        "切到个税资料页"
    );
}

// ---------------------------------------------------------------------------
// 无障碍叠画（AGENTS.md 第 10 节"无障碍激活才建树"；界面分册 6.1）
// ---------------------------------------------------------------------------

/// 模拟读屏软件接入之后，把核对表的几种样子逐个叠在页面上画：勾了行的核对表、上面再叠手工录入（出错的、填好的）、
/// 再叠导入的预览（可写入、提醒、错误的行都有）、再叠"按扣缴端的数改 R"的确认框（带红色警示）和"恢复系统数"的确认框。
/// 两三层界面一起画时编号重复才会暴露。
#[gpui_kit::test]
fn the_tax_check_dialogs_keep_accessibility_ids_unique(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    draw(window, cx);

    let month = ready_month(window, &service, &page, cx);
    let rows = tax_check(&service, month).rows;
    assert!(rows.len() >= 2, "场景本身：至少两个计发的人");
    let (first, second) = (rows[0].clone(), rows[1].clone());
    let system = |row: &TaxCheckRow| row.system_cents.expect("系统数");
    enter_agent_tax(
        window,
        &shell,
        &page,
        month,
        first.employee_id,
        system(&first) + 11_10,
        cx,
    );

    // 核对表（有一处差异，说明条不出现），勾一行
    let _form = open_check(window, &page, cx);
    draw(window, cx);
    click_tick(window, &page, 0, cx);
    draw(window, cx);

    // 再叠手工录入：出错的样子、填好的样子
    let entry = open_entry(window, &page, cx);
    draw(window, cx);
    fill_entry(window, &entry, first.employee_id, "abc", cx);
    click(window, "agenttax-save-close", cx);
    settle(window, &page, cx);
    draw(window, cx);
    fill_entry(
        window,
        &entry,
        first.employee_id,
        &plain(system(&first) + 22_200),
        cx,
    );
    draw(window, cx);
    click(window, "agenttax-cancel", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    draw(window, cx);

    // 再叠导入的预览：可写入、提醒、错误的行都有
    let path = write_import(
        "a11y",
        &[
            agent_row(&first.employee_no, &first.name, system(&first)),
            agent_row(&second.employee_no, "测试写错了", system(&second)),
            agent_row("ZZ-NOT-EMPLOYED", "查无此人", 1_00),
            agent_row(&second.employee_no, &second.name, -1_00),
        ],
    );
    let _import = preview_import(window, &page, &path, cx);
    draw(window, cx);
    click(window, "agenttax-import-cancel", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    draw(window, cx);

    // 再叠"按扣缴端的数改 R"的确认框：取消，再确认
    click(window, "taxcheck-apply", cx);
    settle(window, &page, cx);
    draw(window, cx);
    cancel_confirm(window, cx);
    draw(window, cx);
    click(window, "taxcheck-apply", cx);
    settle(window, &page, cx);
    draw(window, cx);
    confirm(window, &page, cx);
    wait_dialog_gone(window, cx);
    draw(window, cx);

    // 再叠"恢复系统数"的确认框：取消
    click_tick(window, &page, 0, cx);
    draw(window, cx);
    click(window, "taxcheck-restore", cx);
    settle(window, &page, cx);
    draw(window, cx);
    cancel_confirm(window, cx);
    draw(window, cx);

    // 只看有差异的行（改过之后一处差异都没有了）
    click(window, "taxcheck-only-diff", cx);
    settle(window, &page, cx);
    draw(window, cx);
    close_check(window, &page, cx);
    draw(window, cx);
}
