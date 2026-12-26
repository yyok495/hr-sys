//! WP23 的验收：工资表的可编辑接入——手工列的就地编辑、粘贴与导入的预览、撤销 / 重做
//! （`hr_ui::pages::pay::payroll::editing`，界面分册 2.1.4、5.9、5.10、6.4）。
//!
//! 每个用例在自己的临时目录里建一个"手工录工资"的服务（`common::pay_service`，S10 起
//! 示例库先启用了社保自动计算、K～P 是计算列，要就地编辑 K～P 的场景改用它）：工资月份一律从
//! 页面上新建，工资规则、薪酬标准、手工项经服务层的公开方法写进去。
//! 人名、工号、身份证号、金额全部是编造的；月份、人数、行号都不写死，按服务层给的算。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，所以"进入编辑""打字""按键"
//! "断言"各是一次独立的窗口操作；往编辑框里打字走真实的键盘输入（`window.input`），输入框的 `Change` 事件
//! 照常发出——程序填值不发事件，测不到盯着事件的那部分。"一行放得下""格子里的字没被截断"这类结论
//! 这里下不了，靠真实窗口截图。

#![cfg(windows)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, ClipboardItem, ElementId, MouseButton, Role, TestAppContext,
    VisualTestContext,
};
use hr_app::pay::view::{EntryChange, EntrySource};
use hr_app::{AppError, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{Employee, EmployeeId, EmployeeInput};
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    PayMonth, PeriodStatus, SalaryStandard, SalaryStandardId, StandardSource, TaxPeriod,
};
use hr_domain::pay_rule;
use hr_domain::{DomainError, Issues};
use hr_ui::editable_grid::cell_input_id;
use hr_ui::pages::pay::payroll::PayrollPage;
use hr_ui::pages::pay::payroll::editing::NoteKind;
use hr_ui::{AppShell, Page};

use common::{open_shell_with, pay_service};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_paying_";

/// 编造的身份证号（校验位是对的，人不存在的）：测试里登记的新员工用它。
const NEW_HIRE_ID: &str = "000000199001010018";

/// 表头 36px 加两行 44px：表格至少要有这么高才算给数据行留了地方。
const MIN_TABLE_HEIGHT: f32 = 36. + 2. * 44.;

/// 粘贴预览对话框的宽度（界面分册 5.9）减去内容区的左右内边距：预览表的各列加起来不超过它才不出横向滚动条。
const PREVIEW_TABLE_MAX_WIDTH: f32 = 920.;

/// 本用例的临时目录（放导出的文件），用完自动删。
///
/// 目录名不在 `sample_service` 的前缀（`PREFIX`）下面：那个函数每次被调用都会顺手删掉它那个前缀下、不是本次进程的目录，
/// 这里的目录要是也挂在那个前缀下，并行跑着的别的用例一建示例库就会把它连库一起删掉。它也不和示例库同目录：
/// 两个服务打开同一个数据文件会锁住。
struct FilesDir(PathBuf);

impl FilesDir {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for FilesDir {
    fn drop(&mut self) {
        // 数据库文件还被服务开着时删不掉（Windows）：留给下一次运行开头顺手清掉
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 放导出文件的临时目录的前缀（见 [`FilesDir`]）。
const FILES_PREFIX: &str = "hr_sys_ui_wp23_files_";

fn temp_dir() -> FilesDir {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let prefix = FILES_PREFIX;
    let mine = format!("{prefix}{}", std::process::id());
    // 以前运行留下的目录顺手清掉；本次运行里别的用例的目录不动
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(prefix) && !name.starts_with(&mine) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let dir = std::env::temp_dir().join(format!(
        "{mine}_{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建临时目录");
    FilesDir(dir)
}

type Opened = (
    AnyWindowHandle,
    Arc<HrService>,
    gpui_kit::Entity<AppShell>,
    gpui_kit::Entity<PayrollPage>,
);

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
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&PayrollPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

/// 在窗口里做一件事并画几帧。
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

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    in_window(window, cx, |window, cx| window.render_frame(cx));
}

/// 把后台的计算、导出、读文件跑完，再画几帧（横幅、表格跟着新数据重画）。
fn settle(window: AnyWindowHandle, page: &gpui_kit::Entity<PayrollPage>, cx: &mut TestAppContext) {
    cx.executor().run_until_parked();
    for _ in 0..3 {
        frame(window, cx);
    }
    assert!(
        !state(page, cx, |page, _| page.busy()),
        "后台的事跑完之后不该还在忙"
    );
}

/// 按一个键：和真人按键走同一条路（按键绑定、动作派发）；事件回调要等事务结束才到，所以按完把排到后面的跑完。
fn press(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
    key: &str,
) {
    in_window(window, cx, |window, cx| window.press(key, cx));
    settle(window, page, cx);
}

/// 点页面（或开着对话框）里的一个元素。
fn click(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
    id: impl Into<ElementId>,
) {
    in_window(window, cx, |window, cx| window.click(id, cx));
    settle(window, page, cx);
}

fn day(text: &str) -> hr_domain::civil::Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

/// `YYYY-MM-DD` 文本。
fn day_text(date: hr_domain::civil::Date) -> String {
    date.to_string()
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

/// 从页面上新建下一个月份：点入口（空状态的引导按钮，或者标题行的"新建下个月…"），在对话框里把空着的
/// 计划发放日期、税款所属期填上（没设发薪日时服务层给的是空的），点"新建"。返回新建的月份。
fn create_next_through_page(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    pay_date: &str,
    cx: &mut TestAppContext,
) -> PayMonth {
    let entry = in_window(window, cx, |window, cx| {
        window.render_frame(cx);
        if window.try_find("payroll-create").is_some() {
            "payroll-create"
        } else {
            "payroll-new-month"
        }
    });
    click(window, page, cx, entry);
    let month = state(page, cx, |page, cx| {
        page.period_form()
            .expect("点入口之后打开新建月份的对话框")
            .read(cx)
            .default_month()
    });
    let tax_period = TaxPeriod::of(day(pay_date)).display();
    in_window(window, cx, |window, cx| {
        assert!(window.has_active_dialog(cx), "新建月份在对话框里");
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        form.update(cx, |form, cx| {
            if form.pay_date_text(cx).is_empty() {
                form.set_pay_date(pay_date, window, cx);
            }
            if form.tax_period_text(cx).is_empty() {
                form.set_tax_period(&tax_period, window, cx);
            }
        });
        window.click("period-create", cx);
    });
    settle(window, page, cx);
    in_window(window, cx, |window, cx| {
        assert!(
            !window.has_active_dialog(cx),
            "新建之后对话框关掉：{:?}",
            page.read(cx)
                .period_form()
                .and_then(|form| form.read(cx).problem().map(str::to_string))
        );
    });
    assert_eq!(
        state(page, cx, |page, _| page.displayed_month()),
        Some(month),
        "新建之后切到新的月份"
    );
    assert!(
        state(page, cx, |page, _| page.view().is_some()),
        "新建之后取得到这个月的工资表"
    );
    month
}

/// 把计算要用的参数按参考值填上，从 2020-01 起生效（发薪日两项没有参考值，单独给）。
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

/// 给一个人登记一段年薪制标准（金额是编造的数），从 2020-01 起一直有效。
/// 示例库的示例员工都有一段薪酬标准（WP39）：再登记一段会重叠，已有标准的人不重复登记，
/// 场景要的"这个人算得出工资"由已有的一段满足。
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

/// 登记一个在岗的新员工（进入本公司的时间是 `entry`），返回编号。身份证号、姓名、工号都是编造的；
/// 部门取示例库的第一个，人员类别取字典里启用的第一个。
fn register_employee(
    service: &HrService,
    employee_no: &str,
    name: &str,
    entry: &str,
) -> EmployeeId {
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
        employee_no: employee_no.to_string(),
        name: name.to_string(),
        id_number: NEW_HIRE_ID.to_string(),
        company_entry_date: Some(day(entry)),
        first_entry_date: Some(day(entry)),
        department_id: Some(department),
        category_code: Some(category),
        employment_status: codes::status::ON_DUTY.to_string(),
        ..EmployeeInput::default()
    };
    let mut employee = Employee::new(input);
    service.save_employee(&mut employee).expect("登记员工");
    employee.id
}

/// 操作日志里改手工项的那几条（`modify` / `pay_entry`），按时间旧的在前（服务层的 `audit_log` 是新的在前，
/// 这里倒过来，`last()` 就是最新的一条）。
fn entry_audit(service: &HrService) -> Vec<String> {
    // 这个库是 `pay_service` 的空库：场景自己新建月份、自己录手工项，
    // 日志里只有场景自己的改动（原先用示例库时要把示例月份的记录滤出去，S10 起场景换库、不再需要）
    service
        .audit_log(None, 200)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| entry.entity_type == codes::entity::PAY_ENTRY)
        .map(|entry| entry.summary)
        .rev()
        .collect()
}

/// 新建库里还没有月份时的第一个月份，计划 15 号发放。
fn create_first_month(
    window: AnyWindowHandle,
    service: &HrService,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
) -> PayMonth {
    let month = next_month(service);
    create_next_through_page(
        window,
        page,
        &day_text(day(&format!("{}-15", month.display()))),
        cx,
    )
}

/// 表格里第一个计发的人在哪一行。
fn first_included_row(page: &gpui_kit::Entity<PayrollPage>, cx: &mut TestAppContext) -> usize {
    state(page, cx, |page, _| {
        page.lines()
            .iter()
            .position(|line| line.included)
            .expect("名单里有计发的人")
    })
}

/// 表格里最后一个计发的人在哪一行（在他那一格按回车，编辑就到头了）。
fn last_included_row(page: &gpui_kit::Entity<PayrollPage>, cx: &mut TestAppContext) -> usize {
    state(page, cx, |page, _| {
        page.lines()
            .iter()
            .rposition(|line| line.included)
            .expect("名单里有计发的人")
    })
}

/// `row` 之后（不含）第一个计发的人在哪一行；后面没有了是 `None`。
fn next_included_row(
    page: &gpui_kit::Entity<PayrollPage>,
    row: usize,
    cx: &mut TestAppContext,
) -> Option<usize> {
    state(page, cx, |page, _| {
        page.lines()
            .iter()
            .enumerate()
            .find(|(ix, line)| *ix > row && line.included)
            .map(|(ix, _)| ix)
    })
}

/// 某一列在第几列。
fn column_of(page: &gpui_kit::Entity<PayrollPage>, key: &str, cx: &mut TestAppContext) -> usize {
    state(page, cx, |page, _| {
        page.column_keys()
            .iter()
            .position(|found| found == key)
            .unwrap_or_else(|| panic!("表格里有「{key}」这一列"))
    })
}

/// 组件库给第 (行, 列) 格的编号（gpui-component 1.0.0 `src/table/state.rs`）。
fn cell_id(row: usize, col: usize) -> ElementId {
    ElementId::from(("table-cell", (row << 32) | col))
}

/// 正在编辑的格。
fn editing(
    page: &gpui_kit::Entity<PayrollPage>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> Option<(usize, usize)> {
    frame(window, cx);
    state(page, cx, |page, cx| page.grid().read(cx).editing_cell(cx))
}

/// 编辑框里现在的文字。
fn editor_text(
    page: &gpui_kit::Entity<PayrollPage>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> String {
    frame(window, cx);
    state(page, cx, |page, cx| page.grid().read(cx).editing_value(cx))
}

/// 让某一格进入编辑（真人双击；测试用页面的方法，滚不滚得见都进得去）。
fn begin_edit(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    row: usize,
    col: usize,
    cx: &mut TestAppContext,
) -> bool {
    let opened = in_window(window, cx, |window, cx| {
        page.update(cx, |page, cx| page.begin_edit(row, col, window, cx))
    });
    settle(window, page, cx);
    opened
}

/// 往正在编辑的那一格的输入框里打字：点进编辑框、全选、打上新文字。走真实的键盘输入。
fn type_in_editor(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    row: usize,
    col: usize,
    text: &str,
    cx: &mut TestAppContext,
) {
    in_window(window, cx, |window, cx| {
        window.render_frame(cx);
        let editor = window.find(cell_input_id("pay", row, col));
        assert_eq!(
            editor.focused(),
            Some(true),
            "进入编辑后光标应在输入框里（没有的话打字会打到别处）"
        );
        window.click(cell_input_id("pay", row, col), cx);
        window.press("ctrl-a", cx);
        window.input(text, cx);
    });
    settle(window, page, cx);
}

/// 改一格并确认（回车）：进入编辑、打字、回车。之后要是跳进了下一格的编辑（下一行同一列），按 Esc 放弃它——
/// 它的文字没改，Esc 什么都不写。返回服务层里的这一格有没有写入由调用方自己断言。
fn edit_and_enter(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    row: usize,
    col: usize,
    text: &str,
    cx: &mut TestAppContext,
) {
    assert!(
        begin_edit(window, page, row, col, cx),
        "可编辑的格进得了编辑"
    );
    type_in_editor(window, page, row, col, text, cx);
    press(window, page, cx, "enter");
    leave_any_editor(window, page, cx);
}

/// 不在编辑时什么都不做；在编辑（回车之后跳进了下一格）就按 Esc 放弃那一格。最后光标回到表格上。
fn leave_any_editor(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
) {
    if editing(page, window, cx).is_some() {
        press(window, page, cx, "escape");
    }
    assert_eq!(
        editing(page, window, cx),
        None,
        "按 Esc 之后不在编辑；没有跳进别的格时本来就不在"
    );
    in_window(window, cx, |window, cx| {
        assert!(
            page.read(cx).grid().read(cx).table_is_focused(window, cx),
            "编辑结束之后光标在表格上，Ctrl+Z / Ctrl+V 才有去处"
        );
    });
}

/// 服务层里某个人某一项的金额（分）；没填是 `None`。
fn cents_of(service: &HrService, month: PayMonth, employee: EmployeeId, item: &str) -> Option<i64> {
    service
        .payroll(month)
        .expect("这个月的工资表")
        .lines
        .into_iter()
        .find(|line| line.employee_id == employee)
        .expect("这个人在名单里")
        .amounts
        .get(item)
        .copied()
        .flatten()
}

/// 服务层里某个人备注的文字。
fn remark_of(service: &HrService, month: PayMonth, employee: EmployeeId) -> String {
    service
        .payroll(month)
        .expect("这个月的工资表")
        .lines
        .into_iter()
        .find(|line| line.employee_id == employee)
        .expect("这个人在名单里")
        .texts
        .get(pay_item::REMARK)
        .cloned()
        .unwrap_or_default()
}

/// 表格第 `row` 行那个人。
fn employee_at(
    page: &gpui_kit::Entity<PayrollPage>,
    row: usize,
    cx: &mut TestAppContext,
) -> EmployeeId {
    state(page, cx, |page, _| {
        page.lines().get(row).expect("表格里有这一行").employee_id
    })
}

/// 让数据变更登记处通知各页面（测试里直接改了库之后用它）。
fn touch_hub(shell: &gpui_kit::Entity<AppShell>, cx: &mut TestAppContext) {
    cx.update(|cx| {
        shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx))
    });
}

/// 给前几个计发的人登记薪酬标准、按参考值填上参数，从页面上点"计算"：有人算出数来。
fn make_the_month_calculable(
    window: AnyWindowHandle,
    service: &HrService,
    shell: &gpui_kit::Entity<AppShell>,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
) {
    let paid: Vec<EmployeeId> = state(page, cx, |page, _| {
        page.lines()
            .iter()
            .filter(|line| line.included)
            .take(3)
            .map(|line| line.employee_id)
            .collect()
    });
    assert!(paid.len() >= 2, "名单里至少有两个人");
    for employee in &paid {
        annual_standard(service, *employee, "180000.00");
    }
    fill_rules(service);
    // 新登记的标准如果和取名单时的口径不一样（示例里有的人原本是固定月金额），服务层封账时会拦；
    // 按它的提示重新取一次名单，口径跟着标准走
    let month = state(page, cx, |page, _| {
        page.view().expect("工资表").period.month
    });
    service.refresh_members(month).expect("重新取名单");
    touch_hub(shell, cx);
    settle(window, page, cx);
    click(window, page, cx, "payroll-calculate");
    settle(window, page, cx);
    let view = state(page, cx, |page, _| page.view().expect("工资表").clone());
    assert!(view.period.calculated_at.is_some(), "算过了");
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
    assert!(computed >= 2, "有薪酬标准的人算出了数：{computed} 人");
}

/// 算出了实发的第一个人在哪一行（要算过才有）。
fn first_computed_row(page: &gpui_kit::Entity<PayrollPage>, cx: &mut TestAppContext) -> usize {
    state(page, cx, |page, _| {
        page.lines()
            .iter()
            .position(|line| {
                line.included
                    && line
                        .amounts
                        .get(pay_item::NET_PAY)
                        .is_some_and(|cents| cents.is_some())
            })
            .expect("有算出数的人")
    })
}

/// 表格里连续的 `count` 个计发的人，第一行在哪（粘贴一块时要连着几行都能写）。
fn first_run_of_included(
    page: &gpui_kit::Entity<PayrollPage>,
    count: usize,
    cx: &mut TestAppContext,
) -> usize {
    let included: Vec<bool> = state(page, cx, |page, _| {
        page.lines().iter().map(|line| line.included).collect()
    });
    (0..included.len().saturating_sub(count) + 1)
        .find(|&start| included[start..start + count].iter().all(|flag| *flag))
        .unwrap_or_else(|| panic!("名单里有连续 {count} 个计发的人"))
}

/// 往剪贴板放一段文本（和从 Excel 复制出来的一样）。
fn copy(cx: &mut TestAppContext, text: &str) {
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_string())));
}

/// 选中一格并让表格拿到键盘焦点（真人按 Ctrl+V 之前先点一下表格）。
fn select_cell(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    row: usize,
    col: usize,
    cx: &mut TestAppContext,
) {
    in_window(window, cx, |window, cx| {
        window.render_frame(cx);
        // 单击表格拿到焦点（点在哪里不要紧），再把选中的格挪到要的位置上；焦点兜底再交一次给表格
        window.click("table", cx);
        page.read(cx).grid().clone().update(cx, |grid, cx| {
            grid.select_cell(row, col, cx);
            grid.focus_table(window, cx);
        });
    });
    settle(window, page, cx);
    in_window(window, cx, |window, cx| {
        assert!(
            page.read(cx).grid().read(cx).table_is_focused(window, cx),
            "单击之后键盘焦点应在表格上"
        );
        assert_eq!(
            page.read(cx).grid().read(cx).selected_cell(cx),
            Some((row, col)),
            "选中的格是粘贴的起点"
        );
    });
}

/// 激活无障碍之后画几帧；有重复编号时引擎里会 panic。
fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    in_window(window, cx, |window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
}

/// 像使用者那样点左侧菜单里名称为 `title` 的一项（同一个组里展开着的二级页面）：鼠标先移过去、按下、抬起。
/// 菜单项在测试框架里登记成同一个编号，只能按无障碍名称找到它（`AGENTS.md` 第 10 节）。
fn click_nav_item(
    window: AnyWindowHandle,
    title: &str,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
) {
    in_window(window, cx, |window, cx| {
        window.render_frame(cx);
        let item = window
            .find_all_by_role(Role::TreeItem)
            .into_iter()
            .find(|element| element.label() == Some(title))
            .unwrap_or_else(|| panic!("左侧菜单里没有展开的「{title}」"));
        assert!(item.visible(), "左侧菜单的「{title}」不在可见范围内");
        let position = item.bounds().center();
        window.pointer_move(position, None, cx);
        window.pointer_down(position, MouseButton::Left, cx);
        window.pointer_up(position, MouseButton::Left, cx);
    });
    settle(window, page, cx);
}

/// 外壳此刻显示的页面。
fn shown_page(shell: &gpui_kit::Entity<AppShell>, cx: &mut TestAppContext) -> Page {
    cx.update(|cx| shell.read(cx).page())
}

// ---------------------------------------------------------------------------
// 改一格、填错、只读格
// ---------------------------------------------------------------------------

/// 某个人这一行的三个数（服务层里的）：应发、个税、实发。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Figures {
    gross: Option<i64>,
    tax: Option<i64>,
    net: Option<i64>,
}

fn figures_of(service: &HrService, month: PayMonth, employee: EmployeeId) -> Figures {
    let line = service
        .payroll(month)
        .expect("这个月的工资表")
        .lines
        .into_iter()
        .find(|line| line.employee_id == employee)
        .expect("这个人在名单里");
    Figures {
        gross: line.amounts.get(pay_item::GROSS_PAY).copied().flatten(),
        tax: line.amounts.get(pay_item::INCOME_TAX).copied().flatten(),
        net: line.amounts.get(pay_item::NET_PAY).copied().flatten(),
    }
}

fn change(employee: EmployeeId, item: &str, amount_text: &str) -> EntryChange {
    EntryChange {
        employee,
        item_code: item.to_string(),
        amount_text: Some(amount_text.to_string()),
        text: None,
    }
}

/// 表格里某一格显示的文字。
fn displayed(
    page: &gpui_kit::Entity<PayrollPage>,
    row: usize,
    col: usize,
    cx: &mut TestAppContext,
) -> Option<String> {
    state(page, cx, |page, cx| {
        page.grid().read(cx).cell_display(row, col, cx)
    })
}

/// 在表格"本月计发"一列点某个人的开关。
fn click_switch(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    row: usize,
    cx: &mut TestAppContext,
) {
    click(window, page, cx, ElementId::from(("pay-included", row)));
}

/// 在开着的不计发对话框里选原因（可以不选）、填补充说明，点"确认不计发"。
fn confirm_off(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    reason: Option<&str>,
    note: &str,
    cx: &mut TestAppContext,
) {
    in_window(window, cx, |window, cx| {
        let form = page
            .read(cx)
            .off_form()
            .expect("不计发的原因的对话框")
            .clone();
        form.update(cx, |form, cx| {
            if let Some(reason) = reason {
                form.pick().select(reason, window, cx);
            }
            if !note.is_empty() {
                form.set_note(note, window, cx);
            }
        });
        window.click("off-confirm", cx);
    });
    settle(window, page, cx);
}

/// 双击可编辑的格进入编辑，输入框里是原来的值；回车确认后服务层里的数变了、有日志（来源记"单格"），
/// 同一行的应发、个税、实发按服务层返回的新数重画。
#[gpui_kit::test]
fn editing_a_cell_writes_through_the_service_and_is_logged(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    make_the_month_calculable(window, &service, &shell, &page, cx);
    let row = first_computed_row(&page, cx);
    let col = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let gross_col = column_of(&page, pay_item::GROSS_PAY, cx);
    let employee = employee_at(&page, row, cx);
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        None,
        "考勤扣款还没填"
    );
    let before = figures_of(&service, month, employee);
    assert!(before.gross.is_some(), "算过之后有应发");
    let audits = entry_audit(&service).len();
    assert_eq!(state(&page, cx, |page, _| page.undo_depth()), 0);

    // 双击可编辑的格：这一格画成输入框，光标在框里，内容是原来的值（空）
    in_window(window, cx, |window, cx| {
        page.read(cx)
            .grid()
            .clone()
            .update(cx, |grid, cx| grid.select_cell(row, col, cx));
        window.render_frame(cx);
        window.double_click(cell_id(row, col), cx);
    });
    settle(window, &page, cx);
    assert_eq!(editing(&page, window, cx), Some((row, col)), "双击进入编辑");
    assert_eq!(editor_text(&page, window, cx), "", "输入框里是原来的值");
    type_in_editor(window, &page, row, col, "1500.5", cx);
    press(window, &page, cx, "enter");
    // 回车之后组件跳进下一行同一列的编辑：那一格的文字没改，按 Esc 放弃它，什么都不写
    leave_any_editor(window, &page, cx);

    // 服务层里的数变了：应发少了这一笔（考勤扣款计入应发）；个税和跟着应发算的代扣按新的应发重算——个税只会少、
    // 不会多；实发跟着变少。这里不替服务层算个税和代扣的公式（那是 `hr-domain` 和服务层测试的事），只看方向
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(150_050)
    );
    let after = figures_of(&service, month, employee);
    assert_eq!(after.gross, before.gross.map(|cents| cents - 150_050));
    assert!(
        matches!(
            (before.tax, after.tax),
            (Some(before_tax), Some(after_tax)) if after_tax <= before_tax
        ),
        "个税不应因为多扣了考勤扣款而变多：{before:?} → {after:?}"
    );
    assert!(
        matches!(
            (before.net, after.net),
            (Some(before_net), Some(after_net)) if after_net < before_net
        ),
        "实发应跟着变少：{before:?} → {after:?}"
    );

    // 页面按服务层返回的新数据显示：这一格，和同一行的应发、个税、实发
    assert_eq!(
        displayed(&page, row, col, cx).as_deref(),
        Some("1,500.50"),
        "编辑框收掉之后这一格显示新的数"
    );
    let tax_col = column_of(&page, pay_item::INCOME_TAX, cx);
    let net_col = column_of(&page, pay_item::NET_PAY, cx);
    for (what, column, figure) in [
        ("应发工资", gross_col, after.gross),
        ("代扣个人所得税", tax_col, after.tax),
        ("实发工资", net_col, after.net),
    ] {
        assert_eq!(
            displayed(&page, row, column, cx),
            figure.map(hr_domain::money::format_cents),
            "「{what}」按服务层返回的数重画"
        );
    }
    // 日志：一条，来源记"单格"
    let audits_now = entry_audit(&service);
    assert_eq!(audits_now.len(), audits + 1, "{audits_now:?}");
    let latest = audits_now.last().expect("有日志").clone();
    assert!(
        latest.contains("修改") && latest.contains("1 人 1 格") && latest.contains("考勤扣款"),
        "{latest}"
    );
    assert!(latest.ends_with("来自单格"), "{latest}");
    assert_eq!(
        state(&page, cx, |page, _| page.undo_depth()),
        1,
        "这一批进撤销栈"
    );
}

/// 填"abc"：不写库、没有日志；这一格的编辑框还在（描红），底部说明行换成出错说明，写明项目、人和怎么改；
/// 还停在编辑状态。改对了再回车就写入，出错说明换回操作提示。
#[gpui_kit::test]
fn an_invalid_value_stays_in_the_editor_with_the_reason_below(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_included_row(&page, cx);
    let col = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let employee = employee_at(&page, row, cx);
    // 先经服务层填一个数：进编辑时输入框里是它的原文
    service
        .set_entries(
            month,
            &[change(employee, pay_item::ATTENDANCE_DEDUCTION, "100")],
            EntrySource::Single,
        )
        .expect("先填一个数");
    touch_hub(&shell, cx);
    settle(window, &page, cx);
    let audits = entry_audit(&service).len();
    let (name, employee_no) = state(&page, cx, |page, _| {
        let line = &page.lines()[row];
        (line.name.clone(), line.employee_no.clone())
    });
    in_window(window, cx, |window, _| {
        assert!(window.find("payroll-hint").visible(), "平时是操作提示");
        assert!(window.try_find("payroll-cell-problem").is_none());
    });

    assert!(begin_edit(window, &page, row, col, cx));
    assert_eq!(
        editor_text(&page, window, cx),
        "100.00",
        "输入框里是原来的值（存库的写法）"
    );
    type_in_editor(window, &page, row, col, "abc", cx);
    press(window, &page, cx, "enter");

    // 没写库、没有日志；编辑框还在，这一格还在编辑
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(10_000),
        "填错的没有写进去"
    );
    assert_eq!(entry_audit(&service).len(), audits);
    assert_eq!(
        editing(&page, window, cx),
        Some((row, col)),
        "还停在编辑状态"
    );
    assert_eq!(editor_text(&page, window, cx), "abc", "打的字留着，让人改");
    in_window(window, cx, |window, _| {
        assert!(
            window.find(cell_input_id("pay", row, col)).visible(),
            "编辑框还画着（描红）"
        );
        assert!(
            window.find("payroll-cell-problem").visible(),
            "出错说明画出来了"
        );
        assert!(
            window.try_find("payroll-hint").is_none(),
            "有错的时候操作提示换成出错说明"
        );
    });
    assert_eq!(
        state(&page, cx, |page, _| page.cell_problem().map(str::to_string)),
        Some(format!(
            "考勤扣款（{name}，{employee_no}）：不是金额，请写成 1234.56 这样的数字"
        )),
        "项目名、人取服务层给的；界面只拼括号和冒号"
    );

    // 改对了：文字一改，出错说明就清掉（组件只认内容改动）；回车写入
    type_in_editor(window, &page, row, col, "1500.5", cx);
    assert_eq!(
        state(&page, cx, |page, _| page.cell_problem().map(str::to_string)),
        None,
        "文字一改，上一次的原因就清掉"
    );
    press(window, &page, cx, "enter");
    leave_any_editor(window, &page, cx);
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(150_050)
    );
    assert_eq!(entry_audit(&service).len(), audits + 1);
    in_window(window, cx, |window, _| {
        assert!(window.try_find("payroll-cell-problem").is_none());
        assert!(window.find("payroll-hint").visible(), "换回操作提示");
    });
}

/// 只读的格进不了编辑：公式列、档案列、薪酬标准列双击没有编辑框，按回车也没反应；本月不计发的人，
/// 手工列也进不了（整行不可编辑）。
#[gpui_kit::test]
fn read_only_cells_and_rows_never_enter_editing(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    create_first_month(window, &service, &page, cx);
    let row = first_included_row(&page, cx);
    for key in [
        pay_item::EMPLOYEE_NO,
        pay_item::ANNUAL_SALARY,
        pay_item::FIXED_WAGE,
        pay_item::GROSS_PAY,
        pay_item::INCOME_TAX,
        pay_item::NET_PAY,
    ] {
        let col = column_of(&page, key, cx);
        assert!(
            !begin_edit(window, &page, row, col, cx),
            "「{key}」是只读列，进不了编辑"
        );
        in_window(window, cx, |window, _| {
            assert!(
                window.try_find(cell_input_id("pay", row, col)).is_none(),
                "「{key}」没有画编辑框"
            );
        });
    }
    // 双击只读的格：组件库不发事件
    let gross_col = column_of(&page, pay_item::GROSS_PAY, cx);
    in_window(window, cx, |window, cx| {
        page.read(cx)
            .grid()
            .clone()
            .update(cx, |grid, cx| grid.select_cell(row, gross_col, cx));
        window.render_frame(cx);
        window.double_click(cell_id(row, gross_col), cx);
    });
    settle(window, &page, cx);
    assert_eq!(editing(&page, window, cx), None);
    press(window, &page, cx, "enter");
    assert_eq!(editing(&page, window, cx), None, "按回车也没反应");
    assert_eq!(entry_audit(&service).len(), 0, "什么都没写");

    // 关掉这个人的计发（要原因）：整行变灰，手工列也进不了编辑
    click_switch(window, &page, row, cx);
    confirm_off(window, &page, Some("long_sick"), "测试：长期病假", cx);
    assert!(!state(&page, cx, |page, _| page.lines()[row].included));
    let attendance_col = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    assert!(
        !begin_edit(window, &page, row, attendance_col, cx),
        "本月不计发的人，手工列也进不了编辑"
    );
    assert_eq!(editing(&page, window, cx), None);
}

// ---------------------------------------------------------------------------
// 跳格、放弃
// ---------------------------------------------------------------------------

/// Tab 确认并跳到右边下一个可编辑的格（中间的应发工资是公式列，跳过去）；Shift+Tab 反向。
/// 行尾换行另有一条（要看窗口宽不宽得下 26 列）。
#[gpui_kit::test]
fn tab_confirms_and_skips_read_only_columns(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_included_row(&page, cx);
    let employee = employee_at(&page, row, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let village = column_of(&page, pay_item::VILLAGE_ALLOWANCE, cx);
    let pension = column_of(&page, pay_item::SOCIAL_PENSION, cx);

    assert!(begin_edit(window, &page, row, attendance, cx));
    type_in_editor(window, &page, row, attendance, "11.5", cx);
    press(window, &page, cx, "tab");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(1_150),
        "Tab 确认了这一格"
    );
    assert_eq!(
        editing(&page, window, cx),
        Some((row, village)),
        "到同一行驻村补贴的格里"
    );
    type_in_editor(window, &page, row, village, "22", cx);
    press(window, &page, cx, "tab");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::VILLAGE_ALLOWANCE),
        Some(2_200)
    );
    assert_eq!(
        editing(&page, window, cx),
        Some((row, pension)),
        "跳过只读的应发工资，到代扣养老"
    );
    // Shift+Tab 反向：文字没改，不惊动服务层，直接回到驻村补贴
    press(window, &page, cx, "shift-tab");
    assert_eq!(editing(&page, window, cx), Some((row, village)));
    leave_any_editor(window, &page, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.undo_depth()),
        2,
        "两次确认两批"
    );
    assert_eq!(
        entry_audit(&service).len(),
        2,
        "一次确认一条日志，Shift+Tab、Esc 不记"
    );
}

/// 行尾（备注是最后一列）Tab 转到下一行第一个可编辑的格，备注是文字项、照样经服务层写入；从那里 Shift+Tab
/// 回到上一行的备注；最后一个计发的人在备注上按 Tab，下面没有可编辑的行了，编辑结束。
///
/// 工资表 26 列一共 3300 多像素，1366 宽的窗口里最右边的备注和最左边的考勤扣款不能同时看得见；这一条把窗口
/// 拉宽到 26 列都在视野里，只看"行尾换行"本身（换行要跳回被横向滚动遮住的列时怎样，见下一条）。
#[gpui_kit::test]
fn tab_at_the_end_of_a_row_moves_on_to_the_next_row(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_included_row(&page, cx);
    let employee = employee_at(&page, row, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let remark = column_of(&page, pay_item::REMARK, cx);
    let next = next_included_row(&page, row, cx).expect("后面还有计发的人");
    let last = last_included_row(&page, cx);
    let last_employee = employee_at(&page, last, cx);
    let audits = entry_audit(&service).len();

    cx.simulate_window_resize(
        window,
        gpui_kit::size(gpui_kit::px(3400.), gpui_kit::px(900.)),
    );
    settle(window, &page, cx);
    in_window(window, cx, |window, cx| {
        for _ in 0..4 {
            window.render_frame(cx);
        }
        let visible = page.read(cx).grid().read(cx).visible_columns(cx);
        assert!(
            visible.contains(&attendance) && visible.contains(&remark),
            "宽窗口里最左边的考勤扣款和最右边的备注都看得见：{visible:?}"
        );
    });

    assert!(begin_edit(window, &page, row, remark, cx));
    type_in_editor(window, &page, row, remark, "测试备注", cx);
    press(window, &page, cx, "tab");
    assert_eq!(
        remark_of(&service, month, employee),
        "测试备注",
        "备注是文字项，Tab 确认后写进去"
    );
    assert_eq!(
        editing(&page, window, cx),
        Some((next, attendance)),
        "行尾转到下一行第一个可编辑的格"
    );
    assert_eq!(
        editor_text(&page, window, cx),
        "",
        "编辑框里是下一格原来的值"
    );

    // Shift+Tab：文字没改，不惊动服务层，回到上一行的备注
    press(window, &page, cx, "shift-tab");
    assert_eq!(editing(&page, window, cx), Some((row, remark)));
    assert_eq!(editor_text(&page, window, cx), "测试备注");
    leave_any_editor(window, &page, cx);
    let written = entry_audit(&service);
    assert_eq!(written.len(), audits + 1, "只有备注那一次写入记了日志");
    assert!(
        written
            .last()
            .is_some_and(|line| line.ends_with("来自单格"))
    );

    // 最后一个计发的人：备注是最后一格，Tab 之后到底了，编辑结束
    select_cell(window, &page, last, remark, cx);
    assert!(begin_edit(window, &page, last, remark, cx));
    type_in_editor(window, &page, last, remark, "最后一条", cx);
    press(window, &page, cx, "tab");
    assert_eq!(remark_of(&service, month, last_employee), "最后一条");
    assert_eq!(
        editing(&page, window, cx),
        None,
        "最后一行最后一格之后编辑结束"
    );
    in_window(window, cx, |window, cx| {
        assert!(
            page.read(cx).grid().read(cx).table_is_focused(window, cx),
            "光标回到表格上"
        );
    });
}

/// 1366 宽的窗口里（26 列要横向滚动才看得完）：在最右边的备注上按 Tab，要跳回下一行最左边的考勤扣款——
/// 那一列这时被横向滚动遮着，组件应把它滚进视野接着编辑（界面分册 2.1.4："跳到被横向滚动遮住的列时组件库会
/// 把它滚进视野"），不能因为下一格暂时不在视野里就收掉编辑。
#[gpui_kit::test]
fn tab_at_the_end_of_a_row_brings_the_first_editable_column_back_into_view(
    cx: &mut TestAppContext,
) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_included_row(&page, cx);
    let employee = employee_at(&page, row, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let remark = column_of(&page, pay_item::REMARK, cx);
    let next = next_included_row(&page, row, cx).expect("后面还有计发的人");
    let audits = entry_audit(&service).len();

    // 备注在表格的最右边：先选中它让表格滚过去（真人也是滚过去才双击的）；这时考勤扣款滚出了视野
    select_cell(window, &page, row, remark, cx);
    in_window(window, cx, |_, cx| {
        let visible = page.read(cx).grid().read(cx).visible_columns(cx);
        assert!(
            visible.contains(&remark) && !visible.contains(&attendance),
            "看得见备注的时候看不见考勤扣款，这一幕才成立：{visible:?}"
        );
    });

    assert!(begin_edit(window, &page, row, remark, cx));
    type_in_editor(window, &page, row, remark, "测试备注", cx);
    press(window, &page, cx, "tab");
    assert_eq!(remark_of(&service, month, employee), "测试备注");
    assert_eq!(
        editing(&page, window, cx),
        Some((next, attendance)),
        "行尾转到下一行第一个可编辑的格，不在视野里也不收掉编辑"
    );
    in_window(window, cx, |window, cx| {
        for _ in 0..4 {
            window.render_frame(cx);
        }
        assert!(
            window
                .find(cell_input_id("pay", next, attendance))
                .visible(),
            "考勤扣款那一格滚进了视野，编辑框画出来了"
        );
        assert!(
            page.read(cx)
                .grid()
                .read(cx)
                .visible_columns(cx)
                .contains(&attendance),
            "表格横向滚回去，看得见考勤扣款"
        );
    });

    // 跳过去之后"滚出视野就结束编辑"照常管用（为跳格竖起的标记不能一直竖着）：在这一格里打字，
    // 再像使用者那样把表格横向滚到最右边，考勤扣款滚出视野——值交给了页面，编辑结束
    let next_employee = employee_at(&page, next, cx);
    type_in_editor(window, &page, next, attendance, "5", cx);
    scroll_the_table(window, &page, cx, |grid, cx| grid.scroll_to_far_right(cx));
    assert_eq!(editing(&page, window, cx), None, "横向滚出视野就结束编辑");
    assert_eq!(
        cents_of(
            &service,
            month,
            next_employee,
            pay_item::ATTENDANCE_DEDUCTION
        ),
        Some(500),
        "值在滚走的那一刻交给了页面"
    );
    let written = entry_audit(&service);
    assert_eq!(
        written.len(),
        audits + 2,
        "备注和这一格各记一条：{written:?}"
    );
}

/// 表格此刻画出来的最后一行（登记了的行就是画出来的行）；一张表都没有是 `None`。
fn last_visible_row(window: AnyWindowHandle, cx: &mut TestAppContext) -> Option<usize> {
    in_window(window, cx, |window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
        let mut last = None;
        for row in 0..500usize {
            if window.try_find(ElementId::from(("row", row))).is_some() {
                last = Some(row);
            }
        }
        last
    })
}

/// 像使用者那样滚动表格，并在同一次窗口操作里紧挨着画几帧。组件是在表格通知之后才判断"正在编辑的格还在不在
/// 视野里"，而表格记下的可见范围要到画帧时才更新：滚动和画帧不在同一次操作里的话，表格通知那会儿范围还是旧的，
/// 之后没有第二次通知，判断就落空了（WP22 自己的测试也是滚动之后紧挨着画帧）。
fn scroll_the_table(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    cx: &mut TestAppContext,
    scroll: impl FnOnce(
        &mut hr_ui::editable_grid::EditableGrid,
        &mut gpui_kit::Context<hr_ui::editable_grid::EditableGrid>,
    ),
) {
    in_window(window, cx, |window, cx| {
        page.read(cx).grid().clone().update(cx, scroll);
        for _ in 0..5 {
            window.render_frame(cx);
        }
    });
    settle(window, page, cx);
}

/// 回车一路往下按：按到表格底下、下一行还看不见的时候，组件要把下一行滚进来接着编辑，不能因为下一格暂时
/// 不在视野里就收掉编辑（界面分册 2.1.4：Enter 到下一行同一列）。1366 × 768 下表格只放得下几行，
/// 录 30 个人的考勤扣款一定会碰到。
#[gpui_kit::test]
fn enter_at_the_bottom_of_the_table_keeps_editing_on_the_next_row(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let mut bottom = last_visible_row(window, cx).expect("表格里有行");
    // 从画出来的最后一行往上找计发的人（不计发的行进不了编辑）
    while !state(&page, cx, |page, _| page.lines()[bottom].included) {
        bottom -= 1;
    }
    let below = next_included_row(&page, bottom, cx).expect("名单比一屏长，底下还有人");
    let employee = employee_at(&page, bottom, cx);

    assert!(begin_edit(window, &page, bottom, attendance, cx));
    type_in_editor(window, &page, bottom, attendance, "7", cx);
    press(window, &page, cx, "enter");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(700),
        "回车确认了这一格"
    );
    assert_eq!(
        editing(&page, window, cx),
        Some((below, attendance)),
        "下一行同一列，不在视野里也不收掉编辑"
    );
    in_window(window, cx, |window, cx| {
        for _ in 0..4 {
            window.render_frame(cx);
        }
        assert!(
            window
                .find(cell_input_id("pay", below, attendance))
                .visible(),
            "下一行滚进了视野，编辑框画出来了"
        );
    });

    // 跳过去之后"滚出视野就结束编辑"照常管用（为跳格竖起的标记不能一直竖着）：在新的一格里打字，
    // 再像使用者那样把表格滚到底，这一格滚出视野——值交给了页面，编辑结束
    let below_employee = employee_at(&page, below, cx);
    type_in_editor(window, &page, below, attendance, "8", cx);
    scroll_the_table(window, &page, cx, |grid, cx| grid.scroll_to_bottom(cx));
    assert_eq!(editing(&page, window, cx), None, "滚出视野就结束编辑");
    assert_eq!(
        cents_of(
            &service,
            month,
            below_employee,
            pay_item::ATTENDANCE_DEDUCTION
        ),
        Some(800),
        "值在滚走的那一刻交给了页面"
    );
    assert_eq!(
        state(&page, cx, |page, _| page.undo_depth()),
        2,
        "两次写入两批"
    );
    in_window(window, cx, |window, cx| {
        assert!(
            page.read(cx).grid().read(cx).table_is_focused(window, cx),
            "光标回到表格上"
        );
    });
}

/// Enter 确认并到下一行同一列。
#[gpui_kit::test]
fn enter_confirms_and_moves_down_the_same_column(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_included_row(&page, cx);
    let employee = employee_at(&page, row, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let below = next_included_row(&page, row, cx).expect("后面还有计发的人");

    assert!(begin_edit(window, &page, row, attendance, cx));
    type_in_editor(window, &page, row, attendance, "300", cx);
    press(window, &page, cx, "enter");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(30_000)
    );
    assert_eq!(
        editing(&page, window, cx),
        Some((below, attendance)),
        "下一行同一列"
    );
    // 编辑框里是下一格原来的值，不是上一格打的字
    assert_eq!(editor_text(&page, window, cx), "");
    leave_any_editor(window, &page, cx);
    assert_eq!(
        cents_of(
            &service,
            month,
            employee_at(&page, below, cx),
            pay_item::ATTENDANCE_DEDUCTION
        ),
        None,
        "Esc 放弃的那一格什么都没写"
    );

    // 最后一个计发的人：回车确认之后下面没有可编辑的行了，编辑结束、光标回到表格
    let last = last_included_row(&page, cx);
    let last_employee = employee_at(&page, last, cx);
    // 这一行在窗口外面：先选中它让表格滚过去（真人也是滚过去才双击的）
    select_cell(window, &page, last, attendance, cx);
    assert!(begin_edit(window, &page, last, attendance, cx));
    type_in_editor(window, &page, last, attendance, "400", cx);
    press(window, &page, cx, "enter");
    assert_eq!(
        cents_of(
            &service,
            month,
            last_employee,
            pay_item::ATTENDANCE_DEDUCTION
        ),
        Some(40_000)
    );
    assert_eq!(editing(&page, window, cx), None, "最后一行之后编辑结束");
    in_window(window, cx, |window, cx| {
        assert!(
            page.read(cx).grid().read(cx).table_is_focused(window, cx),
            "编辑结束之后光标在表格上"
        );
    });
}

/// Esc 取消这一格的修改：值不变，编辑结束，这一格仍是选中的格。
#[gpui_kit::test]
fn escape_discards_the_edit_and_keeps_the_cell_selected(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_included_row(&page, cx);
    let employee = employee_at(&page, row, cx);
    let col = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    service
        .set_entries(
            month,
            &[change(employee, pay_item::ATTENDANCE_DEDUCTION, "88")],
            EntrySource::Single,
        )
        .expect("先填一个数");
    let audits = entry_audit(&service).len();

    assert!(begin_edit(window, &page, row, col, cx));
    type_in_editor(window, &page, row, col, "999", cx);
    press(window, &page, cx, "escape");
    assert_eq!(editing(&page, window, cx), None, "编辑结束");
    assert_eq!(
        state(&page, cx, |page, cx| page.grid().read(cx).selected_cell(cx)),
        Some((row, col)),
        "这一格仍是选中的格"
    );
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(8_800),
        "值不变"
    );
    assert_eq!(entry_audit(&service).len(), audits, "没有新的日志");
    assert_eq!(
        state(&page, cx, |page, _| page.undo_depth()),
        0,
        "被放弃的不进撤销栈"
    );
    in_window(window, cx, |window, cx| {
        assert!(
            page.read(cx).grid().read(cx).table_is_focused(window, cx),
            "光标回到表格上"
        );
        assert!(
            window.try_find(cell_input_id("pay", row, col)).is_none(),
            "编辑框收掉了"
        );
    });
}

// ---------------------------------------------------------------------------
// 粘贴：先预览，确认才写入
// ---------------------------------------------------------------------------

/// 这一轮粘贴预览的内容（读一次，后面断言用）。
#[derive(Debug, Clone)]
struct PreviewTake {
    summary: String,
    error_line: Option<String>,
    rows: Vec<hr_ui::pages::pay::payroll::editing::PreviewRow>,
}

fn take_preview(page: &gpui_kit::Entity<PayrollPage>, cx: &mut TestAppContext) -> PreviewTake {
    state(page, cx, |page, cx| {
        let form = page.preview_form().expect("弹出粘贴的预览对话框").read(cx);
        PreviewTake {
            summary: form.summary().to_string(),
            error_line: form.error_line().map(str::to_string),
            rows: form.shown_rows(cx),
        }
    })
}

/// 选中一格、往剪贴板放一块（3 人 × 2 格）、按 Ctrl+V：先弹预览（将写入哪几格、从哪起铺开），点取消什么都不写；
/// 再点"粘贴"按钮来一次、点"确认写入"：写进 6 格，日志一条"来自粘贴"，撤销栈多一批；撤销把 6 格一起改回。
#[gpui_kit::test]
fn pasting_a_block_shows_a_preview_and_writes_only_after_confirm(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_run_of_included(&page, 3, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let people: Vec<EmployeeId> = (0..3).map(|k| employee_at(&page, row + k, cx)).collect();
    let (first_name, first_no) = state(&page, cx, |page, _| {
        let line = &page.lines()[row];
        (line.name.clone(), line.employee_no.clone())
    });
    let audits = entry_audit(&service).len();
    let block = "11.5\t22\n33\t44\n55\t66\n";

    select_cell(window, &page, row, attendance, cx);
    copy(cx, block);
    press(window, &page, cx, "ctrl-v");

    // 预览：汇总行写明几格、几个人几项、从哪起铺开；表里逐格列出原值和新值
    let preview = take_preview(&page, cx);
    assert_eq!(
        preview.summary,
        format!("将写入 6 格（3 人、2 项），从{first_name}（{first_no}）的「考勤扣款」起铺开。")
    );
    assert_eq!(preview.error_line, None);
    assert_eq!(preview.rows.len(), 6);
    assert_eq!(preview.rows[0].item_label, "考勤扣款");
    assert_eq!(
        (preview.rows[0].old.as_str(), preview.rows[0].new.as_str()),
        ("", "11.50")
    );
    assert_eq!(preview.rows[1].item_label, "驻村补贴");
    assert_eq!(preview.rows[1].new, "22.00");
    assert!(!preview.rows.iter().any(|row| row.problem));
    in_window(window, cx, |window, cx| {
        assert!(window.has_active_dialog(cx), "预览在对话框里");
        assert!(window.find("paste-form").visible());
        assert!(window.find("paste-summary").visible());
        assert!(
            window.try_find("paste-errors").is_none(),
            "没有错就没有红字"
        );
        assert_ne!(
            window.find("paste-confirm").disabled(),
            Some(true),
            "没有问题的格时确认按钮能点"
        );
    });
    // 这时还什么都没写
    assert_eq!(entry_audit(&service).len(), audits);
    assert_eq!(
        cents_of(&service, month, people[0], pay_item::ATTENDANCE_DEDUCTION),
        None
    );

    // 取消：什么都不写，光标回到表格
    click(window, &page, cx, "paste-cancel");
    assert!(state(&page, cx, |page, _| page.preview_form().is_none()));
    in_window(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx), "取消之后对话框关掉");
        assert!(
            page.read(cx).grid().read(cx).table_is_focused(window, cx),
            "对话框关掉之后光标回到表格上"
        );
    });
    assert_eq!(entry_audit(&service).len(), audits, "取消不写、不记日志");
    assert_eq!(
        state(&page, cx, |page, _| page.undo_depth()),
        0,
        "取消的不进撤销栈"
    );

    // 再来一次（工具行的"粘贴"按钮和 Ctrl+V 等价），确认写入
    select_cell(window, &page, row, attendance, cx);
    click(window, &page, cx, "payroll-paste");
    assert_eq!(take_preview(&page, cx).summary, preview.summary);
    click(window, &page, cx, "paste-confirm");
    let written = [(1_150, 2_200), (3_300, 4_400), (5_500, 6_600)];
    for (k, (first, second)) in written.into_iter().enumerate() {
        assert_eq!(
            cents_of(&service, month, people[k], pay_item::ATTENDANCE_DEDUCTION),
            Some(first),
            "第 {} 人的考勤扣款",
            k + 1
        );
        assert_eq!(
            cents_of(&service, month, people[k], pay_item::VILLAGE_ALLOWANCE),
            Some(second),
            "第 {} 人的驻村补贴",
            k + 1
        );
    }
    let audits_now = entry_audit(&service);
    assert_eq!(audits_now.len(), audits + 1, "一批一条日志：{audits_now:?}");
    let latest = audits_now.last().expect("有日志");
    assert!(
        latest.contains("3 人 6 格") && latest.ends_with("来自粘贴"),
        "{latest}"
    );
    assert_eq!(
        state(&page, cx, |page, _| page.undo_depth()),
        1,
        "这一块进撤销栈"
    );
    in_window(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx), "写入之后对话框关掉");
        assert!(
            page.read(cx).grid().read(cx).table_is_focused(window, cx),
            "光标回到表格上"
        );
    });
    assert_eq!(
        displayed(&page, row, attendance, cx).as_deref(),
        Some("11.50"),
        "表格按服务层返回的新数据显示"
    );

    // 撤销：6 格一起改回原值（空）；重做：6 格都回来
    press(window, &page, cx, "ctrl-z");
    assert_eq!(
        cents_of(&service, month, people[2], pay_item::VILLAGE_ALLOWANCE),
        None,
        "撤销把整块一起改回"
    );
    assert_eq!(
        (
            state(&page, cx, |page, _| page.undo_depth()),
            state(&page, cx, |page, _| page.redo_depth())
        ),
        (0, 1)
    );
    assert_eq!(
        entry_audit(&service).len(),
        audits + 2,
        "撤销也经服务层、有日志"
    );
    press(window, &page, cx, "ctrl-y");
    assert_eq!(
        cents_of(&service, month, people[2], pay_item::VILLAGE_ALLOWANCE),
        Some(6_600)
    );
    assert_eq!(state(&page, cx, |page, _| page.undo_depth()), 1);
}

/// 粘贴的一块里有一格是"abc"：预览里那一格标出来、另起一行红字，确认键是灰的；勾上"只看有问题的格"只剩它；
/// 取消之后表格没变。
#[gpui_kit::test]
fn a_paste_with_a_bad_cell_is_marked_and_cannot_be_confirmed(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_run_of_included(&page, 3, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let people: Vec<EmployeeId> = (0..3).map(|k| employee_at(&page, row + k, cx)).collect();
    let audits = entry_audit(&service).len();

    select_cell(window, &page, row, attendance, cx);
    copy(cx, "11.5\t22\nabc\t44\n55\t66\n");
    press(window, &page, cx, "ctrl-v");

    let preview = take_preview(&page, cx);
    assert_eq!(
        preview.error_line.as_deref(),
        Some("有 1 格有问题，这一块不会写入。")
    );
    assert!(
        preview.summary.starts_with("将写入 5 格（3 人、2 项）"),
        "{}",
        preview.summary
    );
    assert_eq!(preview.rows.len(), 6, "有问题的格也在表里，逐格标出来");
    let bad = preview
        .rows
        .iter()
        .find(|row| row.problem)
        .expect("有一格标成问题");
    assert_eq!(bad.note, "不是金额，请写成 1234.56 这样的数字");
    assert_eq!(bad.note_kind, NoteKind::Problem);
    assert!(bad.new.is_empty(), "不是金额的格没有新值");
    assert_eq!(
        bad.employee_no,
        state(&page, cx, |page, _| page.lines()[row + 1]
            .employee_no
            .clone())
    );
    in_window(window, cx, |window, _| {
        assert!(window.find("paste-errors").visible(), "红字画出来");
        assert_eq!(
            window.find("paste-confirm").disabled(),
            Some(true),
            "有错整批不写：确认键是灰的"
        );
    });

    // 只看有问题的格：表里只剩那一格；取消勾选又都回来
    click(window, &page, cx, "paste-only-problems");
    let only = take_preview(&page, cx);
    assert_eq!(only.rows.len(), 1);
    assert!(only.rows[0].problem);
    click(window, &page, cx, "paste-only-problems");
    assert_eq!(take_preview(&page, cx).rows.len(), 6);

    // 关掉预览：表格没变、没有日志
    click(window, &page, cx, "paste-cancel");
    assert!(state(&page, cx, |page, _| page.preview_form().is_none()));
    for employee in &people {
        assert_eq!(
            cents_of(&service, month, *employee, pay_item::ATTENDANCE_DEDUCTION),
            None
        );
    }
    assert_eq!(entry_audit(&service).len(), audits);
    assert_eq!(state(&page, cx, |page, _| page.undo_depth()), 0);
}

/// 预览被 Esc 关掉：什么都不写，页面知道预览已经不在了，光标回到表格。
#[gpui_kit::test]
fn escape_closes_the_preview_without_writing(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_run_of_included(&page, 2, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let employee = employee_at(&page, row, cx);

    select_cell(window, &page, row, attendance, cx);
    copy(cx, "11\t22\n33\t44\n");
    press(window, &page, cx, "ctrl-v");
    assert!(state(&page, cx, |page, _| page.preview_form().is_some()));
    press(window, &page, cx, "escape");
    assert!(
        state(&page, cx, |page, _| page.preview_form().is_none()),
        "页面知道预览已经不在了"
    );
    in_window(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx));
        assert!(page.read(cx).grid().read(cx).table_is_focused(window, cx));
    });
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        None
    );
    assert!(entry_audit(&service).is_empty());
}

/// 落点和跳过：起点落在只读的格上时挪到右边第一个可编辑的列；块里落在只读列上的格、越出右边界的格都丢弃，
/// 汇总行写明跳过几格；写得进的那几格照常确认写入（文字项的备注也在内）。
#[gpui_kit::test]
fn what_lands_on_read_only_cells_or_overflows_is_skipped_and_counted(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_run_of_included(&page, 1, cx);
    let employee = employee_at(&page, row, cx);
    let annual = column_of(&page, pay_item::ANNUAL_SALARY, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let remark = column_of(&page, pay_item::REMARK, cx);
    assert!(
        annual < attendance,
        "年度薪酬在考勤扣款的左边（都是只读的中间那几列）"
    );

    // 起点落在只读的"年度薪酬"上：挪到右边第一个可编辑的列（考勤扣款），两格都写得进
    select_cell(window, &page, row, annual, cx);
    copy(cx, "11\t22\n");
    press(window, &page, cx, "ctrl-v");
    let preview = take_preview(&page, cx);
    assert!(
        preview.summary.starts_with("将写入 2 格（1 人、2 项），从"),
        "{}",
        preview.summary
    );
    assert!(
        preview.summary.contains("的「考勤扣款」起铺开。"),
        "{}",
        preview.summary
    );
    click(window, &page, cx, "paste-cancel");

    // 从考勤扣款起铺三格：第三格落在只读的应发工资上，丢弃、计入跳过
    select_cell(window, &page, row, attendance, cx);
    copy(cx, "11\t22\t33\n");
    press(window, &page, cx, "ctrl-v");
    let preview = take_preview(&page, cx);
    assert_eq!(preview.rows.len(), 2, "只列写得进的两格");
    assert!(
        preview
            .summary
            .ends_with("起铺开；跳过 1 格（只读列或越界）。"),
        "{}",
        preview.summary
    );
    click(window, &page, cx, "paste-confirm");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(1_100)
    );
    assert_eq!(
        cents_of(&service, month, employee, pay_item::VILLAGE_ALLOWANCE),
        Some(2_200)
    );

    // 从备注（最后一列）起铺三格：后两格越出右边界，丢弃、计入跳过；备注是文字项，原样写入
    select_cell(window, &page, row, remark, cx);
    copy(cx, "甲\t乙\t丙\n");
    press(window, &page, cx, "ctrl-v");
    let preview = take_preview(&page, cx);
    assert_eq!(preview.rows.len(), 1);
    assert_eq!(
        (preview.rows[0].old.as_str(), preview.rows[0].new.as_str()),
        ("", "甲")
    );
    assert!(
        preview
            .summary
            .ends_with("的「备注」起铺开；跳过 2 格（只读列或越界）。"),
        "{}",
        preview.summary
    );
    click(window, &page, cx, "paste-confirm");
    assert_eq!(remark_of(&service, month, employee), "甲");
    assert_eq!(
        state(&page, cx, |page, _| page.undo_depth()),
        2,
        "两次确认两批"
    );
}

// ---------------------------------------------------------------------------
// 撤销 / 重做
// ---------------------------------------------------------------------------

/// Ctrl+Z 撤销一批、Ctrl+Y 重做，都经服务层（服务层里的数跟着变、日志里各多一条）；栈空时按键没反应、
/// 按钮是灰的；按钮点得动；改了新的一批之后重做栈清空。
#[gpui_kit::test]
fn ctrl_z_undoes_and_ctrl_y_redoes_through_the_service(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_included_row(&page, cx);
    let employee = employee_at(&page, row, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let village = column_of(&page, pay_item::VILLAGE_ALLOWANCE, cx);
    let audits = entry_audit(&service).len();
    assert_eq!(audits, 0, "新建的月份还没有改过手工项");

    // 栈空：按键没反应，按钮是灰的
    press(window, &page, cx, "ctrl-z");
    press(window, &page, cx, "ctrl-y");
    assert!(entry_audit(&service).is_empty());
    in_window(window, cx, |window, _| {
        assert_eq!(window.find("payroll-undo").disabled(), Some(true));
        assert_eq!(window.find("payroll-redo").disabled(), Some(true));
    });

    // 改一格，撤销，重做
    edit_and_enter(window, &page, row, attendance, "150", cx);
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(15_000)
    );
    in_window(window, cx, |window, _| {
        assert_ne!(
            window.find("payroll-undo").disabled(),
            Some(true),
            "有可撤销的批次"
        );
        assert_eq!(
            window.find("payroll-redo").disabled(),
            Some(true),
            "还没有可重做的"
        );
    });
    press(window, &page, cx, "ctrl-z");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        None,
        "撤销回到原值（服务层里的数也回来了）"
    );
    assert_eq!(
        entry_audit(&service).len(),
        2,
        "撤销也经服务层，日志里多一条"
    );
    assert_eq!(displayed(&page, row, attendance, cx).as_deref(), Some(""));
    assert_eq!(
        (
            state(&page, cx, |page, _| page.undo_depth()),
            state(&page, cx, |page, _| page.redo_depth())
        ),
        (0, 1)
    );
    press(window, &page, cx, "ctrl-y");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(15_000)
    );
    assert_eq!(entry_audit(&service).len(), 3);
    assert_eq!(state(&page, cx, |page, _| page.redo_depth()), 0);

    // 按钮也一样：点撤销、点重做
    click(window, &page, cx, "payroll-undo");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        None
    );
    assert_eq!(state(&page, cx, |page, _| page.redo_depth()), 1);
    in_window(window, cx, |window, cx| {
        assert!(
            page.read(cx).grid().read(cx).table_is_focused(window, cx),
            "点按钮撤销之后光标回到表格上，接着按 Ctrl+Z 才接得到"
        );
    });
    click(window, &page, cx, "payroll-redo");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(15_000)
    );

    // 再改一格：撤销两次，第二次栈空了不动；改了新的，原来撤销的不能重做
    edit_and_enter(window, &page, row, village, "7", cx);
    assert_eq!(
        cents_of(&service, month, employee, pay_item::VILLAGE_ALLOWANCE),
        Some(700)
    );
    press(window, &page, cx, "ctrl-z");
    press(window, &page, cx, "ctrl-z");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::VILLAGE_ALLOWANCE),
        None
    );
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        None,
        "两批都撤销了"
    );
    let undone = entry_audit(&service).len();
    press(window, &page, cx, "ctrl-z");
    assert_eq!(entry_audit(&service).len(), undone, "栈空时按键没反应");
    assert_eq!(state(&page, cx, |page, _| page.undo_depth()), 0);
    assert_eq!(state(&page, cx, |page, _| page.redo_depth()), 2);
    press(window, &page, cx, "ctrl-y");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(15_000),
        "重做一次回来一批"
    );
    edit_and_enter(window, &page, row, village, "9", cx);
    assert_eq!(
        state(&page, cx, |page, _| page.redo_depth()),
        0,
        "改了新的一批，重做栈清空"
    );
    in_window(window, cx, |window, _| {
        assert_eq!(window.find("payroll-redo").disabled(), Some(true));
    });
}

/// 撤销只管正在看的那个月份：在两个月里各改一格，撤销栈各记各的；已封账月份的栈不能再动。
#[gpui_kit::test]
fn undo_stacks_are_kept_per_month(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let first = create_first_month(window, &service, &page, cx);
    let second = next_month(&service);
    create_next_through_page(
        window,
        &page,
        &day_text(day(&format!("{}-15", second.display()))),
        cx,
    );
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(second)
    );
    let row = first_included_row(&page, cx);
    let col = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let employee = employee_at(&page, row, cx);
    edit_and_enter(window, &page, row, col, "50", cx);
    assert_eq!(state(&page, cx, |page, _| page.undo_depth()), 1);

    // 切到上个月：那边还没有改过，撤销是灰的；改一格，两个月的栈各记各的
    click(window, &page, cx, "payroll-prev-month");
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(first)
    );
    assert_eq!(state(&page, cx, |page, _| page.undo_depth()), 0);
    let first_row = first_included_row(&page, cx);
    let first_employee = employee_at(&page, first_row, cx);
    edit_and_enter(window, &page, first_row, col, "60", cx);
    press(window, &page, cx, "ctrl-z");
    assert_eq!(
        cents_of(
            &service,
            first,
            first_employee,
            pay_item::ATTENDANCE_DEDUCTION
        ),
        None,
        "撤销的是上个月的那一批"
    );
    assert_eq!(
        cents_of(&service, second, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(5_000),
        "下个月的那一笔不受影响"
    );
    click(window, &page, cx, "payroll-next-month");
    assert_eq!(
        state(&page, cx, |page, _| page.undo_depth()),
        1,
        "回到下个月，它的栈还在"
    );
    assert_eq!(state(&page, cx, |page, _| page.redo_depth()), 0);
}

// ---------------------------------------------------------------------------
// 没保存就切走、已封账的月份
// ---------------------------------------------------------------------------

/// 编辑中打了字、不确认就点"下个月"（界面分册 2.1.4）：内容合法——先确认写入再切过去（服务层里有这一格，
/// 日志记"单格"）；内容不合法——留在本月、还在编辑、原因画在底部说明行，什么都不写；改正之后再切就走得成；
/// 进了编辑但文字没改——不写、不记日志，直接切。
///
/// 这时页面还会弹一条提醒通知（"这一格的内容还没保存（有问题）……"）：通知在无头测试里读不到——组件库 1.0.0 的
/// 通知列表不对外（`gpui-component` `src/root.rs` 的 `WindowState` 是 crate 私有的），通知条又是普通文字、没有
/// 无障碍名称；这里没有断言它，靠真实窗口截图核对（界面分册 6.5）。
#[gpui_kit::test]
fn switching_months_with_an_open_cell_commits_it_or_blocks(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let first = create_first_month(window, &service, &page, cx);
    make_the_month_calculable(window, &service, &shell, &page, cx);
    let second = first.next().expect("下一个月");
    create_next_through_page(
        window,
        &page,
        &day_text(day(&format!("{}-15", second.display()))),
        cx,
    );
    click(window, &page, cx, "payroll-prev-month");
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(first),
        "回到第一个月"
    );
    let row = first_computed_row(&page, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let employee = employee_at(&page, row, cx);
    let audits = entry_audit(&service).len();

    // 内容合法：切月份之前先写入，再切过去
    assert!(begin_edit(window, &page, row, attendance, cx));
    type_in_editor(window, &page, row, attendance, "150", cx);
    assert_eq!(editing(&page, window, cx), Some((row, attendance)));
    click(window, &page, cx, "payroll-next-month");
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(second),
        "写入之后切到下个月"
    );
    assert_eq!(
        cents_of(&service, first, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(15_000),
        "切走之前这一格已经写进去了"
    );
    let written = entry_audit(&service);
    assert_eq!(written.len(), audits + 1, "一批一条日志：{written:?}");
    let latest = written.last().expect("有日志");
    assert!(
        latest.contains("1 人 1 格") && latest.ends_with("来自单格"),
        "{latest}"
    );
    assert_eq!(editing(&page, window, cx), None, "切过去之后不在编辑");

    // 内容不合法：留在本月、还在编辑、原因写在底部说明行，什么都不写
    click(window, &page, cx, "payroll-prev-month");
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(first)
    );
    assert!(begin_edit(window, &page, row, attendance, cx));
    type_in_editor(window, &page, row, attendance, "abc", cx);
    click(window, &page, cx, "payroll-next-month");
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(first),
        "内容有问题就留在本月"
    );
    assert_eq!(
        editing(&page, window, cx),
        Some((row, attendance)),
        "还在这一格的编辑里"
    );
    assert_eq!(editor_text(&page, window, cx), "abc", "打的字还在");
    let problem = state(&page, cx, |page, _| page.cell_problem().map(str::to_string));
    assert!(
        problem
            .as_deref()
            .is_some_and(|text| text.starts_with("考勤扣款（")),
        "底部说明行写着是哪一项、谁：{problem:?}"
    );
    in_window(window, cx, |window, _| {
        assert!(
            window.find("payroll-cell-problem").visible(),
            "原因画在底部说明行"
        );
    });
    assert_eq!(
        cents_of(&service, first, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(15_000),
        "有问题的内容没写"
    );
    assert_eq!(entry_audit(&service).len(), audits + 1, "没写也就不记日志");

    // 改正之后再切：先写入，再走
    type_in_editor(window, &page, row, attendance, "160", cx);
    click(window, &page, cx, "payroll-next-month");
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(second)
    );
    assert_eq!(
        cents_of(&service, first, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(16_000)
    );
    assert_eq!(entry_audit(&service).len(), audits + 2);

    // 进了编辑、文字没改：不写、不记日志，直接切
    click(window, &page, cx, "payroll-prev-month");
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(first)
    );
    assert!(begin_edit(window, &page, row, attendance, cx));
    click(window, &page, cx, "payroll-next-month");
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(second),
        "文字没改就直接切"
    );
    assert_eq!(entry_audit(&service).len(), audits + 2, "没有写入");
    assert_eq!(editing(&page, window, cx), None);
}

/// 编辑中点了左侧菜单的别的页面（界面分册 2.1.4："这时切月份、点别的页面"）。页面的切换不经工资表页（外壳的事），
/// 拦不住"走"；靠的是组件"鼠标在编辑框外面按下就交出来裁定"：内容合法——切走之前先写入；内容有问题——这一格留在
/// 编辑里（描红）、什么都不写，回到这一页还看得见打的字和原因，点进编辑框改正之后照常写入。点侧栏之后光标在侧栏上，
/// 所以回来后要先点一下编辑框才打得了字（和真人一样）。通知在无头测试里读不到（见上一条的说明）。
#[gpui_kit::test]
fn leaving_for_another_page_with_an_open_cell_commits_it_or_keeps_it(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_included_row(&page, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let employee = employee_at(&page, row, cx);
    let editor = cell_input_id("pay", row, attendance);
    let audits = entry_audit(&service).len();

    // 内容合法：切走之前先写入
    assert!(begin_edit(window, &page, row, attendance, cx));
    type_in_editor(window, &page, row, attendance, "150", cx);
    click_nav_item(window, "薪酬标准", &page, cx);
    assert_eq!(
        shown_page(&shell, cx),
        Page::SalaryStandards,
        "点了左侧菜单就切到那一页"
    );
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(15_000),
        "切到别的页面之前这一格已经写进去了"
    );
    let written = entry_audit(&service);
    assert_eq!(written.len(), audits + 1, "一批一条日志：{written:?}");
    assert!(
        written
            .last()
            .is_some_and(|line| line.ends_with("来自单格"))
    );
    assert_eq!(editing(&page, window, cx), None, "写入之后不在编辑");

    // 回到工资表：这一格显示新的数
    click_nav_item(window, "工资表", &page, cx);
    assert_eq!(shown_page(&shell, cx), Page::Payroll);
    assert_eq!(
        displayed(&page, row, attendance, cx).as_deref(),
        Some("150.00")
    );

    // 内容有问题：什么都不写，这一格留在编辑里
    assert!(begin_edit(window, &page, row, attendance, cx));
    type_in_editor(window, &page, row, attendance, "abc", cx);
    click_nav_item(window, "薪酬标准", &page, cx);
    assert_eq!(shown_page(&shell, cx), Page::SalaryStandards);
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(15_000),
        "有问题的内容没写"
    );
    assert_eq!(entry_audit(&service).len(), audits + 1, "没写也就不记日志");
    assert_eq!(
        editing(&page, window, cx),
        Some((row, attendance)),
        "这一格还在编辑里，等人回来改"
    );
    assert_eq!(editor_text(&page, window, cx), "abc", "打的字还在");
    let problem = state(&page, cx, |page, _| page.cell_problem().map(str::to_string));
    assert!(
        problem
            .as_deref()
            .is_some_and(|text| text.starts_with("考勤扣款（")),
        "原因记着是哪一项、谁：{problem:?}"
    );

    // 回到工资表：编辑框还画着，原因画在底部说明行
    click_nav_item(window, "工资表", &page, cx);
    assert_eq!(shown_page(&shell, cx), Page::Payroll);
    in_window(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.find(editor.clone()).visible(), "编辑框还画着");
        assert!(
            window.find("payroll-cell-problem").visible(),
            "原因画在底部说明行"
        );
    });

    // 点进编辑框、改正、回车：照常写入
    click(window, &page, cx, editor);
    type_in_editor(window, &page, row, attendance, "160", cx);
    press(window, &page, cx, "enter");
    leave_any_editor(window, &page, cx);
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(16_000)
    );
    assert_eq!(entry_audit(&service).len(), audits + 2);
    in_window(window, cx, |window, _| {
        assert!(window.try_find("payroll-cell-problem").is_none());
    });
}

/// 已封账的月份对编辑也是只读的：进不了编辑（页面的方法、双击都不行），Ctrl+V 不弹预览，粘贴、导入、撤销、
/// 重做都不画，服务层也拒绝；封账之前记下的撤销栈在这个月份上用不上。
#[gpui_kit::test]
fn a_closed_month_is_read_only_for_editing(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    // 这个库是 `pay_service` 的空库，场景月份是第一个月：没有先前的月份占着同一个税款所属期
    // （原先用示例库时，要先把示例的编辑中月份封掉才不拦场景月份的封账）
    let month = create_first_month(window, &service, &page, cx);
    make_the_month_calculable(window, &service, &shell, &page, cx);
    let row = first_computed_row(&page, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let employee = employee_at(&page, row, cx);
    // 封账之前先改一格：这个月的撤销栈里有一批
    edit_and_enter(window, &page, row, attendance, "150", cx);
    assert_eq!(state(&page, cx, |page, _| page.undo_depth()), 1);
    let audits = entry_audit(&service).len();

    // 算不出来的人不计发，重算一遍，然后封账（说明了拿不到扣缴端的数，就不拦）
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
    let planned = view.period.planned_pay_date;
    service
        .close_period(month, planned, "测试：拿不到扣缴端的数")
        .expect("封账");
    touch_hub(&shell, cx);
    settle(window, &page, cx);

    // 页面的方法进不了编辑；双击也不出编辑框
    assert!(
        !begin_edit(window, &page, row, attendance, cx),
        "已封账的月份进不了编辑"
    );
    in_window(window, cx, |window, cx| {
        assert_eq!(
            page.read(cx).view().expect("工资表").period.status,
            PeriodStatus::Closed
        );
        assert!(page.read(cx).grid().read(cx).is_read_only(), "整表只读");
        page.read(cx)
            .grid()
            .clone()
            .update(cx, |grid, cx| grid.scroll_to_column(attendance, cx));
        window.render_frame(cx);
        window.double_click(cell_id(row, attendance), cx);
    });
    settle(window, &page, cx);
    assert_eq!(
        editing(&page, window, cx),
        None,
        "已封账的月份双击不出编辑框"
    );
    in_window(window, cx, |window, _| {
        assert!(
            window
                .try_find(cell_input_id("pay", row, attendance))
                .is_none(),
            "没有画编辑框"
        );
    });

    // Ctrl+V：不弹预览
    select_cell(window, &page, row, attendance, cx);
    copy(cx, "1\t2\n");
    press(window, &page, cx, "ctrl-v");
    assert!(
        state(&page, cx, |page, _| page.preview_form().is_none()),
        "已封账的月份 Ctrl+V 不弹预览"
    );
    in_window(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx));
    });

    // 粘贴、导入、撤销、重做都不画；底部说明行、导出还在
    in_window(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.find("payroll-hint").visible(), "底部说明行还在");
        assert!(window.find("payroll-counts").visible());
        assert!(window.find("payroll-export").visible());
        for id in [
            "payroll-paste",
            "payroll-import",
            "payroll-undo",
            "payroll-redo",
        ] {
            assert!(window.try_find(id).is_none(), "{id} 不该再画出来");
        }
    });
    assert_eq!(
        state(&page, cx, |page, _| page.undo_depth()),
        0,
        "已封账的月份没有可以撤销的"
    );
    press(window, &page, cx, "ctrl-z");
    assert_eq!(entry_audit(&service).len(), audits, "Ctrl+Z 什么都不做");

    // 服务层也拒绝（界面拦不住的路它自己拦）
    let error = service
        .set_entries(
            month,
            &[change(employee, pay_item::ATTENDANCE_DEDUCTION, "1")],
            EntrySource::Single,
        )
        .expect_err("已封账的月份服务层拒绝修改");
    assert!(error.to_string().contains("封账"), "{error}");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(15_000),
        "封账之后这一格没再变过"
    );
}

// ---------------------------------------------------------------------------
// 从文件导入：走同一个预览
// ---------------------------------------------------------------------------

/// 导出这个月的工资表，返回写出的文件。`hr-ui` 的测试依赖里没有能写 Excel 的库（界面分册 6.1），
/// 所以导入用的文件由服务层的公开方法写；路径、文件名都是编造的。
fn exported_sheet(service: &HrService, month: PayMonth, dir: &FilesDir) -> PathBuf {
    let path = dir.path().join("编造的公司工资表");
    service
        .export_payroll(month, &path, false)
        .expect("导出工资表");
    let file = path.with_extension("xlsx");
    assert!(file.is_file(), "导出写出了文件：{}", file.display());
    file
}

/// "从文件导入…"走和粘贴同一个预览：读文件在后台，取回预览弹出同一个对话框（汇总行写文件名、"只取手工列"），
/// 表里是原来的数和文件里的数；确认之前什么都不写，点"确认写入"才写，日志记"导入"，这一批进撤销栈，撤销改回。
#[gpui_kit::test]
fn an_imported_file_goes_through_the_same_preview(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    make_the_month_calculable(window, &service, &shell, &page, cx);
    let row = first_computed_row(&page, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let employee = employee_at(&page, row, cx);
    let (name, employee_no) = state(&page, cx, |page, _| {
        let line = &page.lines()[row];
        (line.name.clone(), line.employee_no.clone())
    });
    service
        .set_entries(
            month,
            &[change(employee, pay_item::ATTENDANCE_DEDUCTION, "321.05")],
            EntrySource::Single,
        )
        .expect("先填一格再导出");
    let dir = temp_dir();
    let file = exported_sheet(&service, month, &dir);

    // 导出之后库里改成别的数：导入要把它改回文件里的数
    service
        .set_entries(
            month,
            &[change(employee, pay_item::ATTENDANCE_DEDUCTION, "777")],
            EntrySource::Single,
        )
        .expect("改成别的数");
    touch_hub(&shell, cx);
    settle(window, &page, cx);
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(77_700)
    );
    let audits = entry_audit(&service).len();

    // 读文件放在后台：调下去的这一刻标着"在导入"
    in_window(window, cx, |window, cx| {
        page.update(cx, |page, cx| page.import_from(file.clone(), window, cx));
        assert!(page.read(cx).importing(), "读文件的时候标着在导入");
    });
    settle(window, &page, cx);
    assert!(
        !state(&page, cx, |page, _| page.importing()),
        "读完之后标志清掉"
    );

    // 和粘贴同一个预览对话框
    let preview = take_preview(&page, cx);
    let file_name = file
        .file_name()
        .expect("有文件名")
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        preview.summary,
        format!(
            "从文件「{file_name}」导入：将写入 1 格（1 人、1 项）。只取手工列，按姓名认人，读的是文件的第一张工作表。"
        )
    );
    assert_eq!(preview.error_line, None);
    assert_eq!(preview.rows.len(), 1, "{:?}", preview.rows);
    let only = &preview.rows[0];
    assert_eq!(
        (
            only.employee_no.as_str(),
            only.name.as_str(),
            only.item_label.as_str()
        ),
        (employee_no.as_str(), name.as_str(), "考勤扣款")
    );
    assert_eq!(
        (only.old.as_str(), only.new.as_str()),
        ("777.00", "321.05"),
        "{only:?}"
    );
    assert!(!only.problem);
    in_window(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "预览在对话框里");
        assert!(window.find("paste-form").visible());
        assert!(window.find("paste-summary").visible());
        assert!(window.find("paste-only-problems").visible());
        assert!(
            window.try_find("paste-errors").is_none(),
            "没有错就没有红字"
        );
        assert_ne!(window.find("paste-confirm").disabled(), Some(true));
    });
    assert_eq!(entry_audit(&service).len(), audits, "确认之前不写");

    // 确认写入：按服务层返回的新数据显示，日志记"导入"，这一批进撤销栈
    click(window, &page, cx, "paste-confirm");
    assert!(state(&page, cx, |page, _| page.preview_form().is_none()));
    in_window(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx), "写入之后对话框关掉");
        assert!(
            page.read(cx).grid().read(cx).table_is_focused(window, cx),
            "光标回到表格上"
        );
    });
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(32_105)
    );
    assert_eq!(
        displayed(&page, row, attendance, cx).as_deref(),
        Some("321.05")
    );
    let written = entry_audit(&service);
    assert_eq!(written.len(), audits + 1, "一批一条日志：{written:?}");
    let latest = written.last().expect("有日志");
    assert!(
        latest.contains("1 人 1 格") && latest.ends_with("来自导入"),
        "{latest}"
    );
    assert_eq!(state(&page, cx, |page, _| page.undo_depth()), 1);

    // 撤销：改回 777。撤销也经服务层、有日志；服务层的来源只有单格、粘贴、导入三种，
    // 所以这一条沿用那一批的来源"导入"（交付说明里写了这一条）
    press(window, &page, cx, "ctrl-z");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(77_700)
    );
    assert_eq!(
        (
            state(&page, cx, |page, _| page.undo_depth()),
            state(&page, cx, |page, _| page.redo_depth())
        ),
        (0, 1)
    );
    let latest = entry_audit(&service).pop().expect("撤销也记日志");
    assert!(latest.ends_with("来自导入"), "{latest}");
}

/// 导入的文件里有按姓名认不出人的行——服务层整批拒绝：弹出的只有逐条的原因和"关闭"，没有"确认写入"；
/// 点"关闭"什么都不写、不记日志。认不出人用真实的情况造：文件是导出的工资表，导出之后档案里多了一个同名的
/// 人（姓名、工号是编造的），导入按姓名认人，那一行就认不出是哪一位。读不了的文件不开对话框。
#[gpui_kit::test]
fn an_import_the_service_rejects_lists_its_reasons_and_writes_nothing(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    make_the_month_calculable(window, &service, &shell, &page, cx);
    let row = first_computed_row(&page, cx);
    let employee = employee_at(&page, row, cx);
    let name = state(&page, cx, |page, _| page.lines()[row].name.clone());
    let dir = temp_dir();
    let file = exported_sheet(&service, month, &dir);

    // 档案里多了一个同名的人：文件里那一行认不出是哪一位
    register_employee(&service, "", &name, "2026-01-05");
    let audits = entry_audit(&service).len();
    in_window(window, cx, |window, cx| {
        page.update(cx, |page, cx| page.import_from(file.clone(), window, cx));
    });
    settle(window, &page, cx);

    let (refusals, summary) = state(&page, cx, |page, cx| {
        let form = page.preview_form().expect("弹出被拒的说明").read(cx);
        (form.refusals().to_vec(), form.summary().to_string())
    });
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert!(
        refusals[0].contains(&format!("叫「{name}」的有 2 人"))
            && refusals[0].contains("认不出是哪一位"),
        "{}",
        refusals[0]
    );
    assert!(
        summary.contains("不能导入") && summary.contains("什么都没有写入"),
        "{summary}"
    );
    in_window(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(window.find("paste-form").visible());
        // 只有一条原因时内容区按内容的高度收起来，不再占满定下来的 440px（2026-12-25 真实窗口里下面空着一大块）
        let body_height = f32::from(window.find("paste-form-body").bounds().size.height);
        assert!(
            body_height < 220.,
            "只有一条原因时对话框内容区应当按内容收起来，实际高 {body_height}px"
        );
        assert!(
            window
                .find(ElementId::from(("paste-refusal", 0usize)))
                .visible(),
            "原因逐条画出来"
        );
        assert!(window.find("dialog-close").visible(), "只有关闭");
        for id in [
            "paste-confirm",
            "paste-cancel",
            "paste-only-problems",
            "paste-preview",
        ] {
            assert!(window.try_find(id).is_none(), "被拒的导入没有 {id}");
        }
        // "关闭"在 1366 × 768 的窗口里够得着
        let window_height = f32::from(window.bounds().size.height);
        let close = window.find("dialog-close").bounds();
        let close_bottom = f32::from(close.origin.y + close.size.height);
        assert!(
            close_bottom <= window_height,
            "关闭按钮跑到了窗口外面：底边 {close_bottom}，窗口高 {window_height}"
        );
    });
    assert_eq!(entry_audit(&service).len(), audits, "什么都没写");
    assert_eq!(
        cents_of(&service, month, employee, pay_item::ATTENDANCE_DEDUCTION),
        None,
        "这一格本来就没有数，导入被拒之后也没有"
    );

    // 关掉：光标回到表格
    click(window, &page, cx, "dialog-close");
    assert!(state(&page, cx, |page, _| page.preview_form().is_none()));
    in_window(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx), "关闭之后对话框不在了");
        assert!(
            page.read(cx).grid().read(cx).table_is_focused(window, cx),
            "光标回到表格上"
        );
    });

    // 读不了的文件：不开对话框（页面弹一条出错通知，通知本身在无头测试里读不到，见上面切月份那条的说明），
    // 读完之后"在导入"的标志照常清掉，不写、不记日志
    let missing = dir.path().join("不存在的文件.xlsx");
    in_window(window, cx, |window, cx| {
        page.update(cx, |page, cx| page.import_from(missing.clone(), window, cx));
    });
    settle(window, &page, cx);
    assert!(
        state(&page, cx, |page, _| page.preview_form().is_none()),
        "读不了的文件不开对话框"
    );
    assert!(!state(&page, cx, |page, _| page.importing()));
    in_window(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx));
    });
    assert_eq!(entry_audit(&service).len(), audits);
}

/// 整批被拒的导入一次报很多条原因时（认不出人的行一行一条，上不封顶）：逐条原因放在带滚动条的滚动容器里，
/// 每一条保持自然高度、不被压扁；滚到底之后最后一条进了可视区，"关闭"一直在窗口里够得着（`AGENTS.md` 第 10 节
/// "对话框里的表单要限高滚动""滚动条要显式要"）。
#[gpui_kit::test]
fn many_refusal_reasons_scroll_inside_the_dialog_and_the_last_one_can_be_reached(
    cx: &mut TestAppContext,
) {
    const REASONS: usize = 30;
    let (window, service, _shell, page) = open_payroll(cx);
    create_first_month(window, &service, &page, cx);
    let refused = Issues {
        errors: (1..=REASONS)
            .map(|row| {
                DomainError::new(
                    hr_app::pay::sheet_import::FIELD_NAME_COLUMN,
                    format!(
                        "第 {row} 行：找不到叫「编造某{row}」的员工；导入按姓名认人，请核对姓名"
                    ),
                )
            })
            .collect(),
        warnings: Vec::new(),
    };
    in_window(window, cx, |window, cx| {
        page.update(cx, |page, cx| {
            page.import_previewed(
                PathBuf::from("编造的工资表.xlsx"),
                Err(AppError::Issues(refused)),
                window,
                cx,
            )
        });
    });
    settle(window, &page, cx);
    let first = ElementId::from(("paste-refusal", 0usize));
    let last = ElementId::from(("paste-refusal", REASONS - 1));

    in_window(window, cx, |window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
        assert!(window.has_active_dialog(cx), "被拒的导入在对话框里");
        assert_eq!(
            page.read(cx)
                .preview_form()
                .map_or(0, |form| form.read(cx).refusals().len()),
            REASONS
        );
        // 逐条原因在带滚动条的滚动容器里：每一条保持自然高度（一行字 18px），加起来比可视区高，才滚得动
        let list = window.find("paste-refusals").bounds();
        let list_height = f32::from(list.size.height);
        assert!(
            list_height >= 100.,
            "逐条原因的可视区只有 {list_height}px 高"
        );
        let mut total = 0.;
        for ix in 0..REASONS {
            let height = f32::from(
                window
                    .find(ElementId::from(("paste-refusal", ix)))
                    .bounds()
                    .size
                    .height,
            );
            assert!(height >= 18., "第 {ix} 条只有 {height}px 高，是被压缩了");
            total += height;
        }
        assert!(
            total > list_height,
            "{REASONS} 条共 {total}px，应超出可视高 {list_height}px，这样才滚得动"
        );
        // 还没滚的时候：第一条在可视区里，最后一条在可视区下面——这一幕才成立
        assert!(window.find(first.clone()).visible());
        assert!(
            !window.find(last.clone()).visible(),
            "还没滚的时候最后一条看不见"
        );
    });

    // 像使用者那样把滚轮放在逐条原因上往下滚（往下滚的滚动量是负的），等滚动动画停稳
    in_window(window, cx, |window, cx| {
        window.scroll(
            "paste-refusals",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-4000.))),
            cx,
        );
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    in_window(window, cx, |window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
        // 滚到底：最后一条进了可视区、整个儿落在里面；第一条滚出去了（真的滚了）
        let list = window.find("paste-refusals").bounds();
        let line = window.find(last.clone()).bounds();
        let (top, bottom) = (
            f32::from(line.origin.y),
            f32::from(line.origin.y + line.size.height),
        );
        let (list_top, list_bottom) = (
            f32::from(list.origin.y),
            f32::from(list.origin.y + list.size.height),
        );
        assert!(
            window.find(last.clone()).visible(),
            "滚到底之后最后一条看得见：{top:?}–{bottom:?}，可视区 {list_top:?}–{list_bottom:?}"
        );
        assert!(
            top >= list_top - 0.5 && bottom <= list_bottom + 0.5,
            "最后一条应整个儿落在可视区里：{top:?}–{bottom:?}，可视区 {list_top:?}–{list_bottom:?}"
        );
        assert!(
            !window.find(first.clone()).visible(),
            "滚到底之后第一条滚出了可视区"
        );
        // "关闭"一直在窗口里够得着；对话框没有比窗口高
        let window_height = f32::from(window.bounds().size.height);
        let close = window.find("dialog-close").bounds();
        let close_bottom = f32::from(close.origin.y + close.size.height);
        assert!(
            close_bottom <= window_height,
            "关闭按钮的底边 {close_bottom} 超出窗口高 {window_height}"
        );
        let body = window.find("paste-form-body").bounds();
        assert!(
            f32::from(body.origin.y + body.size.height) <= window_height,
            "对话框内容区伸出了窗口"
        );

        // 再往上滚回顶上：第一条回来、最后一条又下去（两个方向都通）
        window.scroll(
            "paste-refusals",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(4000.))),
            cx,
        );
        window.render_frame(cx);
        assert!(
            window.find(first.clone()).visible(),
            "滚回顶上之后第一条看得见"
        );
        assert!(
            !window.find(last.clone()).visible(),
            "滚回顶上之后最后一条又到可视区下面了"
        );
    });

    // 关掉：对话框不在了，什么都不写
    click(window, &page, cx, "dialog-close");
    assert!(state(&page, cx, |page, _| page.preview_form().is_none()));
    in_window(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx))
    });
    assert!(entry_audit(&service).is_empty(), "被拒的导入什么都不写");
}

/// 读导入文件的那一会儿切走了月份：预览是按发起时的月份算的，不能算到后来看着的月份头上（确认写入时写的会是
/// 后来看着的月份）——不弹预览、什么都不写；回到原来的月份再导入一次才照常弹预览。提醒的通知在无头测试里读不到。
#[gpui_kit::test]
fn an_import_whose_month_was_switched_away_during_the_read_is_dropped(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let first = create_first_month(window, &service, &page, cx);
    // 导出要有算过的数：先把第一个月弄成算得出来的样子并点"计算"
    make_the_month_calculable(window, &service, &shell, &page, cx);
    let second = first.next().expect("下一个月");
    create_next_through_page(
        window,
        &page,
        &day_text(day(&format!("{}-15", second.display()))),
        cx,
    );
    click(window, &page, cx, "payroll-prev-month");
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(first)
    );

    // 一份有改动的文件：先填一格、导出，再把库里的数改掉
    let row = first_included_row(&page, cx);
    let employee = employee_at(&page, row, cx);
    service
        .set_entries(
            first,
            &[change(employee, pay_item::ATTENDANCE_DEDUCTION, "321.05")],
            EntrySource::Single,
        )
        .expect("先填一格再导出");
    let dir = temp_dir();
    let file = exported_sheet(&service, first, &dir);
    service
        .set_entries(
            first,
            &[change(employee, pay_item::ATTENDANCE_DEDUCTION, "777")],
            EntrySource::Single,
        )
        .expect("改成别的数");
    touch_hub(&shell, cx);
    settle(window, &page, cx);
    let audits = entry_audit(&service).len();

    // 文件还在后台读着：这时切到下个月
    in_window(window, cx, |window, cx| {
        page.update(cx, |page, cx| page.import_from(file.clone(), window, cx));
        assert!(page.read(cx).importing(), "读文件的时候标着在导入");
    });
    click(window, &page, cx, "payroll-next-month");
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(second)
    );
    assert!(
        !state(&page, cx, |page, _| page.importing()),
        "读完之后标志清掉"
    );
    assert!(
        state(&page, cx, |page, _| page.preview_form().is_none()),
        "预览是按上个月算的，不弹到这个月份上"
    );
    in_window(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx));
    });
    assert_eq!(entry_audit(&service).len(), audits, "什么都没写");
    assert_eq!(
        cents_of(&service, first, employee, pay_item::ATTENDANCE_DEDUCTION),
        Some(77_700),
        "上个月的数没动"
    );

    // 回到上个月再导入一次：照常弹预览；取消不写
    click(window, &page, cx, "payroll-prev-month");
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(first)
    );
    in_window(window, cx, |window, cx| {
        page.update(cx, |page, cx| page.import_from(file.clone(), window, cx));
    });
    settle(window, &page, cx);
    assert!(
        state(&page, cx, |page, _| page.preview_form().is_some()),
        "回到原来的月份，预览照常弹出来"
    );
    assert_eq!(take_preview(&page, cx).rows.len(), 1);
    click(window, &page, cx, "paste-cancel");
    assert_eq!(entry_audit(&service).len(), audits, "取消不写");
}

// ---------------------------------------------------------------------------
// 对话框的版面、无障碍
// ---------------------------------------------------------------------------

/// 粘贴预览的对话框：预览表有真正的高度（不是只剩表头），各列跟着表格的宽度铺满、又不超过它（不出横向滚动条），
/// 第 0 行画出来了；"确认写入"的底边在 1366 × 768 的窗口里够得着，对话框没有比窗口宽，内容区不比分册定的高。
#[gpui_kit::test]
fn the_preview_table_gets_real_height_and_the_buttons_stay_inside_the_window(
    cx: &mut TestAppContext,
) {
    let (window, service, _shell, page) = open_payroll(cx);
    create_first_month(window, &service, &page, cx);
    let row = first_run_of_included(&page, 6, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    select_cell(window, &page, row, attendance, cx);
    copy(cx, "1.5\t10\n2.5\t20\n3.5\t30\n4.5\t40\n5.5\t50\n6.5\t60\n");
    press(window, &page, cx, "ctrl-v");
    assert_eq!(take_preview(&page, cx).rows.len(), 12);

    in_window(window, cx, |window, cx| {
        for _ in 0..4 {
            window.render_frame(cx);
        }
        let window_bounds = window.bounds();
        let window_height = f32::from(window_bounds.size.height);
        let window_width = f32::from(window_bounds.size.width);
        let confirm = window.find("paste-confirm").bounds();
        let confirm_bottom = f32::from(confirm.origin.y + confirm.size.height);
        assert!(
            confirm_bottom <= window_height,
            "确认按钮跑到了窗口外面够不着：底边 {confirm_bottom}，窗口高 {window_height}"
        );
        let form = window.find("paste-form").bounds();
        let form_left = f32::from(form.origin.x);
        let form_right = f32::from(form.origin.x + form.size.width);
        assert!(
            form_left >= 0. && form_right <= window_width,
            "对话框比窗口宽：{form_left}–{form_right}，窗口宽 {window_width}"
        );
        let body_height = f32::from(window.find("paste-form-body").bounds().size.height);
        assert!(
            body_height <= 440.5 && body_height < window_height,
            "内容区高 {body_height}：不超过分册定的 440，也不超过窗口"
        );

        // 表格有真正的高度；同屏两张表（页面上的工资表、预览表）各自找得到
        let host_height = f32::from(window.find("paste-preview").bounds().size.height);
        assert!(
            host_height >= MIN_TABLE_HEIGHT,
            "预览表只有 {host_height}px 高，数据行没有地方画"
        );
        let table = window.within("paste-preview").find("table").bounds();
        let table_height = f32::from(table.size.height);
        assert!(
            table_height >= MIN_TABLE_HEIGHT,
            "预览表只有 {table_height}px 高"
        );
        let tables = window.find_all("table");
        assert_eq!(tables.len(), 2, "同屏两张表：页面上的和预览里的");

        // 各列铺满表格的宽度，又不超过它（加起来正好等于表格宽度时引擎仍判定可以横向滚动）
        let headers = window
            .within("paste-preview")
            .find_all_by_role(gpui_kit::Role::ColumnHeader);
        assert_eq!(headers.len(), 6, "工号、姓名、项目、原来的值、新的值、说明");
        let table_left = f32::from(table.origin.x);
        let table_right = f32::from(table.origin.x + table.size.width);
        let first_left = f32::from(headers[0].bounds().origin.x);
        let last = headers[5].bounds();
        let last_right = f32::from(last.origin.x + last.size.width);
        assert!(
            first_left >= table_left - 0.5,
            "第一列伸出了表格的左边：{first_left}，表格左边 {table_left}"
        );
        assert!(
            last_right <= table_right + 0.5,
            "各列加起来（右边到 {last_right}）比表格宽（到 {table_right}），底下会多出一条横向滚动条"
        );
        let widths: f32 = headers
            .iter()
            .map(|header| f32::from(header.bounds().size.width))
            .sum();
        assert!(
            widths <= PREVIEW_TABLE_MAX_WIDTH,
            "各列加起来 {widths}px，比 920 宽的对话框的内容区还宽"
        );

        // 第 0 行画在表头下面
        let first_rows = window
            .within("paste-preview")
            .find_all(ElementId::from(("row", 0usize)));
        assert_eq!(first_rows.len(), 1, "预览表的第 0 行");
        assert!(
            f32::from(first_rows[0].bounds().origin.y) > f32::from(headers[0].bounds().origin.y),
            "第 0 行应画在表头下面"
        );
    });
}

/// 无障碍激活（中文输入法一连上窗口就是）之后，某一格正在编辑的那一帧、填错的那一帧、粘贴的预览、从文件导入的
/// 预览、被拒的导入，各自叠在工资表页上画几帧：有重复的元素编号时引擎在这一步就崩（`AGENTS.md` 第 10 节；
/// 界面分册 6.1 把这两帧归给本文件）。
#[gpui_kit::test]
fn a_cell_being_edited_and_the_previews_stack_with_unique_accessibility_ids(
    cx: &mut TestAppContext,
) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let row = first_run_of_included(&page, 2, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    // 先模拟读屏接入再画：使用者就是在窗口一出现的那一帧崩的
    visual.simulate_accessibility_activation();
    draw(window, cx);

    // 某一格正在编辑：输入框、底部说明行都在
    assert!(begin_edit(window, &page, row, attendance, cx));
    type_in_editor(window, &page, row, attendance, "12", cx);
    draw(window, cx);
    in_window(window, cx, |window, _| {
        assert!(window.find(cell_input_id("pay", row, attendance)).visible());
    });

    // 填错的那一帧：编辑框描红，底部说明行换成原因
    type_in_editor(window, &page, row, attendance, "abc", cx);
    press(window, &page, cx, "enter");
    assert_eq!(editing(&page, window, cx), Some((row, attendance)));
    draw(window, cx);
    in_window(window, cx, |window, _| {
        assert!(window.find("payroll-cell-problem").visible());
    });
    press(window, &page, cx, "escape");
    assert_eq!(editing(&page, window, cx), None);

    // 粘贴的预览
    select_cell(window, &page, row, attendance, cx);
    copy(cx, "11.5\t22\n33\t44\n");
    press(window, &page, cx, "ctrl-v");
    assert!(state(&page, cx, |page, _| page.preview_form().is_some()));
    draw(window, cx);
    click(window, &page, cx, "paste-cancel");

    // 从文件导入的预览：同一个对话框，标题不同。预览由服务层给（这里不走读文件那一步）
    let employee = employee_at(&page, row, cx);
    let preview = service
        .preview_entries(
            month,
            &[change(employee, pay_item::ATTENDANCE_DEDUCTION, "88")],
        )
        .expect("取一格的预览");
    in_window(window, cx, |window, cx| {
        page.update(cx, |page, cx| {
            page.import_previewed(PathBuf::from("编造的工资表.xlsx"), Ok(preview), window, cx)
        });
    });
    settle(window, &page, cx);
    assert!(state(&page, cx, |page, _| page.preview_form().is_some()));
    draw(window, cx);
    click(window, &page, cx, "paste-cancel");

    // 被拒的导入：逐条原因
    let refused = Issues {
        errors: vec![DomainError::new(
            hr_app::pay::sheet_import::FIELD_NAME_COLUMN,
            "第 3 行：找不到叫「韦验算」的员工；导入按姓名认人，请核对姓名",
        )],
        warnings: Vec::new(),
    };
    in_window(window, cx, |window, cx| {
        page.update(cx, |page, cx| {
            page.import_previewed(
                PathBuf::from("编造的工资表.xlsx"),
                Err(AppError::Issues(refused)),
                window,
                cx,
            )
        });
    });
    settle(window, &page, cx);
    draw(window, cx);
    in_window(window, cx, |window, _| {
        assert!(
            window
                .find(ElementId::from(("paste-refusal", 0usize)))
                .visible()
        );
    });
    click(window, &page, cx, "dialog-close");
    in_window(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx));
    });
}
