//! WP24 的验收：工资表页面的封账确认、更正实际发放日期、复算核对（`hr_ui::pages::pay::payroll::close_dialogs`）。
//!
//! 每个用例在自己的临时目录里建一个带编造示例数据的服务（`common::sample_service`）；示例库里没有工资数据，所以每个用例
//! 自己造：月份、薪酬标准、工资规则、扣缴端税额经服务层的公开方法写进去（这里测的是封账，不是新建月份的对话框），
//! 封账、更正实际发放日期、复算核对都从页面上做。登记的标准、写的手工项、喂给页面的复算结果都是编造的；人数、金额、
//! 月份都不写死在断言里，一律拿服务层 `close_check` / `payroll` 给的数来比。
//!
//! 界面上"画出来了什么"：本包自己画的文字（原因、合计、说明行）在 `close_dialogs.rs` 里用 `test_text` 登记给了测试框架，
//! 这里从测试框架记下的文字快照里读（`gpui_kit::base::test_support::texts`）——每段文字带着包着它的带编号元素的路径，
//! 按编号取就是"这个编号的元素里画出来的文字"。现成组件画的（`widgets` 的出错说明、`support::confirm` 里的话、通知条、
//! 共用表格里的格子）读不到：编号在、位置对，文字读表单的状态，句子本身由本包的单元测试盯着。标黄的底色和文字颜色
//! 无头测试看不到，要靠真实窗口截图核对；这里查的是"变化大"的行行首那个带编号的小三角在不在、其余的行没有。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，所以"触发"和"断言"分成两次窗口操作；
//! 程序往输入框里填值不发事件，表单自己的 `set_*` 会顺手清掉上一次的提示。对话框内容区的滚轮量取负的才是"往下滚"
//! （组件库自己的滚动测试的写法）；关掉的对话框走完退场动画之前还画在窗口里，马上再开一个会出现两份同样的编号。

#![cfg(windows)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, ElementId, ScrollDelta, TestAppContext, point, px,
};
use hr_app::HrService;
use hr_app::pay::tax_check::AgentTaxSource;
use hr_app::pay::view::{
    CloseCheck, EntryChange, EntrySource, ReplayMismatch, ReplayReport, TotalChangeRow,
};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, EmployeeId};
use hr_domain::money::format_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    PayMethod, PayMonth, PeriodStatus, SalaryStandard, SalaryStandardId, StandardSource, TaxPeriod,
};
use hr_domain::pay_rule;
use hr_ui::pages::pay::payroll::PayrollPage;
use hr_ui::{AppShell, Page};

use common::{open_shell_with, pay_service};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_closing_";

/// 等动画走完的时间：内容区的滚动、对话框的退场（同一期 `tests/employee_editing.rs` 拨 600 毫秒的做法）。
const SCROLL_SETTLE: Duration = Duration::from_millis(600);

type Opened = (
    AnyWindowHandle,
    Arc<HrService>,
    gpui_kit::Entity<AppShell>,
    gpui_kit::Entity<PayrollPage>,
);

/// 用"手工录工资"的空库（S10：社保自动计算没启用，K～P 还是手工列，名单里没有示例的社保演示）
/// 打开外壳，切到工资表页。服务的句柄从外壳上拿（和外壳用的是同一个服务）。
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
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&PayrollPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 把后台的核对、封账、复算跑完，再画两帧（对话框、横幅、表格跟着新数据重画）。
fn settle(window: AnyWindowHandle, page: &gpui_kit::Entity<PayrollPage>, cx: &mut TestAppContext) {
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

/// `YYYY-MM-DD` 文本。
fn day_text(date: hr_domain::civil::Date) -> String {
    date.to_string()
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
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
) {
    touch_hub(shell, cx);
    settle(window, page, cx);
}

/// 页面切到某个月份（"去封 ×× 月"按钮走的是同一个方法）。
fn show_month(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    month: PayMonth,
    cx: &mut TestAppContext,
) {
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

/// 某个编号的元素里画出来的文字（按画的先后，不管此刻在不在可见范围里——对话框的内容区会滚动）。
/// 读的是测试框架在最近一帧里记下的文字快照：每段文字带着包着它的带编号元素的路径，路径里有这个编号的就算。
fn texts_in(window: &gpui_kit::Window, id: impl Into<ElementId>) -> Vec<String> {
    let id = id.into();
    gpui_kit::base::test_support::texts(window)
        .iter()
        .filter(|text| text.path().contains(&id))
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

/// 把对话框的内容区滚到底（字段在下半截），等滚动动画停稳。滚轮的量取负的才是"往下滚"（组件库自己的滚动测试的写法）。
fn scroll_to_bottom(window: AnyWindowHandle, body: &'static str, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.scroll(body, ScrollDelta::Pixels(point(px(0.), px(-4000.))), cx);
    });
    cx.executor().advance_clock(SCROLL_SETTLE);
    frame(window, cx);
}

/// 操作日志里某种操作、某类对象的记录，新的在前。
fn audits(service: &HrService, action: &str, entity_type: &str) -> Vec<AuditEntry> {
    service
        .audit_log(None, 1000)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| entry.action == action && entry.entity_type == entity_type)
        // 示例库自带的数据（WP39）写日志时说明都带"示例数据"；这里查的是场景自己的记录，不查它们
        .filter(|entry| !entry.summary.contains("示例数据"))
        .collect()
}

/// 操作日志里"更正实际发放日期"的记录，新的在前（场景准备时的"重新取名单"也是修改类的日志，不算在内）。
fn correction_logs(service: &HrService) -> Vec<AuditEntry> {
    audits(service, codes::audit::MODIFY, codes::entity::PAY_PERIOD)
        .into_iter()
        .filter(|entry| entry.summary.starts_with("更正 "))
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
/// 这个月和它后面两个月的计划发放日期都放在次月，税款所属期才落在同一个纳税年度里（拦住的原因第 ⑧ 条只管同一年度的）。
///
/// 示例库自带两个工资月份（WP39，税款所属期最晚到场景起点的前一年）：再跳过一个纳税年度——个税按税款所属期
/// 先后累计，示例月份和场景月份同年度时它的收入、税额会进场景的累计、它没封账还会拦住场景月份的封账
/// （封账前的检查第 ⑧ 条）；隔一个年度两样都不发生，场景的期望值和"示例库没有工资数据"时一样。
fn first_month(service: &HrService) -> PayMonth {
    let mut month = next_month(service);
    month = PayMonth(YearMonth::from_index(month.0.index() + 12).expect("月份推得下去"));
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
    if !service
        .salary_standards(Some(employee))
        .expect("取薪酬标准")
        .is_empty()
    {
        return;
    }
    let cents = hr_domain::money::parse_cents(annual)
        .expect("金额写法有效")
        .expect("不是空金额");
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: employee,
        method: PayMethod::Annual,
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

/// 「不计发原因」里"其他"的编码。
fn off_reason_other(service: &HrService) -> String {
    service
        .dict_options(codes::dict::PAY_OFF_REASON)
        .expect("不计发原因的取值")
        .into_iter()
        .find(|(code, _)| code == "other")
        .map(|(code, _)| code)
        .expect("字典里有\"其他\"")
}

/// 让这个月"算过、每个计发的人都有数"：给名单里前几个计发的人登记年薪制的薪酬标准（编造的数；工资规则要先用
/// [`fill_rules`] 填好），重新取名单让口径跟着标准走，算一遍；算不出来的人关掉计发（原因"其他"），再算一遍。
/// 都在服务层做，页面不参与。
fn calculate_everyone(service: &HrService, month: PayMonth) {
    let view = service.payroll(month).expect("这个月的工资表");
    for line in view.lines.iter().filter(|line| line.included).take(3) {
        annual_standard(service, line.employee_id, "180000.00");
    }
    service.refresh_members(month).expect("重新取名单");
    service.calculate_payroll(month).expect("计算");
    let view = service.payroll(month).expect("这个月的工资表");
    let other = off_reason_other(service);
    // 示例库的员工都有薪酬标准（WP39）之后，"算不出来的人"不再自然出现；明确关掉名单里
    // 最后一个人的本月计发，场景里才一直有一个带着原因的不计发行
    if let Some(last) = view.lines.iter().rev().find(|line| line.included) {
        service
            .set_included(month, last.employee_id, false, &other, "")
            .expect("关掉本月计发");
    }
    for problem in &view.problems {
        service
            .set_included(month, problem.employee, false, &other, "")
            .expect("算不出来的人不计发");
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
    let computed = view
        .lines
        .iter()
        .filter(|line| {
            line.included
                && line
                    .amounts
                    .get(pay_item::NET_PAY)
                    .is_some_and(|cents| cents.is_some())
        })
        .count();
    assert!(computed >= 2, "有算出数的人：{computed} 人");
}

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

/// 给某人这个月写一笔手工项（金额以元给）；保存后服务层自动重算。
fn manual_item(
    service: &HrService,
    month: PayMonth,
    employee: EmployeeId,
    code: &str,
    amount: &str,
) {
    service
        .set_entries(
            month,
            &[EntryChange {
                employee,
                item_code: code.to_string(),
                amount_text: Some(amount.to_string()),
                text: None,
            }],
            EntrySource::Single,
        )
        .expect("写手工项");
}

/// 这个月名单里第一个算出了实发的人。
fn first_computed(service: &HrService, month: PayMonth) -> (EmployeeId, String) {
    service
        .payroll(month)
        .expect("这个月的工资表")
        .lines
        .into_iter()
        .find(|line| {
            line.included
                && line
                    .amounts
                    .get(pay_item::NET_PAY)
                    .is_some_and(|cents| cents.is_some())
        })
        .map(|line| (line.employee_id, line.name.clone()))
        .expect("有算出数的人")
}

/// 复算结果对话框此刻开着的那一份结果。
fn replay_report(page: &gpui_kit::Entity<PayrollPage>, cx: &mut TestAppContext) -> ReplayReport {
    state(page, cx, |page, cx| {
        page.replay_form()
            .expect("复算结果的对话框开着")
            .read(cx)
            .report()
            .clone()
    })
}

// ---------------------------------------------------------------------------
// 封账确认框（界面分册 5.6）
// ---------------------------------------------------------------------------

/// `2027 年 1 月`：页头、对话框标题里月份的写法。
fn month_title(month: PayMonth) -> String {
    format!("{} 年 {} 月", month.0.year, month.0.month)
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

/// 某个编号的元素里画出来的文字连成一句（长句子可能折成几段）。
fn joined(window: &gpui_kit::Window, id: impl Into<ElementId>) -> String {
    texts_in(window, id).join("")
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

/// 点"封账…"之后等后台的核对做完，返回服务层同一时刻给的核对结果（断言拿它比，不在测试里自己算）。
fn wait_close_checked(
    window: AnyWindowHandle,
    service: &HrService,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
) -> CloseCheck {
    settle(window, page, cx);
    let (checking, failed) = state(page, cx, |page, cx| {
        let form = page.close_form().expect("封账确认框开着").read(cx);
        (form.is_checking(), form.failure().map(str::to_string))
    });
    assert!(!checking, "后台的核对做完了");
    assert_eq!(failed, None, "核对没有失败");
    let month = state(page, cx, |page, _| {
        page.view().expect("工资表").period.month
    });
    service.close_check(month).expect("封账前的检查")
}

/// 从页面上点"封账…"，等后台的核对做完（见 [`wait_close_checked`]）。
fn open_close_checked(
    window: AnyWindowHandle,
    service: &HrService,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
) -> CloseCheck {
    click(window, "payroll-close", cx);
    wait_close_checked(window, service, page, cx)
}

/// 确认框此刻开着的"确认封账"能不能点。
fn confirm_enabled(window: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.find("close-confirm").disabled() != Some(true)
    })
    .expect("窗口还在")
}

/// 等关掉的对话框走完退场动画：动画没走完它还画在窗口里，这时再开一个同类对话框，同一个编号会出现两份。
fn wait_dialog_gone(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.executor().advance_clock(SCROLL_SETTLE);
    for _ in 0..3 {
        frame(window, cx);
    }
}

/// 此刻挂在窗口上的通知条数。通知的文字读不到（组件库的 `Notification` 没有读文字的公开方法），只能数条数——
/// "弹没弹"在这里查，措辞由本包的单元测试盯着（`close_dialogs.rs` 的 `the_notices_name_the_month_the_people_and_the_date`）。
fn notification_count(window: AnyWindowHandle, cx: &mut TestAppContext) -> usize {
    cx.update_window(window, |_, window, cx| window.notifications(cx).len())
        .expect("窗口还在")
}

/// 点确认框里的"取消"，等它走完退场动画，确认它关掉了。
fn cancel_close(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
) {
    click(window, "dialog-cancel", cx);
    wait_dialog_gone(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "取消关掉确认框");
    });
    assert!(
        state(page, cx, |page, _| page.close_form().is_none()),
        "页面不再记着这个对话框"
    );
}

/// 确认框里并排合计某一行的文字（排序后）：`close-total-{编号}`。
fn total_row_texts(window: &gpui_kit::Window, code: &str) -> Vec<String> {
    let mut texts = texts_in(window, ElementId::from(format!("close-total-{code}")));
    texts.sort();
    texts
}

/// 拦住封账的原因的文字，按服务层给的顺序。
fn blocker_texts(check: &CloseCheck) -> Vec<String> {
    check
        .blockers
        .iter()
        .map(|error| error.message.clone())
        .collect()
}

/// 合计和变化里某个项目的那一行。
fn change<'a>(rows: &'a [TotalChangeRow], code: &str) -> &'a TotalChangeRow {
    rows.iter()
        .find(|row| row.item_code == code)
        .unwrap_or_else(|| panic!("合计里有「{code}」这一项"))
}

/// 界面分册 5.6 定的"变化"一栏的写法（测试里的期望值照它拼）：上个月没有这一项时是"上月无"；上个月是 0 时只写"—"；
/// 否则是带正负号的金额后面跟服务层给的比例文字——比例只说幅度，正负号取自金额的，金额没变就不带。
fn expected_change(row: &TotalChangeRow) -> String {
    if row.last_cents.is_none() {
        return "上月无".to_string();
    }
    let Some(amount) = row.change_cents else {
        return "—".to_string();
    };
    let signed = if amount > 0 {
        format!("+{}", format_cents(amount))
    } else {
        format_cents(amount)
    };
    let sign = match amount.signum() {
        1 => "+",
        -1 => "-",
        _ => "",
    };
    let ratio = row
        .change_ratio
        .as_deref()
        .map(|ratio| format!("{sign}{ratio}"))
        .unwrap_or_else(|| "—".to_string());
    format!("{signed} {ratio}")
}

/// 界面分册 5.6 定的"不计发 N 人"那一行的写法（测试里的期望值照它拼）：每个名字后面括号里是原因名称，超过 5 个只列
/// 5 个再写"等 N 人"；没有不计发的人时没有这一行。
fn expected_not_included(people: &[(String, String)]) -> Option<String> {
    if people.is_empty() {
        return None;
    }
    let mut names: Vec<String> = people
        .iter()
        .take(5)
        .map(|(name, reason)| {
            if reason.is_empty() {
                name.clone()
            } else {
                format!("{name}（{reason}）")
            }
        })
        .collect();
    if people.len() > 5 {
        names.push(format!("等 {} 人", people.len()));
    }
    Some(format!("不计发 {} 人：{}", people.len(), names.join("、")))
}

/// 没有可对比的上个月时（不存在或已作废）：表头不画"上个月""变化"，每一项只有项目和本月两格，说明换成"上个月没有
/// 可对比的工资表"，人数那一句只写本月，也没有"上个月还没封账"的提醒。
fn assert_no_previous_columns(window: &gpui_kit::Window, check: &CloseCheck) {
    assert!(check.previous.is_none(), "场景本身：没有可对比的上个月");
    let head = texts_in(window, "close-totals");
    assert!(
        !head
            .iter()
            .any(|text| ["上个月", "变化"].contains(&text.as_str())),
        "没有可对比的上个月时不画这两栏：{head:?}"
    );
    for row in &check.changes {
        let mut expected = vec![row.item_label.clone(), format_cents(row.this_cents)];
        expected.sort();
        assert_eq!(total_row_texts(window, &row.item_code), expected);
    }
    assert_eq!(
        text_of(window, "close-totals-note"),
        "上个月没有可对比的工资表。"
    );
    let facts = joined(window, "close-facts");
    assert!(facts.contains(&format!(
        "本月：名单 {} 人，其中计发 {} 人",
        check.this_month.member_count, check.this_month.included_count
    )));
    assert!(!facts.contains("上个月：名单"), "{facts:?}");
    assert!(
        window.try_find("close-previous-open").is_none(),
        "没有上个月就没有\"上个月还没封账\"的提醒"
    );
}

/// 该做的事没做完时封账被拦住：没算过的月份，点"封账…"先只有"正在核对…"；核对做完，确认框逐条列出服务层给的
/// 原因（第一条是"还没有计算过"），确认键灰着、点了也没反应，月份还是编辑中、操作日志里没有封账。按 Esc 关掉之后
/// 页面不再记着这个对话框，再点"封账…"能重新打开。
#[gpui_kit::test]
fn blockers_keep_the_period_open_and_are_listed_one_by_one(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = first_month(&service);
    create_month(&service, month, tenth(month));
    show_month(window, &page, month, cx);

    // 核对在后台做：做完之前只有警示行和"正在核对…"，不列原因；三个按钮都在窗口里，确认键灰着
    click(window, "payroll-close", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "封账确认框开着");
        assert!(window.find("close-warning").visible(), "警示行画出来");
        assert!(
            window.find("close-progress").visible(),
            "正在核对的那一行画出来"
        );
        assert!(
            window.try_find("close-blockers").is_none(),
            "核对做完之前不列原因"
        );
        assert_inside_window(
            window,
            &["dialog-cancel", "close-recheck", "close-confirm"],
            "封账确认框",
        );
        assert_eq!(
            window.find("close-confirm").disabled(),
            Some(true),
            "核对做完之前确认键灰着"
        );
    });

    // 核对做完：原因一条一行，文字和服务层给的一样；没算过时服务层给不出阈值，并排合计下面不写那句说明
    let check = wait_close_checked(window, &service, &page, cx);
    let expected = blocker_texts(&check);
    assert!(
        !expected.is_empty() && expected[0].contains("还没有计算过"),
        "没算过的月份，第一条原因是没算过：{expected:?}"
    );
    assert_eq!(
        state(&page, cx, |page, cx| page
            .close_form()
            .expect("确认框开着")
            .read(cx)
            .blocker_texts()),
        expected,
        "确认框里的原因和服务层给的一样"
    );
    assert_eq!(check.change_threshold, None, "没算过时服务层给不出阈值");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("close-progress").is_none(),
            "核对做完了，不再画\"正在核对…\""
        );
        for (ix, text) in expected.iter().enumerate() {
            let id = ElementId::from(format!("close-blocker-{ix}"));
            assert_eq!(
                text_of(window, id),
                text.clone(),
                "第 {ix} 条原因一行、文字同服务层"
            );
        }
        assert!(
            window
                .try_find(ElementId::from(format!("close-blocker-{}", expected.len())))
                .is_none(),
            "没有多出来的一行"
        );
        // 没算过时服务层给不出阈值：不写"变化大"阈值那一句（头一个月前面没有月份，说明是"没有可对比的上个月"）
        assert_eq!(
            text_of(window, "close-totals-note"),
            "上个月没有可对比的工资表。"
        );
        assert_eq!(
            window.find("close-confirm").disabled(),
            Some(true),
            "有拦住的原因时确认键是灰的"
        );
    });

    // 灰着的确认键点了没反应：月份还是编辑中，什么都不写，说明下面也没有出错提示（真点了就会就地提示）
    click(window, "close-confirm", cx);
    settle(window, &page, cx);
    assert_eq!(
        service
            .payroll(month)
            .expect("这个月的工资表")
            .period
            .status,
        PeriodStatus::Open,
        "灰着的确认键点了没反应"
    );
    assert!(
        audits(
            &service,
            codes::audit::CLOSE_PERIOD,
            codes::entity::PAY_PERIOD
        )
        .is_empty(),
        "被拦住时不封账、不记日志"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "确认框还开着");
        assert!(
            window.try_find("close-note-problem").is_none(),
            "灰着的确认键点了不触发确认"
        );
    });

    // Esc 关掉确认框：页面不再记着它；等它退场之后再点"封账…"能重新打开
    let _unused = cx.update_window(window, |_, window, cx| window.press("escape", cx));
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "按 Esc 关掉确认框");
    });
    assert!(
        state(&page, cx, |page, _| page.close_form().is_none()),
        "页面不再记着这个对话框"
    );
    let again = open_close_checked(window, &service, &page, cx);
    assert_eq!(blocker_texts(&again), expected, "重新打开，原因照旧");
}

/// 封账前的核对在后台做的那一会儿"取消"照样能点（核对只是把整月干跑一遍、什么都不写）：点了确认框关掉、页面不再
/// 记着它；晚到的核对结果回来时不把页面又标成"正在核对"，月份还是编辑中。同一时候"重新核对"和确认键是灰的。
#[gpui_kit::test]
fn cancelling_while_the_check_is_still_running_drops_its_result(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = first_month(&service);
    create_month(&service, month, tenth(month));
    show_month(window, &page, month, cx);

    click(window, "payroll-close", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "封账确认框开着");
        assert!(window.find("close-progress").visible(), "后台还在核对");
        assert_ne!(
            window.find("dialog-cancel").disabled(),
            Some(true),
            "核对的那一会儿\"取消\"能点"
        );
        assert_eq!(
            window.find("close-recheck").disabled(),
            Some(true),
            "\"重新核对\"灰着：同一个确认框不能同时跑两遍核对"
        );
        assert_eq!(
            window.find("close-confirm").disabled(),
            Some(true),
            "核对做完之前确认键灰着"
        );
    });
    assert!(
        state(&page, cx, |page, _| page.busy()),
        "场景本身：后台正在核对"
    );

    // 后台的结果还没回来就点"取消"：确认框关掉；之后结果回来了也不起作用
    click(window, "dialog-cancel", cx);
    wait_dialog_gone(window, cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "取消关掉确认框");
    });
    assert!(
        state(&page, cx, |page, _| page.close_form().is_none()),
        "页面不再记着这个对话框"
    );
    assert!(
        !state(&page, cx, |page, _| page.busy()),
        "晚到的核对结果不把页面又标成在核对"
    );
    assert_eq!(
        service
            .payroll(month)
            .expect("这个月的工资表")
            .period
            .status,
        PeriodStatus::Open
    );
}

/// 本月和上个月并排：人数一句、每一项的"本月 / 上个月 / 变化"和服务层给的 `CloseCheck` 一致；不计发的人另起一行
/// （姓名、原因名称，最多 5 个）；上个月不存在或已作废时没有后两栏，说明换成"上个月没有可对比的工资表"。
#[gpui_kit::test]
fn the_close_dialog_lists_this_and_last_month_side_by_side(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    fill_rules(&service);
    let first = first_month(&service);
    let second = first.next().expect("下一个月");
    create_month(&service, first, tenth(first));
    create_month(&service, second, tenth(second));
    calculate_everyone(&service, first);
    calculate_everyone(&service, second);
    show_month(window, &page, second, cx);

    let check = open_close_checked(window, &service, &page, cx);
    let previous = check.previous.as_ref().expect("上个月建了、没作废：有得比");
    assert_eq!(previous.month, first);
    assert!(!check.changes.is_empty(), "算过的月份有各项合计");
    // 不计发的人：（姓名，服务层翻好的原因名称），顺序同工资表的行
    let off: Vec<(String, String)> = service
        .payroll(second)
        .expect("这个月的工资表")
        .lines
        .iter()
        .filter(|line| !line.included)
        .map(|line| (line.name.clone(), line.off_reason.clone()))
        .collect();
    assert!(
        !off.is_empty() && off.iter().all(|(_, reason)| !reason.is_empty()),
        "场景本身：有不计发的人，而且都带着原因名称：{off:?}"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 警示行
        assert!(window.find("close-warning").visible(), "最上面是警示行");
        assert!(
            text_of(window, "close-warning").contains("没有「解除封账」"),
            "{}",
            text_of(window, "close-warning")
        );
        // 事实：月份；人数一句里本月和上个月都有
        assert!(window.find("close-facts").visible(), "事实那一块画出来");
        let facts = joined(window, "close-facts");
        assert!(facts.contains(&month_title(second)), "{facts:?}");
        let people = format!(
            "本月：名单 {} 人，其中计发 {} 人；上个月：名单 {} 人，其中计发 {} 人",
            check.this_month.member_count,
            check.this_month.included_count,
            previous.member_count,
            previous.included_count
        );
        assert!(facts.contains(&people), "人数那一句：{facts:?}");
        // 不计发的人：一行列全原因，数和名字同工资表
        assert_eq!(
            text_of(window, "close-not-included"),
            expected_not_included(&off).expect("有不计发的人就有这一行")
        );
        // 并排合计：表头四栏；每一项一行，四格同服务层给的一样
        let head = texts_in(window, "close-totals");
        for label in ["项目", "本月", "上个月", "变化"] {
            assert!(
                head.iter().any(|text| text.as_str() == label),
                "表头要有「{label}」：{head:?}"
            );
        }
        for row in &check.changes {
            let mut expected = vec![
                row.item_label.clone(),
                format_cents(row.this_cents),
                format_cents(row.last_cents.expect("有上个月就有上个月的合计")),
                expected_change(row),
            ];
            expected.sort();
            assert_eq!(total_row_texts(window, &row.item_code), expected);
        }
    });

    // 头一个月：前面没有月份，不画"上个月""变化"两栏
    cancel_close(window, &page, cx);
    show_month(window, &page, first, cx);
    let check = open_close_checked(window, &service, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_no_previous_columns(window, &check);
    });

    // 上个月已作废：同样没有可对比的，不画后两栏
    cancel_close(window, &page, cx);
    service
        .void_period(first, "测试：建重复了（编造）")
        .expect("作废上个月");
    sync_page(window, &shell, &page, cx);
    show_month(window, &page, second, cx);
    let check = open_close_checked(window, &service, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_no_previous_columns(window, &check);
    });
}

/// "变化大"的标记和服务层给的 `notable` 一样：上个月某人有一笔手工的考勤扣款、本月没有，这一项跌了 100%，服务层标它，
/// 确认框里就这一行行首有小三角（底色和文字颜色无头测试看不到，靠真实窗口截图核对）；其余的行没有。说明里的阈值
/// 文字直接用服务层给的 `CloseCheck.change_threshold`（总纲 3.6 修订版：界面不从 `pay_rules()` 自己推）。
#[gpui_kit::test]
fn notable_changes_are_flagged_the_same_way_as_the_service_says(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    fill_rules(&service);
    let first = first_month(&service);
    let second = first.next().expect("下一个月");
    create_month(&service, first, tenth(first));
    create_month(&service, second, tenth(second));
    calculate_everyone(&service, first);
    let (employee, _) = first_computed(&service, first);
    manual_item(
        &service,
        first,
        employee,
        pay_item::ATTENDANCE_DEDUCTION,
        "1234.56",
    );
    calculate_everyone(&service, second);
    show_month(window, &page, second, cx);

    let check = open_close_checked(window, &service, &page, cx);
    let threshold = check
        .change_threshold
        .as_deref()
        .expect("算过的月份，服务层给得出阈值");
    let dropped = change(&check.changes, pay_item::ATTENDANCE_DEDUCTION);
    assert!(
        dropped.notable,
        "场景本身：考勤扣款从有到无是\"变化大\"：{dropped:?}"
    );
    assert!(
        check.changes.iter().any(|row| !row.notable),
        "场景本身：有没标黄的项"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for row in &check.changes {
            let mark = window.try_find(ElementId::from(format!(
                "close-total-{}-notable",
                row.item_code
            )));
            assert_eq!(
                mark.is_some(),
                row.notable,
                "「{}」这一行{}标黄",
                row.item_label,
                if row.notable { "要" } else { "不该" }
            );
        }
        assert_eq!(
            text_of(window, "close-totals-note"),
            format!(
                "标黄的行本月比上个月的变化不小于「工资规则 › 封账对比时\"变化大\"的阈值」（{threshold}）。"
            )
        );
    });
}

/// 和本月同一个税款所属期、工资月份排在前面的月份还没封账（第 ⑦ 条）：确认框列出服务层给的那句话，确认键灰着，
/// 下面有"去封 ×× 月"的按钮。封了它之后这一条消失、按钮不再画。
#[gpui_kit::test]
fn an_earlier_month_sharing_the_tax_period_must_be_closed_first(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    fill_rules(&service);
    let first = first_month(&service);
    let second = first.next().expect("下一个月");
    // 两笔都落在 second 那一个月里发放：同一个税款所属期，first 排在前面
    let first_pay_date = day(&format!("{}-05", second.display()));
    create_month(&service, first, first_pay_date);
    create_month(&service, second, tenth(second));
    assert_eq!(
        TaxPeriod::of(first_pay_date),
        TaxPeriod::of(tenth(second)),
        "场景本身：同一个税款所属期"
    );
    calculate_everyone(&service, second);
    enter_system_numbers(&service, second);
    show_month(window, &page, second, cx);

    let check = open_close_checked(window, &service, &page, cx);
    let texts = blocker_texts(&check);
    assert_eq!(
        texts.len(),
        1,
        "场景里只拦着\"同期的前一笔没封账\"：{texts:?}"
    );
    assert!(
        texts[0].contains(&format!(
            "和本月同一个税款所属期的 {} 还没有封账",
            first.display()
        )) && texts[0].contains("请先封账它"),
        "原因的文字来自服务层：{}",
        texts[0]
    );
    assert_eq!(check.must_close_first, vec![first]);
    let go_first = ElementId::from(format!("close-go-{}", first.display()));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            text_of(window, ElementId::from("close-blocker-0")),
            texts[0].clone()
        );
        assert_ne!(
            window.find(go_first.clone()).disabled(),
            Some(true),
            "\"去封\"按钮能点"
        );
        assert_eq!(
            text_of(window, "close-go-note"),
            "封完之后回到本月，重新点「封账…」核对。"
        );
        assert_eq!(
            window.find("close-confirm").disabled(),
            Some(true),
            "有拦住的原因时确认键是灰的"
        );
    });

    // 经服务层封掉前一笔（先算一遍；它不是这一期的最后一笔，不用录扣缴端税额、不用写说明），回来重新核对：这一条消失
    cancel_close(window, &page, cx);
    calculate_everyone(&service, first);
    service
        .close_period(first, first_pay_date, "")
        .expect("封前一笔");
    sync_page(window, &shell, &page, cx);
    let check = open_close_checked(window, &service, &page, cx);
    assert!(check.must_close_first.is_empty());
    assert!(
        !blocker_texts(&check)
            .iter()
            .any(|text| text.contains("同一个税款所属期")),
        "{:?}",
        blocker_texts(&check)
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find(go_first).is_none(),
            "没有要先封账的月份就不画\"去封\""
        );
    });
}

/// 本纳税年度里税款所属期在前的月份还在编辑中（第 ⑧ 条）：原因的文字来自服务层，`must_close_first` 是那个月份，
/// 确认框照它画"去封"的按钮；确认键灰着。
#[gpui_kit::test]
fn an_earlier_tax_period_still_open_blocks_the_close(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    fill_rules(&service);
    let first = first_month(&service);
    let second = first.next().expect("下一个月");
    assert_eq!(
        TaxPeriod::of(tenth(first)).tax_year(),
        TaxPeriod::of(tenth(second)).tax_year(),
        "场景本身：两期在同一个纳税年度"
    );
    create_month(&service, first, tenth(first));
    create_month(&service, second, tenth(second));
    calculate_everyone(&service, second);
    enter_system_numbers(&service, second);
    show_month(window, &page, second, cx);

    let check = open_close_checked(window, &service, &page, cx);
    let texts = blocker_texts(&check);
    assert_eq!(
        texts.len(),
        1,
        "场景里只拦着\"税款所属期在前的月份没封账\"：{texts:?}"
    );
    assert!(
        texts[0].contains(&format!(
            "{} 年 {} 月（税款所属期 {}）还没有封账",
            first.0.year,
            first.0.month,
            TaxPeriod::of(tenth(first)).display()
        )) && texts[0].contains("个税按税款所属期先后累计"),
        "原因的文字来自服务层：{}",
        texts[0]
    );
    assert_eq!(check.must_close_first, vec![first]);
    // 原因和"去封"按钮在对话框的下半截（上面还有并排的合计）：像真人那样先滚到底
    scroll_to_bottom(window, "close-form-body", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            text_of(window, ElementId::from("close-blocker-0")),
            texts[0].clone()
        );
        assert!(
            window
                .find(ElementId::from(format!("close-go-{}", first.display())))
                .visible(),
            "\"去封\"按钮画出来、够得着"
        );
        assert_eq!(
            window.find("close-confirm").disabled(),
            Some(true),
            "有拦住的原因时确认键是灰的"
        );
    });
}

/// `must_close_first` 里有几个就有几个"去封 ×× 月"的按钮（工资月份从小到大）；点哪个，确认框关掉、页面切到那个月份，
/// 封账按钮就在标题行上。
#[gpui_kit::test]
fn the_go_close_buttons_switch_to_each_month_in_must_close_first(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    fill_rules(&service);
    let first = first_month(&service);
    let second = first.next().expect("下一个月");
    let third = second.next().expect("下一个月");
    for month in [first, second, third] {
        create_month(&service, month, tenth(month));
    }
    calculate_everyone(&service, third);
    enter_system_numbers(&service, third);
    show_month(window, &page, third, cx);

    let check = open_close_checked(window, &service, &page, cx);
    assert_eq!(
        check.must_close_first,
        vec![first, second],
        "工资月份从小到大"
    );
    let go_first = ElementId::from(format!("close-go-{}", first.display()));
    let go_second = ElementId::from(format!("close-go-{}", second.display()));
    // "去封"的按钮在对话框的下半截（上面还有并排的合计）：像真人那样先滚到底
    scroll_to_bottom(window, "close-form-body", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for month in &check.must_close_first {
            let button = window.find(ElementId::from(format!("close-go-{}", month.display())));
            assert!(button.visible(), "\"去封 {}\"画出来", month.display());
            assert_eq!(
                button.label(),
                Some(format!("去封 {}", month.display()).as_str()),
                "按钮上的字"
            );
            assert_ne!(
                button.disabled(),
                Some(true),
                "\"去封 {}\"能点",
                month.display()
            );
        }
        assert!(
            window
                .try_find(ElementId::from(format!("close-go-{}", third.display())))
                .is_none(),
            "本月自己不在清单里，没有它的按钮"
        );
    });

    // 点"去封 second"（不是最早的那个）：确认框关掉，页面切到 second
    click(window, go_second, cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "点了\"去封\"确认框关掉");
        assert!(
            window.find("payroll-close").visible(),
            "封账按钮就在标题行上"
        );
    });
    assert!(
        state(&page, cx, |page, _| page.close_form().is_none()),
        "页面不再记着这个对话框"
    );
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(second),
        "页面切到要去封的那个月份"
    );

    // 再打开 second 的确认框：只剩 first 要先封；滚到底，点"去封 first"
    let check = open_close_checked(window, &service, &page, cx);
    assert_eq!(check.must_close_first, vec![first]);
    scroll_to_bottom(window, "close-form-body", cx);
    click(window, go_first, cx);
    settle(window, &page, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(first),
        "页面切到最早的那个月份"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
        assert!(window.find("payroll-close").visible());
    });
    assert!(
        state(&page, cx, |page, _| page.close_form().is_none()),
        "页面不再记着这个对话框"
    );
}

/// 上个月还在编辑中：并排的两栏照常显示，"事实"那一块后面紧跟一句提醒"上个月还没封账，数字还会变"；上个月封了账
/// 之后不再提醒，两栏照旧。
#[gpui_kit::test]
fn a_previous_month_still_open_is_shown_side_by_side_with_a_note(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    fill_rules(&service);
    let first = first_month(&service);
    let second = first.next().expect("下一个月");
    create_month(&service, first, tenth(first));
    create_month(&service, second, tenth(second));
    calculate_everyone(&service, first);
    calculate_everyone(&service, second);
    show_month(window, &page, second, cx);

    let check = open_close_checked(window, &service, &page, cx);
    let previous = check.previous.as_ref().expect("有上个月");
    assert_eq!(
        previous.status,
        PeriodStatus::Open,
        "场景本身：上个月还在编辑中"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            text_of(window, "close-previous-open"),
            "上个月还没封账，数字还会变。"
        );
        let facts = window.find("close-facts").bounds();
        let hint = window.find("close-previous-open").bounds();
        assert!(
            hint.top() >= facts.bottom() && hint.top() - facts.bottom() <= px(24.),
            "提醒紧跟在\"事实\"那一块后面：{facts:?}，{hint:?}"
        );
        // 两栏照常
        let head = texts_in(window, "close-totals");
        assert!(
            head.iter().any(|text| text.as_str() == "上个月")
                && head.iter().any(|text| text.as_str() == "变化"),
            "{head:?}"
        );
        let row = &check.changes[0];
        let mut expected = vec![
            row.item_label.clone(),
            format_cents(row.this_cents),
            format_cents(row.last_cents.expect("有上个月的合计")),
            expected_change(row),
        ];
        expected.sort();
        assert_eq!(total_row_texts(window, &row.item_code), expected);
    });

    // 经服务层封掉上个月，回来重新核对：不再提醒
    cancel_close(window, &page, cx);
    enter_system_numbers(&service, first);
    service
        .close_period(first, tenth(first), "")
        .expect("封上个月");
    sync_page(window, &shell, &page, cx);
    let check = open_close_checked(window, &service, &page, cx);
    assert_eq!(
        check.previous.as_ref().map(|last| last.status),
        Some(PeriodStatus::Closed),
        "上个月已封账时照样给"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("close-previous-open").is_none(),
            "上个月封了账就不再提醒"
        );
        assert!(
            texts_in(window, "close-totals")
                .iter()
                .any(|text| text.as_str() == "上个月"),
            "两栏照旧"
        );
    });
}

/// 只拦着"没有录入扣缴端税额"这一条时：那一条后面跟一句怎么解开；封账说明空着（只有空白也算空）时确认键灰着，硬要
/// 确认（确认键灰着点不到，直接调页面的确认）就在说明下面就地提示；写了说明确认键就能点（真打字，走输入框的事件），
/// 封账成功，说明写进操作日志。
#[gpui_kit::test]
fn a_missing_agent_tax_is_unlocked_by_writing_the_close_note(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    fill_rules(&service);
    let month = first_month(&service);
    create_month(&service, month, tenth(month));
    calculate_everyone(&service, month);
    show_month(window, &page, month, cx);

    let check = open_close_checked(window, &service, &page, cx);
    let texts = blocker_texts(&check);
    assert_eq!(
        texts.len(),
        1,
        "场景里只拦着\"没有扣缴端税额\"这一条：{texts:?}"
    );
    assert!(texts[0].contains("没有录入扣缴端税额"), "{}", texts[0]);
    let without = check.without_agent_tax;
    assert!(without > 0, "有人没录扣缴端税额");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 那一句怎么解开，紧跟在这一条原因后面
        let blocker = window.find(ElementId::from("close-blocker-0")).bounds();
        let unlock = window.find("close-unlock").bounds();
        assert!(
            unlock.top() >= blocker.bottom() && unlock.top() - blocker.bottom() <= px(8.),
            "怎么解开的那一句应紧跟在原因后面：{blocker:?}，{unlock:?}"
        );
        assert_eq!(
            text_of(window, "close-unlock"),
            "确实拿不到扣缴端的数，就在封账说明里写明原因。"
        );
        assert_eq!(
            window.find("close-confirm").disabled(),
            Some(true),
            "说明空着：确认键灰着"
        );
        assert!(
            text_of(window, "close-note-hint").contains("写明原因"),
            "说明下面是填写提示：{}",
            text_of(window, "close-note-hint")
        );
    });

    // 硬要确认：说明下面就地提示，画在说明栏下面；月份还是编辑中
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.confirm_close(window, cx));
    });
    frame(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "确认框不关");
        // 出错说明是 `widgets` 的现成组件（不在本包的文件里），它的文字不登记给测试框架：编号在、位置对，文字读表单的状态
        assert_eq!(
            page.read(cx)
                .close_form()
                .expect("确认框开着")
                .read(cx)
                .note_problem(),
            Some(format!("有 {without} 人没有扣缴端的数，请写明原因才能封账"))
        );
        assert_problem_under(window, "close-note-problem", "close-note", "封账说明");
    });
    assert_eq!(
        service
            .payroll(month)
            .expect("这个月的工资表")
            .period
            .status,
        PeriodStatus::Open
    );

    // 只有空白也算没写
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).close_form().expect("确认框开着").clone();
        form.update(cx, |form, cx| form.set_note("   ", window, cx));
    });
    frame(window, cx);
    assert!(!confirm_enabled(window, cx), "只有空白也算没写");

    // 真打字写上说明：提示清掉，确认键能点了
    let note = "测试：扣缴端的数还没拿到，先按系统数发（编造）";
    scroll_to_bottom(window, "close-form-body", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("close-note", cx);
        window.press("ctrl-a", cx);
        window.input(note, cx);
    });
    settle(window, &page, cx);
    assert_eq!(
        state(&page, cx, |page, cx| page
            .close_form()
            .expect("确认框开着")
            .read(cx)
            .note_text(cx)),
        note,
        "打进去的说明读得到"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("close-note-problem").is_none(),
            "内容一改，上一次的出错提示清掉"
        );
    });
    assert!(confirm_enabled(window, cx), "写了说明确认键就能点");

    // 确认封账：对话框关掉，月份已封账，说明记在日志里
    click(window, "close-confirm", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "封账成功后对话框关掉");
    });
    assert!(
        state(&page, cx, |page, _| page.close_form().is_none()),
        "页面不再记着这个对话框"
    );
    let period = service.payroll(month).expect("这个月的工资表").period;
    assert_eq!(period.status, PeriodStatus::Closed);
    assert_eq!(period.closed_by, "界面测试");
    let logs = audits(
        &service,
        codes::audit::CLOSE_PERIOD,
        codes::entity::PAY_PERIOD,
    );
    assert_eq!(logs.len(), 1, "封账记一条日志");
    assert!(
        logs[0]
            .summary
            .contains(&format!("封账 {}：", month.display()))
            && logs[0].summary.contains(&format!("封账说明：{note}")),
        "日志里带着封账说明：{}",
        logs[0].summary
    );
}

/// 实发为负又没写处理说明的行拦住封账（第 ⑥ 条）：原因逐条列着（文字来自服务层），确认框里另有一块列出这些行
/// （姓名、工号、负数金额、"还没写处理说明"），确认键灰着。经服务层写上处理说明后点"重新核对"：这一条原因和
/// "拦住的原因"那一块消失，那一行改成"已写处理说明"，确认键能点了；核对之前填的封账说明留着。
#[gpui_kit::test]
fn negative_rows_block_the_close_until_a_note_is_written_and_recheck_refreshes(
    cx: &mut TestAppContext,
) {
    let (window, service, shell, page) = open_payroll(cx);
    fill_rules(&service);
    let month = first_month(&service);
    create_month(&service, month, tenth(month));
    calculate_everyone(&service, month);
    // 给第一个算出数的人写一笔很大的考勤扣款（同一期 `tests/pay_payroll.rs` 里造实发为负的做法）：实发为负
    let (employee, name) = first_computed(&service, month);
    manual_item(
        &service,
        month,
        employee,
        pay_item::ATTENDANCE_DEDUCTION,
        "99999.00",
    );
    // 扣缴端税额按系统数录齐：场景里只拦着实发为负这一条
    enter_system_numbers(&service, month);
    show_month(window, &page, month, cx);

    let check = open_close_checked(window, &service, &page, cx);
    let texts = blocker_texts(&check);
    assert_eq!(
        texts.len(),
        1,
        "场景里只拦着\"实发为负又没写说明\"：{texts:?}"
    );
    let negative = check.negative_rows.first().expect("有实发为负的行");
    assert_eq!(negative.employee, employee, "就是他的那一行");
    let net = negative.net_cents.expect("实发数");
    assert!(net < 0, "场景本身：实发为负：{net}");
    let magnitude = format_cents(net.saturating_abs());
    assert!(
        texts[0].contains(&name)
            && texts[0].contains(&format!("的实发工资为负（−{magnitude} 元）")),
        "原因的文字来自服务层：{}",
        texts[0]
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            text_of(window, ElementId::from("close-blocker-0")),
            texts[0].clone(),
            "原因逐条列出"
        );
        // 实发为负的行：一行一条，金额是负数，后半句说明还没写处理说明
        assert_eq!(
            joined(window, ElementId::from("close-negative-0")),
            format!(
                "{}（{}）：−{magnitude}，还没写处理说明",
                negative.name, negative.employee_no
            )
        );
        assert!(
            window
                .try_find(ElementId::from("close-negative-1"))
                .is_none(),
            "只有这一行"
        );
        assert_eq!(
            window.find("close-confirm").disabled(),
            Some(true),
            "有拦住的原因时确认键是灰的"
        );
    });

    // 核对之前先写了封账说明（这一条拦不住写说明），经服务层给那一行写上处理说明，回来点"重新核对"
    let note = "测试：已和经办人核对过（编造）";
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).close_form().expect("确认框开着").clone();
        form.update(cx, |form, cx| form.set_note(note, window, cx));
    });
    service
        .set_negative_note(
            month,
            employee,
            "测试：记成欠扣，下个月做一笔不计税的补扣（编造）",
        )
        .expect("写处理说明");
    sync_page(window, &shell, &page, cx);
    click(window, "close-recheck", cx);
    let check = wait_close_checked(window, &service, &page, cx);
    assert!(
        check.blockers.is_empty(),
        "写了处理说明就不再拦：{:?}",
        check.blockers
    );
    let still_listed = check
        .negative_rows
        .iter()
        .find(|row| row.employee == employee)
        .expect("填没填说明的行都在清单里");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("close-blockers").is_none(),
            "\"拦住的原因\"那一块不再画"
        );
        assert_eq!(
            joined(window, ElementId::from("close-negative-0")),
            format!(
                "{}（{}）：−{magnitude}，已写处理说明",
                still_listed.name, still_listed.employee_no
            )
        );
        assert_ne!(
            window.find("close-confirm").disabled(),
            Some(true),
            "没有拦住的原因了，确认键能点"
        );
    });
    assert_eq!(
        state(&page, cx, |page, cx| {
            page.close_form()
                .expect("确认框开着")
                .read(cx)
                .note_text(cx)
        }),
        note,
        "重新核对不清掉已经填的封账说明"
    );
}

/// 没有拦住的原因时直接能封：确认键能点、说明不必填；计划发放日期空着点了就在日期栏下面就地提示；填上别的日期（跨到
/// 下一个月）再确认，封账成功，页面变成只读的样子——页头写明哪天由谁封账、计划哪天发放，标题行只剩"更正实际发放日期"
/// "复算核对""导出"，表格只读；服务层从此拒绝改这个月。
#[gpui_kit::test]
fn a_successful_close_makes_the_page_read_only(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    fill_rules(&service);
    let month = first_month(&service);
    create_month(&service, month, tenth(month));
    calculate_everyone(&service, month);
    enter_system_numbers(&service, month);
    show_month(window, &page, month, cx);

    let check = open_close_checked(window, &service, &page, cx);
    assert!(check.blockers.is_empty(), "场景本身没有拦住的原因");
    assert!(confirm_enabled(window, cx), "没有拦住的原因时确认键能点");
    assert!(
        !state(&page, cx, |page, cx| page
            .close_form()
            .expect("确认框开着")
            .read(cx)
            .note_required()),
        "没人缺扣缴端税额时说明不必填"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 事实里的计划发放日期默认是月份上记的那个
        let facts = joined(window, "close-facts");
        assert!(facts.contains(&day_text(tenth(month))), "{facts:?}");
        assert!(
            window.try_find("close-blockers").is_none(),
            "没有拦住的原因就不画那一块"
        );
        assert_inside_window(
            window,
            &["dialog-cancel", "close-recheck", "close-confirm"],
            "封账确认框",
        );
    });

    // 日期清掉再确认：就地提示画在日期栏下面，月份还是编辑中
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).close_form().expect("确认框开着").clone();
        form.update(cx, |form, cx| form.set_pay_date("", window, cx));
    });
    frame(window, cx);
    click(window, "close-confirm", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "确认框不关");
        assert_eq!(
            page.read(cx)
                .close_form()
                .expect("确认框开着")
                .read(cx)
                .pay_date_problem(),
            Some("请填写计划发放日期".to_string())
        );
        assert_problem_under(
            window,
            "close-pay-date-problem",
            "close-pay-date",
            "计划发放日期",
        );
    });
    assert_eq!(
        service
            .payroll(month)
            .expect("这个月的工资表")
            .period
            .status,
        PeriodStatus::Open
    );
    assert!(
        audits(
            &service,
            codes::audit::CLOSE_PERIOD,
            codes::entity::PAY_PERIOD
        )
        .is_empty()
    );

    // 填一个跨到下个月的日期再确认：封账成功
    let later = day(&format!(
        "{}-05",
        TaxPeriod::of(tenth(month))
            .next()
            .expect("下一期")
            .display()
    ));
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).close_form().expect("确认框开着").clone();
        form.update(cx, |form, cx| {
            form.set_pay_date(&day_text(later), window, cx)
        });
        window.render_frame(cx);
        assert!(
            window.try_find("close-pay-date-problem").is_none(),
            "内容一改，上一次的出错提示清掉"
        );
    });
    // 封账时填的日期跨到了下一期：成功之后弹两条通知（成功 + "税款所属期和发放日期不在同一个月"的提醒）。
    // 通知的文字读不到，这里数条数；措辞由本包的单元测试盯着
    let notices_before = notification_count(window, cx);
    click(window, "close-confirm", cx);
    settle(window, &page, cx);
    assert_eq!(
        notification_count(window, cx),
        notices_before + 2,
        "封账成功：成功通知和归期不一致的提醒各一条"
    );

    let view = service.payroll(month).expect("这个月的工资表");
    assert_eq!(view.period.status, PeriodStatus::Closed);
    assert_eq!(
        view.period.planned_pay_date, later,
        "封账时填的日期才是定稿"
    );
    assert_eq!(
        view.period.tax_period,
        TaxPeriod::of(tenth(month)),
        "税款所属期不跟着改"
    );
    assert_eq!(view.period.closed_by, "界面测试");
    assert!(!view.period.closed_at.is_empty());
    let logs = audits(
        &service,
        codes::audit::CLOSE_PERIOD,
        codes::entity::PAY_PERIOD,
    );
    assert_eq!(logs.len(), 1, "封账记一条日志");
    assert!(
        logs[0].summary.starts_with(&format!(
            "封账 {}：共 {} 人（计发 {} 人）；计划发放日期 {}",
            month.display(),
            check.this_month.member_count,
            check.this_month.included_count,
            day_text(later)
        )),
        "{}",
        logs[0].summary
    );

    // 页面只读
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "封账后对话框关掉");
        assert!(page.read(cx).close_form().is_none());
        assert_eq!(
            page.read(cx).view().expect("工资表").period.status,
            PeriodStatus::Closed
        );
        let subtitle = page.read(cx).subtitle();
        assert!(
            subtitle.starts_with("已于 ")
                && subtitle.contains("由 界面测试 封账，更正请在之后的月份做补发或补扣")
                && subtitle.contains(&format!("计划 {later} 发放")),
            "页头写明哪天由谁封账：{subtitle}"
        );
        assert!(page.read(cx).grid().read(cx).is_read_only(), "整表只读");
        for id in [
            "payroll-close",
            "payroll-void",
            "payroll-calculate",
            "payroll-members",
            "payroll-new-month",
        ] {
            assert!(window.try_find(id).is_none(), "{id} 不该再画出来");
        }
        for id in ["payroll-correct-date", "payroll-replay", "payroll-export"] {
            assert!(window.find(id).visible(), "{id} 还在");
        }
    });

    // 服务层也拒绝改已封账月份的数据
    let who = view
        .lines
        .first()
        .map(|line| line.employee_id)
        .expect("名单里有人");
    let error = service
        .set_included(month, who, true, "", "")
        .expect_err("已封账的月份不能改")
        .to_string();
    assert!(error.contains("封账"), "{error}");
}

// ---------------------------------------------------------------------------
// 更正实际发放日期（界面分册 5.7）、复算核对（界面分册 5.8）
// ---------------------------------------------------------------------------

/// 经服务层封好一个月并让页面显示它（这里测的是封账之后的更正、复算，封账本身见上面的用例）。返回月份和计划发放日期。
fn closed_month(
    window: AnyWindowHandle,
    service: &HrService,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
) -> (PayMonth, hr_domain::civil::Date) {
    fill_rules(service);
    let month = first_month(service);
    create_month(service, month, tenth(month));
    calculate_everyone(service, month);
    enter_system_numbers(service, month);
    service.close_period(month, tenth(month), "").expect("封账");
    show_month(window, page, month, cx);
    assert_eq!(
        state(page, cx, |page, _| page
            .view()
            .expect("工资表")
            .period
            .status),
        PeriodStatus::Closed,
        "页面显示的是已封账的月份"
    );
    (month, tenth(month))
}

/// 页面上每一行的金额（按工号排）：更正发放日期前后各取一份比。
fn amounts(
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
) -> Vec<(String, std::collections::BTreeMap<String, Option<i64>>)> {
    let mut rows: Vec<_> = state(page, cx, |page, _| {
        page.view()
            .expect("工资表")
            .lines
            .iter()
            .map(|line| (line.employee_no.clone(), line.amounts.clone()))
            .collect()
    });
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows
}

/// 更正实际发放日期对话框此刻开着的那一份的说明行。
fn paydate_note(page: &gpui_kit::Entity<PayrollPage>, cx: &mut TestAppContext) -> String {
    state(page, cx, |page, cx| {
        page.paydate_form()
            .expect("更正实际发放日期的对话框开着")
            .read(cx)
            .note(cx)
    })
}

/// 更正实际发放日期：空着点确认就地提示；日期还在同一个税款所属期里时不弹确认框，直接更正，页头多一句"实际 ×× 发放"，
/// 记一条日志；更正到下一个月时先过一道确认框（第一条是警示，写着"原来填的税款所属期被覆盖"），取消什么都不改，
/// 确认后税款所属期跟着变、日志里多一条写明前后两期；每一行的金额一个都没动。
#[gpui_kit::test]
fn correcting_the_pay_date_moves_the_tax_period_and_is_logged(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let (month, planned) = closed_month(window, &service, &page, cx);
    let tax_period = TaxPeriod::of(planned);
    let next_period = tax_period.next().expect("下一期");
    // 同一个税款所属期里的另一天；下一个月的 5 号
    let same = day(&format!("{}-12", tax_period.display()));
    let other = day(&format!("{}-05", next_period.display()));
    let before = amounts(&page, cx);
    let notices_before = notification_count(window, cx);

    // 打开：计划发放日期只读摆着；实际发放日期空着；说明行说"填了才算"
    click(window, "payroll-correct-date", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "更正实际发放日期的对话框开着");
        assert!(window.find("paydate-form").visible());
        // 计划发放日期（只读的输入框）摆着月份上记的那个日期：输入框的值从它自己的状态读
        assert_eq!(
            page.read(cx)
                .paydate_form()
                .expect("对话框开着")
                .read(cx)
                .planned_text(cx),
            day_text(planned)
        );
        assert_inside_window(
            window,
            &["dialog-cancel", "paydate-confirm"],
            "更正实际发放日期",
        );
        let form = page.read(cx).paydate_form().expect("对话框开着").clone();
        assert_eq!(
            form.read(cx).actual_text(cx),
            "",
            "没更正过时实际发放日期空着"
        );
    });
    assert_eq!(
        paydate_note(&page, cx),
        "填上实际发放日期后，这里写出更正后的税款所属期。金额不变、不重算。"
    );

    // 空着点确认：就地提示画在日期栏下面，什么都不写
    click(window, "paydate-confirm", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "对话框不关");
        assert_eq!(
            page.read(cx)
                .paydate_form()
                .expect("对话框开着")
                .read(cx)
                .actual_problem(),
            Some("请填写实际发放日期".to_string())
        );
        assert_problem_under(
            window,
            "paydate-actual-problem",
            "paydate-actual",
            "实际发放日期",
        );
    });
    assert!(
        service
            .payroll(month)
            .expect("这个月的工资表")
            .period
            .actual_pay_date
            .is_none()
    );

    // 同一个税款所属期里的另一天：说明行说"不变"；点确认不弹确认框，直接更正
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).paydate_form().expect("对话框开着").clone();
        form.update(cx, |form, cx| form.set_actual(&day_text(same), window, cx));
        window.render_frame(cx);
        assert!(
            window.try_find("paydate-actual-problem").is_none(),
            "内容一改，上一次的出错提示清掉"
        );
        assert!(!form.read(cx).period_changes(cx));
    });
    assert_eq!(
        paydate_note(&page, cx),
        format!(
            "更正后税款所属期不变（{}）。金额不变、不重算。",
            tax_period.display()
        )
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            text_of(window, "paydate-note"),
            format!(
                "更正后税款所属期不变（{}）。金额不变、不重算。",
                tax_period.display()
            ),
            "说明行画在表单下面"
        );
    });

    // 点确认：归期不变，不弹确认框，更正完对话框关掉
    click(window, "paydate-confirm", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !window.has_active_dialog(cx),
            "归期不变：不弹确认框，更正完对话框关掉"
        );
        assert!(page.read(cx).paydate_form().is_none());
    });
    let period = service.payroll(month).expect("这个月的工资表").period;
    assert_eq!(period.actual_pay_date, Some(same));
    assert_eq!(period.tax_period, tax_period, "归期没变");
    assert_eq!(period.planned_pay_date, planned, "计划发放日期不改");
    assert_eq!(period.status, PeriodStatus::Closed, "更正不解除封账");
    let subtitle = state(&page, cx, |page, _| page.subtitle());
    assert!(
        subtitle.contains(&format!("实际 {same} 发放")),
        "页头多了\"实际 ×× 发放\"：{subtitle}"
    );
    let logs = correction_logs(&service);
    assert_eq!(logs.len(), 1, "更正记一条日志");
    assert_eq!(
        logs[0].summary,
        format!(
            "更正 {} 的实际发放日期：从 {planned} 到 {same}，税款所属期从 {} 到 {}",
            month.display(),
            tax_period.display(),
            tax_period.display()
        )
    );
    assert_eq!(amounts(&page, cx), before, "不改任何金额");

    // 再打开：初值是现在的实际发放日期；填到下一个月：说明行写出更正后的税款所属期和原来那一期
    click(window, "payroll-correct-date", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).paydate_form().expect("对话框开着").clone();
        assert_eq!(
            form.read(cx).actual_text(cx),
            day_text(same),
            "更正过的话初值是现在的实际发放日期"
        );
        form.update(cx, |form, cx| form.set_actual(&day_text(other), window, cx));
        window.render_frame(cx);
        assert!(form.read(cx).period_changes(cx));
    });
    let expected_note = format!(
        "更正后税款所属期：{}（原 {}）。金额不变、不重算；归期变了会影响个税的累计，差额在之后的月份退还或补收。",
        next_period.display(),
        tax_period.display()
    );
    assert_eq!(paydate_note(&page, cx), expected_note);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(text_of(window, "paydate-note"), expected_note);
    });

    // 点确认：先弹确认框（第一条是警示，写着原来填的税款所属期被覆盖）；取消什么都不改
    click(window, "paydate-confirm", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("confirm-warning").visible(),
            "归期会变时先过一道确认"
        );
        // 确认框里的话（第一条警示、"原来填的税款所属期被覆盖"那几句）是 `support::confirm` 用现成组件画的，无头测试
        // 读不到文字；句子本身在本包的单元测试里盯着（`paydate_impact`）
        assert!(window.find("ok").visible());
        assert!(window.find("cancel").visible());
        assert!(
            page.read(cx).paydate_form().is_some(),
            "底下还开着更正的对话框"
        );
    });
    click(window, "cancel", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("ok").is_none(), "确认框关掉");
        assert!(page.read(cx).paydate_form().is_some(), "更正的对话框还开着");
        assert!(window.find("paydate-confirm").visible());
    });
    assert_eq!(
        service
            .payroll(month)
            .expect("这个月的工资表")
            .period
            .tax_period,
        tax_period,
        "取消什么都不改"
    );

    // 再点确认、这回确认：两层对话框都关掉，税款所属期跟着变，日志里多一条写明前后两期；金额一个都没动
    click(window, "paydate-confirm", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("ok").visible(), "又弹出确认框");
    });
    click(window, "ok", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "确认之后两层对话框都关掉");
        assert!(page.read(cx).paydate_form().is_none());
        assert_eq!(
            page.read(cx).view().expect("工资表").period.tax_period,
            next_period,
            "页面上的税款所属期跟着变"
        );
    });
    let period = service.payroll(month).expect("这个月的工资表").period;
    assert_eq!(period.tax_period, next_period);
    assert_eq!(period.actual_pay_date, Some(other));
    assert_eq!(period.status, PeriodStatus::Closed, "更正不解除封账");
    let logs = correction_logs(&service);
    assert_eq!(logs.len(), 2, "再更正一次再多一条");
    assert!(
        logs[0].summary.contains(&format!(
            "税款所属期从 {} 到 {}",
            tax_period.display(),
            next_period.display()
        )),
        "{}",
        logs[0].summary
    );
    assert_eq!(amounts(&page, cx), before, "不改任何金额");
    // 归期变了：服务层带回一句说明影响的话，界面用提醒通知弹出来（文字读不到，以服务层给的为准）
    assert_eq!(
        notification_count(window, cx),
        notices_before + 2,
        "两次更正各弹一条通知（归期不变是成功通知，归期变了是服务层那句提醒）"
    );
}

/// 已封账的月份点"复算核对…"：按钮禁用并画着"复算中…"，复算在后台做；全部一致时不弹对话框、弹一条成功通知
/// （文字读不到，只数条数），操作日志里服务层记了一条"全部一致"。
#[gpui_kit::test]
fn replaying_a_closed_period_reports_a_match(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let (month, _) = closed_month(window, &service, &page, cx);
    let members = state(&page, cx, |page, _| {
        page.view().expect("工资表").period.member_count
    });
    let notices_before = notification_count(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("payroll-replay", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("payroll-replay").disabled(),
            Some(true),
            "复算在后台做：按钮禁用"
        );
        assert!(
            window.find("payroll-replaying").visible(),
            "画着\"复算中…\""
        );
        assert!(page.read(cx).replaying(), "页面记着正在复算");
    });
    settle(window, &page, cx);
    assert!(!state(&page, cx, |page, _| page.replaying()));
    assert_eq!(
        notification_count(window, cx),
        notices_before + 1,
        "全部一致：弹一条成功通知（文字读不到，措辞由本包的单元测试盯着）"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "全部一致不弹对话框");
        assert!(window.try_find("payroll-replaying").is_none());
        assert_ne!(
            window.find("payroll-replay").disabled(),
            Some(true),
            "做完按钮恢复"
        );
        assert!(page.read(cx).replay_form().is_none());
    });
    let logs = audits(&service, codes::audit::REPLAY, codes::entity::PAY_SNAPSHOT);
    assert_eq!(logs.len(), 1, "复算记一条日志");
    assert_eq!(
        logs[0].summary,
        format!("复算 {}：{members} 人全部一致", month.display()),
        "快照一人一行，全部一致"
    );
}

/// 一处对不上的金额（编造的）：`stored`、`replayed` 是整数"分"（`11_100` 就是 111.00 元）。
fn mismatch(no: &str, name: &str, item: &str, stored: i64, replayed: i64) -> ReplayMismatch {
    ReplayMismatch {
        employee_no: no.to_string(),
        name: name.to_string(),
        item_label: item.to_string(),
        stored_cents: stored,
        replayed_cents: replayed,
    }
}

/// 复算有不一致时弹结果对话框（结果由测试喂给页面——让快照真的对不上要直接改库，界面测试里做不了）：最上面一句警示
/// 说几人对不上，表里逐行列出工号、姓名、项目和封账时、重算的两个数（都是服务层给的名字和数），表有真正的高度；
/// 对不上的人比表里列出来的多时，表上面一句把他们指向表下面的说明，说明逐条列在表下面；只有"关闭"一个按钮，
/// 关掉之后页面不再记着它。没有整行的说明时不画那两句。
#[gpui_kit::test]
fn replay_mismatches_come_with_names_and_item_labels(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = first_month(&service);
    create_month(&service, month, tenth(month));
    show_month(window, &page, month, cx);

    let note = "测试丙（T0773）的快照解不开：格式版本认不出（编造）".to_string();
    let report = ReplayReport {
        month,
        rows: 9,
        matched: 4,
        mismatches: vec![
            mismatch("T0771", "测试甲", "代扣个人所得税", 11_100, 22_200),
            mismatch("T0772", "测试乙", "实发工资", 858_900, 847_800),
            mismatch("T0772", "测试乙", "代扣个人所得税", 11_100, 22_200),
        ],
        notes: vec![note.clone()],
    };
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.replayed(Ok(report.clone()), window, cx));
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "有不一致弹结果对话框");
        assert!(window.find("replay-form").visible());
        assert_eq!(
            text_of(window, "replay-warning"),
            "有 5 人的结果和封账时存的不一样。请把这份结果交给维护人员核对，不要改动已封账月份的数据。"
        );
        // 警示下面一句"共几人、几人一致、几人不一致"（总纲 WP24）
        assert_eq!(text_of(window, "replay-summary"), "共 9 人：4 人一致，5 人不一致。");
        assert_eq!(
            text_of(window, "replay-extra"),
            "对不上的 5 人里，有 3 人的问题不在表里，见表下面的说明。"
        );
        // 表要真的画出来：容器里得有表格，表格有高度，第 0 行画了
        let drawn = window.within("replay-table").find("table");
        assert!(
            f32::from(drawn.bounds().size.height) >= 36. + 3. * 44.,
            "复算结果的表没有画出来：表格只有 {:?} 高",
            drawn.bounds().size.height
        );
        // 表里一行一处，行数同给的对不上的条目（格子里的文字是共用的表格模块画的，不登记给测试框架；
        // "工号、姓名、项目、封账时的数、重算的数"五格由本包的单元测试盯着）
        for ix in 0..report.mismatches.len() {
            window
                .within("replay-table")
                .find(ElementId::from(("row", ix)));
        }
        assert!(
            window
                .within("replay-table")
                .try_find(ElementId::from(("row", report.mismatches.len())))
                .is_none(),
            "没有多出来的行"
        );
        assert_eq!(
            text_of(window, ElementId::from("replay-note-0")),
            note,
            "整行的说明列在表下面"
        );
        assert_inside_window(window, &["dialog-close"], "复算结果");
    });
    assert_eq!(
        replay_report(&page, cx),
        report,
        "对话框里摆的就是给它的结果"
    );
    // 各列的基准宽度合计不超过表格的宽度（超了表底会多出一条横向滚动条）：基准宽度读表的状态，宽度量画出来的表
    let bases = state(&page, cx, |page, cx| {
        page.replay_form()
            .expect("复算结果的对话框开着")
            .read(cx)
            .table()
            .read(cx)
            .delegate()
            .base_widths()
    });
    let base_sum: f32 = bases.iter().sum();
    assert_eq!(
        bases.len(),
        5,
        "五列：工号、姓名、项目、封账时的数、重算的数：{bases:?}"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let table_width = f32::from(
            window
                .within("replay-table")
                .find("table")
                .bounds()
                .size
                .width,
        );
        assert!(
            base_sum <= table_width - 2.,
            "各列的基准宽度合计 {base_sum} 超过表格的宽度 {table_width}（留 2px 的铺满余量）：{bases:?}"
        );
    });
    click(window, "dialog-close", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "\"关闭\"关掉对话框");
        assert!(page.read(cx).replay_form().is_none());
    });
    wait_dialog_gone(window, cx);

    // 没有整行的说明时不画那两句；对不上的人数照"行数减一致的人数"算
    let plain = ReplayReport {
        month,
        rows: 3,
        matched: 2,
        mismatches: vec![mismatch("T0771", "测试甲", "实发工资", 858_900, 847_800)],
        notes: Vec::new(),
    };
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.replayed(Ok(plain), window, cx));
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(window.try_find("replay-extra").is_none());
        assert!(window.try_find(ElementId::from("replay-note-0")).is_none());
        assert_eq!(
            text_of(window, "replay-warning"),
            "有 1 人的结果和封账时存的不一样。请把这份结果交给维护人员核对，不要改动已封账月份的数据。"
        );
        assert_eq!(text_of(window, "replay-summary"), "共 3 人：2 人一致，1 人不一致。");
        window.click("dialog-close", cx);
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
    });
    // 全部一致时不弹对话框
    let matched = ReplayReport {
        month,
        rows: 3,
        matched: 3,
        mismatches: Vec::new(),
        notes: Vec::new(),
    };
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.replayed(Ok(matched), window, cx));
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "全部一致不弹对话框");
        assert!(page.read(cx).replay_form().is_none());
    });
}

// ---------------------------------------------------------------------------
// 无障碍叠画（AGENTS.md 第 10 节"无障碍激活才建树"；界面分册 6.1）
// ---------------------------------------------------------------------------

/// 激活无障碍之后画几帧；有重复编号时引擎里会 panic。
fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
}

/// 模拟读屏软件接入之后，把封账确认框的三种样子逐个叠在页面上画：有拦住的原因（带"去封 ×× 月"的按钮）、带"变化大"
/// 的标黄、没有拦住的原因。两层界面一起画时编号重复才会暴露。
#[gpui_kit::test]
fn the_close_dialog_keeps_accessibility_ids_unique_on_the_page(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    draw(window, cx);

    fill_rules(&service);
    let first = first_month(&service);
    let second = first.next().expect("下一个月");
    let third = second.next().expect("下一个月");
    for month in [first, second, third] {
        create_month(&service, month, tenth(month));
    }
    calculate_everyone(&service, third);
    enter_system_numbers(&service, third);
    show_month(window, &page, third, cx);

    // 有拦住的原因，带"去封"的按钮
    let _unused = open_close_checked(window, &service, &page, cx);
    draw(window, cx);
    cancel_close(window, &page, cx);
    draw(window, cx);

    // 带"变化大"的标黄：上个月某人有一笔手工的考勤扣款、本月没有
    calculate_everyone(&service, first);
    let (employee, _) = first_computed(&service, first);
    manual_item(
        &service,
        first,
        employee,
        pay_item::ATTENDANCE_DEDUCTION,
        "1234.56",
    );
    calculate_everyone(&service, second);
    sync_page(window, &_shell, &page, cx);
    show_month(window, &page, second, cx);
    let check = open_close_checked(window, &service, &page, cx);
    assert!(
        check.changes.iter().any(|row| row.notable),
        "场景本身：有\"变化大\"的项"
    );
    draw(window, cx);
    cancel_close(window, &page, cx);
    draw(window, cx);

    // 没有拦住的原因
    enter_system_numbers(&service, second);
    let _unused = open_close_checked(window, &service, &page, cx);
    draw(window, cx);
    cancel_close(window, &page, cx);
    draw(window, cx);
}

/// 模拟读屏软件接入之后画"更正实际发放日期"的对话框（归期会变的那一帧）、它上面叠的确认框，和复算结果的对话框。
#[gpui_kit::test]
fn the_pay_date_and_replay_dialogs_keep_accessibility_ids_unique(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    draw(window, cx);

    let (month, planned) = closed_month(window, &service, &page, cx);
    click(window, "payroll-correct-date", cx);
    draw(window, cx);
    let other = day(&format!(
        "{}-05",
        TaxPeriod::of(planned).next().expect("下一期").display()
    ));
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).paydate_form().expect("对话框开着").clone();
        form.update(cx, |form, cx| form.set_actual(&day_text(other), window, cx));
    });
    draw(window, cx);
    // 归期会变：确认键实心红的那一帧，上面再叠确认框
    click(window, "paydate-confirm", cx);
    draw(window, cx);
    click(window, "cancel", cx);
    draw(window, cx);
    click(window, "dialog-cancel", cx);
    draw(window, cx);

    // 复算结果
    let report = ReplayReport {
        month,
        rows: 9,
        matched: 4,
        mismatches: vec![
            mismatch("T0771", "测试甲", "代扣个人所得税", 11_100, 22_200),
            mismatch("T0772", "测试乙", "实发工资", 858_900, 847_800),
        ],
        notes: vec!["测试丙（T0773）的快照解不开（编造）".to_string()],
    };
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.replayed(Ok(report), window, cx));
    });
    draw(window, cx);
    click(window, "dialog-close", cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
    });
}
