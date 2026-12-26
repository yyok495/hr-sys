//! WP27 的验收：薪酬标准页面（`hr_ui::pages::pay::standards`，界面分册 2.2、6.2）。
//!
//! 每个用例在自己的临时目录里建一个**空库**（`common::empty_service`）：示例库自带每个示例员工的
//! 一段标准（WP39），"全部人员"的清单、汇总和行数都会把它们数进去，所以从零数据开始、场景要的人
//! 由用例现登记（`people`）。要事先有的段经服务层的公开方法写进去，页面上的新增、修改、作废从界面上走。
//! 金额全部是编造的；月份、人数、行号都不写死，一律按"本月"往前往后推、按编号找行。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，所以"触发"和"断言"分成两次
//! 窗口操作；程序往输入框里填值不发事件，表单自己的 `fill` / `select_employee` 会顺手清掉上一次的提示。

#![cfg(windows)]

mod common;

use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, TestAppContext, VisualTestContext};
use hr_app::pay::standards::{FIELD_AMOUNT, FIELD_EFFECTIVE_TO, TRACEBACK_HINT};
use hr_app::{EmployeeFilter, EmployeeId, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    PayMethod, PayMonth, SalaryStandard, SalaryStandardId, StandardSource, TaxPeriod,
};
use hr_domain::pay_rule;
use hr_ui::pages::pay::standards::SalaryStandardsPage;
use hr_ui::pages::pay::standards::view::{FIELD_FROM, SegmentState};
use hr_ui::{AppShell, Page};

use common::open_shell_with;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_standards_";

/// 表头 36px 加两行 44px：表格至少要有这么高才算给数据行留了地方。
const MIN_TABLE_HEIGHT: f32 = 36. + 2. * 44.;

/// 无头窗口的高度。
const WINDOW_HEIGHT: f32 = 768.;

/// 字段编号（界面测试往表单里填时用）。
const EMPLOYEE: &str = "employee";

/// 薪酬标准页面的实体（测试里到处要传它）。
type Standards = gpui_kit::Entity<SalaryStandardsPage>;

/// 打开外壳切到薪酬标准页。服务的句柄从外壳上拿（和外壳用的是同一个服务）。
///
/// 用的是**空库**（`common::empty_service`）：示例库自带每个示例员工的一段标准（WP39），
/// 页面上"全部人员"的清单、汇总和行数都会把那些段数进去，用例从"零数据"开始的断言就对不上了；
/// 场景要的人由各用例经 [`people`] 现登记（登记之后 `touch_hub` 让页面重新取数）。
fn open_standards(
    cx: &mut TestAppContext,
) -> (
    AnyWindowHandle,
    Arc<HrService>,
    gpui_kit::Entity<AppShell>,
    Standards,
) {
    let service = common::empty_service(PREFIX);
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = cx.update(|cx| {
        let shell = shell.read(cx);
        shell.pages().salary_standards.clone()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::SalaryStandards, cx));
        window.render_frame(cx);
    });
    (window, service, shell, page)
}

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn state<T>(
    page: &Standards,
    cx: &mut TestAppContext,
    get: impl FnOnce(&SalaryStandardsPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 把后台的事跑完，再画三帧（表格、横幅跟着新数据重画）。
fn settle(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.executor().run_until_parked();
    for _ in 0..3 {
        frame(window, cx);
    }
}

/// 点页面或对话框上的一个按钮。
fn click(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.click(id, cx));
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

// ---------------------------------------------------------------------------
// 造数据
// ---------------------------------------------------------------------------

/// 本月（系统日期所在的月）。
fn this_month() -> YearMonth {
    PayMonth::of(hr_domain::clock::today()).0
}

/// `YYYY-MM`。
fn month_text(month: YearMonth) -> String {
    month.display()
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

/// 登记几个在岗的新员工作为场景里的人：示例库的示例员工都有一段薪酬标准（WP39），
/// "还没有标准的人"要现登记（工号、姓名、身份证号都是编造的，身份证号用不存在的地址码）。
/// 序号在一个进程里递增，同一个测试里多次调用也不会重号。
fn people(service: &HrService, count: usize) -> Vec<EmployeeId> {
    const NAMES: [&str; 5] = ["测试编丙", "测试编丁", "测试编戊", "测试编己", "测试编庚"];
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    // 空库里连单位和部门都没有（页面从零数据开始），先建一套
    if service.departments().expect("部门的清单").is_empty() {
        let mut unit = hr_domain::model::Unit {
            id: hr_domain::model::UnitId(0),
            code: "TQY".to_string(),
            name: "测试编制单位".to_string(),
            short_name: "测试编制".to_string(),
            sort_order: 0,
            status: hr_domain::model::ItemStatus::Active,
        };
        service.save_unit(&mut unit).expect("建单位");
        let mut department = hr_domain::model::Department {
            id: hr_domain::model::DepartmentId(0),
            unit_id: unit.id,
            parent_id: None,
            code: "TCAI".to_string(),
            name: "测试编制部".to_string(),
            sort_order: 0,
            status: hr_domain::model::ItemStatus::Active,
        };
        service.save_department(&mut department).expect("建部门");
    }
    let department = service
        .departments()
        .expect("部门的清单")
        .into_iter()
        .next()
        .expect("刚建好的部门")
        .id;
    let category = service
        .dict_options(codes::dict::PERSON_CATEGORY)
        .expect("人员类别的取值")
        .into_iter()
        .next()
        .expect("字典里至少有一个启用的人员类别")
        .0;
    (0..count)
        .map(|_| {
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut employee = hr_domain::model::Employee::new(hr_domain::model::EmployeeInput {
                employee_no: format!("E2099{:04}", n + 1),
                name: NAMES[(n as usize) % NAMES.len()].to_string(),
                id_number: hr_app::sample::sample_id_number("1990-01-01", "male", 21 + n * 2),
                company_entry_date: Some(
                    hr_domain::dates::parse_day("2020-01-06", "date").expect("日期有效"),
                ),
                first_entry_date: Some(
                    hr_domain::dates::parse_day("2020-01-06", "date").expect("日期有效"),
                ),
                department_id: Some(department),
                category_code: Some(category.clone()),
                employment_status: codes::status::ON_DUTY.to_string(),
                address: "某市某区示例路 2099 号".to_string(),
                emergency_contact_name: "李某某".to_string(),
                emergency_contact_relationship: Some("spouse".to_string()),
                emergency_contact_phone: format!("139{:08}", n + 1),
                ..hr_domain::model::EmployeeInput::default()
            });
            service.save_employee(&mut employee).expect("登记员工");
            employee.id
        })
        .collect()
}

/// 一个人的姓名（示例库里的）。
fn name_of(service: &HrService, employee: EmployeeId) -> String {
    service
        .employees(&EmployeeFilter {
            include_voided: true,
            ..EmployeeFilter::default()
        })
        .expect("员工的清单")
        .into_iter()
        .find(|row| row.id == employee)
        .expect("这个人在档案里")
        .name
}

/// 经服务层登记一段薪酬标准（测试里事先造数据用），返回保存后的那一段。金额是编造的。
fn add_segment(
    service: &HrService,
    employee: EmployeeId,
    method: PayMethod,
    from: YearMonth,
    to: Option<YearMonth>,
    amount: &str,
) -> SalaryStandard {
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: employee,
        method,
        effective_from: from,
        effective_to: to,
        amount_cents: parse_cents(amount)
            .expect("金额写法有效")
            .expect("不是空金额"),
        source: StandardSource::Manual,
        note: String::new(),
        voided: false,
    };
    service
        .save_salary_standard(&mut standard)
        .expect("保存薪酬标准");
    standard
}

/// 某个人现在的各段（含已作废的），服务层给的顺序。
fn segments_of(service: &HrService, employee: EmployeeId) -> Vec<SalaryStandard> {
    service
        .salary_standards(Some(employee))
        .expect("这个人的薪酬标准")
        .into_iter()
        .map(|row| row.standard)
        .collect()
}

/// 某个人没作废的各段里，自 `from` 起的那一段。
fn segment_from(segments: &[SalaryStandard], from: YearMonth) -> &SalaryStandard {
    segments
        .iter()
        .find(|segment| !segment.voided && segment.effective_from == from)
        .unwrap_or_else(|| {
            panic!(
                "没有自 {} 起的那一段：{:?}",
                from.display(),
                segments
                    .iter()
                    .map(|segment| format!(
                        "{}..{}",
                        segment.effective_from.display(),
                        segment
                            .effective_to
                            .map_or_else(|| "一直有效".to_string(), |month| month.display())
                    ))
                    .collect::<Vec<_>>()
            )
        })
}

/// 操作日志里和薪酬标准有关的那几条。
fn standard_audit(service: &HrService) -> Vec<hr_domain::model::AuditEntry> {
    service
        .audit_log(None, 100)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| entry.entity_type == codes::entity::SALARY_STANDARD)
        .collect()
}

// ---------------------------------------------------------------------------
// 从页面上操作
// ---------------------------------------------------------------------------

/// 往此刻打开的新增 / 修改对话框里填一项：`employee` 有值就先选这个人，`field` 非空就填那一栏。
fn fill(
    window: AnyWindowHandle,
    page: &Standards,
    employee: Option<EmployeeId>,
    field: &'static str,
    value: &str,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).form().expect("对话框开着").clone();
        form.update(cx, |form, cx| {
            if let Some(employee) = employee {
                form.select_employee(employee, window, cx);
            }
            if !field.is_empty() {
                form.fill(field, value, window, cx);
            }
        });
    });
}

/// 一次把对话框要填的几项都填上。"往输入框里打字"和"点保存"要分成两次窗口操作，所以这里不点保存。
fn fill_all(
    window: AnyWindowHandle,
    page: &Standards,
    items: &[(Option<EmployeeId>, &'static str, &str)],
    cx: &mut TestAppContext,
) {
    for (employee, field, value) in items {
        fill(window, page, *employee, field, value, cx);
    }
    settle(window, cx);
}

/// 此刻对话框里某个字段的问题说明。
fn problem_of(page: &Standards, field: &'static str, cx: &mut TestAppContext) -> Option<String> {
    state(page, cx, |page, cx| {
        page.form().expect("对话框开着").read(cx).problem_of(field)
    })
}

/// 此刻写在对话框最下面的那条问题。
fn general_problem(page: &Standards, cx: &mut TestAppContext) -> Option<String> {
    state(page, cx, |page, cx| {
        page.form()
            .expect("对话框开着")
            .read(cx)
            .general_problem()
            .map(str::to_string)
    })
}

/// 此刻对话框是不是"日期段冲突"（两个月份栏描红）的状态。
fn dates_conflict(page: &Standards, cx: &mut TestAppContext) -> bool {
    state(page, cx, |page, cx| {
        page.form().expect("对话框开着").read(cx).dates_conflict()
    })
}

/// 此刻表单最下面"原来的一段自动截止到 ×× 月"的说明。
fn cutoff_hint(page: &Standards, cx: &mut TestAppContext) -> Option<String> {
    state(page, cx, |page, cx| {
        page.form().expect("对话框开着").read(cx).cutoff_hint(cx)
    })
}

/// 此刻选中的那一段的编号。
fn selected_id(page: &Standards, cx: &mut TestAppContext) -> Option<SalaryStandardId> {
    state(page, cx, |page, _| {
        page.selected_row().map(|row| row.standard.id)
    })
}

/// 点"新增…"，打开对话框。
fn open_add(window: AnyWindowHandle, cx: &mut TestAppContext) {
    click(window, "std-add", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "新增在对话框里");
    });
}

/// 点对话框里的"保存"，回来之后对话框还开着（有就地提示）。
fn save_and_stay(window: AnyWindowHandle, cx: &mut TestAppContext) {
    click(window, "std-save", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "有问题时对话框不关");
    });
}

/// 点对话框里的"保存"，回来之后对话框已经关掉。
fn save_and_close(window: AnyWindowHandle, page: &Standards, cx: &mut TestAppContext) {
    click(window, "std-save", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !window.has_active_dialog(cx),
            "保存成功之后对话框关掉：{:?}",
            page.read(cx)
                .form()
                .and_then(|form| form.read(cx).general_problem().map(str::to_string))
        );
    });
    assert!(state(page, cx, |page, _| page.form().is_none()));
}

/// 出错说明要真的画出来、紧挨着画在控件下面（只查表单内部的状态发现不了"记下了却没画出来"）。
fn assert_problem_under(
    window: &gpui_kit::Window,
    problem: &'static str,
    control: &'static str,
    what: &str,
) {
    assert_problem_below(window, problem, control, 16., what);
}

/// 同 [`assert_problem_under`]，允许说明和控件之间隔着几行（金额栏下面还有一句说明和一条核对提醒）。
fn assert_problem_below(
    window: &gpui_kit::Window,
    problem: &'static str,
    control: &'static str,
    max_gap: f32,
    what: &str,
) {
    let line = window.find(problem).bounds();
    let target = window.find(control).bounds();
    assert!(
        line.top() >= target.bottom() && line.top() - target.bottom() <= gpui_kit::px(max_gap),
        "{what}：出错说明应画在控件下面：控件 {target:?}，说明 {line:?}"
    );
    assert!(
        line.left() >= target.left() - gpui_kit::px(1.)
            && line.left() - target.left() <= gpui_kit::px(4.),
        "{what}：出错说明应和控件左缘对齐：控件 {target:?}，说明 {line:?}"
    );
}

/// 关掉此刻打开着的对话框（取消）。
fn cancel_dialog(window: AnyWindowHandle, cx: &mut TestAppContext) {
    click(window, "dialog-cancel", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "取消之后对话框关掉");
    });
}

/// 在表里点第 `row` 行。
fn click_row(window: AnyWindowHandle, row: usize, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(ElementId::from(("row", row)), cx);
    });
    settle(window, cx);
}

// ---------------------------------------------------------------------------
// 列表、新增、修改
// ---------------------------------------------------------------------------

/// 还没有一段薪酬标准：卡片中间是空状态和引导，没有表格和底部操作行；页头、汇总、筛选行、右上的两个按钮都在。
#[gpui_kit::test]
fn an_empty_list_shows_the_empty_state_and_the_entries(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_standards(cx);
    assert!(
        service
            .salary_standards(None)
            .expect("薪酬标准的清单")
            .is_empty(),
        "示例库里现在没有薪酬标准"
    );
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.subtitle()),
        "每人自某月起按哪一种发法、金额多少；一个人可以有多段，新的一段接在后面时，原来的一段自动截止到上个月。"
    );
    assert_eq!(
        state(&page, cx, |page, _| page.summary_text()),
        "共 0 人有现行标准 · 年薪制 0 人 · 固定月金额 0 人"
    );
    assert_eq!(
        state(&page, cx, |page, cx| page.person_pick_label(cx)),
        "全部人员"
    );
    assert!(state(&page, cx, |page, _| page.load_error().map(str::to_string)).is_none());
    let _unused = cx.update_window(window, |_, window, _| {
        for id in [
            "std-title",
            "std-subtitle",
            "std-summary",
            "std-empty",
            "std-person",
            "std-method",
        ] {
            assert!(window.find(id).visible(), "{id} 要画出来");
        }
        for id in ["std-add", "std-import"] {
            let button = window.find(id);
            assert!(button.visible(), "{id} 要画出来：{button:?}");
            assert_ne!(button.disabled(), Some(true), "{id} 要能点");
        }
        assert!(
            window.try_find("std-footer").is_none(),
            "没有可列的段时不画底部操作行"
        );
        assert!(window.try_find("std-banner-traceback").is_none());
        assert!(window.find_all("table").is_empty(), "空状态没有表格");
    });
}

/// 新增一段：保存前表单最下面就写明"原来的一段自动截止到 ×× 月"；保存后列表更新，原来的一段截止到新一段的
/// 上一个月，新的一段是"未生效"。修改一段：人员一栏只读，改了金额保存后列表跟着变。日志不写金额。
#[gpui_kit::test]
fn adding_a_segment_updates_the_list_and_cuts_off_the_old_one(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_standards(cx);
    let people = people(&service, 3);
    let (first, second, third) = (people[0], people[1], people[2]);
    let first_name = name_of(&service, first);
    // 事先：两个人各有一段一直有效的标准
    let old_first = add_segment(
        &service,
        first,
        PayMethod::Annual,
        month_after(-24),
        None,
        "150000.00",
    );
    add_segment(
        &service,
        second,
        PayMethod::Monthly,
        month_after(-30),
        None,
        "3000.00",
    );
    touch_hub(&shell, cx);
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.rows().len()),
        2,
        "两段各一行"
    );
    assert_eq!(
        state(&page, cx, |page, _| page.summary_text()),
        "共 2 人有现行标准 · 年薪制 1 人 · 固定月金额 1 人"
    );
    for ix in 0..2 {
        assert_eq!(
            state(&page, cx, |page, _| page.row_state(ix)),
            Some(SegmentState::Current)
        );
    }
    let first_row =
        state(&page, cx, |page, _| page.row_of(old_first.id)).expect("原来那一段在表里");
    assert_eq!(first_row, 0, "按工号排，工号最小的那个人在最上面");

    // 点"新增…"：人员停在"请选择"，别的都空着，默认年薪制
    open_add(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).form().expect("新增对话框").clone();
        let form = form.read(cx);
        assert!(form.is_new());
        assert_eq!(form.selected_employee(cx), None, "新增时人员停在请选择");
        assert_eq!(form.amount_text(cx), "");
        assert_eq!(form.method_code(cx), PayMethod::Annual);
        assert_eq!(
            form.cutoff_hint(cx),
            None,
            "还没选人、没填月份，没有截止的说明"
        );
        for id in [
            "std-employee",
            "std-method-field",
            "std-amount",
            "std-amount-hint",
            "std-from",
            "std-to",
            "std-save",
            "dialog-cancel",
        ] {
            assert!(window.find(id).visible(), "{id} 要画出来");
        }
        assert!(window.try_find("std-cutoff-hint").is_none());
        // 对话框里的按钮在窗口里够得着
        let save = window.find("std-save").bounds();
        assert!(
            f32::from(save.bottom()) <= WINDOW_HEIGHT,
            "保存按钮伸出了窗口：{save:?}"
        );
    });

    // 什么都不填就点"保存"：三项就地提示，对话框不关，什么都没写
    save_and_stay(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_problem_under(window, "std-employee-problem", "std-employee", "人员");
        assert_problem_below(window, "std-amount-problem", "std-amount", 96., "金额");
        assert_problem_under(window, "std-from-problem", "std-from", "生效月份");
    });
    assert_eq!(
        problem_of(&page, EMPLOYEE, cx).as_deref(),
        Some("请选择人员")
    );
    assert_eq!(
        problem_of(&page, FIELD_AMOUNT, cx).as_deref(),
        Some("请填写年度薪酬")
    );
    assert_eq!(
        problem_of(&page, FIELD_FROM, cx).as_deref(),
        Some("请填写生效月份")
    );
    assert_eq!(
        service.salary_standards(None).expect("清单").len(),
        2,
        "没写进去"
    );

    // 选人、填金额、自下个月起。表单最下面写明原来的一段会截止到本月
    let next = month_after(1);
    fill_all(
        window,
        &page,
        &[
            (Some(first), "", ""),
            (None, FIELD_AMOUNT, "180000.00"),
            (None, FIELD_FROM, &month_text(next)),
            (None, "note", "测试：编造的调薪"),
        ],
        cx,
    );
    assert_eq!(
        cutoff_hint(&page, cx),
        Some(format!(
            "保存后，{first_name}原来那一段（自 {} 起）自动截止到 {}。",
            month_after(-24).display(),
            this_month().display()
        ))
    );
    assert_eq!(
        problem_of(&page, FIELD_AMOUNT, cx),
        None,
        "内容一改，上一次的提示清掉"
    );
    assert_eq!(problem_of(&page, EMPLOYEE, cx), None);
    assert_eq!(problem_of(&page, FIELD_FROM, cx), None);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("std-cutoff-hint").visible(),
            "截止的说明画在表单最下面"
        );
        assert!(
            window.try_find("std-amount-problem").is_none(),
            "改对了之后出错说明不再画"
        );
    });

    save_and_close(window, &page, cx);
    // 服务层：原来的一段截止到本月，新的一段自下月起一直有效，带着备注
    let segments = segments_of(&service, first);
    assert_eq!(segments.len(), 2);
    assert_eq!(
        segment_from(&segments, month_after(-24)).effective_to,
        Some(this_month()),
        "原来的一段截止到新一段的上一个月"
    );
    let added = segment_from(&segments, next);
    assert_eq!(added.effective_to, None);
    assert_eq!(added.amount_cents, 18_000_000);
    assert_eq!(added.note, "测试：编造的调薪");
    assert_eq!(
        added.source,
        StandardSource::Manual,
        "页面上登记的记成手工登记"
    );
    // 列表：三行；这个人的两段挨着、新的在前（未生效），原来的一段到本月为止仍是现行；另一个人往后排
    assert_eq!(
        state(&page, cx, |page, _| page.shown().len()),
        3,
        "新增一段后列表更新"
    );
    assert_eq!(
        state(&page, cx, |page, _| page.row_of(added.id)),
        Some(first_row)
    );
    assert_eq!(
        state(&page, cx, |page, _| page.row_of(old_first.id)),
        Some(first_row + 1)
    );
    assert_eq!(
        state(&page, cx, |page, _| page.row_state(first_row)),
        Some(SegmentState::Upcoming)
    );
    assert_eq!(
        state(&page, cx, |page, _| page.row_state(first_row + 1)),
        Some(SegmentState::Current)
    );
    assert_eq!(
        state(&page, cx, |page, _| page.row_state(first_row + 2)),
        Some(SegmentState::Current)
    );
    assert_eq!(
        selected_id(&page, cx),
        Some(added.id),
        "保存之后接着选中刚保存的那一段"
    );
    assert_eq!(
        state(&page, cx, |page, _| page.summary_text()),
        "共 2 人有现行标准 · 年薪制 1 人 · 固定月金额 1 人",
        "汇总按今天所在月份有现行标准的人数算"
    );
    // 没有已封账的月份，没有追溯提示
    assert!(state(&page, cx, |page, _| page.traceback().is_empty()));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("std-banner-traceback").is_none());
        assert_eq!(
            window.find(ElementId::from(("row", first_row))).selected(),
            Some(true),
            "表里选中的是新保存的那一行"
        );
    });
    // 日志：登记了一条，写明原来的一段截止到哪个月，不写金额
    let audits = standard_audit(&service);
    let entry = audits
        .iter()
        .find(|entry| {
            entry.action == codes::audit::REGISTER && entry.summary.contains("原来的一段截止到")
        })
        .expect("登记的日志里写明衔接");
    assert!(
        !entry.summary.contains("180000") && !entry.summary.contains("150000"),
        "日志不写金额：{}",
        entry.summary
    );

    // 修改：人员一栏只读，带原来的值，没有截止的说明
    click(window, "std-edit", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert_eq!(
            window.find("std-employee").disabled(),
            Some(true),
            "修改时人员不可改"
        );
        let form = page.read(cx).form().expect("修改对话框").clone();
        let form = form.read(cx);
        assert!(!form.is_new());
        assert_eq!(form.selected_employee(cx), Some(first));
        assert_eq!(form.amount_text(cx), "180000.00", "带原来的金额");
        assert_eq!(form.method_code(cx), PayMethod::Annual);
        assert_eq!(form.cutoff_hint(cx), None, "修改时没有截止的说明");
        assert!(window.try_find("std-cutoff-hint").is_none());
    });
    cancel_dialog(window, cx);
    assert_eq!(
        selected_id(&page, cx),
        Some(added.id),
        "取消修改后选中的还是这一段"
    );

    // 真的改：金额、发法、备注
    click(window, "std-edit", cx);
    fill_all(
        window,
        &page,
        &[
            (None, FIELD_AMOUNT, "200000.00"),
            (None, "method", PayMethod::Monthly.as_str()),
            (None, "note", "测试：改过备注"),
        ],
        cx,
    );
    save_and_close(window, &page, cx);
    let segments = segments_of(&service, first);
    assert_eq!(segments.len(), 2, "修改不多出一段");
    let edited = segments
        .iter()
        .find(|segment| segment.id == added.id)
        .expect("那一段还在");
    assert_eq!(edited.amount_cents, 20_000_000);
    assert_eq!(edited.method, PayMethod::Monthly);
    assert_eq!(edited.note, "测试：改过备注");
    assert_eq!(edited.effective_from, next, "月份没动");
    let shown = state(&page, cx, |page, _| page.shown().to_vec());
    assert_eq!(shown.len(), 3);
    assert_eq!(
        shown[first_row].standard.method,
        PayMethod::Monthly,
        "列表里这一行跟着变"
    );
    assert!(
        standard_audit(&service)
            .iter()
            .any(|entry| entry.action == codes::audit::MODIFY)
    );
    assert!(
        segments_of(&service, third).is_empty(),
        "没动过的人一直没有标准"
    );
}

// ---------------------------------------------------------------------------
// 就地提示
// ---------------------------------------------------------------------------

/// 填错的内容就地提示（红框加原因），不弹窗、不写库：金额不是数、是负数，月份认不出，截止早于生效；
/// 和这个人别的段时间上重叠时服务层的话写在表单下面、两个月份栏描红；两头日期填对后在中间插一段能保存。
#[gpui_kit::test]
fn overlapping_dates_are_reported_in_place(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_standards(cx);
    let first = people(&service, 1)[0];
    // 事先：前后两段，中间空着一年
    add_segment(
        &service,
        first,
        PayMethod::Annual,
        month_after(-24),
        Some(month_after(-13)),
        "120000.00",
    );
    add_segment(
        &service,
        first,
        PayMethod::Annual,
        month_after(-6),
        None,
        "150000.00",
    );
    touch_hub(&shell, cx);
    settle(window, cx);
    let before = segments_of(&service, first);
    assert_eq!(before.len(), 2);

    // 金额不是数、月份认不出
    open_add(window, cx);
    let bad_month = format!("{}-13", i32::from(this_month().year) + 1);
    fill_all(
        window,
        &page,
        &[
            (Some(first), FIELD_AMOUNT, "abc"),
            (None, FIELD_FROM, &bad_month),
        ],
        cx,
    );
    save_and_stay(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_problem_below(window, "std-amount-problem", "std-amount", 96., "金额");
        assert_problem_under(window, "std-from-problem", "std-from", "生效月份");
    });
    let amount_problem = problem_of(&page, FIELD_AMOUNT, cx).expect("金额的问题");
    assert!(amount_problem.contains("不是金额"), "{amount_problem}");
    assert!(
        problem_of(&page, FIELD_FROM, cx).is_some_and(|problem| problem.contains("生效月份要写成")),
        "认不出的月份照 FormReader 的说法"
    );
    assert!(!dates_conflict(&page, cx));
    assert_eq!(segments_of(&service, first).len(), 2, "没写进去");

    // 认不出的月份改对了之后那一栏的提示就没了，只报金额是负数
    fill_all(
        window,
        &page,
        &[
            (None, FIELD_AMOUNT, "-5"),
            (None, FIELD_FROM, &month_text(month_after(-5))),
        ],
        cx,
    );
    save_and_stay(window, cx);
    assert_eq!(
        problem_of(&page, FIELD_AMOUNT, cx).as_deref(),
        Some("金额不能是负数")
    );
    assert_eq!(
        problem_of(&page, FIELD_FROM, cx),
        None,
        "月份改对了，这一栏不再报"
    );

    // 截止早于生效
    fill_all(
        window,
        &page,
        &[
            (None, FIELD_AMOUNT, "160000.00"),
            (None, FIELD_FROM, &month_text(month_after(-5))),
            (None, FIELD_EFFECTIVE_TO, &month_text(month_after(-9))),
        ],
        cx,
    );
    save_and_stay(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_problem_under(window, "std-to-problem", "std-to", "截止月份");
    });
    assert_eq!(
        problem_of(&page, FIELD_EFFECTIVE_TO, cx).as_deref(),
        Some("截止月份不能早于生效月份")
    );
    assert_eq!(
        problem_of(&page, FIELD_AMOUNT, cx),
        None,
        "改对了的那一栏提示清掉"
    );
    assert_eq!(
        general_problem(&page, cx),
        None,
        "界面自己查出来的问题都挂在字段下面"
    );

    // 和前面的那段重叠：新的一段自 20 个月前起、至 7 个月前止（前面那段到 13 个月前才结束）。
    // 界面查不出重叠（要连同库里别的段一起看），是服务层拦下的：说明写在表单下面，日期栏描红
    fill_all(
        window,
        &page,
        &[
            (None, FIELD_FROM, &month_text(month_after(-20))),
            (None, FIELD_EFFECTIVE_TO, &month_text(month_after(-7))),
        ],
        cx,
    );
    assert_eq!(general_problem(&page, cx), None, "还没点保存");
    let _unused = cx.update_window(window, |_, window, _| {
        assert!(window.try_find("std-form-problem").is_none());
    });
    save_and_stay(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 说明画在表单最下面（最后一个年月栏的下面），和表单的左缘对齐
        let line = window.find("std-form-problem").bounds();
        let last_control = window.find("std-to").bounds();
        let first_control = window.find("std-employee").bounds();
        assert!(
            line.top() >= last_control.bottom(),
            "重叠的说明应画在表单最下面：{line:?}"
        );
        assert!(
            (line.left() - first_control.left()).abs() <= gpui_kit::px(4.),
            "重叠的说明应和表单左缘对齐：{line:?} / {first_control:?}"
        );
    });
    let problem = general_problem(&page, cx).expect("服务层的话写在表单下面");
    assert!(problem.contains("重叠"), "{problem}");
    assert!(
        problem.contains(&format!("改到 {} 的上一个月", month_after(-20).display())),
        "说明里写怎么改：{problem}"
    );
    assert!(dates_conflict(&page, cx), "两个月份栏描红");
    assert_eq!(
        problem_of(&page, FIELD_FROM, cx),
        None,
        "重叠不挂在某一栏下面"
    );
    assert_eq!(
        segments_of(&service, first),
        before,
        "重叠的一段没写进去，别的段也没动"
    );

    // 两头的日期填对（正好插在空着的那一年里）就能保存；填的时候上一次的说明清掉
    fill(
        window,
        &page,
        None,
        FIELD_FROM,
        &month_text(month_after(-12)),
        cx,
    );
    settle(window, cx);
    assert_eq!(
        general_problem(&page, cx),
        None,
        "内容一改，上一次的说明清掉"
    );
    assert!(!dates_conflict(&page, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("std-form-problem").is_none());
    });
    save_and_close(window, &page, cx);
    let segments = segments_of(&service, first);
    assert_eq!(segments.len(), 3, "在中间插了一段");
    let inserted = segment_from(&segments, month_after(-12));
    assert_eq!(inserted.effective_to, Some(month_after(-7)));
    assert_eq!(
        segment_from(&segments, month_after(-24)).effective_to,
        Some(month_after(-13)),
        "前面那段没被改动"
    );
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 3);
}

// ---------------------------------------------------------------------------
// 作废
// ---------------------------------------------------------------------------

/// 作废要原因：原因空着就地提示、对话框不关；填了才作废，这一段留在列表里（已作废）、不能再改，
/// 操作日志里有原因。作废最后的一段时前一段恢复成一直有效。
#[gpui_kit::test]
fn voiding_requires_a_reason(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_standards(cx);
    let first = people(&service, 1)[0];
    // 事先：前一段到上个月为止，后一段自本月起一直有效
    let earlier = add_segment(
        &service,
        first,
        PayMethod::Annual,
        month_after(-24),
        Some(month_after(-1)),
        "120000.00",
    );
    let latest = add_segment(
        &service,
        first,
        PayMethod::Annual,
        this_month(),
        None,
        "150000.00",
    );
    touch_hub(&shell, cx);
    settle(window, cx);
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 2);
    let row = state(&page, cx, |page, _| page.row_of(latest.id)).expect("在表里");
    assert_eq!(row, 0, "新的在前");
    let _unused = cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("std-void").disabled(),
            Some(true),
            "没选中时不能作废"
        );
        assert_eq!(
            window.find("std-edit").disabled(),
            Some(true),
            "没选中时不能修改"
        );
        assert!(window.find("std-hint").visible());
        assert!(
            window.try_find("std-void-confirm").is_none(),
            "确认框还没打开"
        );
    });

    // 选中自本月起的那一段：两个按钮能点了
    click_row(window, row, cx);
    assert_eq!(selected_id(&page, cx), Some(latest.id));
    let _unused = cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find(ElementId::from(("row", row))).selected(),
            Some(true),
            "表里这一行是选中的"
        );
        assert_ne!(
            window.find("std-void").disabled(),
            Some(true),
            "选中后能作废"
        );
        assert_ne!(
            window.find("std-edit").disabled(),
            Some(true),
            "选中后能修改"
        );
    });

    // 原因空着就确认：就地提示，对话框不关
    click(window, "std-void", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        let form = page.read(cx).void_form().expect("作废的确认框").clone();
        let impact = form.read(cx).impact();
        assert_eq!(impact.len(), 4, "影响范围四条：{impact:?}");
        assert!(
            impact[0].starts_with("作废后这一段不再生效"),
            "第一条是要紧的那句：{impact:?}"
        );
        assert!(
            impact[1].contains(&format!("自 {} 起一直有效", this_month().display()))
                && impact[1].contains("年薪制"),
            "第二条写明作废的是哪一段：{}",
            impact[1]
        );
        assert!(impact.iter().any(|line| line == "已封账月份的工资不变。"));
        assert!(impact.iter().any(|line| line.contains("记进操作日志")));
        assert!(
            impact
                .iter()
                .all(|line| !line.contains("150000") && !line.contains("150,000")),
            "确认框里不写金额：{impact:?}"
        );
        window.click("std-void-confirm", cx);
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "原因空着不关");
        assert_problem_under(window, "reason-text-problem", "reason-text", "作废的原因");
    });
    assert!(
        !segment_from(&segments_of(&service, first), this_month()).voided,
        "还没作废"
    );

    // 填了原因再确认
    let reason = "测试：登记错了";
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).void_form().expect("作废的确认框").clone();
        form.update(cx, |form, cx| form.set_reason(reason, window, cx));
    });
    click(window, "std-void-confirm", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "作废之后对话框关掉");
        assert!(page.read(cx).void_form().is_none());
    });
    // 服务层：那一段标了作废、没有删除；它是最后的一段、前一段正好截止在它的上一个月，前一段恢复成一直有效
    let segments = segments_of(&service, first);
    assert_eq!(segments.len(), 2, "作废不删除");
    assert!(
        segments
            .iter()
            .find(|segment| segment.id == latest.id)
            .is_some_and(|segment| segment.voided),
        "自本月起的那一段作废了"
    );
    let restored = segments
        .iter()
        .find(|segment| segment.id == earlier.id)
        .expect("前一段还在");
    assert_eq!(restored.effective_to, None, "前一段恢复成一直有效");
    assert!(!restored.voided);
    // 列表：这一段还在（已作废），排在这个人没作废的段的后面；接着选中的还是它，但不能再改
    let shown = state(&page, cx, |page, _| page.shown().to_vec());
    assert_eq!(shown.len(), 2, "作废的段留在列表里");
    assert_eq!(shown[0].standard.id, earlier.id, "没作废的在前");
    assert_eq!(shown[1].standard.id, latest.id);
    assert_eq!(
        state(&page, cx, |page, _| page.row_state(1)),
        Some(SegmentState::Voided)
    );
    assert_eq!(
        state(&page, cx, |page, _| page.row_state(0)),
        Some(SegmentState::Current)
    );
    assert_eq!(selected_id(&page, cx), Some(latest.id));
    let _unused = cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find(ElementId::from(("row", 1usize))).selected(),
            Some(true),
            "表里接着选中已作废的那一行"
        );
        assert_eq!(
            window.find("std-void").disabled(),
            Some(true),
            "已作废的不能再作废"
        );
        assert_eq!(
            window.find("std-edit").disabled(),
            Some(true),
            "已作废的不能再修改"
        );
    });
    let audits = standard_audit(&service);
    assert!(
        audits.iter().any(|entry| entry.action == codes::audit::VOID
            && entry.summary.contains(reason)
            && entry
                .summary
                .contains(&format!("自 {} 起", this_month().display()))),
        "作废（含原因）要记进操作日志：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------------
// 表格的高度、对话框够得着
// ---------------------------------------------------------------------------

/// 表格有真正的高度（不是只剩表头）、第 0 行画出来了；底部操作行在窗口里；表头都在。
/// 新增对话框带着截止说明的那一帧：表单和按钮都在窗口里够得着。
#[gpui_kit::test]
fn the_table_gets_real_height(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_standards(cx);
    let people = people(&service, 3);
    for (ix, employee) in people.iter().enumerate() {
        let method = if ix % 2 == 0 {
            PayMethod::Annual
        } else {
            PayMethod::Monthly
        };
        add_segment(
            &service,
            *employee,
            method,
            month_after(-12),
            None,
            "100000.00",
        );
    }
    touch_hub(&shell, cx);
    for _ in 0..4 {
        frame(window, cx);
    }
    let _unused = cx.update_window(window, |_, window, _| {
        let tables = window.find_all("table");
        assert_eq!(tables.len(), 1, "薪酬标准页只有一张表");
        let height = f32::from(tables[0].bounds().size.height);
        assert!(
            height >= MIN_TABLE_HEIGHT,
            "画出来的表格只有 {height}px 高，数据行没有地方画"
        );
        assert!(
            !window.find_all(ElementId::from(("row", 0usize))).is_empty(),
            "第 0 行没有画出来"
        );
        // 底部操作行整个在窗口里，提示和两个按钮都画出来
        let footer = window.find("std-footer").bounds();
        assert!(
            f32::from(footer.bottom()) <= WINDOW_HEIGHT,
            "底部操作行伸出了窗口：{footer:?}"
        );
        assert!(window.find("std-hint").visible());
        assert!(window.find("std-void").visible());
        assert!(window.find("std-edit").visible());
        // 前五列的表头（后面的列要横向滚动才看得到）
        for col in 0..5usize {
            assert!(
                window.find(ElementId::from(("col-header", col))).visible(),
                "第 {col} 列的表头没有画出来"
            );
        }
        assert!(
            window.try_find("std-empty").is_none(),
            "有段可列时不画空状态"
        );
    });

    open_add(window, cx);
    fill_all(
        window,
        &page,
        &[
            (Some(people[0]), FIELD_AMOUNT, "120000.00"),
            (None, FIELD_FROM, &month_text(month_after(1))),
        ],
        cx,
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("std-cutoff-hint").visible());
        for id in [
            "std-employee",
            "std-method-field",
            "std-amount",
            "std-amount-hint",
            "std-from",
            "std-to",
            "std-cutoff-hint",
            "std-save",
            "dialog-cancel",
        ] {
            let found = window.find(id);
            assert!(found.visible(), "{id} 要画出来：{found:?}");
            assert!(
                f32::from(found.bounds().bottom()) <= WINDOW_HEIGHT,
                "{id} 伸出了窗口：{:?}",
                found.bounds()
            );
        }
    });
}

// ---------------------------------------------------------------------------
// 从别的页面带着人来
// ---------------------------------------------------------------------------

/// 从员工档案、工资表带着人来（`Go::SalaryStandard(某人)` 落到页面的 `pick`）：只列这个人的各段，
/// 人员下拉停在他上，表里选中他现行的那一段。双击一行也是只看那个人的各段；发法能筛、能和人员叠加。
#[gpui_kit::test]
fn arriving_with_go_salary_standard_selects_that_person(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_standards(cx);
    let people = people(&service, 3);
    let (first, second, third) = (people[0], people[1], people[2]);
    let history = add_segment(
        &service,
        first,
        PayMethod::Monthly,
        month_after(-24),
        Some(month_after(-1)),
        "3000.00",
    );
    let current = add_segment(
        &service,
        first,
        PayMethod::Annual,
        this_month(),
        None,
        "150000.00",
    );
    let second_segment = add_segment(
        &service,
        second,
        PayMethod::Annual,
        month_after(-12),
        None,
        "160000.00",
    );
    touch_hub(&shell, cx);
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.shown().len()),
        3,
        "带着人来之前列全部"
    );
    assert_eq!(state(&page, cx, |page, _| page.person_filter()), None);

    // 外壳的 `go` 就是这么调的：先让页面 pick，再切过来（这里页面已经开着）
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.pick(second, window, cx));
    });
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.picked()),
        Some(second),
        "记下跳过来要选的人"
    );
    assert_eq!(
        state(&page, cx, |page, _| page.person_filter()),
        Some(second),
        "只列这个人"
    );
    assert_eq!(
        state(&page, cx, |page, cx| page.person_pick_label(cx)),
        label_of(&service, second),
        "人员下拉停在他上"
    );
    let shown = state(&page, cx, |page, _| page.shown().to_vec());
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].standard.employee_id, second);
    assert_eq!(
        selected_id(&page, cx),
        Some(second_segment.id),
        "选中他现行的那一段"
    );
    let _unused = cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find(ElementId::from(("row", 0usize))).selected(),
            Some(true),
            "表里这一行是选中的"
        );
        assert!(
            window.find("std-person").visible() && window.find("std-method").visible(),
            "筛选行还在，能换回全部人员"
        );
    });

    // 换成另一个人：他有两段，现行的一段在第一行并被选中
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.pick(first, window, cx));
    });
    settle(window, cx);
    let shown = state(&page, cx, |page, _| page.shown().to_vec());
    assert_eq!(shown.len(), 2, "这个人的两段都列出来");
    assert_eq!(shown[0].standard.id, current.id, "现行的在前");
    assert_eq!(shown[1].standard.id, history.id, "历史的在后");
    assert_eq!(
        state(&page, cx, |page, _| page.row_state(0)),
        Some(SegmentState::Current)
    );
    assert_eq!(
        state(&page, cx, |page, _| page.row_state(1)),
        Some(SegmentState::History)
    );
    assert_eq!(
        state(&page, cx, |page, _| page.selected_row_index()),
        Some(0),
        "表里选中他现行的那一段"
    );
    assert_eq!(
        state(&page, cx, |page, cx| page.person_pick_label(cx)),
        label_of(&service, first),
        "人员下拉跟着停到这个人"
    );

    // 回到全部人员，双击一行：只看那个人的各段
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.filter_person(None, window, cx));
    });
    settle(window, cx);
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 3);
    assert_eq!(
        state(&page, cx, |page, cx| page.person_pick_label(cx)),
        "全部人员"
    );
    let row = state(&page, cx, |page, _| page.row_of(current.id)).expect("在表里");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.double_click(ElementId::from(("row", row)), cx);
    });
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.person_filter()),
        Some(first),
        "双击一行只看这个人的各段"
    );
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 2);

    // 发法筛选和人员筛选可以叠加；筛不出东西时是空状态
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.filter_method(Some(PayMethod::Monthly), window, cx)
        });
    });
    settle(window, cx);
    let shown = state(&page, cx, |page, _| page.shown().to_vec());
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].standard.method, PayMethod::Monthly);
    assert_eq!(selected_id(&page, cx), None, "选中的段被筛掉了就不算选中");
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.filter_person(Some(second), window, cx));
    });
    settle(window, cx);
    assert!(state(&page, cx, |page, _| page.shown().is_empty()));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("std-empty").visible());
        assert!(window.find_all("table").is_empty());
        assert!(
            window.try_find("std-footer").is_none(),
            "没有行的时候不画底部操作行"
        );
    });

    // 一个标准都没有的人被带过来：空状态里写明是谁，引导去"新增"
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.filter_method(None, window, cx);
            page.pick(third, window, cx);
        });
    });
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.person_filter()),
        Some(third)
    );
    assert!(state(&page, cx, |page, _| page.shown().is_empty()));
    assert!(state(&page, cx, |page, _| page.selected_row().is_none()));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("std-empty").visible());
        assert_ne!(
            window.find("std-add").disabled(),
            Some(true),
            "空状态的时候「新增」能点"
        );
    });
}

/// 一个人在人员下拉里的那一项："姓名（工号）· 部门"。
fn label_of(service: &HrService, employee: EmployeeId) -> String {
    let row = service
        .employees(&EmployeeFilter {
            include_voided: true,
            ..EmployeeFilter::default()
        })
        .expect("员工的清单")
        .into_iter()
        .find(|row| row.id == employee)
        .expect("这个人在档案里");
    format!("{}（{}）· {}", row.name, row.employee_no, row.department)
}

// ---------------------------------------------------------------------------
// 日期段落在已封账的月份
// ---------------------------------------------------------------------------

/// 把计算要用的参数按参考值填上，从 2020-01 起生效。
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

/// 造一个已封账的工资月份（库里一个月份都没有，所以是本月）：给名单里前两个计发的人登记年薪制标准，
/// 按参考值填参数、计算，把算不出来的人标成不计发，然后带着说明封账。返回这个月和其中计发的第一个人。
fn close_this_month(service: &HrService) -> (PayMonth, EmployeeId) {
    // 空库从零开始：先登记两个人（没有标准），建月份时名单规则才带得进人
    let paid = people(service, 2);
    let month = service.next_period_defaults().expect("预填值").month;
    let pay_date = hr_domain::dates::parse_day(&format!("{}-15", month.display()), "date")
        .expect("发放日期有效");
    service
        .create_period(month, pay_date, Some(TaxPeriod::of(pay_date)))
        .expect("新建月份");
    assert_eq!(paid.len(), 2, "名单里至少有两个人计发");
    for employee in &paid {
        add_segment(
            service,
            *employee,
            PayMethod::Annual,
            month_after(-12),
            None,
            "180000.00",
        );
    }
    fill_rules(service);
    // 登记的标准和取名单时的口径可能不一样：按服务层的规矩重新取一次名单
    service.refresh_members(month).expect("重新取名单");
    service.calculate_payroll(month).expect("计算");
    let view = service.payroll(month).expect("工资表");
    let other = service
        .dict_options(codes::dict::PAY_OFF_REASON)
        .expect("不计发原因的取值")
        .into_iter()
        .find(|(code, _)| code == "other")
        .map(|(code, _)| code)
        .expect("字典里有「其他」");
    for problem in &view.problems {
        service
            .set_included(month, problem.employee, false, &other, "")
            .expect("算不出来的人不计发");
    }
    service.calculate_payroll(month).expect("重算");
    service
        .close_period(
            month,
            view.period.planned_pay_date,
            "测试：拿不到扣缴端的数",
        )
        .expect("封账");
    (month, paid[0])
}

/// 某个月工资表里某个人的年度薪酬（存下来的格）。
fn stored_annual(service: &HrService, month: PayMonth, employee: EmployeeId) -> Option<i64> {
    service
        .payroll(month)
        .expect("工资表")
        .lines
        .iter()
        .find(|line| line.employee_id == employee)
        .and_then(|line| line.amounts.get(pay_item::ANNUAL_SALARY).copied().flatten())
}

/// 新的一段落在已封账的月份里：照常保存（不拦），横幅里显示服务层那句"已封账月份的工资不变。"，横幅能关；
/// 已封账月份存下来的金额不变。
#[gpui_kit::test]
fn a_segment_in_closed_months_shows_the_traceback_hint_without_blocking(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_standards(cx);
    let (month, employee) = close_this_month(&service);
    let before = stored_annual(&service, month, employee).expect("已封账月份里存着他的年度薪酬");
    touch_hub(&shell, cx);
    settle(window, cx);
    assert!(state(&page, cx, |page, _| page.traceback().is_empty()));

    // 从已封账的那个月（本月）起换一段新的：表单不拦，保存成功
    open_add(window, cx);
    fill_all(
        window,
        &page,
        &[
            (Some(employee), FIELD_AMOUNT, "200000.00"),
            (None, FIELD_FROM, &month_text(month.0)),
        ],
        cx,
    );
    assert_eq!(
        cutoff_hint(&page, cx),
        Some(format!(
            "保存后，{}原来那一段（自 {} 起）自动截止到 {}。",
            name_of(&service, employee),
            month_after(-12).display(),
            month_after(-1).display()
        ))
    );
    save_and_close(window, &page, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.traceback().to_vec()),
        vec![TRACEBACK_HINT.to_string()],
        "服务层的追溯提示写进横幅（只提示、不拦）"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("std-banner-traceback").visible(),
            "追溯提示的横幅画出来"
        );
    });
    // 已封账月份存的金额不变；新的一段从本月起、原来的一段截止到上个月
    assert_eq!(
        stored_annual(&service, month, employee),
        Some(before),
        "已封账月份的工资不变"
    );
    let segments = segments_of(&service, employee);
    assert_eq!(segments.len(), 2);
    assert_eq!(
        segment_from(&segments, month.0).effective_to,
        None,
        "新的一段从本月起一直有效"
    );
    assert_eq!(
        segment_from(&segments, month_after(-12)).effective_to,
        Some(month_after(-1)),
        "原来的一段截止到上个月"
    );

    // 横幅能关；关了不再画，页面上的别的还在
    let _unused = cx.update_window(window, |_, window, cx| {
        window.within("std-banner-traceback").click("close", cx);
    });
    settle(window, cx);
    assert!(state(&page, cx, |page, _| page.traceback().is_empty()));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("std-banner-traceback").is_none(),
            "关掉之后横幅不画"
        );
        assert!(window.find("std-add").visible());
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

/// 模拟读屏软件接入之后，把这一页的对话框逐个叠在页面上画：新增（空着的、带出错说明的、带截止说明的几帧）、
/// 作废（原因空着的那一帧）。两层界面一起画时编号重复才会暴露。
#[gpui_kit::test]
fn dialogs_stack_on_the_page_with_unique_accessibility_ids(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_standards(cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    // 空状态的那几帧
    draw(window, cx);

    let first = people(&service, 1)[0];
    let latest = add_segment(
        &service,
        first,
        PayMethod::Annual,
        month_after(-24),
        None,
        "150000.00",
    );
    touch_hub(&shell, cx);
    settle(window, cx);
    draw(window, cx);

    // 新增：空着的、带出错说明的、带截止说明的
    click(window, "std-add", cx);
    draw(window, cx);
    click(window, "std-save", cx);
    draw(window, cx);
    fill_all(
        window,
        &page,
        &[
            (Some(first), FIELD_AMOUNT, "abc"),
            (None, FIELD_FROM, &month_text(month_after(1))),
        ],
        cx,
    );
    click(window, "std-save", cx);
    draw(window, cx);
    fill(window, &page, None, FIELD_AMOUNT, "160000.00", cx);
    settle(window, cx);
    draw(window, cx);
    cancel_dialog(window, cx);
    draw(window, cx);

    // 作废：选中一行，叠上确认框，原因空着点确认（带出错说明）的那一帧
    let row = state(&page, cx, |page, _| page.row_of(latest.id)).expect("在表里");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click(ElementId::from(("row", row)), cx);
    });
    draw(window, cx);
    click(window, "std-void", cx);
    draw(window, cx);
    click(window, "std-void-confirm", cx);
    draw(window, cx);
    cancel_dialog(window, cx);
    draw(window, cx);
}
