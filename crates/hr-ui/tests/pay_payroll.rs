//! WP21 的验收：工资表页面的骨架与月份操作（`hr_ui::pages::pay::payroll`）。
//!
//! 每个用例在自己的临时目录里建一个"手工录工资"的服务（`common::pay_service`，S10 起示例库
//! 先启用了社保自动计算、K～P 是计算列，骨架场景改用它）：夹具先建本月的工资表，
//! 工资规则、薪酬标准、员工档案、手工项经服务层的公开方法写进去。
//! 人名、工号、身份证号、金额全部是编造的；月份、人数、行号都不写死，按服务层给的算。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，所以"触发事件"与"断言结果"分成两次
//! 窗口操作；程序往输入框里填值不发事件，表单自己的 `set_*` 会顺手清掉上一次的提示。

#![cfg(windows)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, TestAppContext};
use hr_app::HrService;
use hr_app::pay::slips::PaySlipExport;
use hr_app::pay::view::{EntryChange, EntrySource};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{Employee, EmployeeId, EmployeeInput, ItemStatus};
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    JoinSource, PayItem, PayItemId, PayItemKind, PayMethod, PayMonth, PaySource, PeriodStatus,
    Rounding, SalaryStandard, SalaryStandardId, StandardSource, TaxAttribute, TaxPeriod,
};
use hr_domain::pay_rule::{self, keys};
use hr_ui::pages::pay::payroll::PayrollPage;
use hr_ui::{AppShell, Page};

use common::{open_shell_with, pay_service};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_payroll_";

/// 编造的身份证号（校验位是对的，人不存在的）：测试里登记的新员工用它。
const NEW_HIRE_ID: &str = "000000199001010018";

/// 表头 36px 加两行 44px：表格至少要有这么高才算给数据行留了地方。
const MIN_TABLE_HEIGHT: f32 = 36. + 2. * 44.;

/// 本用例的临时目录（放空库、导出的文件），用完自动删。
///
/// 目录名不在 `sample_service` 的前缀（`PREFIX`）下面：那个函数每次被调用都会顺手删掉它那个前缀下、不是本次进程的目录，
/// 这里的目录要是也挂在那个前缀下，并行跑着的别的用例一建示例库就会把它连库一起删掉
/// （出过一次"unable to open database file"）。它也不和示例库同目录：两个服务打开同一个数据文件会锁住。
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

/// 放空库、导出文件的临时目录的前缀（见 [`FilesDir`]）。
const FILES_PREFIX: &str = "hr_sys_ui_wp21_files_";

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

/// 用给定的服务打开外壳，切到工资表页。
fn open_payroll_with(service: Arc<HrService>, cx: &mut TestAppContext) -> Opened {
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = cx.update(|cx| shell.read(cx).pages().payroll.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::Payroll, cx));
        window.render_frame(cx);
    });
    (window, service, shell, page)
}

/// 用"手工录工资"的空库（S10：社保自动计算没启用，K～P 还是手工列）打开外壳，切到工资表页。
/// 服务的句柄从外壳上拿（和外壳用的是同一个服务）。
///
/// 夹具先用服务层建好本月这个月份（不计算）、**再**打开外壳：工资表页在外壳构造时装载
/// "最近的一个月份"，库里先有月份页面才不是空状态（S10 前示例库自带两个月，"新建下个月…"、
/// 横幅这些场景都以"库里已有月份"为前提）；各用例的场景月份照旧从页面上往后建。
fn open_payroll(cx: &mut TestAppContext) -> Opened {
    cx.update(hr_ui::init);
    let service = pay_service(PREFIX);
    let month = service.next_period_defaults().expect("预填值").month;
    let pay_date = hr_domain::dates::parse_day(&format!("{}-15", month.display()), "date")
        .expect("15 号在日历里");
    service
        .create_period(month, pay_date, None)
        .expect("夹具先建本月的工资表");
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = cx.update(|cx| shell.read(cx).pages().payroll.clone());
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

/// 把后台的计算、导出跑完，再画两帧（横幅、表格跟着新数据重画）。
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
    let _unused = cx.update_window(window, |_, window, cx| {
        let entry = if window.try_find("payroll-create").is_some() {
            "payroll-create"
        } else {
            "payroll-new-month"
        };
        window.click(entry, cx);
    });
    let month = state(page, cx, |page, cx| {
        page.period_form()
            .expect("点入口之后打开新建月份的对话框")
            .read(cx)
            .default_month()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "新建月份在对话框里");
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        form.update(cx, |form, cx| {
            // 示例库自带发薪规则（WP39）时服务层已经预填了计划发放日期和税款所属期；
            // 场景给定的日期就是这个月要用的，总是覆盖成它——税款所属期没被改过，
            // 会跟着这次填写带出（pay_date_edited 的同步）
            form.set_pay_date(pay_date, window, cx);
        });
        window.click("period-create", cx);
    });
    settle(window, page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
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

/// 设发薪日：几号发、发的是哪个月的工资。
fn set_payday(service: &HrService, day_of_month: &str, lag: &str) {
    let from = YearMonth::parse("2020-01").expect("生效月份");
    service
        .save_pay_rule(keys::PAY_DAY, from, day_of_month, "测试：发薪日")
        .expect("保存发薪日");
    service
        .save_pay_rule(keys::PAY_MONTH_LAG, from, lag, "测试：发的是哪个月的工资")
        .expect("保存发放的月份差");
}

/// 把库里已有的发薪日两版参数全部作废。示例库自带"每月 15 日发上个月的工资"（WP39），
/// 要从"两项都没设"开始试预填和发薪日的场景时用它清场。
fn void_payday(service: &HrService) {
    for view in service.pay_rules().expect("工资规则") {
        if !matches!(view.key.as_str(), "pay.pay_day" | "pay.pay_month_lag") {
            continue;
        }
        for rule in &view.versions {
            if !rule.voided {
                service
                    .void_pay_rule(rule.id, "测试：清掉示例的发薪日")
                    .expect("作废发薪日参数");
            }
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

/// 登记一个在岗的新员工（进入本公司的时间是 `entry`），返回编号。
fn register_employee(
    service: &HrService,
    employee_no: &str,
    name: &str,
    entry: &str,
) -> EmployeeId {
    register_employee_with_status(service, employee_no, name, entry, codes::status::ON_DUTY)
}

/// 登记一个新员工（进入本公司的时间是 `entry`，在岗状态是 `status`），返回编号。
/// 身份证号、姓名、工号都是编造的；部门取示例库的第一个，人员类别取字典里启用的第一个
/// （服务层保存前校验这两项必须有）。
fn register_employee_with_status(
    service: &HrService,
    employee_no: &str,
    name: &str,
    entry: &str,
    status: &str,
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
        employment_status: status.to_string(),
        ..EmployeeInput::default()
    };
    let mut employee = Employee::new(input);
    service.save_employee(&mut employee).expect("登记员工");
    employee.id
}

/// 操作日志里和工资有关的那几条。
fn pay_audit(service: &HrService) -> Vec<hr_domain::model::AuditEntry> {
    service
        .audit_log(None, 100)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| entry.entity_type.starts_with("pay_"))
        .collect()
}

// ---------------------------------------------------------------------------
// 空状态、新建月份
// ---------------------------------------------------------------------------

/// 一个月都没建：页头只有"工资表"，卡片中间是空状态和"新建 ×× 工资表"（月份是服务层预填的）。
#[gpui_kit::test]
fn an_empty_database_shows_the_empty_state_and_the_create_button(cx: &mut TestAppContext) {
    let dir = temp_dir();
    let (service, _) = HrService::open(dir.path(), "界面测试").expect("在临时目录里建空库");
    assert!(
        service.pay_periods().expect("工资月份的清单").is_empty(),
        "空库里一个工资月份都没有"
    );
    let (window, service, _shell, page) = open_payroll_with(service, cx);

    assert!(state(&page, cx, |page, _| page.view().is_none()));
    assert_eq!(state(&page, cx, |page, _| page.title()), "工资表");
    assert_eq!(
        state(&page, cx, |page, _| page.subtitle()),
        "每月工资在这里计算、核对、封账和导出。"
    );
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(PayMonth::of(hr_domain::clock::today())),
        "一个月都没有时月份栏停在本月"
    );
    let defaults = service.next_period_defaults().expect("预填值");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let empty = window.find("payroll-empty");
        assert!(empty.visible(), "空状态要画出来：{empty:?}");
        let create = window.find("payroll-create");
        assert!(create.visible(), "引导按钮要画出来：{create:?}");
        assert_ne!(create.disabled(), Some(true), "引导按钮要能点");
        // 空状态下没有表格，也没有只有建了月份才有的按钮
        assert!(window.try_find("payroll-calculate").is_none());
        assert!(window.try_find("payroll-members").is_none());
    });

    // 点引导按钮：对话框打开，月份可以改（库里一个月份都没有），预填的是服务层给的月份
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("payroll-create", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        let form = form.read(cx);
        assert!(form.month_editable(), "一个月份都没有时月份能改");
        assert_eq!(form.month_text(cx), defaults.month.display());
        assert_eq!(form.pay_date_text(cx), "", "没设发薪日时日期是空的");
        assert_eq!(form.tax_period_text(cx), "");
        window.click("dialog-cancel", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "取消之后对话框关掉");
    });
    assert!(state(&page, cx, |page, _| page.view().is_none()));
}

/// 在一个输入框里打字改内容：点进去、全选、打上新文字。走的是真实的键盘输入，输入框的事件照常发出
/// （程序填值 `set_*` 不发事件，测不到盯着事件的那部分）。
fn type_into(window: &mut gpui_kit::Window, id: &'static str, text: &str, cx: &mut App) {
    window.click(id, cx);
    window.press("ctrl-a", cx);
    window.input(text, cx);
}

/// 某个月往后数 `plus` 个月的 `YYYY-MM`（跨年也对）。
fn months_after(base: YearMonth, plus: i32) -> String {
    let total = i32::from(base.year) * 12 + i32::from(base.month) - 1 + plus;
    let year = total.div_euclid(12);
    let month = total.rem_euclid(12) + 1;
    format!("{year}-{month:02}")
}

/// 新建月份的对话框由服务层预填：没设发薪日时计划发放日期是空的；设了之后月份、日期、税款所属期和
/// `next_period_defaults()` 给的一致（日期可以改）。
///
/// 税款所属期在没被改过之前跟着计划发放日期带出——改日期的三条路都要走到：在栏里打字、从日历里选中（程序填值，
/// 不发输入框的事件）、先改过税款所属期（打字、从年历里选中）之后不再跟着变。最后点"新建"，建出来的月份带着
/// 对话框里的那个发放日期和税款所属期（界面分册 5.1、6.2、6.5 点名的检查）。
#[gpui_kit::test]
fn the_new_period_dialog_is_prefilled_by_the_service(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);

    // 示例库自带一套发薪规则和两个工资月份（WP39）：先把发薪日两版参数作废，从"两项都没设"开始；
    // 库里已有月份，新建入口用标题行的按钮
    void_payday(&service);

    // 没设发薪日：预填的只有月份
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("payroll-new-month", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        let form = form.read(cx);
        let defaults = service.next_period_defaults().expect("预填值");
        assert_eq!(form.month_text(cx), defaults.month.display());
        assert_eq!(defaults.pay_date, None, "没设发薪日时服务层给的日期是空的");
        assert_eq!(form.pay_date_text(cx), "");
        assert_eq!(form.tax_period_text(cx), "");
        window.click("dialog-cancel", cx);
    });

    // 设了发薪日（每月 5 号发上个月的工资）：计划发放日期和税款所属期都带出来
    set_payday(&service, "5", "1");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("payroll-new-month", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        let form = form.read(cx);
        let defaults = service
            .next_period_defaults()
            .expect("设了发薪日之后预填值取得到");
        let pay_date = defaults.pay_date.expect("按发薪日带出的计划发放日期");
        assert_eq!(form.month_text(cx), defaults.month.display());
        assert_eq!(form.pay_date_text(cx), pay_date.to_string());
        assert_eq!(
            form.tax_period_text(cx),
            defaults
                .tax_period
                .expect("税款所属期跟着发放日期带出")
                .display()
        );
        window.click("dialog-cancel", cx);
    });
    let prefilled = service
        .next_period_defaults()
        .expect("预填值")
        .tax_period
        .expect("税款所属期");
    let year = i32::from(prefilled.0.year);
    let later = |plus: i32| year + plus;

    // 在栏里打字，把发放日期改到另一年（跨年）：税款所属期跟着变到发放日期所在的月
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
        window.click("payroll-new-month", cx);
    });
    let typed = day(&format!("{}-03-15", later(1)));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        type_into(window, "period-pay-date", &day_text(typed), cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        let form = form.read(cx);
        assert_eq!(form.pay_date_text(cx), day_text(typed));
        assert_eq!(
            form.tax_period_text(cx),
            TaxPeriod::of(typed).display(),
            "发放日期改到别的月，税款所属期跟着变"
        );
    });

    // 先改过税款所属期，再改发放日期：税款所属期停在改过的那个月上，不跟着变
    let kept = format!("{}-07", later(2));
    let _unused = cx.update_window(window, |_, window, cx| {
        type_into(window, "period-tax-period", &kept, cx);
    });
    settle(window, &page, cx);
    let moved_again = day(&format!("{}-11-20", later(1)));
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        assert_eq!(form.read(cx).tax_period_text(cx), kept, "税款所属期栏改了");
        type_into(window, "period-pay-date", &day_text(moved_again), cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        let form = form.read(cx);
        assert_eq!(form.pay_date_text(cx), day_text(moved_again));
        assert_eq!(
            form.tax_period_text(cx),
            kept,
            "改过税款所属期之后，再改发放日期不跟着变"
        );
        window.click("dialog-cancel", cx);
    });

    // 从日历里选中发放日期（程序填值，不发输入框的事件）：税款所属期照样跟着变。
    // 新开一个对话框，税款所属期回到"没改过"：日历打开时对着预填日期所在的月，往后翻一个月再选 9 号
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
        window.click("payroll-new-month", cx);
    });
    let next_month_text = months_after(prefilled.0, 1);
    let picked = day(&format!("{next_month_text}-09"));
    // 年历打开时对着的是栏里现文字的年份（support/date_field.rs 的 open_calendar），不是预填值的年份：
    // 预填的税款所属期是 12 月时，上一步带出来的月份已经跨到下一年。所以按"栏里的年份加一"算，不按预填的年份
    let shown = YearMonth::parse(&next_month_text).expect("栏里的年月");
    let chosen = format!("{}-06", i32::from(shown.year) + 1);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        assert_eq!(
            form.read(cx).tax_period_text(cx),
            prefilled.display(),
            "新开的对话框里税款所属期是预填的"
        );
        window.click("period-pay-date-pick", cx);
        window.render_frame(cx);
        window.click("period-pay-date-next", cx);
        window.render_frame(cx);
        window.click("period-pay-date-day-9", cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        let form = form.read(cx);
        assert_eq!(
            form.pay_date_text(cx),
            day_text(picked),
            "日历里选中的日期写进栏里"
        );
        assert_eq!(
            form.tax_period_text(cx),
            TaxPeriod::of(picked).display(),
            "从日历里改发放日期，税款所属期也跟着变"
        );
        // 从年历里改税款所属期（往后翻一年，选 6 月）：算改过
        window.click("period-tax-period-pick", cx);
        window.render_frame(cx);
        window.click("period-tax-period-next", cx);
        window.render_frame(cx);
        window.click("period-tax-period-month-6", cx);
    });
    settle(window, &page, cx);
    let picked_again = day(&format!("{}-12", months_after(prefilled.0, 2)));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        assert_eq!(
            form.read(cx).tax_period_text(cx),
            chosen,
            "年历里选中的月份写进栏里"
        );
        // 再从日历里把发放日期改到别的月：税款所属期不动
        window.click("period-pay-date-pick", cx);
        window.render_frame(cx);
        window.click("period-pay-date-next", cx);
        window.render_frame(cx);
        window.click("period-pay-date-day-12", cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        let form = form.read(cx);
        assert_eq!(form.pay_date_text(cx), day_text(picked_again));
        assert_eq!(
            form.tax_period_text(cx),
            chosen,
            "年历里改过税款所属期之后，再从日历里改发放日期不跟着变"
        );
        assert_eq!(form.problem(), None);
        // 点"新建"：建出来的月份带着对话框里的发放日期和税款所属期
        window.click("period-create", cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !window.has_active_dialog(cx),
            "新建之后对话框关掉：{:?}",
            page.read(cx)
                .period_form()
                .and_then(|form| form.read(cx).problem().map(str::to_string))
        );
    });
    let created = state(&page, cx, |page, _| {
        page.view()
            .expect("新建之后取得到这个月的工资表")
            .period
            .clone()
    });
    assert_eq!(created.planned_pay_date, picked_again);
    assert_eq!(
        created.tax_period.display(),
        chosen,
        "建出来的月份用的是对话框里的税款所属期"
    );
}

/// 年历那一步跨年时也对。上一条用例里年历对着的是哪一年，要看运行日期碰上预填的税款所属期是不是 12 月；
/// 这里不靠运行日期：先用服务层把库里的月份一直建到某个 10 月，下一个要建的就是 11 月（次月 5 号发，
/// 税款所属期是 12 月），从日历带出来的税款所属期就跨到了下一年，年历再打开时对着的是下一年。
#[gpui_kit::test]
fn a_year_calendar_pick_across_new_year_follows_the_year_shown_in_the_field(
    cx: &mut TestAppContext,
) {
    let (window, service, shell, page) = open_payroll(cx);
    // 示例库的发薪日从 2024-12 起生效（WP39），比测试这版"2020-01 起"的更晚、取值会取到它：
    // 先作废示例的两版，场景自己的"每月 5 号发上个月的工资"才说了算
    void_payday(&service);
    set_payday(&service, "5", "1");

    // 离现在最近的那个 10 月（现在是 11 月、12 月的话是明年的 10 月）：把它前面的月份都用服务层建掉
    let today = hr_domain::clock::today();
    let mut year = i32::from(today.year());
    if today.month() >= 11 {
        year += 1;
    }
    let year_text = year.to_string();
    let october = PayMonth(YearMonth::new(i16::try_from(year).expect("年份"), 10).expect("10 月"));
    let november = PayMonth(YearMonth::new(i16::try_from(year).expect("年份"), 11).expect("11 月"));
    loop {
        let defaults = service.next_period_defaults().expect("预填值");
        if defaults.month > october {
            break;
        }
        let pay_date = defaults
            .pay_date
            .unwrap_or_else(|| defaults.month.first_day().expect("这个月的 1 日"));
        service
            .create_period(defaults.month, pay_date, defaults.tax_period)
            .expect("先把前面的月份建掉");
    }
    assert_eq!(
        service.next_period_defaults().expect("预填值").month,
        november,
        "下一个要建的是 11 月"
    );

    // 页面切到最后的那个月（10 月），点标题行的"新建下个月…"：预填的是 11 月，次月 5 号发，税款所属期是 12 月
    touch_hub(&shell, cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.show_month(october, window, cx));
        window.render_frame(cx);
        assert_eq!(page.read(cx).displayed_month(), Some(october));
        window.click("payroll-new-month", cx);
    });
    let december = format!("{year_text}-12");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        let form = form.read(cx);
        assert_eq!(form.month_text(cx), november.display());
        assert_eq!(form.pay_date_text(cx), format!("{december}-05"));
        assert_eq!(
            form.tax_period_text(cx),
            december,
            "预填的税款所属期是 12 月"
        );
        // 日历对着 12 月，往后翻一个月就是下一年：选 9 号，税款所属期跟着跨年
        window.click("period-pay-date-pick", cx);
        window.render_frame(cx);
        window.click("period-pay-date-next", cx);
        window.render_frame(cx);
        window.click("period-pay-date-day-9", cx);
    });
    settle(window, &page, cx);
    let next_year = year + 1;
    let january = format!("{next_year}-01");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        let form = form.read(cx);
        assert_eq!(form.pay_date_text(cx), format!("{january}-09"));
        assert_eq!(
            form.tax_period_text(cx),
            january,
            "从日历里把发放日期改到下一年，税款所属期跟着跨年"
        );
        // 年历打开时对着栏里的下一年，再往后翻一年选 6 月：写进去的是再下一年的 6 月
        window.click("period-tax-period-pick", cx);
        window.render_frame(cx);
        window.click("period-tax-period-next", cx);
        window.render_frame(cx);
        window.click("period-tax-period-month-6", cx);
    });
    settle(window, &page, cx);
    let chosen = format!("{}-06", next_year + 1);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        assert_eq!(
            form.read(cx).tax_period_text(cx),
            chosen,
            "年历里选中的月份写进栏里：栏里的年份加一"
        );
        // 再从日历里把发放日期改到别的月：税款所属期不动
        window.click("period-pay-date-pick", cx);
        window.render_frame(cx);
        window.click("period-pay-date-next", cx);
        window.render_frame(cx);
        window.click("period-pay-date-day-12", cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).period_form().expect("对话框内容").clone();
        let form = form.read(cx);
        assert_eq!(form.pay_date_text(cx), format!("{next_year}-02-12"));
        assert_eq!(
            form.tax_period_text(cx),
            chosen,
            "年历里改过税款所属期之后，再从日历里改发放日期不跟着变"
        );
    });
}

/// 新建月份之后：页头是"某年某月工资表"、编辑中，小字里有计划发放日期、税款所属期、人数；
/// 表格的行数、列数和服务层给的一致（固定四列加启用的工资项目）。
#[gpui_kit::test]
fn creating_a_period_fills_the_header_and_the_member_rows(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    // 月份用"最后一个月的下一个月"算出来，不写死（示例库以后可能自带工资月份）。
    // 示例库自带发薪规则（每月 15 日发上个月的工资，WP39）：新建月份预填的计划发放日期是
    // 规则带出的"下个月 15 日"、税款所属期跟着它；没设发薪日时才由测试给"本月 15 日"
    let expected_month = next_month(&service);
    let defaults = service.next_period_defaults().expect("预填值");
    let pay_date = defaults
        .pay_date
        .unwrap_or_else(|| day(&format!("{}-15", expected_month.display())));
    let month = create_next_through_page(window, &page, &day_text(pay_date), cx);
    assert_eq!(month, expected_month);

    let view = service.payroll(month).expect("这个月的工资表");
    let members = view.lines.len();
    assert!(members > 0, "示例库里应有进名单的人");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            page.read(cx).title(),
            format!("{} 年 {} 月工资表", month.0.year, month.0.month)
        );
        assert_eq!(page.read(cx).displayed_month(), Some(month));
        assert_eq!(page.read(cx).month_text(cx), month.display());
        let status = page.read(cx).view().expect("取到工资表").period.status;
        assert_eq!(status, PeriodStatus::Open, "新建的月份是编辑中");
        let subtitle = page.read(cx).subtitle();
        assert!(
            subtitle.contains(&format!("计划 {} 发放", pay_date)),
            "{subtitle}"
        );
        assert!(
            subtitle.contains(&format!("税款所属期 {}", TaxPeriod::of(pay_date).display())),
            "{subtitle}"
        );
        assert!(subtitle.contains(&format!("共 {members} 人")), "{subtitle}");
        assert!(subtitle.contains("还没有计算过"), "{subtitle}");

        // 表格：行数同名单，列是固定四列加工资项目。"本月计发"加 25 个预置项目（其中的工号、姓名、部门
        // 就是固定列），共 26 列
        let grid = page.read(cx).grid().clone();
        assert_eq!(grid.read(cx).row_count(cx), members);
        let keys = page.read(cx).column_keys();
        assert_eq!(keys.len(), 1 + pay_item::PRESET.len(), "列：{keys:?}");
        assert!(
            pay_item::PRESET
                .iter()
                .all(|code| keys.iter().any(|key| key == code)),
            "预置的项目都在列里：{keys:?}"
        );
        assert_eq!(
            &keys[..4],
            &[
                pay_item::EMPLOYEE_NO,
                pay_item::NAME,
                pay_item::DEPARTMENT,
                "included"
            ]
        );
        assert_eq!(grid.read(cx).fixed_column_count(cx), 4, "左四列固定");
        assert_eq!(page.read(cx).lines().len(), members);
        assert!(!grid.read(cx).is_read_only(), "编辑中的月份表格可以操作");
        // 页面上有这个月份能做的操作
        for id in [
            "payroll-calculate",
            "payroll-export",
            "payroll-void",
            "payroll-new-month",
            "payroll-members",
            "payroll-columns",
            "payroll-month",
            "payroll-department",
        ] {
            assert!(window.try_find(id).is_some(), "{id} 要画出来");
        }
    });
    // 操作日志里有"新建工资表"这一条，名单人数对得上
    let audits = pay_audit(&service);
    assert!(
        audits
            .iter()
            .any(|entry| entry.action == codes::audit::REGISTER
                && entry.entity_type == codes::entity::PAY_PERIOD
                && entry.summary.contains(&format!("名单 {members} 人"))),
        "新建月份要记进操作日志：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );
}

/// 发薪日只设了一项：预填值取不到，对话框不开，横幅上写明原因并带"去工资规则"；补上之后横幅消失、能新建。
#[gpui_kit::test]
fn a_half_set_payday_blocks_the_new_month_dialog_and_points_to_the_rules(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    // 两项都没设时预填值给得出（日期是空的，界面上让使用者直接填）
    assert!(
        service.next_period_defaults().is_ok(),
        "两项都没设时预填值给得出"
    );
    // 示例库自带发薪日两项（WP39）：先作废掉，才能构造"只设了一项"的场景
    void_payday(&service);
    set_payday_half(&service);
    let error = service
        .next_period_defaults()
        .expect_err("只设了一项")
        .to_string();

    // 提醒两条以上时默认收成一行：先展开，错误提示和它的按钮才画出来
    expand_notices(window, &page, cx);
    // 点新建入口（库里已有月份，用标题行的按钮）：对话框不开，错误提示在横幅的位置
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("payroll-new-month", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "预填值取不到时对话框不开");
        assert!(page.read(cx).period_form().is_none());
        let banner = window.find("payroll-banner-defaults-error");
        assert!(banner.visible(), "错误提示要画出来：{banner:?}");
        assert_ne!(
            window.find("payroll-defaults-go-rules").disabled(),
            Some(true)
        );
        // 这时空状态里没有引导按钮（点了也开不了），只有一句说明
        assert!(window.try_find("payroll-create").is_none());
    });
    assert_eq!(
        state(&page, cx, |page, _| page
            .defaults_error()
            .map(str::to_string)),
        Some(error.clone()),
        "横幅上的文字是服务层给的"
    );
    let texts = state(&page, cx, |page, _| page.banner_texts());
    // 示例的编辑中月份（WP39）自带实发为负的提醒和税额核对那条横幅，也画在页面上；
    // 这里查的是"服务层的那句话原样显示"，其余几条不固定
    assert!(
        texts
            .iter()
            .any(|(id, text)| *id == "payroll-banner-defaults-error" && text == &error),
        "服务层的那句话原样显示：{texts:?}"
    );

    // "去工资规则"切到工资规则页
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("payroll-defaults-go-rules", cx);
    });
    assert_eq!(cx.update(|cx| shell.read(cx).page()), Page::PayRules);

    // 补上另一项，回来：横幅消失，引导按钮回来了
    service
        .save_pay_rule(
            keys::PAY_MONTH_LAG,
            YearMonth::parse("2020-01").expect("生效月份"),
            "1",
            "测试：发的是哪个月的工资",
        )
        .expect("保存发放的月份差");
    cx.update(|cx| {
        shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx))
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, _, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::Payroll, cx));
    });
    settle(window, &page, cx);
    assert!(state(&page, cx, |page, _| page.defaults_error().is_none()));
    let _unused = cx.update_window(window, |_, window, _| {
        assert!(window.try_find("payroll-banner-defaults-error").is_none());
        assert!(
            window.try_find("payroll-new-month").is_some(),
            "补上之后能新建了"
        );
    });
}

/// 只设发薪日，不设"发的是哪个月的工资"。
fn set_payday_half(service: &HrService) {
    service
        .save_pay_rule(
            keys::PAY_DAY,
            YearMonth::parse("2020-01").expect("生效月份"),
            "5",
            "测试：发薪日",
        )
        .expect("保存发薪日");
}

// ---------------------------------------------------------------------------
// 开关计发、名单
// ---------------------------------------------------------------------------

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

/// 某一列在第几列。
fn column_of(page: &gpui_kit::Entity<PayrollPage>, key: &str, cx: &mut TestAppContext) -> usize {
    state(page, cx, |page, _| {
        page.column_keys()
            .iter()
            .position(|found| found == key)
            .unwrap_or_else(|| panic!("表格里有「{key}」这一列"))
    })
}

/// 表格里某一格的编号（组件库给单元格的编号：行号和列号拼成一个数）。
fn cell_id(row: usize, col: usize) -> ElementId {
    ElementId::from(("table-cell", (row << 32) | col))
}

/// 在表格"本月计发"一列点某个人的开关。
fn click_switch(window: AnyWindowHandle, row: usize, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(ElementId::from(("pay-included", row)), cx);
    });
}

/// 在开着的不计发对话框里选原因（可以不选）、填补充说明，点"确认不计发"。
fn confirm_off(
    window: AnyWindowHandle,
    page: &gpui_kit::Entity<PayrollPage>,
    reason: Option<&str>,
    note: &str,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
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
        line.top() >= input.bottom() && line.top() - input.bottom() <= gpui_kit::px(12.),
        "{what}：出错说明应紧挨着画在控件下面：控件 {input:?}，说明 {line:?}"
    );
    assert!(
        line.left() >= input.left() && line.left() - input.left() <= gpui_kit::px(4.),
        "{what}：出错说明应和控件左缘对齐：控件 {input:?}，说明 {line:?}"
    );
}

/// 点页面上的一个按钮。
fn click(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click(id, cx);
    });
}

/// 这个月名单里某个人的那一行（按编号找）。
fn line_of(
    page: &gpui_kit::Entity<PayrollPage>,
    employee: EmployeeId,
    cx: &mut TestAppContext,
) -> hr_app::pay::view::PayLineView {
    state(page, cx, |page, _| {
        page.view()
            .expect("取到工资表")
            .lines
            .iter()
            .find(|line| line.employee_id == employee)
            .cloned()
            .unwrap_or_else(|| panic!("这个人在名单里"))
    })
}

/// 关掉"本月计发"要选原因；确认之后这一行不计发、开关关着、提示里带着原因、操作日志里有一条；打开不弹框。
/// 这一行"整行变灰"是交给表格的 `dimmed` 标记画的，无头测试看不到颜色，要靠真实窗口截图核对。
#[gpui_kit::test]
fn turning_off_the_included_switch_requires_a_reason_and_marks_the_row(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    create_first_month(window, &service, &page, cx);
    let row = first_included_row(&page, cx);
    let (employee, name) = state(&page, cx, |page, _| {
        let line = &page.lines()[row];
        (line.employee_id, line.name.clone())
    });
    let included_col = column_of(&page, "included", cx);
    // 开关的编号每次现造（ElementId 不是 Copy，不能让一个值被几个闭包搬来搬去）
    let switch = || ElementId::from(("pay-included", row));

    // 开着：开关是开着的，提示写明点了要选原因
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let snapshot = window.find(switch());
        assert!(snapshot.visible());
        assert_eq!(snapshot.checked(), Some(true));
        assert!(
            snapshot
                .label()
                .is_some_and(|label| label.contains("本月计发") && label.contains("要选原因")),
            "开关的提示：{:?}",
            snapshot.label()
        );
    });

    // 点开关关掉：先弹原因的对话框，确认之前库里不变
    click_switch(window, row, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "关掉计发要先选原因");
        assert!(window.find("off-form").visible());
        assert!(
            page.read(cx).view().expect("工资表").lines[row].included,
            "确认之前库里不变"
        );
    });

    // 不选原因就确认：就地提示画在下拉框下面，对话框不关
    confirm_off(window, &page, None, "", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "没选原因对话框不关");
        assert_problem_under(window, "off-reason-problem", "off-reason", "不计发的原因");
        assert!(page.read(cx).view().expect("工资表").lines[row].included);
    });

    // 选了原因再确认：这一行不计发，开关关着，提示里带着原因和补充说明
    let reasons = service
        .dict_options(codes::dict::PAY_OFF_REASON)
        .expect("不计发原因的取值");
    let (reason_code, reason_name) = reasons
        .iter()
        .find(|(code, _)| code == "secondment")
        .cloned()
        .unwrap_or_else(|| reasons.first().cloned().expect("字典里有不计发原因"));
    confirm_off(
        window,
        &page,
        Some(&reason_code),
        "测试：借调到别的单位",
        cx,
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "确认之后对话框关掉");
        assert!(page.read(cx).off_form().is_none());
        let view = page.read(cx).view().expect("工资表");
        assert!(!view.lines[row].included, "确认之后这一行不计发");
        assert_eq!(view.lines[row].off_reason, reason_name);
        assert_eq!(view.lines[row].off_note, "测试：借调到别的单位");
        let snapshot = window.find(switch());
        assert_eq!(snapshot.checked(), Some(false), "开关关着");
        let label = snapshot.label().expect("开关的提示").to_string();
        assert!(
            label.contains(&format!("本月不计发：{reason_name}"))
                && label.contains("测试：借调到别的单位")
                && label.contains("点一下恢复计发"),
            "关掉之后的提示：{label}"
        );
        // 这一格里除开关外没有别的带编号的元素（记号的编号是"行号 ×128 + 列号 ×4 + 第几个"）
        assert!(
            window
                .try_find(ElementId::from((
                    "payroll-mark",
                    row * 128 + included_col * 4
                )))
                .is_none()
        );
        // 读屏读到的格文字
        let grid = page.read(cx).grid().clone();
        assert_eq!(
            grid.read(cx).cell_display(row, included_col, cx),
            Some(format!("本月不计发（{reason_name}）"))
        );
    });
    assert!(
        !line_of(&page, employee, cx).included,
        "重新取数之后还是不计发"
    );
    let audits = pay_audit(&service);
    assert!(
        audits
            .iter()
            .any(|entry| entry.action == codes::audit::MODIFY
                && entry.entity_type == codes::entity::PAY_MEMBER
                && entry.summary.contains(&name)
                && entry.summary.contains("不计发")),
        "关掉计发要记进操作日志：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );

    // 再点一下：不弹框，直接恢复计发
    click_switch(window, row, cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx), "打开计发不弹框");
        assert!(page.read(cx).off_form().is_none());
        assert_eq!(window.find(switch()).checked(), Some(true));
    });
    let restored = line_of(&page, employee, cx);
    assert!(restored.included);
    assert_eq!(restored.off_reason, "", "恢复之后原因清掉");
    let audits = pay_audit(&service);
    assert!(
        audits
            .iter()
            .any(|entry| entry.summary.contains(&name) && entry.summary.contains("恢复本月计发")),
        "恢复计发要记进操作日志：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );
}

/// 重新取名单：档案里新来的人进名单，已关掉的计发开关保留；对话框里逐项列出来。
#[gpui_kit::test]
fn refreshing_the_members_keeps_switched_off_rows_and_lists_what_changed(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let before = state(&page, cx, |page, _| {
        page.view().expect("工资表").lines.len()
    });

    // 先关掉一个人的计发
    let row = first_included_row(&page, cx);
    click_switch(window, row, cx);
    confirm_off(window, &page, Some("long_sick"), "", cx);
    let (kept, kept_no, kept_reason) = state(&page, cx, |page, _| {
        let line = &page.view().expect("工资表").lines[row];
        (
            line.employee_id,
            line.employee_no.clone(),
            line.off_reason.clone(),
        )
    });
    assert!(!kept_reason.is_empty());

    // 名单建好之后，档案里多了一个在岗的人（进公司的日子是这个月的 1 日）
    let first_day = month.first_day().expect("这个月的 1 日");
    let newcomer = register_employee(&service, "20269901", "测试新来", &day_text(first_day));
    assert_eq!(
        state(&page, cx, |page, _| page
            .view()
            .expect("工资表")
            .lines
            .len()),
        before,
        "没重新取名单之前页面上的名单不变"
    );

    // 打开"名单与核对"：差异里列着这个人；还没有重新取过，结果那一块不画
    click(window, "payroll-members", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        let form = page.read(cx).members_form().expect("名单与核对").clone();
        let summary = form.read(cx).diff_summary();
        // 名册里有、没计发：刚登记的新来的人，加上前面关掉计发的那个人；另一组照服务层给的数
        let diff = service.member_diff(month).expect("名单的差异");
        assert!(
            diff.in_roster_not_paid
                .iter()
                .any(|row| row.employee_no == "20269901"),
            "新来的人在差异里：{:?}",
            diff.in_roster_not_paid
        );
        assert!(
            diff.in_roster_not_paid
                .iter()
                .any(|row| row.employee_no == kept_no),
            "关掉计发的人在差异里：{:?}",
            diff.in_roster_not_paid
        );
        assert_eq!(
            summary,
            format!(
                "名册里有、没计发：{} 人 · 计发了、不在名册里：{} 人 · 对不上：{} 人",
                diff.in_roster_not_paid.len(),
                diff.paid_not_in_roster.len(),
                diff.unexplained.len()
            ),
            "汇总照服务层的数写"
        );
        assert!(window.find("members-diff").visible());
        assert!(
            window.try_find("members-refresh-result").is_none(),
            "没取过之前没有结果"
        );
    });

    // 点"重新取名单"
    click(window, "members-refresh", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "重新取名单之后对话框还开着");
        assert!(window.find("members-refresh-result").visible());
        let form = page.read(cx).members_form().expect("名单与核对").clone();
        let lines = form.read(cx).refresh_lines();
        let added = refresh_value(&lines, "新增");
        assert!(
            added.starts_with("1 人") && added.contains("测试新来"),
            "新增的人要列出名字：{added}"
        );
        assert_eq!(refresh_value(&lines, "移出"), "0 人");
        assert_eq!(refresh_value(&lines, "重新进入"), "0 人");
        assert_eq!(refresh_value(&lines, "保留的已关掉的计发开关"), "1 个");
        assert!(form.read(cx).manual().is_empty(), "没有手工加入的人");
    });

    // 页面：新来的人进了名单；关掉的那个人还是关着，原因不变
    let lines = state(&page, cx, |page, _| {
        page.view().expect("工资表").lines.clone()
    });
    assert_eq!(lines.len(), before + 1, "多了一个");
    let added = lines
        .iter()
        .find(|line| line.employee_id == newcomer)
        .expect("新来的人在名单里");
    assert!(added.included);
    assert_eq!(
        added.joined_by,
        JoinSource::Rule,
        "重新取名单带进来的人是按规则进的"
    );
    let kept_line = line_of(&page, kept, cx);
    assert!(!kept_line.included, "已关掉的计发开关保留");
    assert_eq!(kept_line.off_reason, kept_reason);
}

/// 重新取名单的结果里某一项的内容；没有这一项时报错并列出全部。
fn refresh_value(lines: &[(String, String)], label: &str) -> String {
    lines
        .iter()
        .find(|(found, _)| found == label)
        .map(|(_, value)| value.clone())
        .unwrap_or_else(|| panic!("结果里有「{label}」一项：{lines:?}"))
}

/// 建好月份、登记一个人、从"名单与核对"里手工把他加进来，返回（哪个月、这个人）。
///
/// `by_rules` 为真：登记的是在岗的人，按规则本来就该进名单（名单建好之后才登记，所以这次只能手工加入）；
/// 为假：登记的是"未入职"的人并给他一段薪酬标准——按规则不进名单，服务层凭薪酬标准让他加进来。
/// 两段都核对：小表只列手工加入的人，没选中时"移出名单"点不到；加进来之后小表里只有他，他是手工加入的。
fn add_a_member_manually(
    window: AnyWindowHandle,
    service: &HrService,
    page: &gpui_kit::Entity<PayrollPage>,
    by_rules: bool,
    cx: &mut TestAppContext,
) -> (PayMonth, EmployeeId) {
    let month = create_first_month(window, service, page, cx);
    let listed = state(page, cx, |page, _| page.view().expect("工资表").lines.len());
    assert!(listed > 0, "示例库里应有按规则进名单的人");

    let first_day = month.first_day().expect("这个月的 1 日");
    let person = if by_rules {
        register_employee(service, "20269902", "测试手工", &day_text(first_day))
    } else {
        let person = register_employee_with_status(
            service,
            "20269902",
            "测试手工",
            &day_text(first_day),
            codes::status::NOT_JOINED,
        );
        annual_standard(service, person, "180000.00");
        person
    };

    // 打开"名单与核对"：小表里只有手工加入的人——现在一个都没有，"移出名单"是灰的
    click(window, "payroll-members", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        let form = page.read(cx).members_form().expect("名单与核对").clone();
        assert!(
            form.read(cx).manual().is_empty(),
            "按规则进名单的 {listed} 个人不在小表里"
        );
        assert!(window.find("members-manual").visible());
        assert_eq!(
            window.find("members-remove").disabled(),
            Some(true),
            "没选中手工加入的人时\"移出名单\"点不到"
        );
    });

    // "加入人员…"：下拉里选中他，点"加入"
    click(window, "members-add", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("members-add-form").visible(),
            "加入人员的小对话框叠在上面"
        );
        let form = page.read(cx).add_form().expect("加入人员").clone();
        form.update(cx, |form, cx| form.select(person, window, cx));
        assert_eq!(form.read(cx).selected(cx), Some(person));
        window.click("members-add-confirm", cx);
    });
    settle(window, page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(page.read(cx).add_form().is_none(), "加入之后小对话框关掉");
        assert!(window.has_active_dialog(cx), "名单与核对还开着");
        assert!(window.find("members-add").visible());
        let form = page.read(cx).members_form().expect("名单与核对").clone();
        assert_eq!(
            form.read(cx).manual(),
            vec![("20269902".to_string(), "测试手工".to_string())],
            "小表里只有手工加入的人"
        );
    });
    let added = line_of(page, person, cx);
    assert_eq!(added.joined_by, JoinSource::Manual, "他是手工加入的");
    assert_eq!(
        state(page, cx, |page, _| page.view().expect("工资表").lines.len()),
        listed + 1
    );
    (month, person)
}

/// 在"名单与核对"里选中小表第 0 行的那个人，点"移出名单…"：先过确认框（第一条是警示），原因空着就地提示，
/// 填了原因才移出；移出之后他不在名单里，操作日志里有一条带原因的记录。对话框还开着。
fn remove_the_member(
    window: AnyWindowHandle,
    service: &HrService,
    page: &gpui_kit::Entity<PayrollPage>,
    person: EmployeeId,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).members_form().expect("名单与核对").clone();
        form.update(cx, |form, cx| form.select(0, cx));
        window.render_frame(cx);
        assert_ne!(window.find("members-remove").disabled(), Some(true));
        window.click("members-remove", cx);
        window.render_frame(cx);
        let confirm = page
            .read(cx)
            .remove_form()
            .expect("移出名单的确认框")
            .clone();
        let impact = confirm.read(cx).impact();
        assert!(
            impact[0].contains("测试手工") && impact[0].contains("这个月不计算、不导出"),
            "第一条写明移出后怎么样：{impact:?}"
        );
        assert!(
            impact.iter().any(|line| line.contains("记进操作日志")),
            "{impact:?}"
        );
        // 原因空着就确认：就地提示画在原因框下面，他还在名单里
        window.click("members-remove-confirm", cx);
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert_problem_under(
            window,
            "reason-text-problem",
            "reason-text",
            "移出名单的原因",
        );
        assert!(
            page.read(cx)
                .view()
                .expect("工资表")
                .lines
                .iter()
                .any(|line| line.employee_id == person)
        );
        // 填了原因再确认
        confirm.update(cx, |form, cx| {
            form.set_reason("测试：这个人不该手工加入", window, cx)
        });
        window.click("members-remove-confirm", cx);
    });
    settle(window, page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(page.read(cx).remove_form().is_none(), "移出之后确认框关掉");
        assert!(window.has_active_dialog(cx), "名单与核对还开着");
        let form = page.read(cx).members_form().expect("名单与核对").clone();
        assert!(form.read(cx).manual().is_empty(), "小表里也没有他了");
    });
    assert!(
        state(page, cx, |page, _| page
            .view()
            .expect("工资表")
            .lines
            .iter()
            .all(|line| line.employee_id != person)),
        "移出之后他不在名单里"
    );
    let audits = pay_audit(service);
    assert!(
        audits
            .iter()
            .any(|entry| entry.entity_type == codes::entity::PAY_MEMBER
                && entry.summary.contains("测试手工")
                && entry.summary.contains("测试：这个人不该手工加入")),
        "移出名单（含原因）要记进操作日志：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );
}

/// 手工加入的人可以从"名单与核对"里移出（要原因、记日志）；按规则进名单的人不在小表里、按钮点不到；
/// 按规则不进名单的人（凭薪酬标准手工加入的）移出之后不在名单里，重新取名单也不回来（界面分册 6.2）。
#[gpui_kit::test]
fn a_manually_added_member_can_be_removed_with_a_reason(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let (month, person) = add_a_member_manually(window, &service, &page, false, cx);

    // 前提：他按规则不进名单——加进来之后差异里把他列在"计发了、不在名册里"，说明是"手工加入"
    let diff = service.member_diff(month).expect("名单的差异");
    let row = diff
        .paid_not_in_roster
        .iter()
        .find(|row| row.employee == person)
        .expect("按规则不进名单的人，手工加入之后出现在\"计发了、不在名册里\"里");
    assert_eq!(row.explanation, "手工加入");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).members_form().expect("名单与核对").clone();
        assert_eq!(
            form.read(cx).diff_summary(),
            format!(
                "名册里有、没计发：{} 人 · 计发了、不在名册里：{} 人 · 对不上：{} 人",
                diff.in_roster_not_paid.len(),
                diff.paid_not_in_roster.len(),
                diff.unexplained.len()
            ),
            "差异表的汇总照服务层的数写（他在\"计发了、不在名册里\"里）"
        );
    });

    remove_the_member(window, &service, &page, person, cx);

    // 重新取名单：规则里没有他，已移出的行不动——他不在工资表里，也不在小表里，没有任何人重新进入
    click(window, "members-refresh", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "重新取名单之后对话框还开着");
        let form = page.read(cx).members_form().expect("名单与核对").clone();
        let form = form.read(cx);
        assert!(form.manual().is_empty(), "小表里没有他");
        // 新增、移出、重新进入全是 0 时，结果块只有一句"名单没有变化。"（界面分册 2.1.6）
        assert_eq!(
            form.refresh_lines(),
            vec![("重新取名单".to_string(), "名单没有变化。".to_string())],
            "按规则不进名单的人不会被带回来"
        );
        assert!(
            !page
                .read(cx)
                .view()
                .expect("工资表")
                .lines
                .iter()
                .any(|line| line.employee_id == person),
            "重新取名单之后他不在工资表里"
        );
    });
    let audits = pay_audit(&service);
    assert!(
        audits
            .iter()
            .any(|entry| entry.summary.contains("重新取名单")
                && entry
                    .summary
                    .contains("新增 0 人、移出 0 人、重新进入 0 人")),
        "这次重新取名单一个人也没动：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );
    let stored = service.payroll(month).expect("这个月的工资表");
    assert!(
        stored.lines.iter().all(|line| line.employee_id != person),
        "库里他也不在名单里"
    );
    let diff = service.member_diff(month).expect("名单的差异");
    for (what, rows) in [
        ("名册里有、没计发", &diff.in_roster_not_paid),
        ("计发了、不在名册里", &diff.paid_not_in_roster),
        ("对不上", &diff.unexplained),
    ] {
        assert!(
            !rows.iter().any(|row| row.employee == person),
            "重新取名单之后差异里没有他（{what}）"
        );
    }
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("dialog-close", cx);
        window.render_frame(cx);
        assert!(
            !window.has_active_dialog(cx),
            "底部的\"关闭\"关掉名单与核对"
        );
    });
}

/// 移出的人按规则本来就该进名单（在岗，名单建好之后才登记）：重新取名单会把他带回来，加入方式还是手工加入，
/// 结果里"重新进入"写着他的名字（服务层：规则里有、库里已移出的重新激活）。
#[gpui_kit::test]
fn a_removed_member_the_rules_include_comes_back_on_refresh(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let (month, person) = add_a_member_manually(window, &service, &page, true, cx);
    remove_the_member(window, &service, &page, person, cx);

    click(window, "members-refresh", cx);
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "重新取名单之后对话框还开着");
        let form = page.read(cx).members_form().expect("名单与核对").clone();
        let lines = form.read(cx).refresh_lines();
        let reentered = refresh_value(&lines, "重新进入");
        assert!(
            reentered.starts_with("1 人") && reentered.contains("测试手工"),
            "重新进入的人要列出名字：{lines:?}"
        );
        assert_eq!(
            form.read(cx).manual(),
            vec![("20269902".to_string(), "测试手工".to_string())],
            "回来以后还是手工加入的那一行"
        );
    });
    let returned = line_of(&page, person, cx);
    assert_eq!(
        returned.joined_by,
        JoinSource::Manual,
        "重新激活时加入方式保留"
    );
    assert_eq!(
        service
            .payroll(month)
            .expect("这个月的工资表")
            .lines
            .iter()
            .filter(|line| line.employee_id == person)
            .count(),
        1,
        "库里他也回来了，只有一行"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("dialog-close", cx);
        window.render_frame(cx);
        assert!(
            !window.has_active_dialog(cx),
            "底部的\"关闭\"关掉名单与核对"
        );
    });
}

/// 按状态不进工资表、又没有薪酬标准的人，"加入人员"被服务层拒绝：那句话原样显示在下拉框下面，多一个"去薪酬标准"；
/// 点它先关掉叠着的两个对话框，再切到薪酬标准页。没选人就点"加入"只有一句提示、没有这个按钮。
#[gpui_kit::test]
fn adding_someone_the_rules_leave_out_is_refused_with_a_link_to_the_standards(
    cx: &mut TestAppContext,
) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    // 名单建好之后，档案里多了一个"未入职"的人：按状态不进工资表，也没有薪酬标准
    let first_day = month.first_day().expect("这个月的 1 日");
    let outsider = register_employee_with_status(
        &service,
        "20269904",
        "测试未入职",
        &day_text(first_day),
        codes::status::NOT_JOINED,
    );
    let error = service
        .add_member(month, outsider)
        .expect_err("按状态不进工资表的人加不进来")
        .to_string();
    assert!(error.contains("不进工资表"), "{error}");

    click(window, "payroll-members", cx);
    click(window, "members-add", cx);

    // 没选人就点"加入"：一句提示，没有"去薪酬标准"
    click(window, "members-add-confirm", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).add_form().expect("加入人员").clone();
        assert_eq!(
            form.read(cx).problem(),
            Some("请选择要加入的人"),
            "没选人就点加入"
        );
        assert!(window.try_find("members-add-go-standards").is_none());
    });

    // 选中他再点"加入"：服务层的那句话画在下拉框下面，多一个"去薪酬标准"；对话框留着，他不在名单里
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).add_form().expect("加入人员").clone();
        form.update(cx, |form, cx| form.select(outsider, window, cx));
        assert_eq!(form.read(cx).problem(), None, "改了下拉，上一次的提示清掉");
        window.click("members-add-confirm", cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "被拒绝时对话框留着");
        let form = page.read(cx).add_form().expect("加入人员").clone();
        assert_eq!(form.read(cx).problem(), Some(error.as_str()), "原话显示");
        assert_problem_under(
            window,
            "members-add-person-problem",
            "members-add-person",
            "加入人员",
        );
        assert_ne!(
            window.find("members-add-go-standards").disabled(),
            Some(true)
        );
        assert!(
            page.read(cx)
                .view()
                .expect("工资表")
                .lines
                .iter()
                .all(|line| line.employee_id != outsider),
            "被拒绝的人不在名单里"
        );
        window.click("members-add-go-standards", cx);
    });
    settle(window, &page, cx);

    // 叠着的两个对话框都关掉了，切到薪酬标准页
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "跳走之前把对话框都关掉");
    });
    assert_eq!(cx.update(|cx| shell.read(cx).page()), Page::SalaryStandards);
    assert!(state(&page, cx, |page, _| page.add_form().is_none()));
    assert!(state(&page, cx, |page, _| page.members_form().is_none()));
    assert!(state(&page, cx, |page, _| page
        .view()
        .expect("工资表")
        .lines
        .iter()
        .all(|line| line.employee_id != outsider)));
}

/// 作废月份要原因；作废后页头写着原因、时间、操作人，名单留着不删、表格只读、标题行没有按钮；
/// 同一个月不能再建。
#[gpui_kit::test]
fn voiding_a_period_needs_a_reason_keeps_its_rows_and_blocks_recreating_it(
    cx: &mut TestAppContext,
) {
    let (window, service, _shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    let rows = state(&page, cx, |page, _| {
        page.view().expect("工资表").lines.len()
    });
    let reason = "测试：建重复了";

    click(window, "payroll-void", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        let form = page.read(cx).void_form().expect("作废的确认框").clone();
        let impact = form.read(cx).impact();
        assert!(
            impact[0].contains("作废后同一个月不能再建"),
            "第一条是要紧的那句：{impact:?}"
        );
        assert!(
            impact[1].contains(&format!("名单 {rows} 人")) && impact[1].contains("手工项 0 格"),
            "{}",
            impact[1]
        );
        assert!(
            impact
                .iter()
                .any(|line| line.contains("已封账的月份不能作废"))
        );
        assert!(impact.iter().any(|line| line.contains("记进操作日志")));
        // 原因空着就确认：就地提示，对话框不关，月份还是编辑中
        window.click("void-confirm", cx);
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "原因空着不关");
        assert_problem_under(window, "reason-text-problem", "reason-text", "作废的原因");
        assert_eq!(
            page.read(cx).view().expect("工资表").period.status,
            PeriodStatus::Open
        );
        form.update(cx, |form, cx| form.set_reason(reason, window, cx));
        window.click("void-confirm", cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
        assert!(page.read(cx).void_form().is_none());
        let view = page.read(cx).view().expect("工资表");
        assert_eq!(view.period.status, PeriodStatus::Voided);
        assert_eq!(view.lines.len(), rows, "名单留着不删");
        assert_eq!(view.period.void_reason, reason);
        assert_eq!(view.period.voided_by, "界面测试");
        assert_eq!(
            page.read(cx).title(),
            format!("{} 年 {} 月工资表", month.0.year, month.0.month)
        );
        let subtitle = page.read(cx).subtitle();
        assert!(
            subtitle.contains("已作废")
                && subtitle.contains(reason)
                && subtitle.contains("界面测试")
                && subtitle.contains("作废。"),
            "页头写明原因、操作人：{subtitle}"
        );
        // 标题行一个按钮都不放，工具行只剩月份和两个箭头；表格只读、行还在；不画横幅
        for id in [
            "payroll-calculate",
            "payroll-export",
            "payroll-payslip",
            "payroll-void",
            "payroll-new-month",
            "payroll-members",
            "payroll-columns",
            "payroll-department",
            "payroll-only-flagged",
            "payroll-create",
        ] {
            assert!(window.try_find(id).is_none(), "{id} 不该再画出来");
        }
        assert!(window.find("payroll-month").visible());
        assert!(window.find("payroll-prev-month").visible());
        assert!(window.find("payroll-next-month").visible());
        let grid = page.read(cx).grid().clone();
        assert!(grid.read(cx).is_read_only(), "已作废的月份整表只读");
        assert_eq!(grid.read(cx).row_count(cx), rows);
        assert!(page.read(cx).banner_texts().is_empty());
    });
    let voided_on = state(&page, cx, |page, _| {
        page.view().expect("工资表").period.voided_at.clone()
    });
    let today = day_text(hr_domain::clock::today());
    assert_eq!(
        voided_on.get(..10),
        Some(today.as_str()),
        "作废的时间是现在"
    );

    // 服务层也不让重建同一个月；清单里还是这一个（已作废）
    let error = service
        .create_period(month, day(&format!("{}-20", month.display())), None)
        .expect_err("同一个月不能再建")
        .to_string();
    assert!(error.contains("已经建过"), "{error}");
    // 示例库自带的两个月（WP39）也在清单里；作废的只是场景这个月
    let periods = service.pay_periods().expect("工资月份的清单");
    let voided = periods
        .iter()
        .find(|period| period.month == month)
        .expect("作废的月份还在清单里");
    assert_eq!(voided.status, PeriodStatus::Voided);
    let audits = pay_audit(&service);
    assert!(
        audits.iter().any(|entry| entry.action == codes::audit::VOID
            && entry.entity_type == codes::entity::PAY_PERIOD
            && entry.summary.contains(reason)),
        "作废（含原因）要记进操作日志：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );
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
    click(window, "payroll-calculate", cx);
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

/// 已封账的月份整表只读：双击不出编辑框、开关锁着、编辑类的按钮都没了；页头有"已于…封账"那句。
#[gpui_kit::test]
fn a_closed_period_is_read_only(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    // 这个库是 `pay_service` 的空库，场景月份是第一个月：没有先前的月份占着同一个税款所属期
    // （原先用示例库时，要先把示例的编辑中月份封掉才不拦场景月份的封账）
    let month = create_first_month(window, &service, &page, cx);
    make_the_month_calculable(window, &service, &shell, &page, cx);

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

    let row = 0usize;
    let manual_code = state(&page, cx, |page, _| {
        // 一列手工项（白底、平时可以双击修改的）
        let view = page.view().expect("工资表");
        let item = view
            .items
            .iter()
            .find(|item| item.code == pay_item::ATTENDANCE_DEDUCTION)
            .expect("有考勤扣款这一项");
        assert!(item.source == PaySource::Manual, "考勤扣款是手工项");
        item.code.clone()
    });
    let col = column_of(&page, &manual_code, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            page.read(cx).view().expect("工资表").period.status,
            PeriodStatus::Closed
        );
        let subtitle = page.read(cx).subtitle();
        assert!(
            subtitle.starts_with("已于 ")
                && subtitle.contains("由 界面测试 封账，更正请在之后的月份做补发或补扣")
                && subtitle.contains(&format!("计划 {planned} 发放")),
            "页头写明哪天由谁封账：{subtitle}"
        );
        assert!(page.read(cx).grid().read(cx).is_read_only(), "整表只读");
        // 双击手工项的格：不出编辑框
        page.read(cx)
            .grid()
            .clone()
            .update(cx, |grid, cx| grid.scroll_to_column(col, cx));
        window.render_frame(cx);
        window.double_click(cell_id(row, col), cx);
    });
    settle(window, &page, cx);
    let switch_row = first_included_row(&page, cx);
    assert!(
        state(&page, cx, |page, _| page.banner_texts().is_empty()),
        "已封账的月份不画横幅：{:?}",
        state(&page, cx, |page, _| page.banner_texts())
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let grid = page.read(cx).grid().clone();
        assert_eq!(
            grid.read(cx).editing_cell(cx),
            None,
            "已封账的月份双击不出编辑框"
        );
        assert!(
            window
                .try_find(hr_ui::editable_grid::cell_input_id("pay", row, col))
                .is_none(),
            "没有画编辑框"
        );
        assert!(!grid.read(cx).cell_editable(row, col, cx));
        // 开关锁着；编辑类的按钮没了，导出还在
        assert_eq!(
            window
                .find(ElementId::from(("pay-included", switch_row)))
                .disabled(),
            Some(true),
            "已封账的月份开关锁着"
        );
        for id in [
            "payroll-calculate",
            "payroll-void",
            "payroll-new-month",
            "payroll-members",
        ] {
            assert!(window.try_find(id).is_none(), "{id} 不该再画出来");
        }
        assert!(window.find("payroll-export").visible());
        assert!(
            window.find("payroll-payslip").visible(),
            "已封账的月份照样能导工资条"
        );
    });
    // 服务层也拒绝改已封账月份的数据
    let error = service
        .set_included(
            month,
            state(&page, cx, |page, _| page.lines()[0].employee_id),
            true,
            "",
            "",
        )
        .expect_err("已封账的月份不能改")
        .to_string();
    assert!(error.contains("封账"), "{error}");
}

/// 表格有真正的高度（不是只剩表头）、第 0 行画出来了；底部说明行在窗口里；固定四列的表头都在。
#[gpui_kit::test]
fn the_payroll_table_gets_real_height(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    create_first_month(window, &service, &page, cx);
    assert!(
        state(&page, cx, |page, _| page.lines().len()) >= 2,
        "示例库里至少两个人"
    );
    for _ in 0..4 {
        frame(window, cx);
    }
    let row = first_included_row(&page, cx);
    let _unused = cx.update_window(window, |_, window, _| {
        let tables = window.find_all("table");
        assert_eq!(tables.len(), 1, "工资表页只有一张表");
        let height = f32::from(tables[0].bounds().size.height);
        assert!(
            height >= MIN_TABLE_HEIGHT,
            "画出来的表格只有 {height}px 高，数据行没有地方画"
        );
        assert!(
            !window.find_all(ElementId::from(("row", 0usize))).is_empty(),
            "第 0 行没有画出来"
        );
        // 底部说明行整个在窗口里（768 高的窗口），左边的提示和右边的人数都画出来
        let footer = window.find("payroll-footer").bounds();
        assert!(
            f32::from(footer.bottom()) <= 768.,
            "底部说明行伸出了窗口：{footer:?}"
        );
        assert!(window.find("payroll-hint").visible());
        assert!(window.find("payroll-counts").visible());
        // 固定四列的表头、第一行的开关
        for (col, key) in [
            pay_item::EMPLOYEE_NO,
            pay_item::NAME,
            pay_item::DEPARTMENT,
            "included",
        ]
        .into_iter()
        .enumerate()
        {
            assert!(
                window.find(ElementId::from(("col-header", col))).visible(),
                "第 {col} 列（{key}）的表头没有画出来"
            );
        }
        let switch = window.find(ElementId::from(("pay-included", row)));
        assert!(switch.visible(), "第一行的开关没有画出来：{switch:?}");
        assert!(
            switch.bounds().left()
                >= window
                    .find(ElementId::from(("col-header", 3usize)))
                    .bounds()
                    .left(),
            "开关画在\"本月计发\"那一列里"
        );
    });
}

/// 月份切换：标题行的"新建下个月"、上个月 / 下个月按已有的月份跳；月份栏里打字按回车切到那个月
/// （还没建的显示空状态）；认不出的月份提示并退回。
#[gpui_kit::test]
fn month_navigation_shows_the_right_period(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let first = create_first_month(window, &service, &page, cx);
    let second = first.next().expect("下一个月");
    create_next_through_page(
        window,
        &page,
        &day_text(day(&format!("{}-15", second.display()))),
        cx,
    );
    assert_eq!(second, first.next().expect("下一个月"));
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(page.read(cx).month_text(cx), second.display());
        assert!(
            page.read(cx)
                .title()
                .ends_with(&format!("{} 年 {} 月工资表", second.0.year, second.0.month))
        );
        assert_eq!(
            window.find("payroll-next-month").disabled(),
            Some(true),
            "已经是最后一个月，没有下个月"
        );
        assert_ne!(window.find("payroll-prev-month").disabled(), Some(true));
        window.click("payroll-prev-month", cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(page.read(cx).displayed_month(), Some(first));
        assert_eq!(page.read(cx).month_text(cx), first.display());
        assert!(
            page.read(cx)
                .title()
                .contains(&format!("{} 年 {} 月", first.0.year, first.0.month))
        );
        // 示例库自带两个更早的工资月份（WP39），还能往前翻；翻到最早已建的才没有上个月
        assert_ne!(
            window.find("payroll-prev-month").disabled(),
            Some(true),
            "示例的月份排在前面，可以继续往前翻"
        );
    });
    let earliest = service
        .pay_periods()
        .expect("工资月份")
        .into_iter()
        .map(|period| period.month)
        .min()
        .expect("清单里还有月份");
    // 一直往前翻到最早已建的月份（每翻一步等表格跟上；步数有个上限，防死循环）
    for _ in 0..12 {
        let (displayed, prev_disabled) = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let disabled = window.find("payroll-prev-month").disabled();
                (page.read(cx).displayed_month(), disabled)
            })
            .expect("窗口还在");
        if displayed == Some(earliest) {
            assert_eq!(prev_disabled, Some(true), "最早的一个月没有上个月");
            break;
        }
        assert_ne!(prev_disabled, Some(true), "还没到最早的一个月");
        let _unused = cx.update_window(window, |_, window, cx| {
            window.click("payroll-prev-month", cx);
        });
        settle(window, &page, cx);
    }
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(page.read(cx).displayed_month(), Some(earliest));
        assert_eq!(
            window.find("payroll-prev-month").disabled(),
            Some(true),
            "最早的一个月没有上个月"
        );
        assert_ne!(window.find("payroll-next-month").disabled(), Some(true));
    });
    settle(window, &page, cx);
    // 在月份栏里打字跳回场景的第二个月，继续后面的检查
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("payroll-month", cx);
        window.press("ctrl-a", cx);
        window.input(&second.display(), cx);
        window.press("enter", cx);
    });
    settle(window, &page, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(second)
    );

    // 在月份栏里打字按回车：切到一个还没建的月份，显示空状态
    let far = second.next().expect("下一个月").next().expect("再下一个月");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("payroll-month", cx);
        window.press("ctrl-a", cx);
        window.input(&far.display(), cx);
        window.press("enter", cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(page.read(cx).displayed_month(), Some(far));
        assert!(page.read(cx).view().is_none(), "还没建的月份没有工资表");
        assert_eq!(page.read(cx).month_text(cx), far.display());
        assert_eq!(page.read(cx).title(), "工资表");
        assert!(window.find("payroll-empty").visible(), "空状态");
        // 比最后一个月晚，可以建；建的月份是"最后一个月的下一个月"，按钮文字照它写
        let create = window.find("payroll-create");
        assert!(create.visible());
        let offered = page.read(cx).create_offer().expect("引导按钮上的文字");
        let after_last = second.next().expect("下一个月");
        assert!(
            offered.contains(&format!(
                "{} 年 {} 月",
                after_last.0.year, after_last.0.month
            )),
            "引导按钮的文字照预填的月份写：{offered}"
        );
    });
    // 认不出的月份：月份栏退回正在看的那个月
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("payroll-month", cx);
        window.press("ctrl-a", cx);
        window.input("2027-13", cx);
        window.press("enter", cx);
    });
    settle(window, &page, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(far)
    );
    assert_eq!(
        state(&page, cx, |page, cx| page.month_text(cx)),
        far.display()
    );

    // 从还没建的月份往回走：回到已有的最新月份
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("payroll-prev-month", cx);
    });
    settle(window, &page, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(second)
    );
    assert!(state(&page, cx, |page, _| page.view().is_some()));
}

/// 两个编辑中的月份落在同一个税款所属期：前面那个月写"扣缴端的税额录在后一笔 ×× 月上，本月不用录"，
/// 不写"还没有录入"；后面那个月写它是这一期的最后一笔。
#[gpui_kit::test]
fn the_tax_check_banner_says_where_the_agent_tax_goes(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_payroll(cx);
    let first = next_month(&service);
    let second = first.next().expect("下一个月");
    // 两个月的税款所属期都是 second：first 次月 5 号发放，second 当月 20 号发放
    let first = create_next_through_page(window, &page, &format!("{}-05", second.display()), cx);
    let second = create_next_through_page(window, &page, &format!("{}-20", second.display()), cx);
    let first_view = service.payroll(first).expect("第一个月的工资表");
    let second_view = service.payroll(second).expect("第二个月的工资表");
    assert_eq!(
        first_view.period.tax_period, second_view.period.tax_period,
        "同一个税款所属期"
    );
    assert_eq!(first_view.period.status, PeriodStatus::Open);
    assert_eq!(second_view.period.status, PeriodStatus::Open);

    let banner =
        |page: &gpui_kit::Entity<PayrollPage>, id: &'static str, cx: &mut TestAppContext| {
            state(page, cx, |page, _| {
                page.banner_texts()
                    .into_iter()
                    .find(|(found, _)| *found == id)
                    .map(|(_, text)| text)
                    .unwrap_or_else(|| panic!("应有横幅 {id}"))
            })
        };

    // 停在 second（这一期的最后一笔）
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(second)
    );
    let tax = banner(&page, "payroll-banner-tax-check", cx);
    assert!(tax.contains("还没有录入扣缴端算出的税额"), "{tax}");
    let shared = banner(&page, "payroll-banner-shared-period", cx);
    assert!(
        shared.contains(&format!(
            "税款所属期 {} 里还有别的编辑中的月份（{}）",
            second.display(),
            first.display()
        )) && shared.ends_with("本月是这一期的最后一笔，扣缴端的税额录在本月上。"),
        "{shared}"
    );

    // 回到 first：它后面还有同一期的月份
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("payroll-prev-month", cx);
    });
    settle(window, &page, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.displayed_month()),
        Some(first)
    );
    let tax = banner(&page, "payroll-banner-tax-check", cx);
    assert!(
        tax.contains(&format!("录在后一笔 {} 月上，本月不用录", second.display()))
            && !tax.contains("还没有录入"),
        "{tax}"
    );
    let shared = banner(&page, "payroll-banner-shared-period", cx);
    assert!(
        shared.contains(&format!("里还有别的编辑中的月份（{}）", second.display()))
            && !shared.contains("本月是这一期的最后一笔"),
        "两句同时出现时不重复：{shared}"
    );
    expand_notices(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("payroll-banner-tax-check").visible());
        assert!(window.find("payroll-banner-shared-period").visible());
    });
}

// ---------------------------------------------------------------------------
// 计算报错、实发为负、导出
// ---------------------------------------------------------------------------

/// 点「计算」报出全月性的错（还没设置某个必需的参数）：原因写在横幅的位置、带着"去工资规则"，不弹通知、
/// 什么都不写；补上参数再算，横幅消失。
#[gpui_kit::test]
fn a_month_wide_calculation_error_is_shown_as_a_banner_with_a_link_to_the_rules(
    cx: &mut TestAppContext,
) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    // 示例库自带全套参数（WP39）：把"固定工资比例"的所有版本作废，整月才会算不出来
    // （缺参数是全月性的错；缺这一个键就够）
    for view in service.pay_rules().expect("工资规则") {
        if view.key != keys::FIXED_RATIO {
            continue;
        }
        for rule in &view.versions {
            if !rule.voided {
                service
                    .void_pay_rule(rule.id, "测试：清掉示例的参数")
                    .expect("作废固定工资比例");
            }
        }
    }

    click(window, "payroll-calculate", cx);
    settle(window, &page, cx);
    // 出错时服务层什么都不写，所以这里再问一次要那句话（两次是同一句）
    let error = service
        .calculate_payroll(month)
        .expect_err("没设置参数时整月算不出来")
        .to_string();
    assert!(error.contains("还没有设置"), "{error}");
    expand_notices(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("payroll-banner-calc-error").visible(),
            "原因写在横幅的位置"
        );
        assert_ne!(window.find("payroll-go-rules").disabled(), Some(true));
        assert_eq!(page.read(cx).calc_error(), Some(error.as_str()));
        assert!(
            page.read(cx)
                .view()
                .expect("工资表")
                .period
                .calculated_at
                .is_none(),
            "出错时什么都不写"
        );
        assert_ne!(
            window.find("payroll-calculate").disabled(),
            Some(true),
            "算完之后按钮恢复"
        );
    });
    // 同时可能出现好几条（界面分册 2.1.3）：全月性的错排第一；参数没填全时 `needs_recalc` 为真，
    // "点「计算」重算"照常提示；税额核对那条编辑中一直显示。示例库的编辑中月份（WP39）
    // 和场景月份同一个税款所属期，还会多出"同税期里别的月份"那一条——条数不固定
    let banners = state(&page, cx, |page, _| page.banner_texts());
    assert_eq!(
        banners.first(),
        Some(&("payroll-banner-calc-error", error.clone())),
        "全月性的错排第一：{banners:?}"
    );
    assert!(
        banners.iter().any(|(id, _)| *id == "payroll-banner-recalc"),
        "参数改过之后要点「计算」：{banners:?}"
    );
    assert!(
        banners
            .iter()
            .any(|(id, _)| *id == "payroll-banner-tax-check"),
        "税额核对一直在：{banners:?}"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let banners: Vec<gpui_kit::Bounds<gpui_kit::Pixels>> = [
            "payroll-banner-calc-error",
            "payroll-banner-recalc",
            "payroll-banner-tax-check",
        ]
        .into_iter()
        .map(|id| window.find(id).bounds())
        .collect();
        assert!(
            banners[0].bottom() <= banners[1].top() && banners[1].bottom() <= banners[2].top(),
            "三条从上到下按这个顺序画：{banners:?}"
        );
        assert!(
            window.find("table").bounds().top() >= banners[2].bottom(),
            "横幅画在表格上面"
        );
    });

    let audits = pay_audit(&service);
    // 示例数据自己算过两个月（WP39），日志里有计算记录；这里查的是场景月份没有
    assert!(
        !audits
            .iter()
            .any(|entry| entry.action == codes::audit::CALCULATE
                && entry.entity_id == month.display()),
        "出错时不记计算日志：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );

    // "去工资规则"切到工资规则页
    click(window, "payroll-go-rules", cx);
    assert_eq!(cx.update(|cx| shell.read(cx).page()), Page::PayRules);

    // 回来：补上参数、给两个人薪酬标准，再算：横幅消失，算出数来。
    // 示例库的员工都带了薪酬标准（WP39），"没有标准、算不出来"的那条横幅要再造一个出来：
    // 登记一个新员工并重新取名单，他没有标准
    let _new_hire = register_employee(&service, "E2099042", "测试编甲", "2027-01-05");
    service.refresh_members(month).expect("重新取名单");
    let paid: Vec<EmployeeId> = state(&page, cx, |page, _| {
        page.lines()
            .iter()
            .filter(|line| line.included)
            .take(2)
            .map(|line| line.employee_id)
            .collect()
    });
    for employee in &paid {
        annual_standard(&service, *employee, "180000.00");
    }
    fill_rules(&service);
    touch_hub(&shell, cx);
    let _unused = cx.update_window(window, |_, _, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::Payroll, cx));
    });
    settle(window, &page, cx);
    click(window, "payroll-calculate", cx);
    settle(window, &page, cx);
    assert!(state(&page, cx, |page, _| page.calc_error().is_none()));
    let view = state(&page, cx, |page, _| page.view().expect("工资表").clone());
    assert!(view.period.calculated_at.is_some(), "这次算成了");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("payroll-banner-calc-error").is_none());
        assert!(
            window.try_find("payroll-banner-recalc").is_none(),
            "算过之后不再提示重算"
        );
        assert!(
            window.find("payroll-banner-problems").visible(),
            "没有薪酬标准的人算不出来，照常提示"
        );
    });
}

/// 实发为负的行：横幅提示、带"去处理"；对话框里说明空着不能保存，写了之后横幅消失（对话框开着）。
#[gpui_kit::test]
fn a_negative_net_row_is_flagged_until_its_note_is_written(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    make_the_month_calculable(window, &service, &shell, &page, cx);

    // 给第一个算出数的人填一笔很大的考勤扣款：实发为负
    let (employee, name) = state(&page, cx, |page, _| {
        page.view()
            .expect("工资表")
            .lines
            .iter()
            .find(|line| {
                line.included
                    && line
                        .amounts
                        .get(pay_item::NET_PAY)
                        .is_some_and(|cents| cents.is_some())
            })
            .map(|line| (line.employee_id, line.name.clone()))
            .expect("有算出数的人")
    });
    service
        .set_entries(
            month,
            &[EntryChange {
                employee,
                item_code: pay_item::ATTENDANCE_DEDUCTION.to_string(),
                amount_text: Some("99999.00".to_string()),
                text: None,
            }],
            EntrySource::Single,
        )
        .expect("写手工项");
    touch_hub(&shell, cx);
    settle(window, &page, cx);
    let view = state(&page, cx, |page, _| page.view().expect("工资表").clone());
    let net = view
        .warnings
        .iter()
        .find(|warning| warning.employee == employee)
        .expect("实发为负的提醒")
        .net_cents
        .expect("实发数");
    assert!(net < 0, "实发为负：{net}");
    // 同时可能出现好几条（界面分册 2.1.3）：算不出来的人、实发为负、税额核对、同一税期里别的月份，
    // 有哪条显示哪条。示例库的员工都带了薪酬标准（WP39），"算不出来"的横幅不再自然出现；
    // 实发为负的横幅必须有，内容一字不差
    let banners = state(&page, cx, |page, _| page.banner_texts());
    let negative = banners
        .iter()
        .find(|(id, _)| *id == "payroll-banner-negative")
        .expect("实发为负的横幅要画出来");
    assert_eq!(
        negative.1,
        "有 1 行实发为负还没写处理说明，处理之前不能封账。"
    );
    if !view.problems.is_empty() {
        let problems = banners
            .iter()
            .find(|(id, _)| *id == "payroll-banner-problems")
            .expect("有算不出来的人就要有横幅");
        assert!(
            problems
                .1
                .starts_with(&format!("有 {} 人算不出来", view.problems.len())),
            "{}",
            problems.1
        );
    }
    assert!(
        banners
            .iter()
            .any(|(id, _)| *id == "payroll-banner-tax-check"),
        "税额核对的横幅一直在：{banners:?}"
    );
    let row = state(&page, cx, |page, _| {
        page.row_of(&name).expect("在显示的行里")
    });
    let net_col = column_of(&page, pay_item::NET_PAY, cx);
    expand_notices(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let grid = page.read(cx).grid().clone();
        assert_eq!(
            grid.read(cx).cell_display(row, net_col, cx),
            Some(hr_domain::money::format_cents(net)),
            "实发那一格是负数"
        );
        assert!(window.find("payroll-banner-negative").visible());
        assert_ne!(window.find("payroll-negative-open").disabled(), Some(true));
        window.click("payroll-negative-open", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(window.find("negative-form").visible());
        assert!(window.find("negative-hint").visible());
        assert!(window.find("negative-table").visible());
        // 表格要真的画出来：容器里得有表格，表格有高度，第 0 行画了（只查容器在不在，发现不了"忘了把表格放进去"）
        let drawn = window.within("negative-table").find("table");
        assert!(
            f32::from(drawn.bounds().size.height) >= 36. + 44.,
            "实发为负的表没有画出来：表格只有 {:?} 高",
            drawn.bounds().size.height
        );
        window
            .within("negative-table")
            .find(ElementId::from(("row", 0usize)));
        let form = page
            .read(cx)
            .negative_form()
            .expect("处理说明的对话框")
            .clone();
        assert_eq!(
            form.read(cx).target(cx).map(|(shown, who, _)| (shown, who)),
            Some((month, employee)),
            "打开时选中第一行"
        );
        // 说明空着就保存：就地提示画在说明栏下面
        window.click("negative-save", cx);
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert_problem_under(window, "negative-note-problem", "negative-note", "处理说明");
        assert!(service_negative_note(&service, month, employee).is_empty());
        // 写了说明再保存：对话框开着，这一行不再标着没处理
        form.update(cx, |form, cx| {
            form.set_note("测试：这个月的欠扣记成一笔，下个月补扣", window, cx)
        });
        window.click("negative-save", cx);
    });
    settle(window, &page, cx);
    assert_eq!(
        service_negative_note(&service, month, employee),
        "测试：这个月的欠扣记成一笔，下个月补扣"
    );
    let banners = state(&page, cx, |page, _| page.banner_texts());
    assert!(
        !banners
            .iter()
            .any(|(id, _)| *id == "payroll-banner-negative"),
        "写了处理说明之后实发为负的横幅消失：{banners:?}"
    );
    // 剩下的横幅里没有 problems 之外不该有的（示例的编辑中月份和场景月份同一个税款所属期，
    // 还有"同税期里别的月份"那条；示例库没有启用社保自动计算，页顶还有"去启用"那条（二期第 2 步 S9）；
    // 条数随场景数据变，negative 消失这一点在上面已经断言过）
    assert!(
        banners.iter().all(|(id, _)| matches!(
            &id[..],
            "payroll-banner-problems"
                | "payroll-banner-tax-check"
                | "payroll-banner-shared-period"
                | "payroll-banner-social-disabled"
        )),
        "其余的横幅照常：{banners:?}"
    );
    assert!(
        banners
            .iter()
            .any(|(id, _)| *id == "payroll-banner-tax-check"),
        "税额核对那条一直在"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("negative-form").visible(), "对话框开着");
        assert_eq!(
            page.read(cx)
                .negative_form()
                .expect("对话框")
                .read(cx)
                .note_text(cx),
            "测试：这个月的欠扣记成一笔，下个月补扣"
        );
        window.click("dialog-close", cx);
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
        assert!(page.read(cx).negative_form().is_none());
    });
    let audits = pay_audit(&service);
    assert!(
        audits
            .iter()
            .any(|entry| entry.entity_type == codes::entity::PAY_MEMBER
                && entry.summary.contains(&name)
                && entry.summary.contains("实发为负的处理说明")),
        "处理说明要记进操作日志：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );
}

/// 库里记着的某人实发为负的处理说明。
fn service_negative_note(service: &HrService, month: PayMonth, employee: EmployeeId) -> String {
    service
        .payroll(month)
        .expect("这个月的工资表")
        .warnings
        .iter()
        .find(|warning| warning.employee == employee)
        .map(|warning| warning.negative_note.clone())
        .expect("这个人还在实发为负的行里")
}

/// 导出：先在对话框里列清这次导出什么、选不选身份证号的完整值；写文件在后台，完成记一条日志。
#[gpui_kit::test]
fn exporting_lists_what_is_exported_then_writes_the_file(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    make_the_month_calculable(window, &service, &shell, &page, cx);
    let view = service.payroll(month).expect("这个月的工资表");
    let included = view.lines.iter().filter(|line| line.included).count();

    // 对话框：这次导出什么，一条一行
    click(window, "payroll-export", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(window.find("export-form").visible());
        let form = page.read(cx).export_form().expect("导出的对话框").clone();
        assert!(!form.read(cx).reveal(), "默认不导出完整值");
        // 勾上完整值：多一句警示
        window.click("export-reveal", cx);
        window.render_frame(cx);
        assert!(
            page.read(cx)
                .export_form()
                .expect("对话框")
                .read(cx)
                .reveal()
        );
        assert!(window.find("export-reveal-warning").visible());
        // 无头测试里"另存为"直接返回没选到：点了"选择保存位置"什么都不导，对话框留着
        window.click("export-choose", cx);
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(page.read(cx).exported().is_none());
        window.click("export-cancel", cx);
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
        assert!(page.read(cx).export_form().is_none());
    });

    // 界面测试直接给路径，不弹"另存为"
    let dir = temp_dir();
    let names = service.export_file_names(month).expect("建议的文件名");
    assert!(
        names
            .payroll
            .ends_with(&format!("{:02}{:02}", month.0.year, month.0.month)),
        "文件名里是工资月份：{}",
        names.payroll
    );
    let target = dir.path().join(format!("{}.xlsx", names.payroll));
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.export_to(target.clone(), false, window, cx)
        });
        assert!(page.read(cx).busy(), "导出期间是忙的");
    });
    settle(window, &page, cx);
    assert!(target.is_file(), "导出的文件要写出来：{}", target.display());
    assert_eq!(
        state(&page, cx, |page, _| page
            .exported()
            .map(|path| path.to_path_buf())),
        Some(target.clone())
    );
    // 日志按发法分开数：年薪制的进"在岗"表，固定月金额的进"内退（待岗）"表；两个数加起来是计发的人数
    let monthly = view
        .lines
        .iter()
        .filter(|line| line.included && line.pay_method != PayMethod::Annual)
        .count();
    let on_duty = included - monthly;
    let audits = pay_audit(&service);
    assert!(
        audits
            .iter()
            .any(|entry| entry.action == codes::audit::EXPORT
                && entry.entity_type == codes::entity::PAY_PERIOD
                && entry.summary.contains(&format!(
                    "导出 {} 工资表：在岗 {on_duty} 人、内退（待岗）{monthly} 人",
                    month.display()
                ))),
        "导出要记进操作日志（写明几个人）：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );

    // 勾了完整值的导出：日志里写明
    let revealed = dir.path().join(format!("{}-完整值.xlsx", names.payroll));
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.export_to(revealed.clone(), true, window, cx)
        });
    });
    settle(window, &page, cx);
    assert!(revealed.is_file());
    let audits = pay_audit(&service);
    assert!(
        audits
            .iter()
            .any(|entry| entry.action == codes::audit::EXPORT && entry.summary.contains("完整值")),
        "导出完整值要在日志里写明：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );
    assert!(
        std::fs::metadata(&target).expect("文件还在").len() > 0,
        "导出的文件不应该是空的"
    );
    // 没算过的月份导不出：界面上是红色通知，这里只看服务层
    let other = month.next().expect("下一个月");
    assert!(
        service
            .export_payroll(other, dir.path().join("没有的月份.xlsx"), false)
            .is_err()
    );
}

/// 工资条（WP38）：编辑中的月份有"工资条…"，点了直接问保存位置（没有要选的地方，不开对话框），后台写文件、
/// 提示几个人、记一条不带金额的日志；用到了自己加的工资项目时，结果里列出来（提示它们不在工资条上）。
#[gpui_kit::test]
fn exporting_payslips_writes_the_file_and_logs_how_many_people(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let month = create_first_month(window, &service, &page, cx);
    make_the_month_calculable(window, &service, &shell, &page, cx);
    let view = service.payroll(month).expect("这个月的工资表");
    let included = view.lines.iter().filter(|line| line.included).count();
    assert!(included > 0, "示例库里得有计发的人");

    // 点按钮：无头测试里"另存为"直接返回没选到——不开对话框、什么都不导
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(window.find("payroll-payslip").label(), Some("工资条…"));
        window.click("payroll-payslip", cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(
            !window.has_active_dialog(cx),
            "工资条没有要选的地方，不开确认框"
        );
        assert!(page.read(cx).slips_exported().is_none());
    });
    assert!(
        pay_audit(&service)
            .iter()
            .all(|entry| !entry.summary.contains("工资条")),
        "取消另存为不导出、不记日志"
    );

    // 界面测试直接给路径，不弹"另存为"
    let dir = temp_dir();
    let names = service.export_file_names(month).expect("建议的文件名");
    assert!(
        names
            .pay_slips
            .ends_with(&format!("{:02}{:02}", month.0.year, month.0.month)),
        "文件名里是工资月份：{}",
        names.pay_slips
    );
    let target = dir.path().join(format!("{}.xlsx", names.pay_slips));
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.export_payslips_to(target.clone(), window, cx)
        });
        assert!(page.read(cx).busy(), "导出期间是忙的");
    });
    settle(window, &page, cx);
    assert!(target.is_file(), "工资条要写出来：{}", target.display());
    assert_eq!(
        state(&page, cx, |page, _| page.slips_exported().cloned()),
        Some(PaySlipExport {
            people: included,
            unlisted: Vec::new(),
        }),
        "返回的人数 = 计发的人数；示例里没有自己加的项目"
    );
    let audits = pay_audit(&service);
    assert!(
        audits
            .iter()
            .any(|entry| entry.action == codes::audit::EXPORT
                && entry.entity_type == codes::entity::PAY_PERIOD
                && entry.summary == format!("导出 {} 工资条：{included} 人", month.display())),
        "导出工资条要记进操作日志（写几个人、不写金额）：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );

    // 自己加的工资项目有人填了数：结果里列出来（工资条上没有它）
    let mut item = PayItem {
        id: PayItemId(0),
        code: String::new(),
        name: "交通补贴（编造）".to_string(),
        kind: PayItemKind::Earning,
        source: PaySource::Manual,
        formula: None,
        in_gross: false,
        in_social_total: false,
        tax_attribute: TaxAttribute::None,
        in_union_base: false,
        rounding: Rounding::Cent,
        export_column: String::new(),
        export_header: String::new(),
        sort_order: 0,
        status: ItemStatus::Active,
        builtin: false,
        note: String::new(),
    };
    service.save_pay_item(&mut item).expect("新增自己加的项目");
    let paid = view
        .lines
        .iter()
        .find(|line| line.included)
        .expect("计发的人");
    service
        .set_entries(
            month,
            &[EntryChange {
                employee: paid.employee_id,
                item_code: item.code.clone(),
                amount_text: Some("88.00".to_string()),
                text: None,
            }],
            EntrySource::Single,
        )
        .expect("填一格");
    touch_hub(&shell, cx);
    settle(window, &page, cx);
    let again = dir.path().join("工资条-有自己加的项目.xlsx");
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.export_payslips_to(again.clone(), window, cx)
        });
    });
    settle(window, &page, cx);
    assert!(again.is_file());
    let exported = state(&page, cx, |page, _| page.slips_exported().cloned()).expect("导出了");
    assert_eq!(exported.people, included);
    assert_eq!(exported.unlisted, vec![item.name.clone()]);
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

/// 模拟读屏软件接入之后，把工资表页的各个对话框逐个叠在页面上画：新建月份、不计发原因、名单与核对
/// （再叠加入人员、再叠移出名单的确认框）、选择列、实发为负的说明、导出、作废月份。两层界面一起画时
/// 编号重复才会暴露。
#[gpui_kit::test]
fn dialogs_stack_on_the_page_with_unique_accessibility_ids(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_payroll(cx);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    draw(window, cx);

    let month = create_first_month(window, &service, &page, cx);
    draw(window, cx);

    // 新建月份
    click(window, "payroll-new-month", cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("dialog-cancel", cx);
    });
    draw(window, cx);

    // 不计发的原因
    let row = first_included_row(&page, cx);
    click_switch(window, row, cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("dialog-cancel", cx);
    });
    draw(window, cx);

    // 名单与核对，上面叠"加入人员"
    let first_day = month.first_day().expect("这个月的 1 日");
    let newcomer = register_employee(&service, "20269903", "测试叠画", &day_text(first_day));
    click(window, "payroll-members", cx);
    draw(window, cx);
    click(window, "members-add", cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).add_form().expect("加入人员").clone();
        form.update(cx, |form, cx| form.select(newcomer, window, cx));
        window.click("members-add-confirm", cx);
    });
    settle(window, &page, cx);
    // 再叠"移出名单"的确认框
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).members_form().expect("名单与核对").clone();
        form.update(cx, |form, cx| form.select(0, cx));
        window.render_frame(cx);
        window.click("members-remove", cx);
    });
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("dialog-cancel", cx);
        window.render_frame(cx);
        window.click("dialog-close", cx);
    });
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx));
    });

    // 选择列
    click(window, "payroll-columns", cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("dialog-cancel", cx);
    });
    draw(window, cx);

    // 导出（勾上完整值、多一句警示的那一帧）
    click(window, "payroll-export", cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("export-reveal", cx);
    });
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("export-cancel", cx);
    });
    draw(window, cx);

    // 作废月份
    click(window, "payroll-void", cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("dialog-cancel", cx);
    });
    draw(window, cx);

    // 实发为负的处理说明：先造出一行实发为负
    let paid: Vec<EmployeeId> = state(&page, cx, |page, _| {
        page.lines()
            .iter()
            .filter(|line| line.included)
            .take(2)
            .map(|line| line.employee_id)
            .collect()
    });
    for employee in &paid {
        annual_standard(&service, *employee, "180000.00");
    }
    fill_rules(&service);
    touch_hub(&shell, cx);
    settle(window, &page, cx);
    click(window, "payroll-calculate", cx);
    settle(window, &page, cx);
    let computed = state(&page, cx, |page, _| {
        page.view()
            .expect("工资表")
            .lines
            .iter()
            .find(|line| {
                line.included
                    && line
                        .amounts
                        .get(pay_item::NET_PAY)
                        .is_some_and(|cents| cents.is_some())
            })
            .map(|line| line.employee_id)
            .expect("有算出数的人")
    });
    service
        .set_entries(
            month,
            &[EntryChange {
                employee: computed,
                item_code: pay_item::ATTENDANCE_DEDUCTION.to_string(),
                amount_text: Some("99999.00".to_string()),
                text: None,
            }],
            EntrySource::Single,
        )
        .expect("写手工项");
    touch_hub(&shell, cx);
    settle(window, &page, cx);
    draw(window, cx);
    expand_notices(window, &page, cx);
    click(window, "payroll-negative-open", cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(window.find("negative-form").visible());
        window.click("dialog-close", cx);
    });
    draw(window, cx);
}
