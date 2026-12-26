//! WP41 的验收：封账演练的界面版（二期方案第 8 章；交付分册 5.3 的九个动作；界面分册 6.2 的 `tests/pay_flow.rs`）。
//!
//! 每个用例在自己的临时目录里建一个**空库**（`common::empty_service`，只有预置字典）并登记演练用的三个新员工，
//! 月份、薪酬标准、工资规则，以及演练里"不在页面上踩"的准备步骤（建月份、算、给其余的人录扣缴端税额）都由
//! 用例自己经服务层的公开方法造。不用示例库，是因为示例库从 WP39 起自带薪酬标准、扣除记录和两个工资月份：
//! 演练的人得是没有这些历史的新员工，断言里的数才干净；示例那个编辑中的月份还会按封账的先后顺序拦住场景月份。
//! 演练的九个动作本体从页面上做——税额核对对话框里的手工录入和"按扣缴端的数改 R"、
//! 个税资料页的新增扣除记录（追溯提示的横幅）、工资表页的"计算"、实发为负的处理说明对话框、封账确认框、
//! 一次性发放与补差对话框、复算核对按钮。登记的金额和原因都是编造的；人数、金额、月份都不写死在断言里，
//! 一律拿服务层 `tax_check` / `payroll` / `adjustments` 给的数来比。
//!
//! 界面上"画出来了什么"：各页自己画的文字（核对表的汇总行、封账确认框的人数句、追溯提示横幅、横幅上的差异数）
//! 用带编号的元素读（`gpui_kit::base::test_support::texts`）；现成组件画的（通知条、确认框里的话）读不到，
//! 只能数条数；行的红色底、标黄的底色无头测试看不到，要靠真实窗口截图核对。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，所以"触发"和"断言"分成两次
//! 窗口操作；"往输入框打字"和"点保存"也分开；关掉的对话框走完退场动画之前还画在窗口里，马上再开一个会出现
//! 两份同样的编号；通知条压得住标题行右边的按钮，登记成功之后马上再点"新增…"要先等通知过去。

#![cfg(windows)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, TestAppContext};
use hr_app::pay::tax_check::AgentTaxSource;
use hr_app::pay::tax_data::{FIELD_AMOUNT, FIELD_KIND, FIELD_START_MONTH, TRACEBACK_HINT};
use hr_app::pay::view::{EntryChange, EntrySource, PayLineView, TaxCheckView};
use hr_app::{AppError, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, EmployeeId};
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, NoTaxCategory, PayMonth, PayPeriodId, PeriodStatus, TaxMethod,
};
use hr_domain::pay_rule;
use hr_ui::editable_grid::cell_input_id;
use hr_ui::pages::pay::adjustment::{AdjustForm, AdjustListForm, FormFill};
use hr_ui::pages::pay::payroll::PayrollPage;
use hr_ui::pages::pay::tax_check::AgentTaxForm;
use hr_ui::{AppShell, Page};

use common::{empty_service, open_shell_with};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_flow_";

/// 等动画走完的时间：内容区的滚动、对话框的退场（同一期 `tests/pay_closing_ui.rs` 拨 600 毫秒的做法）。
const SCROLL_SETTLE: Duration = Duration::from_millis(600);

type Opened = (
    AnyWindowHandle,
    Arc<HrService>,
    gpui_kit::Entity<AppShell>,
    gpui_kit::Entity<PayrollPage>,
);

type PayPage = gpui_kit::Entity<PayrollPage>;

// ---------------------------------------------------------------------------
// 通用的小工具（写法同 `tests/pay_closing_ui.rs`、`tests/pay_tax_check_ui.rs`）
// ---------------------------------------------------------------------------

/// 用空库打开外壳（先登记演练用的三个人，见 [`drill_employees`]），切到工资表页。服务的句柄从外壳上拿
/// （和外壳用的是同一个服务）。
fn open_payroll(cx: &mut TestAppContext) -> Opened {
    cx.update(hr_ui::init);
    let service = empty_service(PREFIX);
    drill_employees(&service);
    let (window, shell) = open_shell_with(service, cx);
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

/// 登记演练用的三个在岗的新员工"测试甲 / 乙 / 丙"：工号、姓名、身份证号全部编造，身份证号用不存在的地址码
/// `000000`（`hr_app::sample::sample_id_number`）。空库里没有单位和部门，先各建一个。
fn drill_employees(service: &HrService) {
    let mut unit = hr_domain::model::Unit {
        id: hr_domain::model::UnitId(0),
        code: "TYL".to_string(),
        name: "演练测试单位".to_string(),
        short_name: "演练测试".to_string(),
        sort_order: 0,
        status: hr_domain::model::ItemStatus::Active,
    };
    service.save_unit(&mut unit).expect("建单位");
    let mut department = hr_domain::model::Department {
        id: hr_domain::model::DepartmentId(0),
        unit_id: unit.id,
        parent_id: None,
        code: "TYL01".to_string(),
        name: "演练测试部".to_string(),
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
    let entry = hr_domain::dates::parse_day("2020-01-06", "date").expect("日期有效");
    for (index, name) in ["测试甲", "测试乙", "测试丙"].into_iter().enumerate() {
        let mut employee = hr_domain::model::Employee::new(hr_domain::model::EmployeeInput {
            employee_no: format!("E3099{:04}", index + 1),
            name: name.to_string(),
            id_number: hr_app::sample::sample_id_number(
                "1990-01-01",
                "male",
                11 + index as u32 * 2,
            ),
            company_entry_date: Some(entry),
            first_entry_date: Some(entry),
            department_id: Some(department.id),
            category_code: Some(category.clone()),
            employment_status: codes::status::ON_DUTY.to_string(),
            address: "某市某区示例路 1 号".to_string(),
            emergency_contact_name: "李某某".to_string(),
            emergency_contact_relationship: Some("spouse".to_string()),
            emergency_contact_phone: format!("138{:08}", index + 1),
            ..hr_domain::model::EmployeeInput::default()
        });
        service
            .save_employee(&mut employee)
            .expect("登记演练用的员工");
    }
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

/// 在窗口里做事（同 `tests/pay_editing.rs` 的 `in_window`）。
fn in_window<R>(
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    work: impl FnOnce(&mut gpui_kit::Window, &mut App) -> R,
) -> R {
    let mut result = None;
    let _unused = cx.update_window(window, |_, window, cx| {
        result = Some(work(window, cx));
    });
    result.expect("窗口还在")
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

/// 切到另一个页面（左侧菜单走的同一个方法），等各页面把后台的事做完。
fn navigate(
    window: AnyWindowHandle,
    shell: &gpui_kit::Entity<AppShell>,
    to: Page,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(to, cx));
        window.render_frame(cx);
    });
    cx.executor().run_until_parked();
    frame(window, cx);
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

/// 某个编号的元素里画出来的文字（按画的先后，不管此刻在不在可见范围里）。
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
    let mut standard = hr_domain::pay_model::SalaryStandard {
        id: hr_domain::pay_model::SalaryStandardId(0),
        employee_id: employee,
        method: hr_domain::pay_model::PayMethod::Annual,
        effective_from: YearMonth::parse("2020-01").expect("生效月份"),
        effective_to: None,
        amount_cents: cents,
        source: hr_domain::pay_model::StandardSource::Manual,
        note: String::from("测试：编造的标准"),
        voided: false,
    };
    service
        .save_salary_standard(&mut standard)
        .expect("保存薪酬标准");
}

/// 让这个月"算过、每个计发的人都有数"：给名单里前三个计发的人登记年薪制的薪酬标准（编造的数；工资规则要先用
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

/// 这个月名单里前三个计发的人（演练的三个人，服务层给的，顺序同工资表的行）。
fn drill_people(service: &HrService, month: PayMonth) -> Vec<PayLineView> {
    let people: Vec<PayLineView> = service
        .payroll(month)
        .expect("这个月的工资表")
        .lines
        .into_iter()
        .filter(|line| line.included)
        .take(3)
        .collect();
    assert_eq!(people.len(), 3, "场景本身：有三个计发的人");
    people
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

/// 服务层此刻给的核对数据。
fn tax_check(service: &HrService, month: PayMonth) -> TaxCheckView {
    service.tax_check(month).expect("取税额核对的数据")
}

/// 这个人在核对数据里的那一行。
fn check_row_of(view: &TaxCheckView, employee: EmployeeId) -> hr_app::pay::view::TaxCheckRow {
    view.rows
        .iter()
        .find(|row| row.employee_id == employee)
        .unwrap_or_else(|| panic!("核对表里没有员工编号 {}", employee.0))
        .clone()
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

/// 某个月的税款所属期。
fn tax_period_of(service: &HrService, month: PayMonth) -> hr_domain::pay_model::TaxPeriod {
    service
        .payroll(month)
        .expect("这个月的工资表")
        .period
        .tax_period
}

/// 等关掉的对话框走完退场动画：动画没走完它还画在窗口里，这时再开一个同类对话框，同一个编号会出现两份。
fn wait_dialog_gone(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.executor().advance_clock(SCROLL_SETTLE);
    for _ in 0..3 {
        frame(window, cx);
    }
}

/// 此刻挂在窗口上的通知条数。通知的文字读不到，只能数条数。
fn notification_count(window: AnyWindowHandle, cx: &mut TestAppContext) -> usize {
    cx.update_window(window, |_, window, cx| window.notifications(cx).len())
        .expect("窗口还在")
}

/// 等通知条自己消失。通知条画在窗口右上角，压得住宽对话框标题行右边的按钮（"新增…"就在那里）。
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

// ---------------------------------------------------------------------------
// 税额核对专用的小工具（同 `tests/pay_tax_check_ui.rs`）
// ---------------------------------------------------------------------------

/// 从标题行点"税额核对…"打开核对表。
fn open_check(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    click(window, "payroll-tax-check", cx);
    settle(window, page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "核对表开着");
        assert!(window.find("taxcheck-form").visible(), "核对表画出来");
    });
}

/// 点核对表的"关闭"，等它走完退场动画。
fn close_check_dialog(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    click(window, "dialog-close", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "\"关闭\"关掉核对表");
        assert!(page.read(cx).tax_check_form().is_none(), "页面不再记着它");
    });
    wait_dialog_gone(window, cx);
}

/// 页面此刻记着的核对数据。
fn tax_check_view(page: &PayPage, cx: &mut TestAppContext) -> TaxCheckView {
    state(page, cx, |page, cx| {
        page.tax_check_form()
            .expect("核对表开着")
            .read(cx)
            .view()
            .clone()
    })
}

/// 这个人此刻在核对表里排第几行（勾了"只看有差异的行"时只有有差异的行）。
fn shown_ix(view: &TaxCheckView, only_diff: bool, employee: EmployeeId) -> usize {
    view.rows
        .iter()
        .filter(|row| !only_diff || row.diff_cents.is_some_and(|cents| cents != 0))
        .position(|row| row.employee_id == employee)
        .expect("这个人在核对表里")
}

/// 勾上核对表里的一行：点那一行最左边的勾选框。`ix` 是这一行此刻在表里的行号。
fn click_tick(window: AnyWindowHandle, page: &PayPage, ix: usize, cx: &mut TestAppContext) {
    click(window, ElementId::from(("taxcheck-tick", ix)), cx);
    settle(window, page, cx);
}

/// 点一个要先确认的按钮（"按扣缴端的数改 R…"），确认框弹出来：最上面是红色警示。
fn ask(window: AnyWindowHandle, page: &PayPage, id: &'static str, cx: &mut TestAppContext) {
    click(window, id, cx);
    settle(window, page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("confirm-warning").visible(),
            "{id}：最上面是红色警示"
        );
        assert!(window.find("ok").visible() && window.find("cancel").visible());
    });
}

/// 点确认框的确认键，把（后台的）事跑完，等确认框走完退场动画。
fn confirm(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    click(window, "ok", cx);
    settle(window, page, cx);
    wait_dialog_gone(window, cx);
}

/// 此刻开着的税额手工录入对话框。
fn entry_form(page: &PayPage, cx: &mut TestAppContext) -> gpui_kit::Entity<AgentTaxForm> {
    state(page, cx, |page, _| {
        page.agent_tax_form().expect("手工录入的对话框开着").clone()
    })
}

/// 点核对表的"手工录入…"，叠着打开录入的对话框。
fn open_entry(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    click(window, "taxcheck-enter", cx);
    settle(window, page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("agenttax-form").visible(),
            "手工录入的对话框开着"
        );
    });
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

/// 点录入对话框的"保存"，等后台跑完；核对表还开着。
fn save_entry(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    click(window, "agenttax-save-close", cx);
    settle(window, page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(page.read(cx).agent_tax_form().is_none(), "录入的对话框关掉");
        assert!(window.has_active_dialog(cx), "核对表还开着");
    });
    wait_dialog_gone(window, cx);
}

/// 金额写成输入框里认得的写法（不带千分位）。
fn plain(cents: i64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

// ---------------------------------------------------------------------------
// 一次性发放与补差专用的小工具（同 `tests/pay_adjustment_ui.rs`）
// ---------------------------------------------------------------------------

/// 点工具行的"一次性发放…"，打开这个月的清单（先等通知过去，别让它压住按钮）。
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
    });
    list
}

/// 点清单的"新增…"，叠着打开登记的表单。
fn open_form(
    window: AnyWindowHandle,
    page: &PayPage,
    cx: &mut TestAppContext,
) -> gpui_kit::Entity<AdjustForm> {
    wait_toasts_gone(window, cx);
    click(window, "adjust-add", cx);
    settle(window, page, cx);
    let form = state(page, cx, |page, _| {
        page.adjust_form().expect("登记的表单开着").clone()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("adjust-form").visible(), "登记的表单画出来了");
    });
    form
}

/// 往表单里填内容（程序填值）。
fn fill(
    window: AnyWindowHandle,
    form: &gpui_kit::Entity<AdjustForm>,
    fill: &FormFill<'_>,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        form.update(cx, |form, cx| form.fill(fill, window, cx))
    });
    frame(window, cx);
}

/// 点"登记"，把后台的事跑完，断言表单和清单都关掉了（登记成功）。
fn save(window: AnyWindowHandle, page: &PayPage, cx: &mut TestAppContext) {
    click(window, "adjust-save", cx);
    settle(window, page, cx);
    wait_dialog_gone(window, cx);
    assert!(
        state(page, cx, |page, _| {
            page.adjust_form().is_none() && page.adjust_list_form().is_none()
        }),
        "登记成之后表单和清单都关掉了"
    );
}

// ---------------------------------------------------------------------------
// 场景准备
// ---------------------------------------------------------------------------

/// 准备"上月已封账、本月编辑中"的两个月（演练主体在编辑中的那个月做）。
/// 返回（上月, 本月, 本月的前三个计发的人）。
fn prepare_two_months(
    service: &HrService,
    page: &PayPage,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> (PayMonth, PayMonth, Vec<PayLineView>) {
    fill_rules(service);
    let last = first_month(service);
    let this = last.next().expect("下一个月");
    create_month(service, last, tenth(last));
    calculate_everyone(service, last);
    enter_system_numbers(service, last);
    service
        .close_period(last, tenth(last), "")
        .expect("封账上月");
    create_month(service, this, tenth(this));
    calculate_everyone(service, this);
    show_month(window, page, this, cx);
    let people = drill_people(service, this);
    (last, this, people)
}

// ---------------------------------------------------------------------------
// 用例一：录入税额 → 补扣除、重算 → 改 R → 实发为负 → 封账 → 封账后被拦
// ---------------------------------------------------------------------------

/// 封账演练的前半条（交付分册 5.3 的 ①②③⑧④⑤）：在税额核对里录入扣缴端算出的税额（差 12.00）、到个税资料页
/// 补录一条扣除记录、回工资表页点"计算"让差额归零；再造一处改不掉的差异、按扣缴端的数改 R；给一个人填大额
/// 考勤扣款造出实发为负的行（横幅、去处理的对话框里填说明）；然后封账（确认框并排本月和上个月），封账之后
/// 页面只读、改这个月的所有入口都被拦住并说明原因。每一步都断言页面状态、横幅和操作日志。
#[gpui_kit::test]
fn the_closing_drill_closes_the_month(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let (_last, this, people) = prepare_two_months(&service, &page, window, cx);
    let [jia, yi, bing] = [people[0].clone(), people[1].clone(), people[2].clone()];
    let tax = pay_item::INCOME_TAX;
    let system_of_jia = cents_of(&line_of(&service, this, jia.employee_id), tax).expect("系统数");
    let gross_of_jia = cents_of(
        &line_of(&service, this, jia.employee_id),
        pay_item::GROSS_PAY,
    )
    .expect("应发");
    let jia_net_before =
        cents_of(&line_of(&service, this, jia.employee_id), pay_item::NET_PAY).expect("实发");
    let yi_net_before =
        cents_of(&line_of(&service, this, yi.employee_id), pay_item::NET_PAY).expect("实发");
    let entered_before = audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD).len();

    // ---------- ① 录入扣缴端算出的税额：甲录成系统数 − 12.00 ----------
    open_check(window, &page, cx);
    open_entry(window, &page, cx);
    fill_entry(
        window,
        &entry_form(&page, cx),
        jia.employee_id,
        &plain(system_of_jia - 1_200),
        cx,
    );
    save_entry(window, &page, cx);
    // 核对表没重开，已经是新的数：三项都在，汇总行说还有 1 处差异没处理
    let view = tax_check_view(&page, cx);
    let row = check_row_of(&view, jia.employee_id);
    assert_eq!(row.system_cents, Some(system_of_jia), "系统数");
    assert_eq!(row.agent_cents, Some(system_of_jia - 1_200), "扣缴端数");
    assert_eq!(row.diff_cents, Some(-1_200), "差额 = 扣缴端数 − 生效的 R");
    assert_eq!(view.unresolved, 1, "还有 1 处差异没处理");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let summary = text_of(window, "taxcheck-summary");
        assert!(summary.contains("还有 1 处差异没处理"), "{summary}");
    });
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        "税额核对：还有 1 处差异没处理。"
    );
    let entered = audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD);
    assert_eq!(entered.len(), entered_before + 1);
    assert_eq!(
        entered[0].summary,
        format!("录入 {} 的扣缴端税额：1 人（手工录入）", this.display())
    );

    // ---------- ② 有差异的行先补录扣除、重算 ----------
    // 到个税资料页给甲新增一条继续教育 400.00/月，起始月 = 本月的税款所属期（还在编辑中，没有追溯提示）
    close_check_dialog(window, &page, cx);
    navigate(window, &shell, Page::TaxData, cx);
    let tax_data = cx.update(|cx| shell.read(cx).pages().tax_data.clone());
    click(window, "tax-add", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "新增扣除记录的对话框开着");
        assert!(
            tax_data.read(cx).hints().is_empty(),
            "起始月不在已封账的期，还没有追溯提示"
        );
    });
    let start = tax_period_of(&service, this);
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = tax_data.read(cx).form().expect("对话框开着").clone();
        form.update(cx, |form, cx| {
            form.select_employee(jia.employee_id, window, cx);
            form.fill(FIELD_KIND, "continuing_education", window, cx);
            form.fill(FIELD_AMOUNT, "400.00", window, cx);
            form.fill(FIELD_START_MONTH, &start.display(), window, cx);
        });
    });
    click(window, "tax-save", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "保存成功之后对话框关掉");
    });
    let deductions = service
        .tax_deductions(Some(jia.employee_id))
        .expect("读扣除记录");
    assert_eq!(deductions.len(), 1, "扣除记录登记上了");
    assert_eq!(deductions[0].record.start_month, start);
    let registered = audits(
        &service,
        codes::audit::REGISTER,
        codes::entity::TAX_DEDUCTION,
    );
    assert_eq!(registered.len(), 1);
    assert!(
        registered[0].summary.contains(&jia.name),
        "日志里带着姓名：{}",
        registered[0].summary
    );

    // 回工资表页：横幅提示要重算，点"计算"；重算后甲的系统数变成扣缴端的数，差额归零
    navigate(window, &shell, Page::Payroll, cx);
    settle(window, &page, cx);
    assert_eq!(
        banner(&page, "payroll-banner-recalc", cx),
        "薪酬标准、扣除记录或参数改过了，表里的结果不是最新的。点「计算」重算。",
    );
    let calculations_before =
        audits(&service, codes::audit::CALCULATE, codes::entity::PAY_PERIOD).len();
    click(window, "payroll-calculate", cx);
    settle(window, &page, cx);
    let view = tax_check(&service, this);
    let row = check_row_of(&view, jia.employee_id);
    assert_eq!(
        row.system_cents,
        Some(system_of_jia - 1_200),
        "重算后系统数和扣缴端的数一致"
    );
    assert_eq!(row.agent_cents, Some(system_of_jia - 1_200));
    assert_eq!(row.diff_cents, Some(0), "差额 0.00");
    assert_eq!(view.unresolved, 0, "还有 0 处差异没处理");
    // 差异都处理完了，横幅改说录入的进度（乙、丙还没录）
    let entered = view
        .rows
        .iter()
        .filter(|row| row.agent_cents.is_some())
        .count();
    assert_eq!(
        banner(&page, "payroll-banner-tax-check", cx),
        format!(
            "税额核对：已录入 {entered} 人，还有 {} 人没有录入扣缴端税额。",
            view.rows.len() - entered
        )
    );
    let jia_line = line_of(&service, this, jia.employee_id);
    assert_eq!(
        cents_of(&jia_line, pay_item::GROSS_PAY),
        Some(gross_of_jia),
        "应发工资 J 没变"
    );
    assert_eq!(
        cents_of(&jia_line, pay_item::NET_PAY),
        Some(jia_net_before + 1_200),
        "税少了 12.00，实发 V 多 12.00"
    );
    assert_eq!(
        audits(&service, codes::audit::CALCULATE, codes::entity::PAY_PERIOD).len(),
        calculations_before + 1,
        "日志里多了\"计算\"一条"
    );

    // ---------- ③ 仍有差异的，按扣缴端的数改 R ----------
    // 乙的扣缴端数录成系统数 + 0.50（补录输入抹不掉），核对表里勾上他、按扣缴端的数改 R
    let system_of_yi = cents_of(&line_of(&service, this, yi.employee_id), tax).expect("系统数");
    open_check(window, &page, cx);
    open_entry(window, &page, cx);
    fill_entry(
        window,
        &entry_form(&page, cx),
        yi.employee_id,
        &plain(system_of_yi + 50),
        cx,
    );
    save_entry(window, &page, cx);
    let (view, only_diff) = state(&page, cx, |page, cx| {
        let form = page.tax_check_form().expect("核对表开着").read(cx);
        (form.view().clone(), form.only_diff())
    });
    let yi_ix = shown_ix(&view, only_diff, yi.employee_id);
    click_tick(window, &page, yi_ix, cx);
    ask(window, &page, "taxcheck-apply", cx);
    confirm(window, &page, cx);
    // 生效的 R 是扣缴端的数、系统数留着、那一格记成改过的；实发少 0.50
    let row = check_row_of(&tax_check(&service, this), yi.employee_id);
    assert!(row.overridden, "格角上有记号");
    assert_eq!(row.stored_cents, Some(system_of_yi + 50), "R 是扣缴端的数");
    assert_eq!(row.system_cents, Some(system_of_yi), "系统数留着");
    assert_eq!(row.diff_cents, Some(0));
    assert_eq!(
        cents_of(&line_of(&service, this, yi.employee_id), pay_item::NET_PAY),
        Some(yi_net_before - 50),
        "V 少 0.50"
    );
    let applied = audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY);
    assert_eq!(applied.len(), 1);
    assert_eq!(
        applied[0].summary,
        format!(
            "{} 按扣缴端的数修改了 1 人的代扣个人所得税（{}）",
            this.display(),
            yi.name
        )
    );
    close_check_dialog(window, &page, cx);

    // ---------- ⑧ 实发为负的行被标红、不处理就不能封账 ----------
    // 给丙填一笔很大的考勤扣款：实发为负。改手工项自动重算，把丙的系统数补录成扣缴端数，
    // 之后拦住封账的就只剩这一条
    manual_item(
        &service,
        this,
        bing.employee_id,
        pay_item::ATTENDANCE_DEDUCTION,
        "99999.00",
    );
    let bing_system = check_row_of(&tax_check(&service, this), bing.employee_id)
        .system_cents
        .expect("丙算出来了");
    service
        .set_agent_tax(
            this,
            &[(bing.employee_id, bing_system)],
            AgentTaxSource::Typed,
        )
        .expect("录入丙的扣缴端税额");
    sync_page(window, &shell, &page, cx);
    let bing_net = cents_of(
        &line_of(&service, this, bing.employee_id),
        pay_item::NET_PAY,
    )
    .expect("实发");
    assert!(bing_net < 0, "场景本身：丙的实发为负（{bing_net} 分）");
    assert_eq!(
        banner(&page, "payroll-banner-negative", cx),
        "有 1 行实发为负还没写处理说明，处理之前不能封账。",
        "实发为负的横幅画出来（行的红底要靠真实窗口截图核对）"
    );
    // 不处理直接点"封账…"：被拦住，原因里有一条他的
    click(window, "payroll-close", cx);
    settle(window, &page, cx);
    let check = service.close_check(this).expect("封账前的检查");
    assert_eq!(check.blockers.len(), 1, "{:?}", check.blockers);
    assert!(
        check.blockers[0].message.contains(&format!(
            "{}（{}）的实发工资为负",
            bing.name, bing.employee_no
        )),
        "{}",
        check.blockers[0].message
    );
    click(window, "dialog-cancel", cx);
    wait_dialog_gone(window, cx);
    // 去处理的对话框：表格第 0 行是他；说明空着保存不了，写上处理说明保存
    expand_notices(window, &page, cx);
    click(window, "payroll-negative-open", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "去处理的对话框开着");
        assert!(window.find("negative-table").visible());
        window
            .within("negative-table")
            .find(ElementId::from(("row", 0usize)));
    });
    let note = "本月考勤补缴，差额记欠扣下月补（示例）";
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).negative_form().expect("对话框开着").clone();
        form.update(cx, |form, cx| form.set_note(note, window, cx));
    });
    click(window, "negative-save", cx);
    settle(window, &page, cx);
    // 说明写进去了：横幅消失（对话框还开着）
    let banners = state(&page, cx, |page, _| page.banner_texts());
    assert!(
        !banners
            .iter()
            .any(|(id, _)| *id == "payroll-banner-negative"),
        "写了处理说明之后实发为负的横幅消失：{banners:?}"
    );
    assert_eq!(
        service
            .close_check(this)
            .expect("还没封账，检查拿得到")
            .negative_rows
            .into_iter()
            .find(|row| row.employee == bing.employee_id)
            .expect("丙的行还在清单里")
            .negative_note,
        note,
        "处理说明存进名单行"
    );
    click(window, "dialog-close", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);

    // ---------- ④ 封账 ----------
    click(window, "payroll-close", cx);
    settle(window, &page, cx);
    // 核对做完：本月和上个月并排，人数一句分开写名单和计发；个税、实发两行标黄
    let check = service.close_check(this).expect("封账前的检查");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "封账确认框开着");
        assert!(
            window.try_find("close-blockers").is_none(),
            "没有拦住的原因了"
        );
        let facts = texts_in(window, "close-facts").join("");
        let previous = check.previous.as_ref().expect("有上个月");
        assert!(
            facts.contains(&format!(
                "本月：名单 {} 人，其中计发 {} 人",
                check.this_month.member_count, check.this_month.included_count
            )),
            "{facts}"
        );
        assert!(
            facts.contains(&format!(
                "上个月：名单 {} 人，其中计发 {} 人",
                previous.member_count, previous.included_count
            )),
            "{facts}"
        );
        for code in [tax, pay_item::NET_PAY] {
            assert!(
                window
                    .try_find(ElementId::from(format!("close-total-{code}-notable")))
                    .is_some(),
                "「{code}」的变化标黄"
            );
        }
        assert_ne!(
            window.find("close-confirm").disabled(),
            Some(true),
            "没有拦住的原因，确认键能点"
        );
    });
    let closing_before = audits(
        &service,
        codes::audit::CLOSE_PERIOD,
        codes::entity::PAY_PERIOD,
    )
    .len();
    let notices_before = notification_count(window, cx);
    click(window, "close-confirm", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    // 封账成功：状态、快照、日志、通知；页面变成只读的样子
    let view = service.payroll(this).expect("这个月的工资表");
    assert_eq!(view.period.status, PeriodStatus::Closed);
    let closed = audits(
        &service,
        codes::audit::CLOSE_PERIOD,
        codes::entity::PAY_PERIOD,
    );
    assert_eq!(closed.len(), closing_before + 1);
    assert!(
        closed[0].summary.starts_with(&format!(
            "封账 {}：共 {} 人（计发 {} 人）",
            this.display(),
            check.this_month.member_count,
            check.this_month.included_count
        )),
        "{}",
        closed[0].summary
    );
    assert_eq!(
        notification_count(window, cx),
        notices_before + 1,
        "弹了成功通知"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let subtitle = page.read(cx).subtitle();
        assert!(
            subtitle.starts_with("已于 ")
                && subtitle.contains("由 界面测试 封账，更正请在之后的月份做补发或补扣"),
            "页头写明哪天由谁封账：{subtitle}"
        );
        assert!(page.read(cx).grid().read(cx).is_read_only(), "整表只读");
        // 编辑类的按钮都撤了；查看类的（更正日期、复算、导出、税额核对）还在
        for id in ["payroll-close", "payroll-calculate"] {
            assert!(window.try_find(id).is_none(), "{id} 不该再画出来");
        }
        for id in ["payroll-tax-check", "payroll-replay", "payroll-export"] {
            assert!(window.find(id).visible(), "{id} 还在");
        }
    });

    // ---------- ⑤ 改这个月份的工资表被拦住并说明原因 ----------
    // 双击不出编辑框（页面的 begin_edit 也返回假、不留下编辑框）；服务层同样的入口给同一句话
    let row = state(&page, cx, |page, _| {
        page.row_of(&bing.name).expect("丙还在显示的行里")
    });
    let col = state(&page, cx, |page, _| {
        page.column_keys()
            .iter()
            .position(|key| key == pay_item::ATTENDANCE_DEDUCTION)
            .expect("有考勤扣款这一列")
    });
    let opened = in_window(window, cx, |window, cx| {
        page.update(cx, |page, cx| page.begin_edit(row, col, window, cx))
    });
    settle(window, &page, cx);
    assert!(!opened, "已封账的月份进不了编辑");
    assert_eq!(
        state(&page, cx, |page, cx| page.grid().read(cx).editing_cell(cx)),
        None,
        "没有编辑框"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find(cell_input_id("pay", row, col)).is_none(),
            "双击不出编辑框"
        );
    });
    let expected = format!(
        "{} 已于{}封账，更正请在之后的月份做补发或补扣",
        this.display(),
        view.period
            .closed_at
            .split_whitespace()
            .next()
            .unwrap_or("某日")
    );
    let error = service
        .set_entries(
            this,
            &[EntryChange {
                employee: jia.employee_id,
                item_code: pay_item::VILLAGE_ALLOWANCE.to_string(),
                amount_text: Some("100.00".to_string()),
                text: None,
            }],
            EntrySource::Single,
        )
        .expect_err("已封账的月份改不了");
    match error {
        AppError::Message(message) => assert_eq!(message, expected, "{message}"),
        other => panic!("应当是一句话，实际是 {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// 用例二：追溯扣除 → 下月的税款差额与退票重发 → 复算一致
// ---------------------------------------------------------------------------

/// 封账演练的后半条（交付分册 5.3 的 ⑥⑦⑨）：先新建下月工资表；把一条扣除记录的起始月填进已封账的税款所属期——
/// 个税资料页保存后出现追溯提示的横幅、不拦，已封账月份的数不变；下月点"计算"重算，那个人下月的个税按累计数
/// 少 400.00；再在下月从页面上录入扣缴端的数（差额 +12.00），登记一笔"税款差额"（退还多扣的税款 12.00，不计税，
/// 关联刚封账的原月份）——税额核对里他的差额回到 0.00（下月的 R 与扣缴端一致）、实发不变；一笔"退票重发"补发
/// 另一个人上月的实发（不计税、累计收入不变）；作废税款差额之后差额又回到 +12.00；切回已封账的月份点
/// "复算核对"，N 人全部一致。
#[gpui_kit::test]
fn the_closing_drill_carries_the_difference_to_the_next_month(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let (last, this, people) = prepare_two_months(&service, &page, window, cx);
    let [jia, yi, bing] = [people[0].clone(), people[1].clone(), people[2].clone()];
    let tax = pay_item::INCOME_TAX;
    let this_tax_period = tax_period_of(&service, this);
    // 演练主体（①②③⑧④）的界面版在上一条用例里，这里经服务层快进：本月人人录系统数、封账
    enter_system_numbers(&service, this);
    service
        .close_period(this, tenth(this), "")
        .expect("封账本月");

    // 先新建下月工资表并算一遍：乙第三期的 R（还没有追溯扣除时的数）
    let next = this.next().expect("下一个月");
    create_month(&service, next, tenth(next));
    calculate_everyone(&service, next);
    navigate(window, &shell, Page::Payroll, cx);
    show_month(window, &page, next, cx);
    let yi_r_before = cents_of(&line_of(&service, next, yi.employee_id), tax).expect("第三期的 R");

    // ---------- ⑥ 把一条扣除记录的起始月填进已封账的税款所属期：提示、不拦 ----------
    navigate(window, &shell, Page::TaxData, cx);
    let tax_data = cx.update(|cx| shell.read(cx).pages().tax_data.clone());
    click(window, "tax-add", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "新增扣除记录的对话框开着");
        assert!(tax_data.read(cx).hints().is_empty(), "还没有追溯提示");
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = tax_data.read(cx).form().expect("对话框开着").clone();
        form.update(cx, |form, cx| {
            form.select_employee(yi.employee_id, window, cx);
            form.fill(FIELD_KIND, "child_education", window, cx);
            form.fill(FIELD_AMOUNT, "2000.00", window, cx);
            form.fill(FIELD_START_MONTH, &this_tax_period.display(), window, cx);
        });
    });
    click(window, "tax-save", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "照常保存，对话框关掉");
        assert!(
            window.find("tax-banner-traceback").visible(),
            "追溯提示的横幅画出来（提示、不拦）"
        );
    });
    assert_eq!(
        cx.update(|cx| tax_data
            .read(cx)
            .hints()
            .iter()
            .map(|text| text.to_string())
            .collect::<Vec<_>>()),
        vec![TRACEBACK_HINT.to_string()],
        "服务层的追溯提示逐字写进横幅"
    );
    let yi_stored_closed =
        cents_of(&line_of(&service, this, yi.employee_id), tax).expect("已封账月份的 R");

    // 回工资表页的下月：横幅提示要重算，点"计算"——乙的个税按累计数变少
    // （演练的人年薪 180,000.00，乙第三期的 R 本来只有 111.00：收入累计 26,100 − 减除费用 15,000 =
    // 11,100 × 3% = 333 − 已预扣 222；应扣回来的 4,000 补进累计之后只剩 7,100 × 3% = 213，比已预扣的
    // 222 还少，R 到 0 为止、不退）
    navigate(window, &shell, Page::Payroll, cx);
    settle(window, &page, cx);
    click(window, "payroll-calculate", cx);
    settle(window, &page, cx);
    let yi_r_after = cents_of(&line_of(&service, next, yi.employee_id), tax).expect("重算后的 R");
    assert_eq!(
        yi_r_before, 11_100,
        "场景本身：乙第三期的 R（重算前，追溯扣除还没生效）"
    );
    assert_eq!(yi_r_after, 0, "编辑中月份的个税按累计数变少，到 0 为止");
    assert_eq!(
        cents_of(&line_of(&service, this, yi.employee_id), tax),
        Some(yi_stored_closed),
        "已封账月份存的个税一格没动"
    );

    // ---------- ⑦ 下个月登记一笔"税款差额"和一笔退票重发，累计收入不变 ----------
    // 甲的扣缴端数录成系统数 + 12.00（封账之后扣缴端更正了申报），差额 +12.00
    let system_of_jia = check_row_of(&tax_check(&service, next), jia.employee_id)
        .system_cents
        .expect("甲算出来了");
    open_check(window, &page, cx);
    open_entry(window, &page, cx);
    fill_entry(
        window,
        &entry_form(&page, cx),
        jia.employee_id,
        &plain(system_of_jia + 1_200),
        cx,
    );
    save_entry(window, &page, cx);
    let view = tax_check_view(&page, cx);
    assert_eq!(view.unresolved, 1);
    assert_eq!(
        check_row_of(&view, jia.employee_id).diff_cents,
        Some(1_200),
        "面板里他的差额 +12.00"
    );
    close_check_dialog(window, &page, cx);

    // "一次性发放与补差"：种类选"税款差额"，金额 12.00、名目"退还多扣的税款"、原月份选刚封账的本月
    let this_id = period_id_of(&service, this);
    let last_id = period_id_of(&service, last);
    let jia_r_before = cents_of(&line_of(&service, next, jia.employee_id), tax).expect("R");
    let jia_net_before =
        cents_of(&line_of(&service, next, jia.employee_id), pay_item::NET_PAY).expect("实发");
    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            kind: Some(AdjustmentKind::TaxDifference),
            people: Some(&[jia.employee_id]),
            amount: Some("12.00"),
            category: Some(NoTaxCategory::RefundTax),
            origin: Some(this_id),
            reason: Some("扣缴端更正申报后上月税额为 99.00（示例）"),
            ..FormFill::default()
        },
        cx,
    );
    // 种类选了"税款差额"之后：原月份的下拉只列已封账的（上月和本月都封了，编辑中的下月不在）
    let origin_titles = state_form_titles(&form, cx, |form| form.origin_titles());
    assert_eq!(
        origin_titles.len(),
        2,
        "两个已封账的月份都在：{origin_titles:?}"
    );
    assert!(
        origin_titles.contains(&format!("{}（已封账）", this.display()))
            && origin_titles.contains(&format!("{}（已封账）", last.display())),
        "原月份只列已封账的：{origin_titles:?}"
    );
    save(window, &page, cx);
    // 登记成功：那一笔存下了；税额核对里甲的差额回到 0.00（累计跟着扣缴端走），实发不变
    let adjustments = service.adjustments(next).expect("补差的清单");
    assert_eq!(adjustments.len(), 1);
    let record = &adjustments[0].record;
    assert_eq!(record.kind, AdjustmentKind::TaxDifference);
    assert_eq!(record.category, Some(NoTaxCategory::RefundTax));
    assert_eq!(record.amount_cents, 1_200);
    assert_eq!(record.tax_method, TaxMethod::None);
    assert_eq!(record.origin_period_id, Some(this_id));
    let row = check_row_of(&tax_check(&service, next), jia.employee_id);
    assert_eq!(row.diff_cents, Some(0), "差额回到 0.00（登记前是 +12.00）");
    assert_eq!(row.system_cents, row.agent_cents, "下月的 R 与扣缴端一致");
    assert_eq!(
        cents_of(&line_of(&service, next, jia.employee_id), tax),
        Some(jia_r_before + 1_200),
        "下月的 R 比登记前多 12.00"
    );
    assert_eq!(
        cents_of(&line_of(&service, next, jia.employee_id), pay_item::NET_PAY),
        Some(jia_net_before),
        "多退的 12.00 被多扣的 12.00 抵掉，实发不变"
    );

    // 再登记一笔退票重发：丙上月的实发（在已封账的工资表里查），不计税、原月份选上个月
    let bing_reissue = cents_of(
        &line_of(&service, last, bing.employee_id),
        pay_item::NET_PAY,
    )
    .expect("上月实发");
    let _list = open_list(window, &page, cx);
    let form = open_form(window, &page, cx);
    fill(
        window,
        &form,
        &FormFill {
            kind: Some(AdjustmentKind::BackPay),
            people: Some(&[bing.employee_id]),
            amount: Some(&plain(bing_reissue)),
            tax_method: Some(TaxMethod::None),
            category: Some(NoTaxCategory::Reissue),
            origin: Some(last_id),
            reason: Some("银行卡注销退票，重发上月的实发（示例）"),
            ..FormFill::default()
        },
        cx,
    );
    save(window, &page, cx);
    let adjustments = service.adjustments(next).expect("补差的清单");
    assert_eq!(adjustments.len(), 2, "两笔都列在补差清单里");
    let reissue = adjustments
        .iter()
        .find(|row| row.record.employee_id == bing.employee_id)
        .expect("丙那一笔");
    assert_eq!(reissue.record.kind, AdjustmentKind::BackPay);
    assert_eq!(reissue.record.tax_method, TaxMethod::None, "不计税");
    assert_eq!(reissue.record.category, Some(NoTaxCategory::Reissue));
    assert_eq!(reissue.record.amount_cents, bing_reissue);
    assert_eq!(reissue.record.origin_period_id, Some(last_id));
    // 丙：实发加上这笔，应发、个税都不变（累计收入不变由服务层的用例断言，这里断言页面上看得见的两格）
    let view = service.payroll(next).expect("这个月的工资表");
    assert_eq!(
        view.adjustment_net.get(&bing.employee_id),
        Some(&bing_reissue),
        "丙的实发加上他上月的实发"
    );
    assert_eq!(
        cents_of(
            &line_of(&service, next, bing.employee_id),
            pay_item::GROSS_PAY
        ),
        cents_of(
            &line_of(&service, this, bing.employee_id),
            pay_item::GROSS_PAY
        ),
        "应发工资不变"
    );
    assert_eq!(
        cents_of(&line_of(&service, next, bing.employee_id), tax),
        check_row_of(&tax_check(&service, next), bing.employee_id).system_cents,
        "个税还是系统数（不计税）"
    );
    // 日志：两笔各一条 adjust（摘要里的姓名带工号、不带部门）
    let logs = audits(
        &service,
        codes::audit::ADJUST,
        codes::entity::PAY_ADJUSTMENT,
    );
    assert_eq!(logs.len(), 2);
    assert!(
        logs.iter().any(|entry| entry.summary.contains(&jia.name)
            && entry.summary.contains(&jia.employee_no)
            && entry.summary.contains("税款差额")),
        "甲的税款差额有一条日志：{:?}",
        logs.iter()
            .map(|entry| entry.summary.clone())
            .collect::<Vec<_>>()
    );
    assert!(
        logs.iter().any(|entry| entry.summary.contains(&bing.name)
            && entry.summary.contains(&bing.employee_no)
            && entry.summary.contains("补发")),
        "丙的退票重发有一条日志"
    );

    // 作废甲那笔税款差额（要原因）：差额又变成 +12.00
    let list = open_list(window, &page, cx);
    let ix = cx
        .update(|cx| {
            list.read(cx)
                .ix_of(jia.employee_id, AdjustmentKind::TaxDifference)
        })
        .expect("清单里有甲那笔");
    let _unused = cx.update_window(window, |_, window, cx| {
        list.update(cx, |list, cx| list.select(ix, cx));
        window.render_frame(cx);
    });
    click(window, "adjust-void", cx);
    settle(window, &page, cx);
    let void_form = state(&page, cx, |page, _| {
        page.adjust_void_form().expect("作废的确认框开着").clone()
    });
    let reason = "登记错了（示例）";
    let _unused = cx.update_window(window, |_, window, cx| {
        void_form.update(cx, |form, cx| form.set_reason(reason, window, cx))
    });
    click(window, "adjust-void-confirm", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    let row = check_row_of(&tax_check(&service, next), jia.employee_id);
    assert_eq!(row.diff_cents, Some(1_200), "作废之后差额又变成 +12.00");
    let adjustments = service.adjustments(next).expect("补差的清单");
    assert_eq!(adjustments.len(), 2, "作废的记录还在清单里");
    assert!(
        adjustments
            .iter()
            .find(|row| row.record.employee_id == jia.employee_id)
            .expect("甲那笔还在")
            .record
            .voided,
        "标着已作废"
    );
    let voids = audits(&service, codes::audit::VOID, codes::entity::PAY_ADJUSTMENT);
    assert_eq!(voids.len(), 1);
    assert!(voids[0].summary.contains(reason), "{}", voids[0].summary);
    // 作废完把清单关掉（确认框关了，清单还开着），别把它带到下一步
    click(window, "dialog-close", cx);
    settle(window, &page, cx);
    wait_dialog_gone(window, cx);
    assert!(
        state(&page, cx, |page, _| page.adjust_list_form().is_none()),
        "清单关掉了"
    );

    // ---------- ⑨ 用快照复算，结果一致 ----------
    show_month(window, &page, this, cx);
    // 先等之前的通知（作废那条）过去，再数：通知条的生死有时限，按"从 0 到 1"断言才稳
    wait_toasts_gone(window, cx);
    assert_eq!(notification_count(window, cx), 0);
    click(window, "payroll-replay", cx);
    settle(window, &page, cx);
    let report = cx.update(|cx| {
        page.read(cx)
            .replay_form()
            .map(|form| form.read(cx).report().clone())
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !window.has_active_dialog(cx),
            "全部一致不弹结果对话框（有不一致才会弹）：{report:?}"
        );
    });
    assert_eq!(
        notification_count(window, cx),
        1,
        "全部一致：弹一条成功通知（文字读不到，之前的通知已等它们全部消失）"
    );
    let members = service
        .payroll(this)
        .expect("这个月的工资表")
        .period
        .member_count;
    let replays = audits(&service, codes::audit::REPLAY, codes::entity::PAY_SNAPSHOT);
    assert_eq!(replays.len(), 1);
    assert_eq!(
        replays[0].summary,
        format!("复算 {}：{} 人全部一致", this.display(), members),
        "快照一人一行，全部一致"
    );
}

/// 此刻表单上某个下拉的选项文字。
fn state_form_titles(
    form: &gpui_kit::Entity<AdjustForm>,
    cx: &mut TestAppContext,
    get: impl Fn(&AdjustForm) -> &[String],
) -> Vec<String> {
    cx.update(|cx| get(form.read(cx)).to_vec())
}
