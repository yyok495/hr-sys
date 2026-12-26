//! WP28 的验收：薪酬标准批量导入向导（`hr_ui::pages::pay::standards_import`，界面分册 2.5、6.2）。
//!
//! 每个用例在自己的临时目录里建一个带编造示例数据的服务（`common::sample_service`），要事先有的段经服务层的
//! 公开方法写进去；导入文件由服务层的夹具函数 `write_standards_workbook` 写（`hr-ui` 自己没有能写 Excel 的依赖，
//! 总纲 WP18 修订版），人取示例库里的，工号找不到的行用编造的工号和姓名，金额全部编造。测的是界面和服务层
//! 连在一起的过程：读文件、预览、确认、写入，薪酬标准页面的列表跟着更新。
//!
//! 进向导有两条路，各有用例：
//! - `the_import_button_opens_the_wizard` 点薪酬标准页面右上角的"批量导入…"（按钮编号 `std-import`，处理函数在
//!   `crates/hr-ui/src/pages/pay/standards.rs`）——这是使用者走的那条路，通道是外壳登记的那一条，走到完成之后点
//!   "去操作日志看记录"，外壳真的切到操作日志；
//! - 其余用例经 [`open_wizard`] 直接调 `StandardsImportWizard::open`，跳转通道由测试自己给（记下向导请求去的
//!   页面），这样能断言"向导把请求交给了通道"，而不只是页面切过去了。
//!
//! 通道没接上时（单独构造那一页，不经外壳）按钮不打开向导、弹一句说明，有单独的用例；那句说明是通知，
//! 无头测试里读不到，用例只能断言"没有悄悄打开向导、没有留下向导"。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，"触发事件"和"断言结果"分成两次
//! 窗口操作；读文件、写入都在后台线程，每一步之后先把后台任务跑完再断言；月份、人数、行号都不写死，
//! 一律按"本月"往前往后推、按工号和月份找段。

#![cfg(windows)]

mod common;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::component::WindowExt;
use gpui_kit::component::table::TableDelegate as _;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, AppContext, Context, ElementId, IntoElement, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div,
};
use hr_app::pay::standards_import::{StandardsImportRow, write_standards_workbook};
use hr_app::pay::view::SalaryStandardRow;
use hr_app::{EmployeeFilter, EmployeeId, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::money::parse_cents;
use hr_domain::pay_model::{PayMethod, PayMonth, SalaryStandard, SalaryStandardId, StandardSource};
use hr_ui::pages::pay::standards::SalaryStandardsPage;
use hr_ui::pages::pay::standards_import::{CLOSED_MONTH_NOTE, StandardsImportWizard, Step};
use hr_ui::support::{Bridge, DataHub, Go};
use hr_ui::{AppShell, Page};

use common::{open_shell, sample_service};

/// 测试数据目录名的前缀，后面是进程号和序号。
const PREFIX: &str = "hr_sys_ui_pay_std_import_";

/// 无头窗口的高度（1366 × 768）。
const WINDOW_HEIGHT: f32 = 768.;
/// 无头窗口的宽度。
const WINDOW_WIDTH: f32 = 1366.;

/// 表头 36px 加两行 44px：表格至少要有这么高才算给数据行留了地方。
const MIN_TABLE_HEIGHT: f32 = 36. + 2. * 44.;

/// 预览步的问题表：表头加五行数据，1366 × 768 下至少要有这么高，才看得下几行问题。
const MIN_PREVIEW_TABLE: f32 = 36. + 5. * 44.;

/// 程序在批量导入之前自动做的备份，文件名的前缀（`hr-storage` 的 `backup::PREFIX_BEFORE_IMPORT`；
/// 那个 crate 不归 `hr-ui` 依赖，这里照着写一遍）。
const BEFORE_IMPORT: &str = "before-import-";

/// 示例库里没有的工号的前缀：用来造"工号找不到"的行。
const MISSING_NO: &str = "NOPE-";

type Wizard = gpui_kit::Entity<StandardsImportWizard>;
type Standards = gpui_kit::Entity<SalaryStandardsPage>;

/// 一个打开着的向导和它周围的东西（窗口、服务、外壳、向导叠在上面的薪酬标准页面）。
struct Fixture {
    window: AnyWindowHandle,
    service: Arc<HrService>,
    shell: gpui_kit::Entity<AppShell>,
    /// 薪酬标准页面（向导就叠在它上面）。
    page: Standards,
    wizard: Wizard,
    /// 向导经跳转通道请求去的页面。
    visits: Rc<RefCell<Vec<Page>>>,
}

// ---------------------------------------------------------------------------
// 打开向导、操作向导
// ---------------------------------------------------------------------------

/// 本用例专属的临时目录（名字带进程号）。以前运行留下的目录在这里顺手清掉。
fn temp_dir() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let mine = format!("{PREFIX}{}", std::process::id());
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(PREFIX) && !name.starts_with(&mine) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    std::env::temp_dir().join(format!("{mine}_{}", NEXT.fetch_add(1, Ordering::Relaxed)))
}

/// 打开外壳（带编造的示例数据），切到薪酬标准页，再打开向导。
///
/// 跳转通道由测试自己给：记下向导请求去的页面，并照外壳的做法切过去——外壳只给各页面登记通道，
/// 向导的通道由打开它的页面交给它（`StandardsImportWizard::open` 的 `bridge`）。
///
/// `accessibility` 为真时先模拟读屏软件接入、画过启动帧再打开向导（无障碍激活才建树，
/// `AGENTS.md` 第 10 节）；返回的第二样是无头界面的上下文，调用处留到最后再丢。
fn open_wizard(
    cx: &mut TestAppContext,
    accessibility: bool,
) -> (Fixture, Option<VisualTestContext>) {
    let (window, shell) = open_shell(PREFIX, cx);
    let mut visual = None;
    if accessibility {
        let mut context = VisualTestContext::from_window(window, cx);
        context.simulate_accessibility_activation();
        // 先模拟读屏接入再画启动帧：使用者就是在这一帧崩的
        draw(window, cx);
        visual = Some(context);
    }
    let (service, page) = cx.update(|cx| {
        let shell = shell.read(cx);
        (
            Arc::clone(shell.service()),
            shell.pages().salary_standards.clone(),
        )
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::SalaryStandards, cx));
        window.render_frame(cx);
    });
    let visits = Rc::new(RefCell::new(Vec::new()));
    let wizard = open_dialog(window, &service, &shell, &visits, cx);
    let fixture = Fixture {
        window,
        service,
        shell,
        page,
        wizard,
        visits,
    };
    let _unused = cx.update_window(fixture.window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "向导在对话框里");
    });
    (fixture, visual)
}

/// 在这个窗口里再开一个向导（同一个库、同一个跳转记录）。
fn open_dialog(
    window: AnyWindowHandle,
    service: &Arc<HrService>,
    shell: &gpui_kit::Entity<AppShell>,
    visits: &Rc<RefCell<Vec<Page>>>,
    cx: &mut TestAppContext,
) -> Wizard {
    let bridge: Bridge = {
        let shell = shell.clone();
        let visits = Rc::clone(visits);
        Rc::new(move |to, _window, cx| {
            if let Go::Page(page) = to {
                visits.borrow_mut().push(page);
                shell.update(cx, |shell, cx| shell.navigate(page, cx));
            }
        })
    };
    let hub = cx.update(|cx| shell.read(cx).hub().clone());
    let wizard = cx
        .update_window(window, |_, window, cx| {
            StandardsImportWizard::open(Arc::clone(service), &hub, Some(bridge), window, cx)
        })
        .expect("打开向导");
    settle(window, cx);
    wizard
}

/// 打开外壳（带编造的示例数据）、切到薪酬标准页，点页面上的"批量导入…"打开向导——使用者走的那条路。
/// 通道是外壳登记的那一条，不是测试给的，所以这个夹具的 `visits` 没人记；断言跳转要看外壳当前在哪一页。
fn open_wizard_by_button(cx: &mut TestAppContext) -> Fixture {
    let (window, shell) = open_shell(PREFIX, cx);
    let (service, page) = cx.update(|cx| {
        let shell = shell.read(cx);
        (
            Arc::clone(shell.service()),
            shell.pages().salary_standards.clone(),
        )
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::SalaryStandards, cx));
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "点之前没有对话框");
        assert!(
            page.read(cx).import_wizard().is_none(),
            "点之前页面里没有向导"
        );
        assert_eq!(
            window.find("std-import").disabled(),
            None,
            "通道接上了，按钮能点"
        );
        window.click("std-import", cx);
    });
    let wizard = cx
        .update(|cx| page.read(cx).import_wizard().cloned())
        .expect("点按钮之后页面里留着向导");
    settle(window, cx);
    let fixture = Fixture {
        window,
        service,
        shell,
        page,
        wizard,
        visits: Rc::default(),
    };
    let _unused = cx.update_window(fixture.window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "向导在对话框里");
    });
    fixture
}

/// 单独打开薪酬标准页面用的宿主：窗口的根视图下面只放这一页（不经外壳）。
struct PageHost {
    page: Standards,
}

impl Render for PageHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.page.clone())
    }
}

/// 单独打开薪酬标准页面（不经过外壳，所以外壳没给它登记跳转通道）。
fn open_page_alone(cx: &mut TestAppContext) -> (AnyWindowHandle, Standards) {
    cx.update(hr_ui::init);
    let service = sample_service(PREFIX);
    let mut page = None;
    let window = cx.open_window(
        gpui_kit::size(gpui_kit::px(WINDOW_WIDTH), gpui_kit::px(WINDOW_HEIGHT)),
        |window, cx| {
            let hub = cx.new(|_| DataHub::default());
            let view =
                cx.new(|cx| SalaryStandardsPage::new(Arc::clone(&service), &hub, window, cx));
            page = Some(view.clone());
            let host = cx.new(|_| PageHost { page: view });
            gpui_kit::base::Root::new(host, window, cx)
        },
    );
    (window.into(), page.expect("窗口建好时页面也建好了"))
}

/// 把后台的事跑完（读文件、核对、写入），再画几帧。
fn settle(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.executor().run_until_parked();
    for _ in 0..3 {
        let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
    }
}

/// 激活无障碍之后画几帧；有重复编号时引擎里会 panic。
fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
}

/// 点向导上的一个按钮（或步骤条的一项），回来之后后台的事已经跑完。
fn click(window: AnyWindowHandle, id: impl Into<ElementId>, cx: &mut TestAppContext) {
    let id = id.into();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    });
    settle(window, cx);
}

/// 读向导的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn wizard_state<T>(
    fixture: &Fixture,
    cx: &mut TestAppContext,
    get: impl FnOnce(&StandardsImportWizard) -> T,
) -> T {
    cx.update(|cx| get(fixture.wizard.read(cx)))
}

/// 向导此刻停在哪一步。
fn step(fixture: &Fixture, cx: &mut TestAppContext) -> Step {
    wizard_state(fixture, cx, |wizard| wizard.step())
}

/// 预览的问题表里此刻有几行。
fn table_rows(fixture: &Fixture, cx: &mut TestAppContext) -> usize {
    cx.update(|cx| {
        fixture
            .wizard
            .read(cx)
            .table()
            .read(cx)
            .delegate()
            .rows_count(cx)
    })
}

/// 选一个文件（不弹选择框）：后台读文件、对着库核对；读的期间是忙的，读完就不忙了。
fn use_file(fixture: &Fixture, path: PathBuf, cx: &mut TestAppContext) {
    let _unused = cx.update_window(fixture.window, |_, window, cx| {
        fixture
            .wizard
            .update(cx, |wizard, cx| wizard.use_file(path, window, cx));
        assert!(fixture.wizard.read(cx).busy(), "读文件、核对期间是忙的");
    });
    settle(fixture.window, cx);
    assert!(
        !wizard_state(fixture, cx, |wizard| wizard.busy()),
        "后台任务跑完之后不该还在忙"
    );
}

/// 画面上一个带无障碍名称的元素此刻写的是什么（汇总行、确认的第一句、完成的第一句）。
fn label(window: &gpui_kit::Window, id: &'static str) -> Option<String> {
    window.find(id).label().map(str::to_string)
}

/// 这些元素都画出来了、整个在窗口里（底部按钮没有被挤出窗口）。
fn assert_inside_window(window: &gpui_kit::Window, ids: &[&'static str]) {
    for id in ids {
        let found = window.find(*id);
        assert!(found.visible(), "{id} 要画出来：{found:?}");
        assert!(
            f32::from(found.bounds().bottom()) <= WINDOW_HEIGHT,
            "{id} 伸出了窗口：{:?}",
            found.bounds()
        );
    }
}

/// 让数据变更登记处通知各页面（测试里直接改了库之后用它）。
fn touch_hub(fixture: &Fixture, cx: &mut TestAppContext) {
    cx.update(|cx| {
        fixture
            .shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx))
    });
    settle(fixture.window, cx);
}

// ---------------------------------------------------------------------------
// 造数据
// ---------------------------------------------------------------------------

/// 本月（系统日期所在的月）。
fn this_month() -> YearMonth {
    PayMonth::of(hr_domain::clock::today()).0
}

/// 本月往后（`plus` 为负是往前）数 `plus` 个月，跨年也对。
fn month_after(plus: i32) -> YearMonth {
    let base = this_month();
    let total = i32::from(base.year) * 12 + i32::from(base.month) - 1 + plus;
    YearMonth::new(
        i16::try_from(total.div_euclid(12)).expect("年份没超范围"),
        i8::try_from(total.rem_euclid(12) + 1).expect("月份没超范围"),
    )
    .expect("年月有效")
}

/// 以元为单位的金额换成整数"分"（`6,000.00` → 600000），不用浮点。
fn cents(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

/// 示例库里的一个人：编号、工号、姓名。
#[derive(Clone)]
struct Person {
    id: EmployeeId,
    employee_no: String,
    name: String,
}

/// 示例库里的人（没作废的，按工号排好）；取前 `count` 个。
fn people(service: &HrService, count: usize) -> Vec<Person> {
    service
        .employees(&EmployeeFilter::default())
        .expect("员工的清单")
        .into_iter()
        .take(count)
        .map(|row| Person {
            id: row.id,
            employee_no: row.employee_no,
            name: row.name,
        })
        .collect()
}

/// 导入文件的一行（示例库里的一个人，自 `from` 起，没有备注）。
fn person_row(
    person: &Person,
    method: PayMethod,
    amount: i64,
    from: YearMonth,
) -> StandardsImportRow {
    StandardsImportRow {
        employee_no: person.employee_no.clone(),
        name: person.name.clone(),
        method,
        amount_cents: amount,
        effective_from: from,
        note: String::new(),
    }
}

/// 导入文件的一行，工号是编造的（示例库里没有）。
fn missing_row(employee_no: &str, from: YearMonth) -> StandardsImportRow {
    StandardsImportRow {
        employee_no: employee_no.to_string(),
        name: "测试乙".to_string(),
        method: PayMethod::Monthly,
        amount_cents: cents("3000.00"),
        effective_from: from,
        note: String::new(),
    }
}

/// 写一个编造的薪酬标准导入文件，返回它的位置。
fn workbook(file_name: &str, rows: &[StandardsImportRow]) -> PathBuf {
    let dir = temp_dir();
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let path = dir.join(file_name);
    write_standards_workbook(&path, rows).expect("写出导入文件");
    path
}

/// 经服务层登记一段薪酬标准（测试里事先造数据用），返回保存后的那一段。
fn add_segment(
    service: &HrService,
    employee: EmployeeId,
    method: PayMethod,
    from: YearMonth,
    to: Option<YearMonth>,
    amount: i64,
) -> SalaryStandard {
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: employee,
        method,
        effective_from: from,
        effective_to: to,
        amount_cents: amount,
        source: StandardSource::Manual,
        note: String::new(),
        voided: false,
    };
    service
        .save_salary_standard(&mut standard)
        .expect("保存薪酬标准");
    standard
}

/// 库里全部的段（含已作废的），按服务层给的顺序。
fn all_standards(service: &HrService) -> Vec<SalaryStandard> {
    service
        .salary_standards(None)
        .expect("薪酬标准的清单")
        .into_iter()
        .map(|row| row.standard)
        .collect()
}

/// 某个人没作废的、自 `from` 起的那一段（库里现在的样子）。
fn segment_from(
    service: &HrService,
    employee: EmployeeId,
    from: YearMonth,
) -> Option<SalaryStandard> {
    all_standards(service).into_iter().find(|segment| {
        !segment.voided && segment.employee_id == employee && segment.effective_from == from
    })
}

/// 操作日志里薪酬标准的导入记录。
fn import_audit(service: &HrService) -> Vec<hr_domain::model::AuditEntry> {
    service
        .audit_log(None, 100)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| {
            entry.action == codes::audit::IMPORT
                && entry.entity_type == codes::entity::SALARY_STANDARD
        })
        .collect()
}

/// 导入之前程序自动做的备份有几份。
fn before_import_backups(service: &HrService) -> usize {
    service
        .backups()
        .expect("备份清单")
        .into_iter()
        .filter(|backup| backup.name.starts_with(BEFORE_IMPORT))
        .count()
}

/// 薪酬标准页面此刻的清单。
fn page_rows(fixture: &Fixture, cx: &mut TestAppContext) -> Vec<SalaryStandardRow> {
    cx.update(|cx| fixture.page.read(cx).rows().to_vec())
}

/// 画一帧之后在窗口里做检查（按钮画没画出来、在不在窗口里、带名称的元素写的是什么）。
fn check(
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    check: impl FnOnce(&mut gpui_kit::Window),
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        check(window);
    });
}

/// 画一帧之后检查对话框还开不开着。
fn assert_dialog(window: AnyWindowHandle, cx: &mut TestAppContext, open: bool, what: &str) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.has_active_dialog(cx), open, "{what}");
    });
}

// ---------------------------------------------------------------------------
// 从页面上的按钮进入
// ---------------------------------------------------------------------------

/// 点薪酬标准页面右上角的"批量导入…"（界面分册 2.5）：窗口里出现向导的对话框，停在选文件这一步，页面还在底下。
/// 通道是外壳登记的那一条：带着文件走到底，页面的清单跟着更新；点"去操作日志看记录"，外壳真的切到操作日志。
#[gpui_kit::test]
fn the_import_button_opens_the_wizard(cx: &mut TestAppContext) {
    let fixture = open_wizard_by_button(cx);
    check(fixture.window, cx, |window| {
        for id in [
            "std-import-wizard",
            "std-import-body",
            "std-import-pick-step",
            "std-import-pick",
            "std-import-cancel",
        ] {
            assert!(window.find(id).visible(), "{id} 要画出来");
        }
        assert_eq!(
            window.find("std-import-next").disabled(),
            Some(true),
            "还没选文件，下一步是灰的"
        );
        assert_inside_window(window, &["std-import-pick", "std-import-cancel"]);
        // 向导叠在薪酬标准页面上面：页面自己的标题还在底下
        assert!(window.find("std-title").visible(), "页面还在向导底下");
    });
    assert_eq!(step(&fixture, cx), Step::Pick, "向导停在选文件这一步");

    // 带着一份文件走到底：新增一段
    let who = people(&fixture.service, 1).remove(0);
    let from = month_after(2);
    let amount = cents("123000.00");
    let standards_before = all_standards(&fixture.service).len();
    use_file(
        &fixture,
        workbook(
            "按钮进来的.xlsx",
            &[person_row(&who, PayMethod::Annual, amount, from)],
        ),
        cx,
    );
    click(fixture.window, "std-import-next", cx);
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Confirm);
    click(fixture.window, "std-import-confirm", cx);
    assert_eq!(step(&fixture, cx), Step::Done);
    assert_eq!(all_standards(&fixture.service).len(), standards_before + 1);
    assert_eq!(
        segment_from(&fixture.service, who.id, from).map(|segment| segment.amount_cents),
        Some(amount)
    );
    // 页面的清单跟着更新（向导写入之后碰了数据变更登记处）
    assert!(
        page_rows(&fixture, cx)
            .iter()
            .any(|row| row.standard.employee_id == who.id && row.standard.effective_from == from),
        "页面的清单里有导入的那一段"
    );

    // 去操作日志看记录：向导关掉，外壳切到操作日志——经的是外壳登记的通道
    click(fixture.window, "std-import-log", cx);
    assert_dialog(fixture.window, cx, false, "去操作日志时向导关掉");
    assert_eq!(
        cx.update(|cx| fixture.shell.read(cx).page()),
        Page::AuditLog
    );
}

/// 通道没接上时（单独构造这一页，不经外壳）点"批量导入…"：不打开向导、页面里不留向导、不崩，页面照常在。
/// 页面这时弹的那句说明是一条通知，无头测试里读不到（见文件开头）——"有说明"这一条只有代码为证。
#[gpui_kit::test]
fn without_a_bridge_the_import_button_opens_nothing(cx: &mut TestAppContext) {
    let (window, page) = open_page_alone(cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
        assert_eq!(window.find("std-import").disabled(), None, "按钮能点");
        window.click("std-import", cx);
    });
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "通道没接上时不打开向导");
        for id in ["std-title", "std-import", "std-add"] {
            assert!(window.find(id).visible(), "{id} 还画着，页面没坏");
        }
    });
    assert!(
        cx.update(|cx| page.read(cx).import_wizard().is_none()),
        "页面里没有留下向导"
    );
}

// ---------------------------------------------------------------------------
// 走完各步
// ---------------------------------------------------------------------------

/// 选文件、预览、确认写入、完成四步从头走到尾：每一步的按钮和说明都在，写入之后可以去操作日志看记录。
/// 这一行问题都没有，所以预览这一步没有表格、写得进去。
#[gpui_kit::test]
fn the_wizard_goes_through_every_step(cx: &mut TestAppContext) {
    let (fixture, _visual) = open_wizard(cx, false);
    let who = people(&fixture.service, 1).remove(0);
    let from = month_after(1);
    let amount = cents("120000.00");
    let file = workbook(
        "薪酬标准.xlsx",
        &[person_row(&who, PayMethod::Annual, amount, from)],
    );
    let standards_before = all_standards(&fixture.service).len();

    // 第一步：还没选文件，"下一步"是灰的，点了也留在原地；底部只有"取消"
    assert_eq!(step(&fixture, cx), Step::Pick);
    check(fixture.window, cx, |window| {
        for id in [
            "std-import-wizard",
            "std-import-body",
            "std-import-pick-area",
            "std-import-pick",
            "std-import-cancel",
        ] {
            assert!(window.find(id).visible(), "{id} 要画出来");
        }
        // 步骤条的四步都在（组件库只登记每一项，不登记步骤条自己的根节点）
        for ix in 0..4usize {
            let item = window.find(ElementId::from(("stepper-item", ix)));
            assert!(item.visible(), "步骤条第 {ix} 项要画出来：{item:?}");
        }
        assert!(window.try_find("std-import-prev").is_none());
        assert_eq!(
            window.find("std-import-next").disabled(),
            Some(true),
            "没选文件时下一步是灰的"
        );
        assert_inside_window(window, &["std-import-next", "std-import-cancel"]);
    });
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Pick, "没选文件点下一步留在原地");

    // 选了文件：后台读文件、核对；做完还停在选文件这一步，这一步什么都没写
    use_file(&fixture, file, cx);
    assert_eq!(step(&fixture, cx), Step::Pick);
    let preview = wizard_state(&fixture, cx, |wizard| wizard.preview().cloned()).expect("核对过");
    assert_eq!(
        (
            preview.to_insert,
            preview.to_update,
            preview.to_skip,
            preview.problems.len(),
            preview.has_errors
        ),
        (1, 0, 0, 0, false),
        "预览的四种计数"
    );
    assert_eq!(
        wizard_state(&fixture, cx, |wizard| wizard.file_name()),
        "薪酬标准.xlsx"
    );
    check(fixture.window, cx, |window| {
        assert_eq!(
            window.find("std-import-next").disabled(),
            None,
            "核对完之后下一步可以点"
        );
        assert!(window.try_find("std-import-busy").is_none());
        assert!(window.try_find("std-import-problem").is_none());
        assert_inside_window(window, &["std-import-pick", "std-import-next"]);
    });
    assert!(
        segment_from(&fixture.service, who.id, from).is_none(),
        "预览不写库"
    );

    // 第二步：预览。汇总行先写文件名和工作表名；一行问题都没有，写一句说明、没有表格
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Preview);
    check(fixture.window, cx, |window| {
        assert_eq!(
            label(window, "std-import-summary").as_deref(),
            Some(
                "文件 薪酬标准.xlsx · 工作表「薪酬标准」：新增 1 条 · 修改 0 条 · 跳过 0 条（和已有的一样） · 有问题 0 条"
            )
        );
        assert!(window.find("std-import-clean").visible());
        assert!(window.try_find("std-import-error-note").is_none());
        assert!(
            window
                .within("std-import-body")
                .find_all("table")
                .is_empty(),
            "一行问题都没有时这一步没有表格"
        );
        for id in ["std-import-prev", "std-import-repick"] {
            assert!(window.find(id).visible(), "{id} 要画出来");
        }
        assert_eq!(window.find("std-import-next").disabled(), None);
        assert!(window.try_find("std-import-cancel").is_none());
        assert_inside_window(
            window,
            &["std-import-prev", "std-import-repick", "std-import-next"],
        );
    });

    // 第三步：确认写入。写明将导入多少、先自动备份
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Confirm);
    check(fixture.window, cx, |window| {
        assert_eq!(
            label(window, "std-import-confirm-text").as_deref(),
            Some("将新增 1 条、修改 0 条，跳过 0 条。")
        );
        assert!(window.find("std-import-backup-note").visible());
        assert!(window.try_find("std-import-next").is_none());
        assert!(window.try_find("std-import-cancel").is_none());
        assert_eq!(window.find("std-import-confirm").disabled(), None);
        assert_inside_window(window, &["std-import-prev", "std-import-confirm"]);
    });
    // 有新增、没有修改：只多衔接的那一句
    assert_eq!(
        wizard_state(&fixture, cx, |wizard| wizard.impact_notes()),
        [
            "新增的一段接在这个人原来最后一段的后面时，原来的一段自动截止到新一段生效月份的上一个月。"
        ]
    );
    // 这次有东西要写：已封账月份的提醒画在确认这一步（橙色的一行），只是提醒、不拦——"开始写入"照常能点
    assert_eq!(
        wizard_state(&fixture, cx, |wizard| wizard.closed_month_note()),
        Some(CLOSED_MONTH_NOTE),
        "有写入就提醒已封账月份"
    );
    check(fixture.window, cx, |window| {
        assert!(
            window.find("std-import-closed-month-note").visible(),
            "已封账月份的提醒要画出来"
        );
        assert_inside_window(
            window,
            &["std-import-closed-month-note", "std-import-confirm"],
        );
    });

    // 点步骤条回到走过的第一步，再往前走：预览还在，不用重读
    click(fixture.window, ElementId::from(("trigger", 0usize)), cx);
    assert_eq!(step(&fixture, cx), Step::Pick, "步骤条能点回走过的步骤");
    assert!(wizard_state(&fixture, cx, |wizard| wizard
        .preview()
        .is_some()));
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Preview);
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Confirm);

    // 开始写入：后台做；做完停在完成这一步
    click(fixture.window, "std-import-confirm", cx);
    assert_eq!(step(&fixture, cx), Step::Done);
    let result = wizard_state(&fixture, cx, |wizard| wizard.result().cloned()).expect("写入的结果");
    assert_eq!((result.inserted, result.updated, result.skipped), (1, 0, 0));
    let backup_name = result
        .backup
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .expect("备份的文件名");
    assert!(
        backup_name.starts_with(BEFORE_IMPORT),
        "写入之前自动做的备份：{backup_name}"
    );
    assert!(result.backup.is_file(), "备份文件在");
    check(fixture.window, cx, |window| {
        assert_eq!(
            label(window, "std-import-done").as_deref(),
            Some("已导入：新增 1 条、修改 0 条、跳过 0 条。")
        );
        // 做完了也留着已封账月份的那一句提醒
        assert!(
            window.find("std-import-done-closed-note").visible(),
            "完成这一步带着已封账月份的提醒"
        );
        assert_inside_window(window, &["std-import-done-closed-note", "std-import-log"]);
        assert!(window.find("std-import-log").visible());
        assert!(window.find("dialog-close").visible());
        for id in [
            "std-import-prev",
            "std-import-next",
            "std-import-cancel",
            "std-import-confirm",
        ] {
            assert!(window.try_find(id).is_none(), "完成之后没有 {id}");
        }
        assert_inside_window(window, &["std-import-log", "dialog-close"]);
    });
    assert_eq!(
        wizard_state(&fixture, cx, |wizard| wizard.done_closed_month_note()),
        Some(CLOSED_MONTH_NOTE)
    );
    assert_eq!(all_standards(&fixture.service).len(), standards_before + 1);
    let stored = segment_from(&fixture.service, who.id, from).expect("写入的那一段");
    assert_eq!(stored.method, PayMethod::Annual);
    assert_eq!(stored.amount_cents, amount);
    assert_eq!(import_audit(&fixture.service).len(), 1, "导入记了一条日志");

    // 做完之后步骤条不再让人回去
    click(fixture.window, ElementId::from(("trigger", 0usize)), cx);
    assert_eq!(step(&fixture, cx), Step::Done, "做完之后回不去");

    // 去操作日志看记录：关掉向导，切到操作日志
    click(fixture.window, "std-import-log", cx);
    assert_dialog(fixture.window, cx, false, "去操作日志时向导关掉");
    assert_eq!(
        cx.update(|cx| fixture.shell.read(cx).page()),
        Page::AuditLog
    );
    assert_eq!(
        fixture.visits.borrow().as_slice(),
        [Page::AuditLog],
        "经跳转通道去的操作日志"
    );
}

// ---------------------------------------------------------------------------
// 有问题进不了确认
// ---------------------------------------------------------------------------

/// 有问题的行进不了确认：预览里只列出有问题的行、"下一步"是灰的、没有"开始写入"；什么都不写
/// （库、备份、日志都没动）。换一个没有问题的文件之后才能往下走；读不出来的文件停在选文件这一步并写明原因。
#[gpui_kit::test]
fn errors_block_the_confirm_step(cx: &mut TestAppContext) {
    let (fixture, _visual) = open_wizard(cx, false);
    let who = people(&fixture.service, 4);
    // 某人已经有挨着的两段：在中间插一段就重叠
    add_segment(
        &fixture.service,
        who[0].id,
        PayMethod::Annual,
        month_after(-12),
        Some(month_after(-7)),
        cents("100000.00"),
    );
    add_segment(
        &fixture.service,
        who[0].id,
        PayMethod::Monthly,
        month_after(-6),
        None,
        cents("6000.00"),
    );
    touch_hub(&fixture, cx);
    let standards_before = all_standards(&fixture.service);
    let backups_before = before_import_backups(&fixture.service);
    let audit_before = import_audit(&fixture.service).len();

    // 第 2 行能导入；第 3 行工号找不到；第 4 行金额是负数；第 5 行在中间插一段造成重叠
    let good_from = month_after(1);
    let overlapping_from = month_after(-9);
    let file = workbook(
        "有问题.xlsx",
        &[
            person_row(&who[1], PayMethod::Annual, cents("90000.00"), good_from),
            missing_row(MISSING_NO, good_from),
            person_row(&who[2], PayMethod::Monthly, -cents("50.00"), good_from),
            person_row(
                &who[0],
                PayMethod::Annual,
                cents("70000.00"),
                overlapping_from,
            ),
        ],
    );
    use_file(&fixture, file, cx);
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Preview);
    let preview = wizard_state(&fixture, cx, |wizard| wizard.preview().cloned()).expect("核对过");
    assert!(preview.has_errors);
    assert_eq!(
        (preview.to_insert, preview.to_update, preview.to_skip),
        (1, 0, 0)
    );
    let problems = &preview.problems;
    assert_eq!(problems.len(), 3, "三行有问题：{problems:?}");
    assert_eq!(
        problems
            .iter()
            .map(|(row_no, _)| *row_no)
            .collect::<Vec<_>>(),
        [3, 4, 5],
        "按 Excel 行号列出来"
    );
    check(fixture.window, cx, |window| {
        assert_eq!(
            label(window, "std-import-summary").as_deref(),
            Some(
                "文件 有问题.xlsx · 工作表「薪酬标准」：新增 1 条 · 修改 0 条 · 跳过 0 条（和已有的一样） · 有问题 3 条"
            )
        );
        assert!(
            window.find("std-import-error-note").visible(),
            "有一句红字说明这次不会写入"
        );
        assert!(window.try_find("std-import-clean").is_none());
        assert!(window.find("std-import-table").visible());
        assert!(window.find("std-import-problems").visible());
        // 预览表只列有问题的行：对话框里只有一张表，三行，和问题清单一样多
        let scoped = window.within("std-import-body");
        assert_eq!(scoped.find_all("table").len(), 1, "对话框里只有一张问题表");
        for row in 0..3usize {
            assert_eq!(
                scoped.find_all(ElementId::from(("row", row))).len(),
                1,
                "问题表第 {row} 行画出来了"
            );
        }
        assert!(
            scoped.find_all(ElementId::from(("row", 3usize))).is_empty(),
            "没问题的那一行不在表里"
        );
        assert_eq!(
            window.find("std-import-next").disabled(),
            Some(true),
            "有问题时下一步是灰的"
        );
        assert!(
            window.try_find("std-import-confirm").is_none(),
            "没有开始写入可点"
        );
        assert_inside_window(
            window,
            &["std-import-prev", "std-import-repick", "std-import-next"],
        );
    });
    assert_eq!(table_rows(&fixture, cx), 3, "问题表里的行数同问题清单");
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Preview, "有问题时进不了确认");
    // 也点不到后面的步骤
    click(fixture.window, ElementId::from(("trigger", 2usize)), cx);
    assert_eq!(step(&fixture, cx), Step::Preview);

    // 什么都不写：库、备份、日志都没动
    assert_eq!(
        all_standards(&fixture.service),
        standards_before,
        "有问题的行一行都不写"
    );
    assert_eq!(
        before_import_backups(&fixture.service),
        backups_before,
        "有错连备份也不做"
    );
    assert_eq!(import_audit(&fixture.service).len(), audit_before);

    // 换一个没有问题的文件：直接回到预览，可以往下走了
    let fixed = workbook(
        "改好了.xlsx",
        &[person_row(
            &who[1],
            PayMethod::Annual,
            cents("95000.00"),
            good_from,
        )],
    );
    use_file(&fixture, fixed, cx);
    assert_eq!(step(&fixture, cx), Step::Preview, "换了文件还停在预览");
    let preview =
        wizard_state(&fixture, cx, |wizard| wizard.preview().cloned()).expect("重新核对过");
    assert!(!preview.has_errors);
    assert_eq!(preview.to_insert, 1);
    assert_eq!(table_rows(&fixture, cx), 0, "没有问题时表里没有行");
    check(fixture.window, cx, |window| {
        assert_eq!(window.find("std-import-next").disabled(), None);
        assert!(window.find("std-import-clean").visible());
        assert!(
            window.try_find("std-import-table").is_none(),
            "没有问题时没有表格"
        );
        assert!(window.try_find("std-import-error-note").is_none());
    });
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Confirm);

    // 读不出来的文件：回到选文件这一步，原因写在画面里，"下一步"是灰的
    let broken = temp_dir().join("不是表格.xlsx");
    std::fs::create_dir_all(broken.parent().expect("有上级目录")).expect("建临时目录");
    std::fs::write(&broken, "这不是一个 Excel 文件").expect("写一个假文件");
    use_file(&fixture, broken, cx);
    assert_eq!(step(&fixture, cx), Step::Pick, "读不出来时回到选文件");
    let problem = wizard_state(&fixture, cx, |wizard| wizard.problem().map(str::to_string))
        .expect("写明原因");
    assert!(problem.starts_with("文件读不出来"), "{problem}");
    check(fixture.window, cx, |window| {
        assert!(window.find("std-import-problem").visible(), "原因画出来了");
        assert_eq!(
            window.find("std-import-next").disabled(),
            Some(true),
            "读不出来的文件不能往下走"
        );
        assert_inside_window(window, &["std-import-pick", "std-import-next"]);
    });
    assert_eq!(all_standards(&fixture.service), standards_before);
    assert_eq!(before_import_backups(&fixture.service), backups_before);
    assert_eq!(import_audit(&fixture.service).len(), audit_before);
}

/// 预览之后文件又被改过（带着问题的行保存了）：点"开始写入"时服务层重新校验，整批不写（备份也不做）；
/// 向导回到预览、把这一个文件重新核对一遍，这一回的问题行列出来，原因写在最上面。
#[gpui_kit::test]
fn a_file_changed_after_the_preview_is_rechecked_and_nothing_is_written(cx: &mut TestAppContext) {
    let (fixture, _visual) = open_wizard(cx, false);
    let who = people(&fixture.service, 1).remove(0);
    let from = month_after(1);
    let file = workbook(
        "后来改了.xlsx",
        &[person_row(&who, PayMethod::Annual, cents("91000.00"), from)],
    );
    let standards_before = all_standards(&fixture.service);
    let backups_before = before_import_backups(&fixture.service);
    let audit_before = import_audit(&fixture.service).len();

    use_file(&fixture, file.clone(), cx);
    click(fixture.window, "std-import-next", cx);
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Confirm);
    // 预览之后，文件在同一个位置被改掉了
    write_standards_workbook(&file, &[missing_row(MISSING_NO, from)]).expect("覆盖导入文件");

    click(fixture.window, "std-import-confirm", cx);
    assert_eq!(step(&fixture, cx), Step::Preview, "写入被拒之后回到预览");
    assert!(!wizard_state(&fixture, cx, |wizard| wizard.busy()));
    let problem = wizard_state(&fixture, cx, |wizard| wizard.problem().map(str::to_string))
        .expect("写明原因");
    assert!(
        problem.starts_with("导入没有完成，数据没有改动"),
        "{problem}"
    );
    let preview =
        wizard_state(&fixture, cx, |wizard| wizard.preview().cloned()).expect("重新核对过");
    assert!(preview.has_errors);
    assert_eq!(preview.problems.len(), 1, "改过的文件里那一行有问题");
    assert_eq!(table_rows(&fixture, cx), 1, "问题行摆出来了");
    check(fixture.window, cx, |window| {
        assert!(window.find("std-import-problem").visible(), "原因画出来了");
        assert!(window.find("std-import-error-note").visible());
        assert!(window.find("std-import-table").visible());
        assert_eq!(window.find("std-import-next").disabled(), Some(true));
        assert!(window.try_find("std-import-confirm").is_none());
        assert_inside_window(window, &["std-import-prev", "std-import-next"]);
    });
    assert_eq!(all_standards(&fixture.service), standards_before);
    assert_eq!(before_import_backups(&fixture.service), backups_before);
    assert_eq!(import_audit(&fixture.service).len(), audit_before);
}

/// 文件里每一行都和库里已有的一样（全部跳过）：确认和完成这两步都不提已封账月份——什么都没改，没有要补的差额；
/// 提醒只在真有新增或修改时才有。确认之后库里的段一条没变，备份和日志照常有（服务层对全跳过的导入也记一笔）。
#[gpui_kit::test]
fn a_file_that_changes_nothing_shows_no_closed_month_note(cx: &mut TestAppContext) {
    let (fixture, _visual) = open_wizard(cx, false);
    let who = people(&fixture.service, 1).remove(0);
    let from = month_after(-4);
    let amount = cents("77000.00");
    add_segment(
        &fixture.service,
        who.id,
        PayMethod::Annual,
        from,
        None,
        amount,
    );
    let standards_before = all_standards(&fixture.service);
    let backups_before = before_import_backups(&fixture.service);
    let audit_before = import_audit(&fixture.service).len();
    // 同一个人、同一段、同样的发法和金额：和已有的一样，跳过
    let file = workbook(
        "原样.xlsx",
        &[person_row(&who, PayMethod::Annual, amount, from)],
    );

    use_file(&fixture, file, cx);
    click(fixture.window, "std-import-next", cx);
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Confirm);
    let preview = wizard_state(&fixture, cx, |wizard| wizard.preview().cloned()).expect("核对过");
    assert_eq!(
        (preview.to_insert, preview.to_update, preview.to_skip),
        (0, 0, 1)
    );
    assert_eq!(
        wizard_state(&fixture, cx, |wizard| wizard.impact_notes()),
        Vec::<&str>::new(),
        "没有新增、没有修改：两句改动说明都不出现"
    );
    assert_eq!(
        wizard_state(&fixture, cx, |wizard| wizard.closed_month_note()),
        None,
        "全跳过时不提已封账月份"
    );
    check(fixture.window, cx, |window| {
        assert_eq!(
            label(window, "std-import-confirm-text").as_deref(),
            Some("将新增 0 条、修改 0 条，跳过 1 条。")
        );
        assert!(
            window.try_find("std-import-closed-month-note").is_none(),
            "全跳过时确认这一步没有已封账月份的提醒"
        );
        assert_eq!(window.find("std-import-confirm").disabled(), None);
        assert_inside_window(window, &["std-import-prev", "std-import-confirm"]);
    });

    click(fixture.window, "std-import-confirm", cx);
    assert_eq!(step(&fixture, cx), Step::Done);
    let result = wizard_state(&fixture, cx, |wizard| wizard.result().cloned()).expect("写入的结果");
    assert_eq!((result.inserted, result.updated, result.skipped), (0, 0, 1));
    assert_eq!(
        wizard_state(&fixture, cx, |wizard| wizard.done_closed_month_note()),
        None
    );
    check(fixture.window, cx, |window| {
        assert_eq!(
            label(window, "std-import-done").as_deref(),
            Some("已导入：新增 0 条、修改 0 条、跳过 1 条。")
        );
        assert!(
            window.try_find("std-import-done-closed-note").is_none(),
            "完成这一步也没有已封账月份的提醒"
        );
        assert!(window.find("std-import-log").visible());
        assert_inside_window(window, &["std-import-log", "dialog-close"]);
    });
    assert_eq!(all_standards(&fixture.service), standards_before);
    assert_eq!(before_import_backups(&fixture.service), backups_before + 1);
    assert_eq!(import_audit(&fixture.service).len(), audit_before + 1);
}

// ---------------------------------------------------------------------------
// 确认之后列表更新
// ---------------------------------------------------------------------------

/// 确认写入之后薪酬标准页面的清单跟着更新：新增的一段在列表里、修改的那一段换成新的金额、跳过的那一段没动；
/// 写入之前有自动备份，操作日志里有这次导入的记录（不写金额）。取消的向导什么都不写。
#[gpui_kit::test]
fn confirming_updates_the_list(cx: &mut TestAppContext) {
    let (fixture, _visual) = open_wizard(cx, false);
    let who = people(&fixture.service, 3);
    // 甲：自 M-6 起一直有效的年薪制一段（文件里改成另一个金额：修改）
    let from_update = month_after(-6);
    let old_amount = cents("100000.00");
    let new_amount = cents("108000.00");
    let old = add_segment(
        &fixture.service,
        who[0].id,
        PayMethod::Annual,
        from_update,
        None,
        old_amount,
    );
    // 乙：自 M-3 起的一段（文件里原样再来一遍：跳过）
    let from_same = month_after(-3);
    let same_amount = cents("6000.00");
    add_segment(
        &fixture.service,
        who[1].id,
        PayMethod::Monthly,
        from_same,
        None,
        same_amount,
    );
    touch_hub(&fixture, cx);
    let rows_before = page_rows(&fixture, cx);
    assert!(
        rows_before.iter().any(|row| row.standard.id == old.id),
        "事先登记的那一段在页面清单里"
    );
    assert!(
        rows_before
            .iter()
            .any(|row| row.standard.amount_cents == old_amount),
        "页面上现在是旧的金额"
    );
    // 丙：自下个月起的一段（新增）
    let from_new = month_after(1);
    let new_segment_amount = cents("88000.00");
    let file = workbook(
        "三种都有.xlsx",
        &[
            person_row(&who[0], PayMethod::Annual, new_amount, from_update),
            person_row(&who[1], PayMethod::Monthly, same_amount, from_same),
            person_row(&who[2], PayMethod::Annual, new_segment_amount, from_new),
        ],
    );
    let audit_before = import_audit(&fixture.service).len();
    let backups_before = before_import_backups(&fixture.service);

    use_file(&fixture, file, cx);
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Preview);
    let preview = wizard_state(&fixture, cx, |wizard| wizard.preview().cloned()).expect("核对过");
    assert_eq!(
        (
            preview.to_insert,
            preview.to_update,
            preview.to_skip,
            preview.problems.len()
        ),
        (1, 1, 1, 0),
        "新增、修改、跳过各一条，没有问题"
    );
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Confirm);
    check(fixture.window, cx, |window| {
        assert_eq!(
            label(window, "std-import-confirm-text").as_deref(),
            Some("将新增 1 条、修改 1 条，跳过 1 条。")
        );
        assert_inside_window(window, &["std-import-confirm", "std-import-prev"]);
    });
    // 有新增、有修改：各多一句说清改动什么；这句关于已封账月份的提醒不在其中，单独一行、橙色
    assert_eq!(
        wizard_state(&fixture, cx, |wizard| wizard.impact_notes()),
        [
            "新增的一段接在这个人原来最后一段的后面时，原来的一段自动截止到新一段生效月份的上一个月。",
            "修改是覆盖那一段的发法、金额和备注；要回到导入前的样子，用写入前自动做的那份备份恢复。",
        ]
    );
    // 有新增、有修改，就有这句提醒（示例库里有没有已封账的月份不影响：预览分不出来，固定给）
    assert_eq!(
        wizard_state(&fixture, cx, |wizard| wizard.closed_month_note()),
        Some(CLOSED_MONTH_NOTE)
    );
    check(fixture.window, cx, |window| {
        assert!(
            window.find("std-import-closed-month-note").visible(),
            "有新增、有修改时已封账月份的提醒画在确认这一步"
        );
        // 只是提醒、不拦：开始写入照常能点
        assert_eq!(window.find("std-import-confirm").disabled(), None);
        assert_inside_window(
            window,
            &["std-import-closed-month-note", "std-import-confirm"],
        );
    });
    // 写入之前页面的清单还是旧的
    let rows = page_rows(&fixture, cx);
    assert_eq!(rows.len(), rows_before.len());
    assert_eq!(
        rows.iter()
            .find(|row| row.standard.id == old.id)
            .map(|row| row.standard.amount_cents),
        Some(old_amount)
    );

    click(fixture.window, "std-import-confirm", cx);
    assert_eq!(step(&fixture, cx), Step::Done);
    let result = wizard_state(&fixture, cx, |wizard| wizard.result().cloned()).expect("写入的结果");
    assert_eq!((result.inserted, result.updated, result.skipped), (1, 1, 1));

    // 页面的清单更新了：多了一段，修改的那一段换成新的金额，跳过的那一段没动
    let rows = page_rows(&fixture, cx);
    assert_eq!(rows.len(), rows_before.len() + 1, "新增的一段在列表里");
    let updated = rows
        .iter()
        .find(|row| row.standard.id == old.id)
        .expect("修改的还是那一段");
    assert_eq!(updated.standard.amount_cents, new_amount);
    assert_eq!(updated.standard.effective_from, from_update);
    assert_eq!(updated.name, who[0].name);
    let added = rows
        .iter()
        .find(|row| {
            row.standard.employee_id == who[2].id && row.standard.effective_from == from_new
        })
        .expect("新增的那一段在列表里");
    assert_eq!(added.standard.amount_cents, new_segment_amount);
    assert_eq!(added.standard.effective_to, None);
    let skipped = segment_from(&fixture.service, who[1].id, from_same).expect("跳过的那一段还在");
    assert_eq!(skipped.amount_cents, same_amount);
    check(fixture.window, cx, |window| {
        assert_eq!(
            label(window, "std-import-done").as_deref(),
            Some("已导入：新增 1 条、修改 1 条、跳过 1 条。")
        );
        assert!(
            window.find("std-import-done-closed-note").visible(),
            "完成这一步带着已封账月份的提醒"
        );
        assert_inside_window(window, &["std-import-done-closed-note", "std-import-log"]);
    });
    assert_eq!(
        wizard_state(&fixture, cx, |wizard| wizard.done_closed_month_note()),
        Some(CLOSED_MONTH_NOTE)
    );

    // 写入之前自动做了备份；日志里有这次导入，摘要里不写金额
    assert_eq!(before_import_backups(&fixture.service), backups_before + 1);
    let audit = import_audit(&fixture.service);
    assert_eq!(audit.len(), audit_before + 1, "导入记了一条日志");
    let entry = audit
        .iter()
        .find(|entry| entry.entity_id == result.batch_id.to_string())
        .expect("按批次号找到这次导入的日志");
    assert!(
        entry
            .summary
            .contains("导入薪酬标准：新增 1 条、修改 1 条、跳过 1 条"),
        "日志的摘要：{}",
        entry.summary
    );
    for text in ["108000", "108,000", "88000", "88,000"] {
        assert!(
            !entry.summary.contains(text),
            "日志里不写金额：{}",
            entry.summary
        );
    }

    // 关掉向导（完成之后的"关闭"）：不跳转
    click(fixture.window, "dialog-close", cx);
    assert_dialog(fixture.window, cx, false, "关闭之后对话框没了");
    assert_eq!(fixture.visits.borrow().len(), 0, "关闭不跳转");

    // 取消的向导什么都不写：在同一个窗口里再开一个，选了文件就取消
    let standards_after = all_standards(&fixture.service);
    let second = open_dialog(
        fixture.window,
        &fixture.service,
        &fixture.shell,
        &fixture.visits,
        cx,
    );
    let other_from = month_after(2);
    let other = workbook(
        "取消.xlsx",
        &[person_row(
            &who[2],
            PayMethod::Monthly,
            cents("5000.00"),
            other_from,
        )],
    );
    let _unused = cx.update_window(fixture.window, |_, window, cx| {
        second.update(cx, |wizard, cx| wizard.use_file(other, window, cx));
    });
    settle(fixture.window, cx);
    click(fixture.window, "std-import-cancel", cx);
    assert_dialog(fixture.window, cx, false, "取消之后对话框关掉");
    assert_eq!(
        all_standards(&fixture.service),
        standards_after,
        "取消什么都不写"
    );
    assert!(segment_from(&fixture.service, who[2].id, other_from).is_none());
    assert_eq!(
        import_audit(&fixture.service).len(),
        audit_before + 1,
        "取消不记日志"
    );
    assert_eq!(
        before_import_backups(&fixture.service),
        backups_before + 1,
        "取消不做备份"
    );
}

// ---------------------------------------------------------------------------
// 预览表有高度
// ---------------------------------------------------------------------------

/// 预览步的问题表有真正的高度（不是只剩表头）、前几行画出来了；它和背后薪酬标准页面的那张表同时画着、
/// 各是各的；底部的按钮都在窗口里。
#[gpui_kit::test]
fn the_preview_table_gets_real_height(cx: &mut TestAppContext) {
    let (fixture, _visual) = open_wizard(cx, false);
    // 背后的页面也有表：对话框里的表要和它分得开
    let who = people(&fixture.service, 2);
    for person in &who {
        add_segment(
            &fixture.service,
            person.id,
            PayMethod::Annual,
            month_after(-12),
            None,
            cents("100000.00"),
        );
    }
    touch_hub(&fixture, cx);
    check(fixture.window, cx, |window| {
        assert_eq!(
            window.find_all("table").len(),
            1,
            "背后薪酬标准页面的一张表"
        );
    });

    // 文件里十几行全是工号找不到的：问题表有十几行
    let count = 12;
    let problem_rows: Vec<StandardsImportRow> = (0..count)
        .map(|ix| missing_row(&format!("{MISSING_NO}{ix:02}"), month_after(1)))
        .collect();
    let file = workbook("很多问题.xlsx", &problem_rows);
    use_file(&fixture, file, cx);
    click(fixture.window, "std-import-next", cx);
    assert_eq!(step(&fixture, cx), Step::Preview);
    assert_eq!(table_rows(&fixture, cx), count);

    for _ in 0..3 {
        let _unused = cx.update_window(fixture.window, |_, window, cx| window.render_frame(cx));
    }
    // 对话框整个在窗口里；内容区保持着定下来的高度（"窗口高度 − 180px"，界面分册 2.5），没有被对话框里
    // 的滚动容器压矮——压矮了表格就少几行，还会多出一条滚动条
    check(fixture.window, cx, |window| {
        let surface = window.find("surface").bounds();
        assert!(f32::from(surface.top()) >= 0. && f32::from(surface.bottom()) <= WINDOW_HEIGHT);
        assert!(f32::from(surface.left()) >= 0. && f32::from(surface.right()) <= WINDOW_WIDTH);
        let body = window.find("std-import-body").bounds();
        assert!(
            (f32::from(body.size.height) - (WINDOW_HEIGHT - 180.)).abs() < 0.5,
            "内容区的高度应是窗口高度减 180px：{body:?}"
        );
    });
    check(fixture.window, cx, |window| {
        // 两张表同时画着：页面的和对话框的
        let dialog_table = {
            let scoped = window.within("std-import-body");
            let tables = scoped.find_all("table");
            assert_eq!(tables.len(), 1, "对话框里只有问题表");
            let dialog_table = tables[0].clone();
            let height = f32::from(dialog_table.bounds().size.height);
            assert!(
                height >= MIN_PREVIEW_TABLE,
                "画出来的问题表只有 {height}px 高，问题行没有地方画"
            );
            let wrapper = scoped.find("std-import-table").bounds();
            assert!(
                f32::from(wrapper.size.height) >= MIN_PREVIEW_TABLE,
                "放表格的那一块只有 {wrapper:?}"
            );
            assert!(scoped.find("std-import-problems").visible());
            for row in 0..6usize {
                let found = scoped.find(ElementId::from(("row", row)));
                assert!(found.visible(), "问题表第 {row} 行没有画出来：{found:?}");
                assert!(
                    found.bounds().bottom() <= dialog_table.bounds().bottom(),
                    "第 {row} 行伸出了表格：{:?}",
                    found.bounds()
                );
            }
            for col in 0..2usize {
                assert!(
                    scoped.find(ElementId::from(("col-header", col))).visible(),
                    "第 {col} 列的表头没有画出来"
                );
            }
            // 汇总行在表格上面
            let summary = scoped.find("std-import-summary").bounds();
            assert!(summary.bottom() <= dialog_table.bounds().top());
            dialog_table
        };
        // 背后页面那张表也有高度（对话框没有把它挤没），和对话框里的表不是同一张
        let others: Vec<_> = window
            .find_all("table")
            .into_iter()
            .filter(|table| table.path() != dialog_table.path())
            .collect();
        assert_eq!(others.len(), 1, "页面自己的那张表");
        assert!(
            f32::from(others[0].bounds().size.height) >= MIN_TABLE_HEIGHT,
            "页面的表格只有 {:?} 高",
            others[0].bounds()
        );
        assert_eq!(
            window.find("std-import-next").disabled(),
            Some(true),
            "有问题时下一步是灰的"
        );
        assert_inside_window(
            window,
            &["std-import-prev", "std-import-repick", "std-import-next"],
        );
    });
}

// ---------------------------------------------------------------------------
// 无障碍叠画（AGENTS.md 第 10 节"无障碍激活才建树"；界面分册 6.1）
// ---------------------------------------------------------------------------

/// 模拟读屏软件接入之后，把向导的四步逐个叠在薪酬标准页面上画。预览这一步带问题表：页面一张表、
/// 对话框一张表，表格根节点的编号是组件库写死的，两层一起画才看得出会不会撞。有重复编号时引擎里当场 panic。
#[gpui_kit::test]
fn the_wizard_stacks_on_the_page_with_unique_accessibility_ids(cx: &mut TestAppContext) {
    let (fixture, visual) = open_wizard(cx, true);
    let _visual = visual.expect("模拟读屏接入");

    // 页面有段可列：背后有一张表
    let who = people(&fixture.service, 2);
    for person in &who {
        add_segment(
            &fixture.service,
            person.id,
            PayMethod::Annual,
            month_after(-12),
            None,
            cents("100000.00"),
        );
    }
    touch_hub(&fixture, cx);
    draw(fixture.window, cx);

    // 第一步：空着的、正在读文件的、读完的
    draw(fixture.window, cx);
    let file = workbook(
        "叠画.xlsx",
        &[
            person_row(
                &who[0],
                PayMethod::Annual,
                cents("96000.00"),
                month_after(1),
            ),
            missing_row(MISSING_NO, month_after(1)),
        ],
    );
    let _unused = cx.update_window(fixture.window, |_, window, cx| {
        fixture
            .wizard
            .update(cx, |wizard, cx| wizard.use_file(file, window, cx));
    });
    draw(fixture.window, cx);
    settle(fixture.window, cx);
    draw(fixture.window, cx);

    // 第二步：带问题表的预览
    click(fixture.window, "std-import-next", cx);
    draw(fixture.window, cx);

    // 读不出来的文件：第一步带着出错说明
    let broken = temp_dir().join("不是表格.xlsx");
    std::fs::create_dir_all(broken.parent().expect("有上级目录")).expect("建临时目录");
    std::fs::write(&broken, "这不是一个 Excel 文件").expect("写一个假文件");
    use_file(&fixture, broken, cx);
    draw(fixture.window, cx);

    // 没有问题的文件：预览（没有表格）、确认、完成
    let good = workbook(
        "叠画改好.xlsx",
        &[person_row(
            &who[1],
            PayMethod::Monthly,
            cents("5200.00"),
            month_after(1),
        )],
    );
    use_file(&fixture, good, cx);
    draw(fixture.window, cx);
    click(fixture.window, "std-import-next", cx);
    draw(fixture.window, cx);
    click(fixture.window, "std-import-next", cx);
    draw(fixture.window, cx);
    click(fixture.window, "std-import-confirm", cx);
    draw(fixture.window, cx);
    click(fixture.window, "dialog-close", cx);
    draw(fixture.window, cx);
}
