//! WP26 的验收：工资表页面的一次性发放与补差（`hr_ui::pages::pay::adjustment`）——清单、登记 / 修改的表单、作废
//! （界面分册 5.3、6.2）。
//!
//! 每个用例在自己的临时目录里建一个带编造示例数据的服务（`common::sample_service`）；示例库里没有工资数据，所以每个用例
//! 自己造：月份、薪酬标准、工资规则、封账都经服务层的公开方法做，登记、修改、作废从页面上做。登记的金额和原因都是编造的；
//! 人数、金额、月份都不写死在断言里，一律拿服务层 `adjustments` / `payroll` 给的数来比。
//!
//! 界面上"画出来了什么"：本包自己画的文字（清单格子里的数和状态、字段下面的说明、被拒的人）在 `adjustment.rs` 里用
//! `test_text` 登记给了测试框架，这里从测试框架记下的文字快照里读（`gpui_kit::base::test_support::texts`）——每段文字
//! 带着包着它的带编号元素的路径，表格的行带着组件库定的编号 `("row", 行号)`，按它取就是"这一行的格子里画出来的文字"。
//! 现成组件画的（确认框里的话、通知条的文字）读不到：编号在、灰不灰查得出，句子本身由本包的单元测试盯着；
//! 下拉底部的脚、36px 的控件高度、长句子折不折行这类只有真实窗口看得到，要靠截图核对。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，所以"触发"和"断言"分成两次窗口操作；
//! 关掉的对话框走完退场动画之前还画在窗口里，马上再开一个会出现两份同样的编号；表格的根节点编号写死成 `table`，
//! 查它要限定在外面的容器里（`window.within("adjust-list-table")`）；多选框的程序填值不发事件，所以测试里除了程序填值，
//! 还有一段是真的点下拉里的行（[`the_people_picker_reports_every_selected_person_however_many`]）。

#![cfg(windows)]

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::WindowExt;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, Role, TestAppContext, px};
use hr_app::HrService;
use hr_app::pay::tax_check::AgentTaxSource;
use hr_app::pay::view::{AdjustmentRow, AdjustmentTemplate, PayLineView};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, EmployeeId};
use hr_domain::money::format_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, NoTaxCategory, PayAdjustment, PayAdjustmentId, PayMonth, PayPeriodId,
    PeriodStatus, SalaryStandard, SalaryStandardId, StandardSource, TaxMethod,
};
use hr_domain::pay_rule;
use hr_ui::pages::pay::adjustment::{
    AdjustForm, AdjustListForm, FormFill, list_base_widths, person_title,
};
use hr_ui::pages::pay::payroll::PayrollPage;
use hr_ui::{AppShell, Page};

use common::{open_shell_with, pay_service};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_adjust_";
/// 等动画走完的时间：对话框的退场（同一期 `tests/employee_editing.rs` 拨 600 毫秒的做法）。
const SCROLL_SETTLE: Duration = Duration::from_millis(600);
/// 表格表头的高和数据行的高（`hr_ui::metrics` 里是一样的数）。
const HEADER: f32 = 36.;
const ROW: f32 = 44.;
/// 各列铺满表格时留的余量（`hr_ui::table_fit` 里的 `FILL_SLACK`，那边是模块私有的，这里照着写一份）。
const FILL_SLACK: f32 = 2.;
/// 清单空着时写的那一句。
const EMPTY_LIST: &str = "这个月还没有登记一次性发放或补差。";

type Opened = (
    AnyWindowHandle,
    Arc<HrService>,
    gpui_kit::Entity<AppShell>,
    gpui_kit::Entity<PayrollPage>,
);

type PayPage = gpui_kit::Entity<PayrollPage>;
type Form = gpui_kit::Entity<AdjustForm>;

// ---------------------------------------------------------------------------
// 通用的小工具（写法同一期的 `tests/pay_closing_ui.rs`、`tests/pay_tax_check_ui.rs`）
// ---------------------------------------------------------------------------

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
    page: &PayPage,
    cx: &mut TestAppContext,
    get: impl FnOnce(&PayrollPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 把后台的事跑完，再画两帧（对话框、表格跟着新数据重画）。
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
        method: hr_domain::pay_model::PayMethod::Annual,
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

/// 字典「不计发原因」里"其他"的编码。
fn off_code(service: &HrService) -> String {
    service
        .dict_options(codes::dict::PAY_OFF_REASON)
        .expect("不计发原因的取值")
        .into_iter()
        .find(|(code, _)| code == "other")
        .map(|(code, _)| code)
        .expect("字典里有\"其他\"")
}

/// 让这个月"算过、有人算出数"：给名单里前 `paid` 个计发的人登记年薪制的薪酬标准（编造的数），重新取名单让口径
/// 跟着标准走，算一遍；算不出来的人关掉计发（原因"其他"），再算一遍。
fn pay_everyone(service: &HrService, month: PayMonth, paid: usize) {
    let view = service.payroll(month).expect("这个月的工资表");
    for line in view.lines.iter().filter(|line| line.included).take(paid) {
        annual_standard(service, line.employee_id, "180000.00");
    }
    service.refresh_members(month).expect("重新取名单");
    service.calculate_payroll(month).expect("计算");
    let view = service.payroll(month).expect("这个月的工资表");
    for problem in &view.problems {
        service
            .set_included(month, problem.employee, false, &off_code(service), "")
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

/// 金额写成输入框里认得的写法（不带千分位）。
fn plain(cents: i64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// 断言里的金额按"元.分"写（`cents("200.00")` 是 200 元，存库是 20000 分）。
fn cents(amount: &str) -> i64 {
    hr_domain::money::parse_cents(amount)
        .expect("金额写法有效")
        .expect("不是空金额")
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

/// 各列的基准宽度合计不超过表格的宽度（超了表底会多出一条横向滚动条）：基准宽度读模块给的数，宽度量画出来的表。
fn assert_columns_fit(window: &mut gpui_kit::Window, container: &'static str, bases: &[f32]) {
    let table_width = f32::from(window.within(container).find("table").bounds().size.width);
    let base_sum: f32 = bases.iter().sum();
    assert!(
        base_sum <= table_width - FILL_SLACK,
        "各列的基准宽度合计 {base_sum} 超过表格的宽度 {table_width}（留 2px 的铺满余量）：{bases:?}"
    );
}

// ---------------------------------------------------------------------------
// 一次性发放与补差专用的小工具
// ---------------------------------------------------------------------------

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
    pay_everyone(service, month, 3);
    show_month(window, page, month, cx);
    month
}

/// 建两个工资月份：前一个已封账（税款差额、补发的原月份），后一个编辑中；页面停在编辑中的那个上。
/// 返回（原月份, 本月）。
fn two_months(
    window: AnyWindowHandle,
    service: &HrService,
    page: &PayPage,
    cx: &mut TestAppContext,
) -> (PayMonth, PayMonth) {
    fill_rules(service);
    let origin = first_month(service);
    create_month(service, origin, tenth(origin));
    pay_everyone(service, origin, 3);
    enter_system_numbers(service, origin);
    service
        .close_period(origin, tenth(origin), "")
        .expect("封账");
    let month = origin.next().expect("下一个月");
    create_month(service, month, tenth(month));
    pay_everyone(service, month, 3);
    show_month(window, page, month, cx);
    (origin, month)
}

/// 这个月计发的人（服务层给的名单）。
fn paid(service: &HrService, month: PayMonth) -> Vec<PayLineView> {
    service
        .payroll(month)
        .expect("这个月的工资表")
        .lines
        .into_iter()
        .filter(|line| line.included)
        .collect()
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

/// 页面上某人某一格此刻显示的数（"分"）；没有是 `None`。
fn shown_cents(
    page: &PayPage,
    cx: &mut TestAppContext,
    employee: EmployeeId,
    key: &str,
) -> Option<i64> {
    state(page, cx, |page, _| {
        page.lines()
            .iter()
            .find(|line| line.employee_id == employee)
            .and_then(|line| cents_of(line, key))
    })
}

/// 某个月的编号（"原月份"存的是它）。
fn period_id_of(service: &HrService, month: PayMonth) -> PayPeriodId {
    service
        .pay_period_ids()
        .expect("月份的编号")
        .into_iter()
        .find(|(found, _)| *found == month)
        .map(|(_, id)| id)
        .expect("这个月建过")
}

/// 某个月此刻的状态。
fn period_status(service: &HrService, month: PayMonth) -> PeriodStatus {
    service
        .pay_periods()
        .expect("工资月份的清单")
        .into_iter()
        .find(|period| period.month == month)
        .expect("这个月建过")
        .status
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

/// 服务层存的这个月的补差记录（含作废的，登记先后），每行带着工号、姓名。
fn adjustments(service: &HrService, month: PayMonth) -> Vec<AdjustmentRow> {
    service.adjustments(month).expect("补差的清单")
}

/// 操作日志里登记 / 修改补差的记录。示例库自带两笔演示的补差（原因里写"示例"），
/// 测试登记的原因都以"测试："开头，日志摘要里带着原因——按它把演示的记录滤出去。
fn adjust_audits(service: &HrService) -> Vec<AuditEntry> {
    audits(service, codes::audit::ADJUST, codes::entity::PAY_ADJUSTMENT)
        .into_iter()
        .filter(|entry| entry.summary.contains("测试："))
        .collect()
}

/// 操作日志里作废补差的记录（同样只算测试场景的；摘要里带着作废时填的原因）。
fn void_audits(service: &HrService) -> Vec<AuditEntry> {
    audits(service, codes::audit::VOID, codes::entity::PAY_ADJUSTMENT)
        .into_iter()
        .filter(|entry| entry.summary.contains("测试："))
        .collect()
}

/// 等通知条自己消失。通知条画在窗口右上角，压得住宽对话框标题行右边的按钮（"新增…"就在那里）：登记成功之后马上再开清单、
/// 点"新增…"，点击会落在通知条上。这是真实窗口里也存在的遮挡（要靠截图核对的版面问题），测试里等它过去再点。
fn wait_toasts_gone(window: AnyWindowHandle, cx: &mut TestAppContext) {
    for _ in 0..40 {
        if notification_count(window, cx) == 0 {
            return;
        }
        cx.executor().advance_clock(Duration::from_millis(500));
        frame(window, cx);
    }
    assert_eq!(notification_count(window, cx), 0, "通知条过了 20 秒还在");
}

/// 点工具行的"一次性发放…"，打开这个月的清单（四个按钮都在窗口里够得着）。
fn open_list(
    window: AnyWindowHandle,
    page: &PayPage,
    cx: &mut TestAppContext,
) -> gpui_kit::Entity<AdjustListForm> {
    wait_toasts_gone(window, cx);
    click(window, "payroll-adjust", cx);
    settle(window, page, cx);
    let list = state(page, cx, |page, _| {
        page.adjust_list_form().expect("清单开着").clone()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("adjust-list").visible(), "清单画出来了");
        assert_inside_window(
            window,
            &["adjust-add", "adjust-edit", "adjust-void", "dialog-close"],
            "清单",
        );
    });
    list
}

/// 此刻开着的登记 / 修改表单。
fn form_of(page: &PayPage, cx: &mut TestAppContext) -> Form {
    state(page, cx, |page, _| {
        page.adjust_form().expect("登记的表单开着").clone()
    })
}

/// 点清单的"新增…"，叠着打开登记的表单（两个按钮都在窗口里够得着）。
fn open_form(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) -> Form {
    wait_toasts_gone(window, cx);
    click(window, "adjust-add", cx);
    settle(window, page, cx);
    let form = form_of(page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("adjust-form").visible(), "登记的表单画出来了");
        assert_inside_window(window, &["adjust-form-cancel", "adjust-save"], "登记的表单");
    });
    form
}

/// 往表单里填内容（程序填值）。
fn fill(window: AnyWindowHandle, form: &Form, fill: &FormFill<'_>, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        form.update(cx, |form, cx| form.fill(fill, window, cx))
    });
    frame(window, cx);
}

/// 点"登记"，把后台的事跑完。
fn save(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    click(window, "adjust-save", cx);
    settle(window, page, cx);
}

/// 关掉登记的表单、等它走完退场动画（清单还开着）。
fn close_form(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    click(window, "adjust-form-cancel", cx);
    settle(window, page, cx);
    wait_dialog_gone(window, cx);
    assert!(
        state(page, cx, |page, _| page.adjust_form().is_none()),
        "登记的表单关掉了"
    );
}

/// 清单第 `ix` 行的格子里画出来的文字。
fn row_texts(window: &gpui_kit::Window, ix: usize) -> Vec<String> {
    texts_under(
        window,
        &[
            ElementId::from(("row", ix)),
            ElementId::from("adjust-list-table"),
        ],
    )
}

/// 选中清单的第 `ix` 行（像在表格里点它一下），画一帧。
fn select_row(
    window: AnyWindowHandle,
    list: &gpui_kit::Entity<AdjustListForm>,
    ix: usize,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        list.update(cx, |list, cx| list.select(ix, cx));
        window.render_frame(cx);
    });
}

/// 清单的表格真画出来了：高度不少于"表头 + `rows` 行"。
fn assert_table_drawn(window: &mut gpui_kit::Window, rows: usize, what: &str) {
    let height = f32::from(
        window
            .within("adjust-list-table")
            .find("table")
            .bounds()
            .size
            .height,
    );
    assert!(
        height >= HEADER + ROW * rows as f32,
        "{what}：表格应画得出表头加 {rows} 行，现在只有 {height}"
    );
}

/// 两个对话框都关掉了。
fn assert_dialogs_closed(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    wait_dialog_gone(window, cx);
    assert!(
        state(page, cx, |page, _| {
            page.adjust_form().is_none() && page.adjust_list_form().is_none()
        }),
        "登记成之后表单和清单都关掉了"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("adjust-form").is_none(), "表单不再画着");
        assert!(window.try_find("adjust-list").is_none(), "清单不再画着");
    });
}

/// 表单里多选框的下拉此刻画着的行。
fn list_items(window: &mut gpui_kit::Window) -> Vec<ElementSnapshot> {
    window.find_all_by_role(Role::ListItem)
}

/// 下拉里此刻画着的、名称在这几个之中的行数。
fn shown_titles(window: &mut gpui_kit::Window, titles: &[String]) -> usize {
    list_items(window)
        .into_iter()
        .filter(|item| {
            item.label()
                .is_some_and(|label| titles.iter().any(|title| title == label))
        })
        .count()
}

/// 点下拉里名称是 `title` 的那一行。
fn click_item(window: AnyWindowHandle, title: &str, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let shown = list_items(window);
        let labels: Vec<Option<String>> = shown
            .iter()
            .map(|item| item.label().map(str::to_string))
            .collect();
        let item = shown
            .into_iter()
            .find(|item| item.label() == Some(title))
            .unwrap_or_else(|| panic!("下拉里应有 {title:?}，现在画着的是 {labels:?}"));
        let id = item.path().last().cloned().expect("这一项有编号");
        window.click(id, cx);
    })
    .expect("窗口还在");
    frame(window, cx);
}

/// 多选框的下拉展开没有（读触发框）。
fn picker_expanded(window: AnyWindowHandle, form: &Form, cx: &mut TestAppContext) -> Option<bool> {
    let trigger = state_form(form, cx, |form, _| form.picker_trigger_id());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.find(trigger).expanded()
    })
    .expect("窗口还在")
}

/// 读表单的状态。
fn state_form<T>(
    form: &Form,
    cx: &mut TestAppContext,
    get: impl FnOnce(&AdjustForm, &App) -> T,
) -> T {
    cx.update(|cx| get(form.read(cx), cx))
}

// ---------------------------------------------------------------------------
// 必填项就地提示（界面分册 6.2）
// ---------------------------------------------------------------------------

/// 什么都不填就点"登记"：人员、金额、原因下面各自写着缺什么，说明紧挨着画在控件下面；金额不是数字、不大于 0 各有一句；
/// 选了"补发"没有原月份也拦下。一条都没写进库，操作日志里也没有。
#[gpui_kit::test]
fn missing_required_fields_are_reported_in_place(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let people = paid(&service, month);
    assert!(people.len() >= 3, "场景本身：至少三个计发的人");
    let first = people[0].employee_id;

    // 清单：空着的时候写明；修改、作废灰着（没有可选中的一笔）
    let list = open_list(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert_eq!(text_of(window, "adjust-list-count"), "本月已登记 0 笔");
        assert_eq!(text_of(window, "adjust-list-empty"), EMPTY_LIST);
        assert!(
            window.try_find("adjust-list-table").is_none(),
            "没有记录时不画表格"
        );
        assert_eq!(window.find("adjust-edit").disabled(), Some(true));
        assert_eq!(window.find("adjust-void").disabled(), Some(true));
        assert_ne!(window.find("adjust-add").disabled(), Some(true));
    });
    assert!(state(&page, cx, |_, cx| list.read(cx).rows().is_empty()));

    // 新增：什么都不填
    let form = open_form(window, &page, cx);
    let fields = state_form(&form, cx, |form, cx| {
        form.read(cx)
            .expect_err("必填项没填")
            .into_iter()
            .map(|(field, _)| field)
            .collect::<Vec<_>>()
    });
    assert_eq!(fields, ["adjust-people", "adjust-amount", "adjust-reason"]);
    save(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(window.find("adjust-form").visible(), "对话框不关");
        assert_problem_under(window, "adjust-people-problem", "adjust-people", "没选人");
        assert_eq!(
            text_of(window, "adjust-people-problem"),
            "请选择人员，至少一人"
        );
        assert_problem_under(window, "adjust-amount-problem", "adjust-amount", "没填金额");
        assert_eq!(text_of(window, "adjust-amount-problem"), "请填写金额");
        assert_problem_under(window, "adjust-reason-problem", "adjust-reason", "没填原因");
        assert_eq!(
            text_of(window, "adjust-reason-problem"),
            "请填写原因，原因会记进操作日志"
        );
        // 一次性发放、并入当月：没有名目、原月份两栏；两个勾选在
        assert!(window.try_find("adjust-category").is_none());
        assert!(window.try_find("adjust-origin").is_none());
        assert!(window.find("adjust-in-gross").visible());
        assert!(window.find("adjust-in-union").visible());
    });
    assert!(adjustments(&service, month).is_empty());
    assert!(adjust_audits(&service).is_empty());

    // 选了人，金额不是数字：人员、原因下面的说明没了，金额下面写怎么改
    fill(
        window,
        &form,
        &FormFill {
            people: Some(&[first]),
            amount: Some("abc"),
            reason: Some("测试：过节费"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(window.try_find("adjust-people-problem").is_none());
        assert!(window.try_find("adjust-reason-problem").is_none());
        assert_problem_under(
            window,
            "adjust-amount-problem",
            "adjust-amount",
            "金额不是数字",
        );
        assert_eq!(
            text_of(window, "adjust-amount-problem"),
            "金额要填数字，例如 1500.00"
        );
    });

    // 不大于 0
    fill(
        window,
        &form,
        &FormFill {
            amount: Some("0"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert_eq!(text_of(window, "adjust-amount-problem"), "金额要大于 0");
    });

    // 补发要关联原来的月份。示例库自带两个月（WP39），这个月之前有月份可选，
    // 栏出现时自动带出了最近的一个；「没选原月份会被拦」这条业务规则由服务层把关，
    // 这一段查的是界面上的显隐和带出的值（有历史月份的库里拦的提示不再自然出现）
    fill(
        window,
        &form,
        &FormFill {
            kind: Some(AdjustmentKind::BackPay),
            amount: Some("1000.00"),
            ..FormFill::default()
        },
        cx,
    );
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(window.find("adjust-origin").visible(), "补发有原月份一栏");
        assert!(
            window.try_find("adjust-origin-problem").is_none(),
            "自动带出了原月份，没有提示"
        );
        assert!(window.try_find("adjust-amount-problem").is_none());
    });
    let origin_titles = state_form(&form, cx, |form, _| form.origin_titles().to_vec());
    assert!(
        origin_titles
            .iter()
            .all(|title| title.ends_with("（编辑中）") || title.ends_with("（已封账）")),
        "原月份列的是这个月之前的工资月份：{origin_titles:?}"
    );
    // 关掉表单，不把这一笔存进库
    close_form(window, &page, cx);
    // 服务层仍然拦得住：缺原月份的补发登不进去（表单自动带出默认值后，界面上的拦截提示触发不到）
    let first = paid(&service, month)[0].employee_id;
    let mut missing_origin = PayAdjustment {
        id: PayAdjustmentId(0),
        period_id: period_id_of(&service, month),
        employee_id: first,
        kind: AdjustmentKind::BackPay,
        amount_cents: 100_000,
        tax_method: TaxMethod::Merged,
        category: None,
        in_gross: false,
        in_union_base: false,
        reason: String::from("测试：缺原月份"),
        origin_period_id: None,
        auto: false,
        voided: false,
    };
    let error = service
        .save_adjustment(&mut missing_origin)
        .expect_err("缺原月份的补发要被拦下")
        .to_string();
    assert!(error.contains("原来的月份"), "{error}");

    assert!(adjustments(&service, month).is_empty(), "一条都没登记");
    assert!(adjust_audits(&service).is_empty(), "操作日志里没有这一条");
    assert_eq!(notification_count(window, cx), 0, "没弹通知");
}

/// 选了"不计税"：名目这一栏出来、必填，两个勾选不画；选了名目才登记得上。不计税的记录个税不变、实发加上。
#[gpui_kit::test]
fn no_tax_requires_a_category(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let first = paid(&service, month).remove(0).employee_id;
    let before = line_of(&service, month, first);
    let net_before = cents_of(&before, pay_item::NET_PAY);
    let tax_before = cents_of(&before, pay_item::INCOME_TAX);

    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    // 并入当月（默认）：有名目没有，两个勾选在
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(window.try_find("adjust-category").is_none());
        assert!(window.find("adjust-in-gross").visible());
        assert!(window.find("adjust-in-union").visible());
    });

    fill(
        window,
        &form,
        &FormFill {
            people: Some(&[first]),
            amount: Some("1500.00"),
            tax_method: Some(TaxMethod::None),
            reason: Some("测试：退票重发"),
            ..FormFill::default()
        },
        cx,
    );
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(window.find("adjust-category").visible(), "不计税有名目一栏");
        assert!(
            window.try_find("adjust-in-gross").is_none(),
            "不计税时不画两个勾选"
        );
        assert!(window.try_find("adjust-in-union").is_none());
    });
    save(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert_problem_under(
            window,
            "adjust-category-problem",
            "adjust-category",
            "没选名目",
        );
        assert_eq!(
            text_of(window, "adjust-category-problem"),
            "选了「不计税」，请选一个名目"
        );
    });
    assert!(adjustments(&service, month).is_empty(), "没选名目登记不上");

    fill(
        window,
        &form,
        &FormFill {
            category: Some(NoTaxCategory::Reissue),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);

    let rows = adjustments(&service, month);
    assert_eq!(rows.len(), 1);
    let record = &rows[0].record;
    assert_eq!(record.employee_id, first);
    assert_eq!(record.kind, AdjustmentKind::OneOff);
    assert_eq!(record.amount_cents, 150_000);
    assert_eq!(record.tax_method, TaxMethod::None);
    assert_eq!(record.category, Some(NoTaxCategory::Reissue));
    // 不计税的两个勾选服务层一律存 0
    assert!(!record.in_gross && !record.in_union_base);
    assert_eq!(record.reason, "测试：退票重发");
    assert_eq!(record.origin_period_id, None);
    assert!(!record.voided);

    // 个税不变、实发加上这一笔；页面重取之后显示的就是服务层的数
    let after = line_of(&service, month, first);
    assert_eq!(cents_of(&after, pay_item::INCOME_TAX), tax_before);
    assert_eq!(
        cents_of(&after, pay_item::NET_PAY),
        net_before.map(|net| net + 150_000)
    );
    assert_eq!(
        shown_cents(&page, cx, first, pay_item::NET_PAY),
        cents_of(&after, pay_item::NET_PAY)
    );
    assert_eq!(adjust_audits(&service).len(), 1);
    assert_eq!(notification_count(window, cx), 1);
}

// ---------------------------------------------------------------------------
// 登记之后表格里的 R、V（界面分册 6.2）
// ---------------------------------------------------------------------------

/// 不计税的一次性发放让实发变、个税不变；并入当月的补发让个税变、应发不变（没勾"计入应发工资"）。
/// 每一步页面上显示的数都是服务层重算之后的数（界面只负责重取）。
#[gpui_kit::test]
fn an_adjustment_changes_r_or_v_in_the_grid(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let (origin, month) = two_months(window, &service, &page, cx);
    let first = paid(&service, month).remove(0).employee_id;
    let tax = pay_item::INCOME_TAX;
    let net = pay_item::NET_PAY;
    let gross = pay_item::GROSS_PAY;

    // 页面此刻显示的数就是服务层的数
    let before = line_of(&service, month, first);
    assert_eq!(shown_cents(&page, cx, first, tax), cents_of(&before, tax));
    assert_eq!(shown_cents(&page, cx, first, net), cents_of(&before, net));

    // 不计税的一次性发放 200.00：R 不变，V 加上 200.00
    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            people: Some(&[first]),
            amount: Some("200.00"),
            tax_method: Some(TaxMethod::None),
            category: Some(NoTaxCategory::Reissue),
            reason: Some("测试：退票重发"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);
    let untaxed = line_of(&service, month, first);
    assert_eq!(
        cents_of(&untaxed, tax),
        cents_of(&before, tax),
        "不计税：R 不变"
    );
    assert_eq!(
        cents_of(&untaxed, net),
        cents_of(&before, net).map(|net| net + cents("200.00")),
        "不计税：V 加上这一笔"
    );
    assert_eq!(shown_cents(&page, cx, first, tax), cents_of(&untaxed, tax));
    assert_eq!(shown_cents(&page, cx, first, net), cents_of(&untaxed, net));

    // 并入当月的补发 1000.00（关联已封账的原月份）：R 变，J 不变
    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            kind: Some(AdjustmentKind::BackPay),
            people: Some(&[first]),
            amount: Some("1000.00"),
            origin: Some(period_id_of(&service, origin)),
            reason: Some("测试：补发调薪的差额"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);
    let merged = line_of(&service, month, first);
    assert_eq!(
        cents_of(&merged, gross),
        cents_of(&untaxed, gross),
        "并入当月、不计入应发：J 不变"
    );
    assert_ne!(
        cents_of(&merged, tax),
        cents_of(&untaxed, tax),
        "并入当月：累计收入多了，R 跟着变"
    );
    assert_eq!(shown_cents(&page, cx, first, tax), cents_of(&merged, tax));
    assert_eq!(shown_cents(&page, cx, first, net), cents_of(&merged, net));
    assert_eq!(adjustments(&service, month).len(), 2);
}

// ---------------------------------------------------------------------------
// 一次选多个人（总纲 3.6 的整批登记）
// ---------------------------------------------------------------------------

/// 选 3 个人登记一次：清单里多 3 条、内容相同、每人的实发都变，操作日志只有一条；再开清单，三条都在、新的在前，
/// 各列铺满表格、表格真画出来了。
#[gpui_kit::test]
fn selecting_several_people_registers_the_same_payment_for_each(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let people = paid(&service, month);
    assert!(people.len() >= 3, "场景本身：至少三个计发的人");
    let chosen: Vec<PayLineView> = people.into_iter().take(3).collect();
    let ids: Vec<EmployeeId> = chosen.iter().map(|line| line.employee_id).collect();
    let net_before: BTreeMap<EmployeeId, Option<i64>> = chosen
        .iter()
        .map(|line| (line.employee_id, cents_of(line, pay_item::NET_PAY)))
        .collect();
    let tax_before: BTreeMap<EmployeeId, Option<i64>> = chosen
        .iter()
        .map(|line| (line.employee_id, cents_of(line, pay_item::INCOME_TAX)))
        .collect();

    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            people: Some(&ids),
            amount: Some("500.00"),
            tax_method: Some(TaxMethod::None),
            category: Some(NoTaxCategory::Reissue),
            reason: Some("测试：过节费"),
            ..FormFill::default()
        },
        cx,
    );
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert_eq!(
            text_of(window, "adjust-note"),
            "将给 3 人各登记一笔同样的一次性发放。登记后每个人的代扣个人所得税、实发工资按新的数重算。"
        );
        // 框里只写一行"已选 3 人：…"
        let trigger = texts_in(window, "adjust-people").join("|");
        assert!(trigger.starts_with("已选 3 人："), "{trigger}");
        assert!(
            trigger.contains(&chosen[2].name),
            "第三个人也在框里写着：{trigger}"
        );
        // 控件统一高度：选了三个人也只有一行高
        let height = f32::from(window.find("adjust-people").bounds().size.height);
        assert_eq!(height, 36., "人员一栏只有一行高");
    });
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);

    // 清单里 3 条，内容相同；每人的个税不变、实发加上 500.00
    let rows = adjustments(&service, month);
    assert_eq!(rows.len(), 3);
    for line in &chosen {
        let row = rows
            .iter()
            .find(|row| row.record.employee_id == line.employee_id)
            .expect("这个人登记上了");
        let record = &row.record;
        assert_eq!(row.employee_no, line.employee_no);
        assert_eq!(row.name, line.name);
        assert_eq!(record.kind, AdjustmentKind::OneOff);
        assert_eq!(record.amount_cents, cents("500.00"));
        assert_eq!(record.tax_method, TaxMethod::None);
        assert_eq!(record.category, Some(NoTaxCategory::Reissue));
        assert_eq!(record.reason, "测试：过节费");
        assert_eq!(record.origin_period_id, None);
        assert!(!record.voided);
        let after = line_of(&service, month, line.employee_id);
        assert_eq!(
            cents_of(&after, pay_item::INCOME_TAX),
            tax_before[&line.employee_id]
        );
        assert_eq!(
            cents_of(&after, pay_item::NET_PAY),
            net_before[&line.employee_id].map(|net| net + cents("500.00"))
        );
        assert_eq!(
            shown_cents(&page, cx, line.employee_id, pay_item::NET_PAY),
            cents_of(&after, pay_item::NET_PAY)
        );
    }
    // 操作日志只有一条，写着给谁登记了同样的一笔；不写金额
    let log = adjust_audits(&service);
    assert_eq!(log.len(), 1, "整批登记只记一条：{:?}", log);
    let summary = &log[0].summary;
    assert!(summary.contains("登记了同样的一笔"), "{summary}");
    for line in &chosen {
        assert!(summary.contains(&line.name), "{summary}");
    }
    assert!(!summary.contains("500.00"), "日志不写金额：{summary}");
    assert_eq!(notification_count(window, cx), 1);

    // 再开清单：三条，新的在前
    let list = open_list(window, &page, cx);
    let shown = state(&page, cx, |_, cx| list.read(cx).rows().to_vec());
    let expected: Vec<EmployeeId> = ids.iter().rev().copied().collect();
    let shown_ids: Vec<EmployeeId> = shown.iter().map(|row| row.record.employee_id).collect();
    assert_eq!(shown_ids, expected, "新的在前");
    assert_eq!(state(&page, cx, |_, cx| list.read(cx).rows().len()), 3);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert_eq!(text_of(window, "adjust-list-count"), "本月已登记 3 笔");
        for (ix, line) in chosen.iter().rev().enumerate() {
            let texts = row_texts(window, ix);
            for expected in [
                line.employee_no.clone(),
                line.name.clone(),
                "一次性发放".to_string(),
                format_cents(cents("500.00")),
                "不计税".to_string(),
                "退票重发".to_string(),
                "测试：过节费".to_string(),
                "有效".to_string(),
            ] {
                assert!(
                    texts.contains(&expected),
                    "第 {ix} 行应有 {expected:?}：{texts:?}"
                );
            }
            // 一次性发放没有原月份：那一格画"—"
            assert!(
                texts.contains(&"—".to_string()),
                "第 {ix} 行的原月份应是—：{texts:?}"
            );
        }
        assert_columns_fit(window, "adjust-list-table", &list_base_widths());
        assert_table_drawn(window, 3, "清单");
    });
}

/// 选 3 个人，其中一人被服务层拒绝（登记前被关掉了计发，页面还不知道）：一条都不写、操作日志里没有这一条；
/// 那个人被标在下拉框下面并从选中里去掉，其余两人仍选着；改好再点"登记"只登记剩下的。
#[gpui_kit::test]
fn a_rejected_person_blocks_the_whole_batch_and_is_marked_under_the_picker(
    cx: &mut TestAppContext,
) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let people = paid(&service, month);
    assert!(people.len() >= 3, "场景本身：至少三个计发的人");
    let chosen: Vec<PayLineView> = people.into_iter().take(3).collect();
    let ids: Vec<EmployeeId> = chosen.iter().map(|line| line.employee_id).collect();
    let (kept, turned_off) = chosen.split_at(2);
    let turned_off = &turned_off[0];

    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            people: Some(&ids),
            amount: Some("300.00"),
            tax_method: Some(TaxMethod::None),
            category: Some(NoTaxCategory::Reissue),
            reason: Some("测试：同一笔"),
            ..FormFill::default()
        },
        cx,
    );
    // 第三个人经别的途径被关掉了计发（不碰登记处，页面和表单都还不知道）
    let other = off_code(&service);
    service
        .set_included(month, turned_off.employee_id, false, &other, "")
        .expect("关掉计发");

    save(window, &page, cx);

    // 整批不写
    assert!(adjustments(&service, month).is_empty(), "一条都没写");
    assert!(adjust_audits(&service).is_empty(), "操作日志里没有这一条");
    assert_eq!(notification_count(window, cx), 0);
    // 对话框留着；被拒的人记下了，其余两人仍选着
    let form = form_of(&page, cx);
    let rejected = state_form(&form, cx, |form, _| form.rejected().to_vec());
    assert_eq!(rejected.len(), 1, "{rejected:?}");
    assert_eq!(rejected[0].0, turned_off.employee_no);
    assert!(rejected[0].1.contains("本月不计发"), "{rejected:?}");
    let selected = state_form(&form, cx, |form, cx| form.selected_people(cx));
    assert_eq!(
        selected,
        kept.iter().map(|line| line.employee_id).collect::<Vec<_>>()
    );
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(window.find("adjust-form").visible(), "对话框不关");
        // 标在下拉框下面：一句说明加那个人的一条
        assert_problem_under(window, "adjust-people-problem", "adjust-people", "被拒的人");
        assert!(text_of(window, "adjust-people-rejected-note").starts_with("这些人没有登记"));
        let line = texts_in(window, ElementId::from(("adjust-people-rejected", 0usize))).join("");
        assert!(line.contains(&turned_off.name), "{line}");
        assert!(line.contains("本月不计发"), "{line}");
        // 框里只剩两个人
        let trigger = texts_in(window, "adjust-people").join("|");
        assert!(trigger.starts_with("已选 2 人："), "{trigger}");
        assert!(!trigger.contains(&turned_off.name), "{trigger}");
    });

    // 改好再点"登记"：只登记剩下的两个人
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);
    let rows = adjustments(&service, month);
    assert_eq!(rows.len(), 2);
    for line in kept {
        assert!(
            rows.iter()
                .any(|row| row.record.employee_id == line.employee_id
                    && row.record.amount_cents == cents("300.00")),
            "{}登记上了",
            line.name
        );
    }
    assert!(
        rows.iter()
            .all(|row| row.record.employee_id != turned_off.employee_id),
        "被拒的那个人没有登记"
    );
    let log = adjust_audits(&service);
    assert_eq!(log.len(), 1);
    assert_eq!(notification_count(window, cx), 1);
}

// ---------------------------------------------------------------------------
// 税款差额（补充口径 C）
// ---------------------------------------------------------------------------

/// 种类选"税款差额"：计税方式固定"不计税"、下拉不画；名目只有"退还多扣的税款""补收少扣的税款"；原月份只列已封账的。
/// 名目选"补收少扣的税款"时交给服务层的金额是负数；名目、原因没填不能保存。本身不计税：登记之后本月的个税恰好挪动
/// 这笔差额、实发不变，页面上显示的就是服务层重算之后的数。退还超过上限时服务层的话原样标在人员下面。
#[gpui_kit::test]
fn a_tax_difference_links_a_closed_month_and_is_never_taxed(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let (origin, month) = two_months(window, &service, &page, cx);
    let origin_id = period_id_of(&service, origin);
    assert_eq!(
        period_status(&service, origin),
        PeriodStatus::Closed,
        "场景本身：原月份已封账"
    );
    let first = paid(&service, month).remove(0).employee_id;
    let tax = pay_item::INCOME_TAX;
    // 原月份这个人生效的 R：退还的上限按它算
    let withheld_then = cents_of(&line_of(&service, origin, first), tax).expect("原月份扣过税");
    let tax_before = cents_of(&line_of(&service, month, first), tax);
    let net_before = cents_of(&line_of(&service, month, first), pay_item::NET_PAY);

    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            kind: Some(AdjustmentKind::TaxDifference),
            people: Some(&[first]),
            amount: Some("10.00"),
            ..FormFill::default()
        },
        cx,
    );
    let titles = state_form(&form, cx, |form, _| form.category_titles().to_vec());
    assert_eq!(titles, ["请选择", "退还多扣的税款", "补收少扣的税款"]);
    let titles = state_form(&form, cx, |form, _| form.origin_titles().to_vec());
    // 示例库自带的两个月份也被场景封了账，同样在清单里；这里查的是"只列已封账的"和场景那个月在列
    assert!(
        titles.iter().all(|title| title.ends_with("（已封账）")),
        "原月份只列已封账的：{titles:?}"
    );
    assert!(
        titles.contains(&format!("{}（已封账）", origin.display())),
        "场景的原月份在清单里：{titles:?}"
    );
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(
            window.try_find("adjust-tax-method").is_none(),
            "税款差额不画计税方式的下拉"
        );
        assert_eq!(text_of(window, "adjust-tax-method-fixed"), "税款差额不计税");
        assert!(window.try_find("adjust-in-gross").is_none());
    });
    // 名目、原因都没填不能保存：两栏下面各写一句；原月份只有已封账的那一个月，打开时就已经选上
    save(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert_problem_under(window, "adjust-reason-problem", "adjust-reason", "没填原因");
        assert_problem_under(
            window,
            "adjust-category-problem",
            "adjust-category",
            "没选名目",
        );
        assert_eq!(
            text_of(window, "adjust-category-problem"),
            "选了「不计税」，请选一个名目"
        );
        assert!(window.try_find("adjust-origin-problem").is_none());
    });
    assert_eq!(
        state_form(&form, cx, |form, cx| {
            form.read(cx).expect_err("没填原因").len()
        }),
        2,
        "原因、名目两处"
    );
    assert!(adjustments(&service, month).is_empty(), "没填原因登记不上");

    // 补收少扣的税款：交给服务层的是负数
    fill(
        window,
        &form,
        &FormFill {
            category: Some(NoTaxCategory::CollectTax),
            reason: Some("测试：扣缴端少扣了"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);
    let rows = adjustments(&service, month);
    assert_eq!(rows.len(), 1);
    let record = &rows[0].record;
    assert_eq!(record.kind, AdjustmentKind::TaxDifference);
    assert_eq!(
        record.amount_cents,
        -cents("10.00"),
        "补收少扣的税款取负之后交给服务层"
    );
    assert_eq!(record.tax_method, TaxMethod::None);
    assert_eq!(record.category, Some(NoTaxCategory::CollectTax));
    assert_eq!(record.origin_period_id, Some(origin_id));
    assert_eq!(record.reason, "测试：扣缴端少扣了");
    // 本身不计税：登记之后本月的 R 恰好挪动 10.00（已预扣税额按"存下的 R − 税款差额"装配，这是服务层的规矩，见
    // `pay_adjustments.rs` 的同名用例），补收的 10.00 进了实发、又被少扣的 10.00 税抵掉，实发不变；
    // 页面显示的就是服务层重算之后的数
    let collected = line_of(&service, month, first);
    assert_eq!(
        cents_of(&collected, tax),
        tax_before.map(|tax| tax - cents("10.00")),
        "本身不计税：R 恰好挪动 10.00"
    );
    assert_eq!(
        cents_of(&collected, pay_item::NET_PAY),
        net_before,
        "实发不变"
    );
    assert_eq!(
        shown_cents(&page, cx, first, tax),
        cents_of(&collected, tax)
    );
    assert_eq!(
        shown_cents(&page, cx, first, pay_item::NET_PAY),
        cents_of(&collected, pay_item::NET_PAY)
    );

    // 退还超过上限：服务层的话（那个月实际扣了多少、最多还能退多少）原样标在人员下面
    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            kind: Some(AdjustmentKind::TaxDifference),
            people: Some(&[first]),
            amount: Some(&plain(withheld_then + cents("100.00"))),
            category: Some(NoTaxCategory::RefundTax),
            reason: Some("测试：退多了"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_eq!(
        adjustments(&service, month).len(),
        1,
        "被拒了，没有多出来的一笔"
    );
    assert_eq!(adjust_audits(&service).len(), 1);
    let form = form_of(&page, cx);
    let rejected = state_form(&form, cx, |form, _| form.rejected().to_vec());
    assert_eq!(rejected.len(), 1, "{rejected:?}");
    assert!(rejected[0].1.contains("在系统里实际扣了"), "{rejected:?}");
    assert!(rejected[0].1.contains("最多还能退"), "{rejected:?}");
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(window.find("adjust-form").visible(), "对话框不关");
        assert_problem_under(window, "adjust-people-problem", "adjust-people", "退多了");
        let line = texts_in(window, ElementId::from(("adjust-people-rejected", 0usize))).join("");
        assert!(line.contains(&format_cents(withheld_then)), "{line}");
        assert!(line.contains("最多还能退"), "{line}");
    });

    // 退在上限之内：登记上了
    fill(
        window,
        &form,
        &FormFill {
            people: Some(&[first]),
            amount: Some("10.00"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);
    let rows = adjustments(&service, month);
    assert_eq!(rows.len(), 2);
    let refund = rows
        .iter()
        .find(|row| row.record.category == Some(NoTaxCategory::RefundTax))
        .expect("退还的那一笔");
    assert_eq!(refund.record.amount_cents, cents("10.00"));
    // 退还 10.00：R 又挪回来（两笔差额相抵），实发还是原样
    let refunded = line_of(&service, month, first);
    assert_eq!(cents_of(&refunded, tax), tax_before, "本身不计税");
    assert_eq!(
        cents_of(&refunded, pay_item::NET_PAY),
        net_before,
        "实发不变"
    );
    assert_eq!(shown_cents(&page, cx, first, tax), cents_of(&refunded, tax));
    let log = adjust_audits(&service);
    assert_eq!(log.len(), 2);
    assert!(log[0].summary.contains("税款差额"), "{}", log[0].summary);
}

// ---------------------------------------------------------------------------
// 多选框：事件和状态一致
// ---------------------------------------------------------------------------

/// 多选框真的点下拉里的行：每点一个人，"选中变了"的事件多一个；事件给出的清单和状态上读出来的一致，保存时从状态上现读
/// （脚上的"全选筛选出来的人"改了选中却不发事件，靠的正是这一条）；选了五个人框里也只有一行"已选 5 人：…"；
/// Esc 只关下拉、不关对话框；登记之后五个人各一条。
#[gpui_kit::test]
fn the_people_picker_reports_every_selected_person_however_many(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    fill_rules(&service);
    let month = first_month(&service);
    create_month(&service, month, tenth(month));
    pay_everyone(&service, month, 5);
    show_month(window, &page, month, cx);
    let people = paid(&service, month);
    assert!(people.len() >= 5, "场景本身：至少五个计发的人");
    let chosen: Vec<PayLineView> = people.into_iter().take(5).collect();
    let ids: Vec<EmployeeId> = chosen.iter().map(|line| line.employee_id).collect();
    let titles: Vec<String> = chosen
        .iter()
        .map(|line| person_title(&line.name, &line.employee_no, &line.department))
        .collect();

    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    // 点一下展开下拉
    click(window, "adjust-people", cx);
    assert_eq!(
        picker_expanded(window, &form, cx),
        Some(true),
        "点一下展开下拉"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 下拉底部脚上的两个文字按钮
        assert!(window.find("adjust-people-select-all").visible());
        assert!(window.find("adjust-people-clear").visible());
    });

    // 刚打开时光标在搜索框里：输一个工号，下拉筛得只剩那一个人
    let _unused = cx.update_window(window, |_, window, cx| {
        window.input(&chosen[4].employee_no, cx);
    });
    frame(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let shown = shown_titles(window, &titles);
        assert_eq!(shown, 1, "搜索框筛得动：只剩工号对得上的那一个");
    });
    // 脚上的"全选筛选出来的人"：只改状态、不发事件——保存时从状态上现读，靠的正是这一条
    click(window, "adjust-people-select-all", cx);
    assert_eq!(
        state_form(&form, cx, |form, cx| form.selected_people(cx)),
        ids[4..].to_vec(),
        "全选筛选出来的人之后只有筛出来的那一个"
    );
    assert!(
        state_form(&form, cx, |form, _| form.last_people_event().is_empty()),
        "全选不发事件"
    );
    // 脚上的"清空"：报一次"选中变了"
    click(window, "adjust-people-clear", cx);
    assert!(
        state_form(&form, cx, |form, cx| form.selected_people(cx).is_empty()),
        "清空之后一个人都没选"
    );
    assert!(
        state_form(&form, cx, |form, _| form.last_people_event().is_empty()),
        "清空报一次事件（清单是空的）"
    );

    // 搜索框清空（程序改值，和在框里删掉走的是同一个状态）：下拉又列出全部的人
    let _unused = cx.update_window(window, |_, window, cx| {
        form.update(cx, |form, cx| form.filter_people("", window, cx))
    });
    frame(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(shown_titles(window, &titles), 5, "搜索框清空之后五个人都在");
    });

    // 五个人逐个点：每点一个，事件报上来的清单多一个人；下拉不关
    for (ix, title) in titles.iter().enumerate() {
        click_item(window, title, cx);
        let event = state_form(&form, cx, |form, _| form.last_people_event().to_vec());
        assert_eq!(
            event.len(),
            ix + 1,
            "点第 {} 个之后事件报上来的人数",
            ix + 1
        );
        assert_eq!(
            picker_expanded(window, &form, cx),
            Some(true),
            "点一个人是勾上，下拉不关"
        );
    }
    // 事件给出的清单和状态上读出来的一致（先后各是各的，按名称比）
    let mut from_event = state_form(&form, cx, |form, _| form.last_people_event().to_vec());
    from_event.sort();
    let mut expected = titles.clone();
    expected.sort();
    assert_eq!(from_event, expected);
    assert_eq!(
        state_form(&form, cx, |form, cx| form.selected_people(cx)),
        ids,
        "选中的按选项的先后读出来"
    );

    // 框里一行"已选 5 人：…"
    let _unused = cx.update_window(window, |_, window, _cx| {
        let trigger = texts_in(window, "adjust-people").join("|");
        assert!(trigger.starts_with("已选 5 人："), "{trigger}");
        for title in &titles {
            assert!(trigger.contains(title.as_str()), "{trigger}");
        }
        // 控件统一高度：选了五个人也只有一行高
        let height = f32::from(window.find("adjust-people").bounds().size.height);
        assert_eq!(height, 36., "人员一栏只有一行高");
    });

    // Esc 只关下拉，不关对话框
    let _unused = cx.update_window(window, |_, window, cx| window.press("escape", cx));
    frame(window, cx);
    assert_eq!(
        picker_expanded(window, &form, cx),
        Some(false),
        "Esc 关掉下拉"
    );
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(window.find("adjust-form").visible(), "Esc 不关对话框");
    });

    // 填齐其余的，读表单：给谁登记是从状态上现读的
    fill(
        window,
        &form,
        &FormFill {
            amount: Some("80.00"),
            tax_method: Some(TaxMethod::None),
            category: Some(NoTaxCategory::Reissue),
            reason: Some("测试：每人一样的补贴"),
            ..FormFill::default()
        },
        cx,
    );
    let draft = state_form(&form, cx, |form, cx| form.read(cx).expect("填齐了"));
    assert_eq!(draft.employees, ids, "保存时从状态上现读");
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);

    let rows = adjustments(&service, month);
    assert_eq!(rows.len(), 5);
    for id in &ids {
        assert!(
            rows.iter()
                .any(|row| row.record.employee_id == *id
                    && row.record.amount_cents == cents("80.00")),
            "{id:?} 登记上了"
        );
    }
    assert_eq!(adjust_audits(&service).len(), 1);
}

// ---------------------------------------------------------------------------
// 修改
// ---------------------------------------------------------------------------

/// 清单里选中一笔点"修改…"：表单带着原值打开，人员锁定成这一笔的那一个人（多选框只读）；改了金额、勾上"计入应发工资"
/// 保存，还是原来那一条（编号不变，清单里不多出来），应发跟着变，操作日志多一条"修改"。
#[gpui_kit::test]
fn modifying_an_adjustment_keeps_its_owner_and_the_same_record(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let (origin, month) = two_months(window, &service, &page, cx);
    let origin_id = period_id_of(&service, origin);
    let first = paid(&service, month).remove(0).employee_id;
    let gross = pay_item::GROSS_PAY;

    // 先登记一笔并入当月的补发 1000.00（不勾"计入应发工资"）
    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            kind: Some(AdjustmentKind::BackPay),
            people: Some(&[first]),
            amount: Some("1000.00"),
            origin: Some(origin_id),
            reason: Some("测试：补发调薪的差额"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);
    let before = adjustments(&service, month);
    assert_eq!(before.len(), 1);
    let id = before[0].record.id;
    assert!(!before[0].record.in_gross);
    let gross_before = cents_of(&line_of(&service, month, first), gross);

    // 再开清单、选中这一行、点"修改…"
    let list = open_list(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        list.update(cx, |list, cx| list.select(0, cx));
        window.render_frame(cx);
    });
    click(window, "adjust-edit", cx);
    settle(window, &page, cx);
    let form = form_of(&page, cx);
    assert!(state_form(&form, cx, |form, _| form.is_editing()), "是修改");
    assert_eq!(
        state_form(&form, cx, |form, cx| form.selected_people(cx)),
        vec![first],
        "人员锁定成这一笔的那个人"
    );
    // 各项带着原值（金额是填的正数，读出来已经是带符号的数）
    let draft = state_form(&form, cx, |form, cx| {
        form.read(cx).expect("带着原值，查得过")
    });
    assert_eq!(draft.template.kind, AdjustmentKind::BackPay);
    assert_eq!(draft.template.amount_cents, cents("1000.00"));
    assert_eq!(draft.template.origin_period_id, Some(origin_id));
    assert_eq!(draft.template.reason, "测试：补发调薪的差额");
    assert!(!draft.template.in_gross);
    let trigger = state_form(&form, cx, |form, _| form.picker_trigger_id());
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find(trigger).disabled(),
            Some(true),
            "修改时人员只读"
        );
        assert_inside_window(window, &["adjust-form-cancel", "adjust-save"], "修改的表单");
    });

    // 改金额、勾上"计入应发工资"，保存
    fill(
        window,
        &form,
        &FormFill {
            amount: Some("800.00"),
            in_gross: Some(true),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);

    // 还是原来那一条
    let after = adjustments(&service, month);
    assert_eq!(after.len(), 1, "清单里不多出来");
    let record = &after[0].record;
    assert_eq!(record.id, id);
    assert_eq!(record.employee_id, first, "人不变");
    assert_eq!(record.kind, AdjustmentKind::BackPay);
    assert_eq!(record.amount_cents, cents("800.00"));
    assert_eq!(record.origin_period_id, Some(origin_id));
    assert_eq!(record.reason, "测试：补发调薪的差额");
    assert!(record.in_gross, "勾上了就计入应发");
    assert!(!record.voided);
    assert_eq!(
        cents_of(&line_of(&service, month, first), gross),
        gross_before.map(|gross| gross + cents("800.00")),
        "计入应发之后应发多了 800.00"
    );
    assert_eq!(
        shown_cents(&page, cx, first, gross),
        cents_of(&line_of(&service, month, first), gross)
    );
    // 操作日志：登记一条、修改一条（新的在前）
    let log = adjust_audits(&service);
    assert_eq!(log.len(), 2);
    assert!(log[0].summary.contains("修改"), "{}", log[0].summary);
    assert_eq!(log[0].entity_id, id.to_string());
    assert_eq!(notification_count(window, cx), 1);
}

// ---------------------------------------------------------------------------
// 补扣（修订版加的验收：交给服务层的是负数）
// ---------------------------------------------------------------------------

/// 从表单走"补扣 → 不计税 → 补扣欠扣"（实发为负的提示让人走的正是这条路），关联已封账的原月份，金额填 300.00：
/// 库里存的是 -300.00（负号由界面取），清单里画负数，实发少 300.00、个税不变。再"修改…"成 200.00：输入框里是绝对值，
/// 存回 -200.00，还是原来那一条。
#[gpui_kit::test]
fn a_back_deduct_is_handed_over_as_a_negative_number(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let (origin, month) = two_months(window, &service, &page, cx);
    let origin_id = period_id_of(&service, origin);
    let first = paid(&service, month).remove(0).employee_id;
    let tax = pay_item::INCOME_TAX;
    let net = pay_item::NET_PAY;
    let before = line_of(&service, month, first);
    let tax_before = cents_of(&before, tax);
    let net_before = cents_of(&before, net);

    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            kind: Some(AdjustmentKind::BackDeduct),
            people: Some(&[first]),
            amount: Some("300.00"),
            tax_method: Some(TaxMethod::None),
            category: Some(NoTaxCategory::Arrears),
            origin: Some(origin_id),
            reason: Some("测试：扣回多发的"),
            ..FormFill::default()
        },
        cx,
    );
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert_eq!(text_of(window, "adjust-amount-hint"), "补扣多少，填正数");
    });
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);

    // 库里是负数；不计税的两个勾选存 0
    let rows = adjustments(&service, month);
    assert_eq!(rows.len(), 1);
    let record = &rows[0].record;
    let id = record.id;
    assert_eq!(record.kind, AdjustmentKind::BackDeduct);
    assert_eq!(record.amount_cents, -cents("300.00"), "补扣的负号由界面取");
    assert_eq!(record.tax_method, TaxMethod::None);
    assert_eq!(record.category, Some(NoTaxCategory::Arrears));
    assert_eq!(record.origin_period_id, Some(origin_id));
    assert_eq!(record.reason, "测试：扣回多发的");
    assert!(!record.in_gross && !record.in_union_base);
    // 不计税：个税不变、实发少 300.00；页面显示的就是服务层重算之后的数
    let after = line_of(&service, month, first);
    assert_eq!(cents_of(&after, tax), tax_before, "不计税：R 不变");
    assert_eq!(
        cents_of(&after, net),
        net_before.map(|net| net - cents("300.00")),
        "实发少 300.00"
    );
    assert_eq!(shown_cents(&page, cx, first, tax), tax_before);
    assert_eq!(shown_cents(&page, cx, first, net), cents_of(&after, net));

    // 再开清单：这一行画的是负数
    let list = open_list(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let texts = row_texts(window, 0);
        assert!(texts.contains(&format_cents(-cents("300.00"))), "{texts:?}");
        assert!(texts.contains(&"补扣".to_string()), "{texts:?}");
        assert!(texts.contains(&"补扣欠扣".to_string()), "{texts:?}");
    });

    // 选中这一行，点"修改…"：输入框里是绝对值 300.00（表单里填的都是正数），不是 -300.00
    select_row(window, &list, 0, cx);
    click(window, "adjust-edit", cx);
    settle(window, &page, cx);
    let form = form_of(&page, cx);
    assert!(state_form(&form, cx, |form, _| form.is_editing()), "是修改");
    // 读表单查得过（输入框里要是 -300.00，会被"金额要大于 0"拦下），交出去的仍是带符号的 -300.00
    let draft = state_form(&form, cx, |form, cx| {
        form.read(cx).expect("带着原值，查得过")
    });
    assert_eq!(
        draft.template.amount_cents,
        -cents("300.00"),
        "读出来的还是带符号的数"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 输入框里画的是绝对值 300.00（表单里填的都是正数）
        assert_eq!(
            window.find("adjust-amount").value(),
            Some("300.00"),
            "输入框里的原文"
        );
    });

    // 改成 200.00：存回 -200.00，还是原来那一条
    fill(
        window,
        &form,
        &FormFill {
            amount: Some("200.00"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);
    let rows = adjustments(&service, month);
    assert_eq!(rows.len(), 1, "还是原来那一条");
    assert_eq!(rows[0].record.id, id);
    assert_eq!(rows[0].record.amount_cents, -cents("200.00"));
    assert_eq!(rows[0].record.kind, AdjustmentKind::BackDeduct);
    assert_eq!(
        cents_of(&line_of(&service, month, first), net),
        net_before.map(|net| net - cents("200.00"))
    );
    assert_eq!(cents_of(&line_of(&service, month, first), tax), tax_before);
    // 再打开"修改…"：输入框里是 200.00
    let list = open_list(window, &page, cx);
    select_row(window, &list, 0, cx);
    click(window, "adjust-edit", cx);
    settle(window, &page, cx);
    let form = form_of(&page, cx);
    let draft = state_form(&form, cx, |form, cx| {
        form.read(cx).expect("带着原值，查得过")
    });
    assert_eq!(draft.template.amount_cents, -cents("200.00"));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("adjust-amount").value(),
            Some("200.00"),
            "输入框里的原文"
        );
    });
    // 操作日志：登记一条、修改一条
    let log = adjust_audits(&service);
    assert_eq!(log.len(), 2);
    assert!(log[0].summary.contains("修改"), "{}", log[0].summary);
}

// ---------------------------------------------------------------------------
// "新增…"不受选中影响
// ---------------------------------------------------------------------------

/// 清单里选中一笔之后点"新增…"：打开的是空白的登记表单（不是修改），人员可以选、按钮是"登记"；选中的是已作废的一笔
/// （作废之后那一行仍是选中的）也一样，那一笔的"修改…"才是灰着的。
#[gpui_kit::test]
fn the_add_button_opens_a_blank_form_whatever_is_selected(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let first = paid(&service, month).remove(0).employee_id;

    // 先登记一笔
    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            people: Some(&[first]),
            amount: Some("100.00"),
            tax_method: Some(TaxMethod::None),
            category: Some(NoTaxCategory::Reissue),
            reason: Some("测试：先登记一笔"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);

    // 选中这一行再点"新增…"：是空白的登记表单
    let list = open_list(window, &page, cx);
    select_row(window, &list, 0, cx);
    assert!(
        state(&page, cx, |_, cx| list.read(cx).selected().is_some()),
        "场景本身：选中了一笔"
    );
    let form = open_form(window, &page, cx);
    assert_blank_form(window, &form, cx);

    // 作废这一笔：那一行还是选中的，"修改…"灰着；再点"新增…"还是空白的登记表单
    close_form(window, &page, cx);
    click(window, "adjust-void", cx);
    settle(window, &page, cx);
    let void_form = state(&page, cx, |page, _| {
        page.adjust_void_form().expect("作废的确认框开着").clone()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        void_form.update(cx, |form, cx| form.set_reason("测试：登记错了", window, cx))
    });
    click(window, "adjust-void-confirm", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    assert!(adjustments(&service, month)[0].record.voided, "作废了");
    assert!(
        state(&page, cx, |_, cx| list.read(cx).selected().is_some()),
        "作废之后那一行仍是选中的"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("adjust-edit").disabled(),
            Some(true),
            "已作废的不能修改"
        );
        assert_ne!(
            window.find("adjust-add").disabled(),
            Some(true),
            "新增…照样能点"
        );
    });
    let form = open_form(window, &page, cx);
    assert_blank_form(window, &form, cx);

    // 从这个空白的表单登记上新的一笔：原来那一笔不变
    fill(
        window,
        &form,
        &FormFill {
            people: Some(&[first]),
            amount: Some("50.00"),
            tax_method: Some(TaxMethod::None),
            category: Some(NoTaxCategory::Reissue),
            reason: Some("测试：再来一笔"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);
    let rows = adjustments(&service, month);
    assert_eq!(rows.len(), 2, "多了一笔，不是改了原来那一笔");
    assert_eq!(rows[0].record.amount_cents, cents("100.00"));
    assert!(rows[0].record.voided);
    assert_eq!(rows[1].record.amount_cents, cents("50.00"));
    assert!(!rows[1].record.voided);
}

/// 空白的登记表单：不是修改、人员可以选（没锁定）、一个人都没选、按钮文字是"登记"。
fn assert_blank_form(window: AnyWindowHandle, form: &Form, cx: &mut TestAppContext) {
    assert!(
        !state_form(form, cx, |form, _| form.is_editing()),
        "是新增，不是修改"
    );
    assert!(
        state_form(form, cx, |form, cx| form.selected_people(cx).is_empty()),
        "一个人都没选"
    );
    let trigger = state_form(form, cx, |form, _| form.picker_trigger_id());
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_ne!(
            window.find(trigger).disabled(),
            Some(true),
            "修改时才锁定人员"
        );
        assert_eq!(window.find("adjust-save").label(), Some("登记"), "按钮文字");
    });
}

// ---------------------------------------------------------------------------
// 作废
// ---------------------------------------------------------------------------

/// 作废要原因：原因空着点"确认作废"，就地写明、这一笔还在；填了原因才作废得上，操作日志里有一条（含原因、不写金额）；
/// 清单里这一笔变成"已作废"，修改、作废灰着；实发回到登记之前的数。
#[gpui_kit::test]
fn voiding_requires_a_reason_and_is_logged(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = ready_month(window, &service, &page, cx);
    let first = paid(&service, month).remove(0).employee_id;
    let net = pay_item::NET_PAY;
    let net_before = cents_of(&line_of(&service, month, first), net);

    // 先登记一笔不计税的一次性发放 120.00
    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            people: Some(&[first]),
            amount: Some("120.00"),
            tax_method: Some(TaxMethod::None),
            category: Some(NoTaxCategory::Reissue),
            reason: Some("测试：登记错了"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    assert_dialogs_closed(window, &page, cx);
    assert_eq!(
        cents_of(&line_of(&service, month, first), net),
        net_before.map(|net| net + cents("120.00"))
    );

    // 再开清单、选中这一行：修改、作废能点了
    let list = open_list(window, &page, cx);
    let ix = state(&page, cx, |_, cx| {
        list.read(cx).ix_of(first, AdjustmentKind::OneOff)
    })
    .expect("清单里有这一笔");
    let _unused = cx.update_window(window, |_, window, cx| {
        list.update(cx, |list, cx| list.select(ix, cx));
        window.render_frame(cx);
        assert_ne!(
            window.find("adjust-edit").disabled(),
            Some(true),
            "选中之后能修改"
        );
        assert_ne!(
            window.find("adjust-void").disabled(),
            Some(true),
            "选中之后能作废"
        );
    });

    // 作废：确认框带着红色警示；原因空着不行
    click(window, "adjust-void", cx);
    settle(window, &page, cx);
    let void_form = state(&page, cx, |page, _| {
        page.adjust_void_form().expect("作废的确认框开着").clone()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("confirm-warning").visible(), "最上面有红色警示");
        assert_inside_window(
            window,
            &["adjust-void-confirm", "dialog-cancel"],
            "作废的确认框",
        );
        assert!(window.find("reason-form").visible());
    });
    let impact = cx.update(|cx| void_form.read(cx).impact());
    assert_eq!(impact.len(), 3);
    assert!(
        impact[0].starts_with("作废后") && impact[0].contains("这一笔一次性发放"),
        "{impact:?}"
    );
    click(window, "adjust-void-confirm", cx);
    settle(window, &page, cx);
    // 现成表单的出错说明不登记文字：画在输入框下面由位置核对，那一句从表单的状态上读
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert_problem_under(window, "reason-text-problem", "reason-text", "没填原因");
    });
    assert_eq!(
        cx.update(|cx| void_form.read(cx).problem()),
        Some("请填写作废的原因，原因会记进操作日志".to_string())
    );
    assert!(
        !adjustments(&service, month)[0].record.voided,
        "原因空着作废不了"
    );
    assert!(void_audits(&service).is_empty());

    // 填了原因
    let _unused = cx.update_window(window, |_, window, cx| {
        void_form.update(cx, |form, cx| form.set_reason("测试：登记错了", window, cx))
    });
    click(window, "adjust-void-confirm", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);

    let rows = adjustments(&service, month);
    assert_eq!(rows.len(), 1, "只标作废、不删除");
    assert!(rows[0].record.voided);
    assert_eq!(rows[0].record.amount_cents, cents("120.00"), "记录原样留着");
    // 操作日志：一条，含原因，不写金额
    let log = void_audits(&service);
    assert_eq!(log.len(), 1);
    let summary = &log[0].summary;
    assert!(summary.contains("作废"), "{summary}");
    assert!(summary.contains("原因：测试：登记错了"), "{summary}");
    assert!(!summary.contains("120.00"), "日志不写金额：{summary}");
    assert_eq!(adjust_audits(&service).len(), 1, "登记的那一条还在");

    // 清单里这一笔是"已作废"，修改、作废灰着；实发回到原样
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let texts = row_texts(window, ix);
        assert!(texts.contains(&"已作废".to_string()), "{texts:?}");
        assert_eq!(
            window.find("adjust-edit").disabled(),
            Some(true),
            "作废过的不能再改"
        );
        assert_eq!(
            window.find("adjust-void").disabled(),
            Some(true),
            "不能再作废"
        );
    });
    assert_eq!(
        cents_of(&line_of(&service, month, first), net),
        net_before,
        "作废之后实发按去掉这一笔重算"
    );
    assert_eq!(shown_cents(&page, cx, first, net), net_before);
    assert_eq!(notification_count(window, cx), 1);
}

// ---------------------------------------------------------------------------
// 无障碍：几层对话框叠着画，编号不能重复（界面分册 6.1）
// ---------------------------------------------------------------------------

/// 清单（空着、有记录）、再叠登记的表单（每栏都有出错说明的样子、被拒的那一块、人员多选框**展开着**的那一帧）、
/// 再叠作废的确认框。两三层界面一起画时编号重复才会暴露。
#[gpui_kit::test]
fn the_adjustment_dialogs_keep_accessibility_ids_unique(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    draw(window, cx);

    let (origin, month) = two_months(window, &service, &page, cx);
    let people = paid(&service, month);
    let (first, second) = (people[0].employee_id, people[1].employee_id);
    let pair = [first, second];

    // 清单（空着）
    let _list = open_list(window, &page, cx);
    draw(window, cx);

    // 表单：什么都不填点登记，各栏的说明都画出来；再换成税款差额、补发出错的样子
    let form = open_form(window, &page, cx);
    save(window, &page, cx);
    draw(window, cx);
    fill(
        window,
        &form,
        &FormFill {
            kind: Some(AdjustmentKind::TaxDifference),
            people: Some(&pair),
            amount: Some("10.00"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    draw(window, cx);
    fill(
        window,
        &form,
        &FormFill {
            kind: Some(AdjustmentKind::BackPay),
            amount: Some("abc"),
            origin: Some(period_id_of(&service, origin)),
            reason: Some("测试：叠画"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    draw(window, cx);

    // 被拒的那一块：第二个人经服务层关掉计发之后整批被拒
    let other = off_code(&service);
    service
        .set_included(month, second, false, &other, "")
        .expect("关掉计发");
    fill(
        window,
        &form,
        &FormFill {
            kind: Some(AdjustmentKind::OneOff),
            amount: Some("10.00"),
            tax_method: Some(TaxMethod::None),
            category: Some(NoTaxCategory::Reissue),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    draw(window, cx);
    assert_eq!(
        state_form(&form, cx, |form, _| form.rejected().len()),
        1,
        "场景本身：第二个人被拒了"
    );

    // 人员多选框展开着的那一帧（点开、勾一个、再关掉）
    click(window, "adjust-people", cx);
    draw(window, cx);
    let title = person_title(
        &people[0].name,
        &people[0].employee_no,
        &people[0].department,
    );
    click_item(window, &title, cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| window.press("escape", cx));
    draw(window, cx);
    close_form(window, &page, cx);
    draw(window, cx);

    // 清单里有记录，选中一笔，再叠作废的确认框（取消）
    let template = AdjustmentTemplate {
        kind: AdjustmentKind::OneOff,
        amount_cents: cents("120.00"),
        tax_method: TaxMethod::None,
        category: Some(NoTaxCategory::Reissue),
        in_gross: false,
        in_union_base: false,
        reason: String::from("测试：叠画"),
        origin_period_id: None,
    };
    service
        .save_adjustments(month, &template, &[first])
        .expect("经服务层登记一笔");
    touch_hub(&shell, cx);
    settle(window, &page, cx);
    let list = state(&page, cx, |page, _| {
        page.adjust_list_form().expect("清单还开着").clone()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        list.update(cx, |list, cx| list.select(0, cx));
        window.render_frame(cx);
    });
    draw(window, cx);
    click(window, "adjust-void", cx);
    settle(window, &page, cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("confirm-warning").visible());
    });
    click(window, "dialog-cancel", cx);
    wait_dialog_gone(window, cx);
    draw(window, cx);

    // 关掉清单
    click(window, "dialog-close", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    draw(window, cx);
}
