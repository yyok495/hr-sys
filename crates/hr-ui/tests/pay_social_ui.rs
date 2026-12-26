//! 二期第 2 步工作包 S9 的验收：工资表页的六项代扣（社保接入后的界面）。
//!
//! 覆盖（二期第 2 步开发方案工作包表 S9 行）：
//! - 没启用自动计算的库：页顶有"去启用"的指引条、K～P 照旧能双击改（没启用的行为另有
//!   `tests/pay_editing.rs` 盯着）；启用之后指引条消失、计算格不可键入、工具条出现"改为手工数…"；
//! - 覆盖对话框：原因必填就地提示、保存后格子变成手工数并出现"改过"的记号；"恢复系统数"也要原因，
//!   恢复之后回到系统数、记号消失；
//! - 欠款提醒：已自动记欠款的行不出在"要填处理说明"的横幅里，另有一条欠款提醒（可收起）；
//!   封账确认框里注明"已记欠款，单位垫付中"、不算拦阻的原因；补差清单里系统生成的补扣标
//!   "系统生成"、不能作废；下月自动补扣的人有补扣提醒；
//! - "导出社保缴费明细…"：直接调页面的导出方法写文件（内容本身的读回核对在服务层的
//!   `tests/pay_social_export.rs`）；0 人 0 行给的是提示不是错误；
//! - 无障碍：覆盖对话框、确认框叠在页面上时编号不重复（激活无障碍后画帧）。
//!
//! 每个用例在自己的临时目录里建一个**空库**（`common::empty_service`），员工、薪酬标准、参保、
//! 基数、参数都经服务层的公开方法写进去；人名、工号、身份证号、金额全部编造。

#![cfg(windows)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, ElementId, Entity, TestAppContext, VisualTestContext,
};
use hr_app::HrService;
use hr_app::pay::tax_check::AgentTaxSource;
use hr_app::pay::view::WarningKind;
use hr_domain::civil::Date;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{
    Department, DepartmentId, Employee, EmployeeId, EmployeeInput, ItemStatus, Unit, UnitId,
};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, EnrollStatus, PayMethod, PayMonth, SocialBase, SocialBaseId, SocialEnrollment,
    SocialEnrollmentId, SocialKind, StandardSource,
};
use hr_domain::pay_rule;
use hr_ui::pages::pay::payroll::PayrollPage;
use hr_ui::{AppShell, Page};

use common::empty_service;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_social_";

/// 本月：2027-03 工资表，2027-04-10 发放；下个月做补扣的场景。
const MONTH: &str = "2027-03";
const MONTH_PAY_DATE: &str = "2027-04-10";
const NEXT_MONTH: &str = "2027-04";
const NEXT_MONTH_PAY_DATE: &str = "2027-05-10";

/// 以元为单位的金额换成整数"分"。
fn yuan(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

fn month(text: &str) -> PayMonth {
    PayMonth::parse(text).expect("测试工资月份有效")
}

fn day(text: &str) -> Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

// ---------------------------------------------------------------------------
// 场景：空库上现造数据（员工、标准、参保、基数、参数、启用），打开工资表页
// ---------------------------------------------------------------------------

/// 一个搭好的场景。
struct Env {
    window: AnyWindowHandle,
    shell: Entity<AppShell>,
    service: Arc<HrService>,
    page: Entity<PayrollPage>,
    /// 正在看的月份（已算过）。
    month: PayMonth,
    /// 测试甲：月标准 `standard_jia` 元。
    jia: EmployeeId,
    /// 测试乙：月标准 `standard_yi` 元。
    yi: EmployeeId,
}

/// 建场景：登记两个人、按参考值填社保参数、登记四险的参保和基数（下限 4,403.00）、启用自动计算，
/// 新建并计算 `MONTH`，打开外壳停在工资表页。
fn setup(cx: &mut TestAppContext, standard_yi: &str) -> Env {
    let service = empty_service(PREFIX);
    let (jia, yi) = drill_people(&service, standard_yi);
    seed_rules(&service);
    enroll(&service, jia);
    enroll(&service, yi);
    service
        .enable_social_auto()
        .expect("启用社保自动计算（还没有工资月份，只改项目）");
    service
        .create_period(month(MONTH), day(MONTH_PAY_DATE), None)
        .expect("新建工资月份");
    let report = service.calculate_payroll(month(MONTH)).expect("计算");
    assert_eq!(report.problems, 0, "两个人都算得出来");
    let (window, shell, page) = open_payroll(Arc::clone(&service), cx);
    Env {
        window,
        shell,
        service,
        page,
        month: month(MONTH),
        jia,
        yi,
    }
}

/// 登记两个在岗的新员工"测试甲 / 测试乙"（月标准、固定月金额），工号、身份证号全部编造。
/// 空库里没有单位和部门，先各建一个。
fn drill_people(service: &HrService, standard_yi: &str) -> (EmployeeId, EmployeeId) {
    let mut unit = Unit {
        id: UnitId(0),
        code: "TYL".to_string(),
        name: "社保测试单位".to_string(),
        short_name: "社保测试".to_string(),
        sort_order: 0,
        status: ItemStatus::Active,
    };
    service.save_unit(&mut unit).expect("建单位");
    let mut department = Department {
        id: DepartmentId(0),
        unit_id: unit.id,
        parent_id: None,
        code: "TYL01".to_string(),
        name: "社保测试部".to_string(),
        sort_order: 0,
        status: ItemStatus::Active,
    };
    service.save_department(&mut department).expect("建部门");
    let category = service
        .dict_options(codes::dict::PERSON_CATEGORY)
        .expect("人员类别的取值")
        .into_iter()
        .next()
        .expect("字典里至少有一个启用的人员类别")
        .0;
    let entry = day("2020-01-06");
    let mut ids = Vec::new();
    for (index, name) in ["测试甲", "测试乙"].into_iter().enumerate() {
        let mut employee = Employee::new(EmployeeInput {
            employee_no: format!("E3097{:03}", index + 1),
            name: name.to_string(),
            id_number: hr_app::sample::sample_id_number(
                "1990-01-01",
                "male",
                21 + index as u32 * 2,
            ),
            company_entry_date: Some(entry),
            first_entry_date: Some(entry),
            department_id: Some(department.id),
            category_code: Some(category.clone()),
            employment_status: codes::status::ON_DUTY.to_string(),
            address: "某市某区示例路 1 号".to_string(),
            ..EmployeeInput::default()
        });
        service
            .save_employee(&mut employee)
            .expect("登记编造的员工");
        // 月标准（固定月金额）：从 2026-01 起一直有效
        let mut standard = hr_domain::pay_model::SalaryStandard {
            id: hr_domain::pay_model::SalaryStandardId(0),
            employee_id: employee.id,
            method: PayMethod::Monthly,
            effective_from: YearMonth::parse("2026-01").expect("测试年月有效"),
            effective_to: None,
            amount_cents: if index == 0 {
                yuan("10,000.00")
            } else {
                yuan(standard_yi)
            },
            source: StandardSource::Manual,
            note: String::new(),
            voided: false,
        };
        service
            .save_salary_standard(&mut standard)
            .expect("登记薪酬标准");
        ids.push(employee.id);
    }
    let (jia, yi) = (ids[0], ids[1]);
    (jia, yi)
}

/// 计算要用的参数：全部按键的参考值各登一版（2026-01 起）；公积金缴存比例的参考值留空，按 5% 填
/// （和 `hr-app` 的 `pay_social_payroll.rs` 同一套）。
fn seed_rules(service: &HrService) {
    for spec in pay_rule::RULES {
        let value: Option<String> = if spec.key == pay_rule::keys::RATE_HPF {
            Some(r#"{"rate":"0.05"}"#.to_string())
        } else {
            pay_rule::default_value(spec.key)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        let Some(value) = value else {
            continue;
        };
        service
            .save_pay_rule(
                spec.key,
                YearMonth::parse("2026-01").expect("测试年月有效"),
                &value,
                "测试：按参考值填入（编造）",
            )
            .unwrap_or_else(|error| panic!("参数 {} 按参考值保存：{error}", spec.key));
    }
}

/// 给一个人登记四个险种（养老、失业、医疗、公积金）的参保与基数：2026-01 起、不设截止，
/// 基数用下限 4,403.00。
fn enroll(service: &HrService, employee: EmployeeId) {
    for kind in [
        SocialKind::Pension,
        SocialKind::Unemployment,
        SocialKind::Medical,
        SocialKind::Hpf,
    ] {
        let mut row = SocialEnrollment {
            id: SocialEnrollmentId(0),
            employee_id: employee,
            kind,
            status: EnrollStatus::Own,
            start_month: YearMonth::parse("2026-01").expect("测试年月有效"),
            end_month: None,
            note: String::new(),
            voided: false,
        };
        service.save_enrollment(&mut row).expect("登记参保");
        let mut base = SocialBase {
            id: SocialBaseId(0),
            employee_id: employee,
            kind,
            base_cents: yuan("4,403.00"),
            start_month: YearMonth::parse("2026-01").expect("测试年月有效"),
            end_month: None,
            note: String::new(),
            voided: false,
        };
        service.save_social_base(&mut base).expect("登记基数");
    }
}

/// 打开外壳，切到工资表页（服务的句柄从外壳上拿，和外壳用的是同一个服务）。
fn open_payroll(
    service: Arc<HrService>,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<AppShell>, Entity<PayrollPage>) {
    cx.update(hr_ui::init);
    let (window, shell) = common::open_shell_with(service, cx);
    let page = cx.update(|cx| shell.read(cx).pages().payroll.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::Payroll, cx));
        window.render_frame(cx);
    });
    (window, shell, page)
}

// ---------------------------------------------------------------------------
// 小工具（照同目录其它测试文件的写法）
// ---------------------------------------------------------------------------

/// 读页面的状态。
fn state<T>(
    page: &Entity<PayrollPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&PayrollPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

/// 提醒两条以上时画面上只画一行"提醒 N 条，点开看"（2026-12-26 起默认收起）：
/// 要在某条横幅里找元素、点它的按钮，先像使用者那样点"展开"。
fn expand_notices(window: AnyWindowHandle, page: &Entity<PayrollPage>, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, _, cx| {
        page.update(cx, |page, cx| page.expand_notices(cx))
    });
    frame(window, cx);
}

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 把后台的事跑完，再画几帧（横幅、表格跟着新数据重画）。
fn settle(window: AnyWindowHandle, page: &Entity<PayrollPage>, cx: &mut TestAppContext) {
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

/// 让数据变更登记处通知各页面（测试里经服务层改了库之后用它）。
fn sync_page(
    window: AnyWindowHandle,
    shell: &Entity<AppShell>,
    page: &Entity<PayrollPage>,
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx))
    });
    settle(window, page, cx);
}

/// 某个编号的元素里画出来的文字（按画的先后）。读的是测试框架在最近一帧里记下的文字快照。
fn texts_in(window: &gpui_kit::Window, id: impl Into<ElementId>) -> Vec<String> {
    let id = id.into();
    gpui_kit::base::test_support::texts(window)
        .iter()
        .filter(|text| text.path().contains(&id))
        .map(|text| text.text().to_string())
        .collect()
}

/// 某个编号的元素里画出来的文字连成一句（长句子可能折成几段）。
fn joined(window: &gpui_kit::Window, id: impl Into<ElementId>) -> String {
    texts_in(window, id).join("")
}

/// 按姓名找这个人在表格里的行号。
fn row_of(page: &Entity<PayrollPage>, name: &str, cx: &mut TestAppContext) -> usize {
    state(page, cx, |page, _| {
        page.row_of(name).expect("表格里有这个人")
    })
}

/// 某个项目编码在表格里的列号。
fn column_of(page: &Entity<PayrollPage>, key: &str, cx: &mut TestAppContext) -> usize {
    state(page, cx, |page, _| {
        page.column_keys()
            .iter()
            .position(|code| code == key)
            .unwrap_or_else(|| panic!("表格里有 {key} 这一列"))
    })
}

/// 选中表格里的某一格（真人点一下），画一帧让工具条跟着换。
fn select_cell(
    window: AnyWindowHandle,
    page: &Entity<PayrollPage>,
    row: usize,
    col: usize,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        let grid = page.read(cx).grid().clone();
        grid.update(cx, |grid, cx| grid.select_cell(row, col, cx));
        window.render_frame(cx);
    });
}

/// 页面数据里某个人某一项目的生效金额。
fn amount(service: &HrService, month: PayMonth, employee: EmployeeId, code: &str) -> Option<i64> {
    service
        .payroll(month)
        .expect("取页面数据")
        .lines
        .into_iter()
        .find(|line| line.employee_id == employee)
        .expect("名单里有这个人")
        .amounts
        .get(code)
        .copied()
        .flatten()
}

/// 把计发的人的系统数录成扣缴端税额（差额 0，封账前的那一条拦阻就过去了）。
fn enter_system_numbers(service: &HrService, month: PayMonth) {
    let rows = service.tax_check(month).expect("取税额核对的数据").rows;
    for row in rows {
        let Some(system) = row.system_cents else {
            continue;
        };
        service
            .set_agent_tax(month, &[(row.employee_id, system)], AgentTaxSource::Typed)
            .expect("录入扣缴端税额");
    }
}

/// 操作日志里某种操作、某类对象的记录，新的在前。
fn audits(
    service: &HrService,
    action: &str,
    entity_type: &str,
) -> Vec<hr_domain::model::AuditEntry> {
    service
        .audit_log(None, 1000)
        .expect("读操作日志")
        .into_iter()
        .filter(|entry| entry.action == action && entry.entity_type == entity_type)
        .collect()
}

// ---------------------------------------------------------------------------
// 没启用 / 启用：指引条、计算格、工具条
// ---------------------------------------------------------------------------

/// 没启用的库：页顶有"去启用"的指引条，K～P 照旧能双击改；启用之后指引条消失、
/// 计算格不可键入、选中计算格后工具条出现"改为手工数…"。
///
/// （启用本身走真的 `enable_social_auto` 用例；启用前的行为 `tests/pay_editing.rs` 也在盯着。）
#[gpui_kit::test]
fn the_guide_banner_disappears_and_formula_cells_stop_editing_after_enabling(
    cx: &mut TestAppContext,
) {
    // 先不启用：登记完参保基数参数，建月份、计算（五项还是手工项）
    let service = empty_service(PREFIX);
    let (jia, _yi) = drill_people(&service, "300.00");
    seed_rules(&service);
    enroll(&service, jia);
    service
        .create_period(month(MONTH), day(MONTH_PAY_DATE), None)
        .expect("新建工资月份");
    service.calculate_payroll(month(MONTH)).expect("计算");
    let (window, shell, page) = open_payroll(service.clone(), cx);
    settle(window, &page, cx);

    // 指引条在，文字照约定；手工列照旧可键入；选中养老列也不出覆盖按钮
    let banners = state(&page, cx, |page, _| page.banner_texts());
    let guide = banners
        .iter()
        .find(|(id, _)| *id == "payroll-banner-social-disabled")
        .map(|(_, text)| text.clone())
        .expect("没启用的库有指引条");
    assert!(
        guide.contains("六项代扣现在是手工录入") && guide.contains("社保 → 缴费参数"),
        "指引条的文字：{guide}"
    );
    let row = row_of(&page, "测试甲", cx);
    let pension = column_of(&page, pay_item::SOCIAL_PENSION, cx);
    let attendance = column_of(&page, pay_item::ATTENDANCE_DEDUCTION, cx);
    let editable = state(&page, cx, |page, cx| {
        page.grid().read(cx).cell_editable(row, pension, cx)
    });
    assert!(editable, "没启用的库 K 列照旧是可编辑的手工列");
    select_cell(window, &page, row, pension, cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(
            window.try_find("payroll-social-override").is_none(),
            "手工项不走覆盖，工具条没有\"改为手工数…\""
        );
    });

    // 启用：走真的启用用例（编辑中月份没有手工格要转，重算整月）
    service.enable_social_auto().expect("启用自动计算");
    sync_page(window, &shell, &page, cx);
    let banners = state(&page, cx, |page, _| page.banner_texts());
    assert!(
        !banners
            .iter()
            .any(|(id, _)| *id == "payroll-banner-social-disabled"),
        "启用之后指引条消失：{banners:?}"
    );
    let editable = state(&page, cx, |page, cx| {
        page.grid().read(cx).cell_editable(row, pension, cx)
    });
    assert!(!editable, "启用之后 K 列是计算格，不可键入");
    // 真人点击能不能选中这一列，组件库看的是列的 selectable 标志（delegate 按 spec.editable || spec.selectable
    // 设的）：社保的计算列要点得中，覆盖录入的入口（选中那一格 → 工具条「改为手工数…」）才出得来。
    // 2026-12-26 之前只读列一律 selectable(false)，这条路在真人手里是断的，只有直接调 select_cell 的测试通。
    let selectable = |page: &Entity<PayrollPage>, col: usize, cx: &mut TestAppContext| {
        state(page, cx, |page, cx| {
            page.grid().read(cx).column_selectable(col, cx)
        })
    };
    assert!(selectable(&page, pension, cx), "社保计算列要点得中");
    let gross = column_of(&page, pay_item::GROSS_PAY, cx);
    assert!(
        !selectable(&page, gross, cx),
        "别的只读列（应发工资）照旧点不中，方向键和 Tab 照旧跳过"
    );
    assert_eq!(
        amount(&service, month(MONTH), jia, pay_item::SOCIAL_PENSION),
        Some(yuan("352.24")),
        "重算按基数和比例出数（下限 4,403.00 × 8%）"
    );

    // 选中计算格：工具条出现"改为手工数…"（还没有"恢复系统数…"）
    select_cell(window, &page, row, pension, cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(window.find("payroll-social-override").visible());
        assert!(window.try_find("payroll-social-restore").is_none());
    });
    // 选中手工列：按钮收起来
    select_cell(window, &page, row, attendance, cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(window.try_find("payroll-social-override").is_none());
    });
}

/// 指引条收起过一次就记住：点它的关闭按钮之后不再画，这件事记进界面设置；同一个数据文件上
/// 重新建一个工资表页，指引条也不再出现——1366 × 768 下工资表只露出三行数据，
/// 一条每次启动都回来的提示太占地方。
#[gpui_kit::test]
fn the_guide_banner_stays_dismissed_once_closed(cx: &mut TestAppContext) {
    let service = empty_service(PREFIX);
    let (jia, _yi) = drill_people(&service, "300.00");
    seed_rules(&service);
    enroll(&service, jia);
    service
        .create_period(month(MONTH), day(MONTH_PAY_DATE), None)
        .expect("新建工资月份");
    service.calculate_payroll(month(MONTH)).expect("计算");
    let (window, shell, page) = open_payroll(Arc::clone(&service), cx);
    settle(window, &page, cx);
    let shown = |page: &Entity<PayrollPage>, cx: &mut TestAppContext| {
        state(page, cx, |page, _| page.banner_texts())
            .iter()
            .any(|(id, _)| *id == "payroll-banner-social-disabled")
    };
    assert!(shown(&page, cx), "没启用的库、还没收起过：指引条在");
    assert!(!state(&page, cx, |page, _| page.guide_banner_dismissed()));

    // 像使用者那样点指引条的关闭按钮（提醒两条以上时默认收成一行，先展开）
    expand_notices(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window
            .within("payroll-banner-social-disabled")
            .click("close", cx);
    });
    settle(window, &page, cx);
    assert!(!shown(&page, cx), "收起之后不再画");
    assert_eq!(
        service
            .setting("ui.payroll.social_hint_dismissed")
            .expect("读界面设置"),
        Some("1".to_string()),
        "收起过这件事记进了界面设置"
    );

    // 同一个数据文件上重新建一个工资表页：一建出来就是"收起过"的状态
    let hub = cx.update(|cx| shell.read(cx).hub().clone());
    let reopened = cx
        .update_window(window, |_, window, cx| {
            cx.new(|cx| PayrollPage::new(Arc::clone(&service), &hub, window, cx))
        })
        .expect("新开一个页面");
    assert!(
        state(&reopened, cx, |page, _| page.guide_banner_dismissed()),
        "重新打开工资表页，指引条不再出现"
    );
}

// ---------------------------------------------------------------------------
// 覆盖与恢复
// ---------------------------------------------------------------------------

/// 启用之后：计算格双击不进编辑；"改为手工数…"的对话框里原因必填（空着就地提示）、
/// 保存后格子变成手工数、出现"改过"的记号；"恢复系统数…"也要原因，恢复之后回到系统数、记号消失。
#[gpui_kit::test]
fn an_override_needs_a_reason_and_a_restore_too(cx: &mut TestAppContext) {
    let env = setup(cx, "300.00");
    let (window, page, service, month, jia) =
        (&env.window, &env.page, &env.service, env.month, env.jia);
    let row = row_of(page, "测试甲", cx);
    let pension = column_of(page, pay_item::SOCIAL_PENSION, cx);

    // 计算格双击不进编辑
    let started = cx
        .update_window(*window, |_, window, cx| {
            let grid = page.read(cx).grid().clone();
            grid.update(cx, |grid, cx| grid.begin_edit(row, pension, window, cx))
        })
        .expect("窗口还在");
    assert!(!started, "计算格不可键入");
    frame(*window, cx);
    let _unused = cx.update_window(*window, |_, _window, cx| {
        let grid = page.read(cx).grid().clone();
        assert!(grid.read(cx).editing_cell(cx).is_none(), "没有编辑框");
    });

    // 打开覆盖对话框：显示人、项目、系统数；这一格还没被覆盖过，没有"已经是手工数"的提示
    // （2026-12-26 之前它对没覆盖过的格也说"已经是手工数"，把系统算的数当成了手工的）
    select_cell(*window, page, row, pension, cx);
    click(*window, "payroll-social-override", cx);
    settle(*window, page, cx);
    let _unused = cx.update_window(*window, |_, window, cx| {
        assert!(window.has_active_dialog(cx));
        assert!(window.find("social-override-form").visible());
        let system = joined(window, "social-override-system");
        assert!(
            system.contains("系统算的数") && system.contains("352.24"),
            "{system}"
        );
        assert!(
            window.try_find("social-override-current").is_none(),
            "没覆盖过的格不出\"已经是手工数\"的提示"
        );
    });

    // 手工数、原因都空着就保存：两条就地提示（对话框打开时手工数带着现在的数，先清掉）
    let _unused = cx.update_window(*window, |_, window, cx| {
        let form = page
            .read(cx)
            .social_override_form()
            .expect("对话框开着")
            .clone();
        form.update(cx, |form, cx| form.set_amount("", window, cx));
    });
    click(*window, "social-override-confirm", cx);
    settle(*window, page, cx);
    let (amount_problem, reason_problem) = state(page, cx, |page, cx| {
        let form = page.social_override_form().expect("对话框开着").clone();
        let form = form.read(cx);
        (
            form.amount_problem().map(str::to_string),
            form.reason_problem().map(str::to_string),
        )
    });
    assert!(
        amount_problem.as_deref() == Some("请填写手工数"),
        "手工数必填：{amount_problem:?}"
    );
    assert!(reason_problem.is_some(), "原因必填：{reason_problem:?}");

    // 只填数、原因空着：还是拒，提示画在原因那一栏下面
    let _unused = cx.update_window(*window, |_, window, cx| {
        let form = page
            .read(cx)
            .social_override_form()
            .expect("对话框开着")
            .clone();
        form.update(cx, |form, cx| form.set_amount("300.00", window, cx));
    });
    click(*window, "social-override-confirm", cx);
    settle(*window, page, cx);
    let _unused = cx.update_window(*window, |_, window, _cx| {
        assert!(
            window.try_find("social-override-reason-problem").is_some(),
            "原因必填的提示要真的画出来"
        );
        assert_eq!(
            amount(service, month, jia, pay_item::SOCIAL_PENSION),
            Some(yuan("352.24")),
            "被拒时什么都不写"
        );
    });

    // 填上原因：保存成功，格子变成手工数、出现"改过"的记号（`overrides` 里有这一项）
    let _unused = cx.update_window(*window, |_, window, cx| {
        let form = page
            .read(cx)
            .social_override_form()
            .expect("对话框开着")
            .clone();
        form.update(cx, |form, cx| {
            form.set_reason("补缴分摊，这个月先按手工数扣（编造）", window, cx)
        });
    });
    click(*window, "social-override-confirm", cx);
    settle(*window, page, cx);
    let _unused = cx.update_window(*window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx), "保存成功之后对话框关掉");
    });
    assert_eq!(
        amount(service, month, jia, pay_item::SOCIAL_PENSION),
        Some(yuan("300.00")),
        "生效的数换成手工数"
    );
    let (overridden, system_kept) = state(page, cx, |page, _| {
        let view = page.view().expect("工资表");
        let line = view
            .lines
            .iter()
            .find(|line| line.employee_id == jia)
            .expect("名单里有测试甲");
        (
            line.overrides
                .contains(&pay_item::SOCIAL_PENSION.to_string()),
            line.system.get(pay_item::SOCIAL_PENSION).copied().flatten(),
        )
    });
    assert!(overridden, "这一格标成改过的");
    assert_eq!(system_kept, Some(yuan("352.24")), "系统数保留着");

    // 工具条上出现"恢复系统数…"；再打开覆盖对话框，这时才带"已经是手工数"的提醒
    select_cell(*window, page, row, pension, cx);
    let _unused = cx.update_window(*window, |_, window, _cx| {
        assert!(window.find("payroll-social-restore").visible());
    });
    click(*window, "payroll-social-override", cx);
    settle(*window, page, cx);
    let _unused = cx.update_window(*window, |_, window, cx| {
        assert!(
            window.find("social-override-current").visible(),
            "覆盖过的格打开覆盖对话框，提示这一格已经是手工数"
        );
        window.close_dialog(cx);
    });
    settle(*window, page, cx);
    click(*window, "payroll-social-restore", cx);
    settle(*window, page, cx);
    click(*window, "social-restore-confirm", cx);
    settle(*window, page, cx);
    let restore_problem = state(page, cx, |page, cx| {
        page.social_restore_form()
            .expect("确认框开着")
            .read(cx)
            .problem()
            .map(|text| text.to_string())
    });
    assert!(
        restore_problem.as_deref() == Some("请填写原因，原因会记进操作日志"),
        "恢复也要原因：{restore_problem:?}"
    );

    // 填上原因：恢复成功，回到系统数、记号消失
    let _unused = cx.update_window(*window, |_, window, cx| {
        let form = page
            .read(cx)
            .social_restore_form()
            .expect("确认框开着")
            .clone();
        form.update(cx, |form, cx| {
            form.set_reason("改错了，恢复系统算的数", window, cx)
        });
    });
    click(*window, "social-restore-confirm", cx);
    settle(*window, page, cx);
    let _unused = cx.update_window(*window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx));
    });
    assert_eq!(
        amount(service, month, jia, pay_item::SOCIAL_PENSION),
        Some(yuan("352.24")),
        "恢复之后回到系统数"
    );
    let overridden = state(page, cx, |page, _| {
        page.view()
            .expect("工资表")
            .lines
            .iter()
            .find(|line| line.employee_id == jia)
            .expect("名单里有测试甲")
            .overrides
            .contains(&pay_item::SOCIAL_PENSION.to_string())
    });
    assert!(!overridden, "恢复之后记号消失");

    // 覆盖和恢复各记一条日志，摘要带原因、不带金额
    let logs = audits(service, codes::audit::MODIFY, codes::entity::PAY_ENTRY);
    assert!(
        logs.iter().any(|entry| entry.summary.contains("改为手工数") && entry.summary.contains("补缴分摊")),
        "覆盖的日志带原因：{:?}",
        logs.iter().map(|entry| &entry.summary).collect::<Vec<_>>()
    );
    assert!(
        logs.iter().any(|entry| entry.summary.contains("恢复")),
        "恢复的日志在：{:?}",
        logs.iter().map(|entry| &entry.summary).collect::<Vec<_>>()
    );
    assert!(
        logs.iter()
            .all(|entry| !entry.summary.contains("352.24") && !entry.summary.contains("300.00")),
        "日志不写金额：{:?}",
        logs.iter().map(|entry| &entry.summary).collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------------
// 欠款与补扣：横幅、封账确认框、补差清单
// ---------------------------------------------------------------------------

/// 实发为负是社保压出来的人：不出在"要填处理说明"的横幅里，另有一条可收起的欠款提醒；
/// 封账确认框里注明"已记欠款，单位垫付中"，不算拦阻的原因；补差清单里系统生成的补扣标
/// "系统生成"、不能作废。
#[gpui_kit::test]
fn an_arrears_row_gets_its_own_banner_and_is_annotated_in_the_close_check(cx: &mut TestAppContext) {
    // 测试乙月标准 300.00：社保个人部分 674.51 压出负实发，差额自动记欠款
    let env = setup(cx, "300.00");
    let (window, shell, page, service, month, yi) = (
        &env.window,
        &env.shell,
        &env.page,
        &env.service,
        env.month,
        env.yi,
    );
    let warnings = state(page, cx, |page, _| {
        page.view()
            .expect("工资表")
            .warnings
            .iter()
            .map(|warning| warning.kind)
            .collect::<Vec<_>>()
    });
    assert!(
        warnings.contains(&WarningKind::ArrearsCharged),
        "场景本身：乙的实发为负、已自动记欠款：{warnings:?}"
    );
    assert!(
        !warnings.contains(&WarningKind::NegativeNet),
        "记了欠款就不再按\"实发为负要手工处理\"提醒：{warnings:?}"
    );

    // 横幅："要填处理说明"的那条不在；欠款提醒的那条在，文字照约定
    let banners = state(page, cx, |page, _| page.banner_texts());
    assert!(
        !banners
            .iter()
            .any(|(id, _)| *id == "payroll-banner-negative"),
        "没有要填处理说明的横幅：{banners:?}"
    );
    let charged = banners
        .iter()
        .find(|(id, _)| *id == "payroll-banner-arrears-charged")
        .map(|(_, text)| text.clone())
        .expect("有欠款提醒的横幅");
    assert!(
        charged.starts_with("有 1 人实发为负是社保个人部分工资不够扣造成的")
            && charged.contains("单位垫付中")
            && charged.contains("不用填处理说明"),
        "欠款提醒的文字：{charged}"
    );

    // 可收起：点了提示条上的关闭按钮，这条不再画（提醒两条以上时默认收成一行，先展开）
    expand_notices(*window, page, cx);
    let _unused = cx.update_window(*window, |_, window, cx| {
        window
            .within("payroll-banner-arrears-charged")
            .click("close", cx);
    });
    settle(*window, page, cx);
    let banners = state(page, cx, |page, _| page.banner_texts());
    assert!(
        !banners
            .iter()
            .any(|(id, _)| *id == "payroll-banner-arrears-charged"),
        "收起之后不再画：{banners:?}"
    );

    // 补差清单：系统生成的"补扣欠款"不在这——欠款"产生"是台账记录，不进补差清单；
    // 清单此刻应该是空的（补扣要到下个月才有）
    // （系统生成的补扣在下面第二个用例里：补扣那个月的清单）

    // 封账确认框：实发为负的行照列，注明"已记欠款，单位垫付中"；扣缴端税额录齐之后没有拦阻的原因
    enter_system_numbers(service, month);
    sync_page(*window, shell, page, cx);
    click(*window, "payroll-close", cx);
    settle(*window, page, cx);
    let check = state(page, cx, |page, cx| {
        let form = page.close_form().expect("确认框开着").clone();
        form.read(cx).check().expect("核对做完了").clone()
    });
    let negative = check
        .negative_rows
        .iter()
        .find(|row| row.employee == yi)
        .expect("实发为负的行在清单里");
    assert_eq!(negative.kind, WarningKind::ArrearsCharged);
    let net = negative.net_cents.expect("实发数");
    assert!(net < 0, "场景本身：实发为负：{net}");
    let magnitude = hr_domain::money::format_cents(net.saturating_abs());
    let _unused = cx.update_window(*window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            joined(window, ElementId::from("close-negative-0")),
            format!(
                "{}（{}）：−{magnitude}，已记欠款，单位垫付中",
                negative.name, negative.employee_no
            )
        );
    });
    assert!(
        check.blockers.is_empty(),
        "已记欠款的行不算拦阻的原因：{:?}",
        check.blockers
    );
    // 没有拦阻的原因，确认键能点（这条用例只核对确认框，不真封账）
    let _unused = cx.update_window(*window, |_, window, cx| {
        window.render_frame(cx);
        assert_ne!(
            window.find("close-confirm").disabled(),
            Some(true),
            "确认键能点"
        );
    });
    click(*window, "dialog-cancel", cx);
    settle(*window, page, cx);
}

/// 下个月工资够扣了：自动补扣欠款，页面有补扣提醒；补差清单里那笔"补扣欠款"标"系统生成"、
/// 不能在这里作废。
#[gpui_kit::test]
fn a_recovered_arrears_gets_its_banner_and_the_auto_record_cannot_be_voided(
    cx: &mut TestAppContext,
) {
    let env = setup(cx, "300.00");
    let yi = env.yi;
    // 乙下个月的月标准涨到 10,000.00：实发够扣，欠款自动补扣
    let mut standard = hr_domain::pay_model::SalaryStandard {
        id: hr_domain::pay_model::SalaryStandardId(0),
        employee_id: yi,
        method: PayMethod::Monthly,
        effective_from: YearMonth::parse("2027-04").expect("测试年月有效"),
        effective_to: None,
        amount_cents: yuan("10,000.00"),
        source: StandardSource::Manual,
        note: String::new(),
        voided: false,
    };
    env.service
        .save_salary_standard(&mut standard)
        .expect("登记新的月标准");
    env.service
        .create_period(month(NEXT_MONTH), day(NEXT_MONTH_PAY_DATE), None)
        .expect("新建下个月的工资月份");
    env.service
        .calculate_payroll(month(NEXT_MONTH))
        .expect("计算下个月");
    sync_page(env.window, &env.shell, &env.page, cx);
    // 页面还停在 2027-03；切到 2027-04
    let _unused = cx.update_window(env.window, |_, window, cx| {
        env.page.update(cx, |page, cx| {
            page.show_month(month(NEXT_MONTH), window, cx)
        });
    });
    settle(env.window, &env.page, cx);

    // 补扣提醒的文字照约定
    let warnings = state(&env.page, cx, |page, _| {
        page.view()
            .expect("工资表")
            .warnings
            .iter()
            .map(|warning| warning.kind)
            .collect::<Vec<_>>()
    });
    assert!(
        warnings.contains(&WarningKind::ArrearsRecovered),
        "场景本身：乙这个月被自动补扣了：{warnings:?}"
    );
    let banners = state(&env.page, cx, |page, _| page.banner_texts());
    let recovered = banners
        .iter()
        .find(|(id, _)| *id == "payroll-banner-arrears-recovered")
        .map(|(_, text)| text.clone())
        .expect("有补扣提醒的横幅");
    assert_eq!(
        recovered,
        "本月已按欠款余额自动补扣 1 人，金额见「一次性发放与补差」清单，实发里已经扣掉。",
        "补扣提醒的文字：{recovered}"
    );
    // 乙的实发不再为负（补扣扣的是"补扣前实发"的一部分）
    let net = amount(&env.service, month(NEXT_MONTH), yi, pay_item::NET_PAY);
    assert!(
        net.is_some_and(|cents| cents > 0),
        "补扣之后实发为正：{net:?}"
    );

    // 补差清单：那笔"补扣欠款"标"系统生成"，不能作废
    click(env.window, "payroll-adjust", cx);
    settle(env.window, &env.page, cx);
    let list = state(&env.page, cx, |page, _| {
        page.adjust_list_form().expect("清单开着").clone()
    });
    let ix = list.read_with(cx, |form, _| {
        form.ix_of(yi, AdjustmentKind::BackDeduct)
            .expect("清单里有那笔补扣")
    });
    let _unused = cx.update_window(env.window, |_, window, cx| {
        list.update(cx, |form, cx| form.select(ix, cx));
        window.render_frame(cx);
    });
    let _unused = cx.update_window(env.window, |_, window, cx| {
window.render_frame(cx);
        assert_eq!(
            texts_in(window, ElementId::from(("adjust-status", ix))).join(""),
            "系统生成",
            "状态那一格标\"系统生成\""
        );
        assert_eq!(
            texts_in(window, "adjust-list-auto-note").join(""),
            "其中 1 笔「补扣欠款」是系统生成的，随每次重算对账，不能在这里修改或作废；欠款的构成到「社保 → 参保信息」页的欠款余额块看。",
            "说明文字交代去向"
        );
        assert_eq!(
            window.find("adjust-void").disabled(),
            Some(true),
            "\"作废…\"对系统生成的补扣是灰的"
        );
        assert_eq!(
            window.find("adjust-edit").disabled(),
            Some(true),
            "\"修改…\"也是灰的：改了会被下一次重算按余额写回来"
        );
    });
    // 点了也什么都不发生（第二道）：确认框不开
    click(env.window, "adjust-void", cx);
    settle(env.window, &env.page, cx);
    let _unused = cx.update_window(env.window, |_, window, cx| {
        assert!(
            window.try_find("adjust-void-confirm").is_none(),
            "系统生成的补扣不给作废的确认框"
        );
        window.click("dialog-close", cx);
    });
    settle(env.window, &env.page, cx);
}

// ---------------------------------------------------------------------------
// 导出社保缴费明细
// ---------------------------------------------------------------------------

/// "社保明细…"：直接调页面的导出方法把文件写到测试目录（对话框、选路径那几步照工资表导出的
/// 同一套流程）；完成提示带人数和行数，日志照记。内容本身的逐列读回在服务层的
/// `tests/pay_social_export.rs`（hr-ui 的测试不引 Excel 读的依赖）。
#[gpui_kit::test]
fn the_social_detail_export_writes_the_file_and_counts_people_and_rows(cx: &mut TestAppContext) {
    let env = setup(cx, "10,000.00");
    struct Files(PathBuf);
    let dir = {
        let path = std::env::temp_dir().join(format!(
            "hr_sys_ui_pay_social_files_{}_1",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("建临时目录");
        Files(path)
    };
    let target = dir.0.join("社保缴费明细.xlsx");
    let _unused = cx.update_window(env.window, |_, window, cx| {
        env.page.update(cx, |page, cx| {
            page.export_social_detail_to(target.clone(), false, window, cx);
            assert!(page.busy(), "导出期间是忙的");
        });
    });
    settle(env.window, &env.page, cx);
    assert!(target.is_file(), "导出的文件要写出来：{}", target.display());
    let (exported, notice) = state(&env.page, cx, |page, _| {
        (
            page.social_exported().cloned(),
            page.social_export_notice().map(str::to_string),
        )
    });
    let exported = exported.expect("导出的结果");
    assert_eq!(exported.employees, 2, "两个人都有参保记录");
    assert_eq!(exported.rows, 8, "每人四个险种，各一行");
    assert_eq!(exported.path, target, "写到的就是传入的路径");
    assert_eq!(
        notice.as_deref(),
        Some("已导出 2027 年 3 月社保缴费明细：2 人、8 行"),
        "完成提示带人数和行数：{notice:?}"
    );
    let logs = audits(
        &env.service,
        codes::audit::EXPORT,
        codes::entity::PAY_PERIOD,
    );
    assert!(
        logs.iter()
            .any(|entry| entry.summary == "导出 2027-03 社保缴费明细：2 人、8 行"),
        "日志不写金额不写路径：{:?}",
        logs.iter().map(|entry| &entry.summary).collect::<Vec<_>>()
    );
    let _ = std::fs::remove_dir_all(&dir.0);
}

/// 0 人 0 行：这个月没有人参保（或者参数没设置齐）——给的是提醒，不是错误，文件照样写出空表。
#[gpui_kit::test]
fn exporting_a_month_without_enrollments_warns_instead_of_failing(cx: &mut TestAppContext) {
    // 只有员工和参数，没有参保：明细是 0 人 0 行
    let service = empty_service(PREFIX);
    let (jia, _yi) = drill_people(&service, "10,000.00");
    seed_rules(&service);
    let _ = jia;
    service.enable_social_auto().expect("启用社保自动计算");
    service
        .create_period(month(MONTH), day(MONTH_PAY_DATE), None)
        .expect("新建工资月份");
    service.calculate_payroll(month(MONTH)).expect("计算");
    let (window, _shell, page) = open_payroll(service, cx);
    settle(window, &page, cx);
    let dir =
        std::env::temp_dir().join(format!("hr_sys_ui_pay_social_empty_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let target = dir.join("空的明细.xlsx");
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.export_social_detail_to(target.clone(), false, window, cx)
        });
    });
    settle(window, &page, cx);
    assert!(
        target.is_file(),
        "空明细的文件照样写出：{}",
        target.display()
    );
    let (exported, notice) = state(&page, cx, |page, _| {
        (
            page.social_exported().cloned(),
            page.social_export_notice().map(str::to_string),
        )
    });
    let exported = exported.expect("导出的结果");
    assert_eq!(exported.employees, 0);
    assert_eq!(exported.rows, 0);
    assert!(
        notice
            .as_deref()
            .is_some_and(|text| text.contains("没有参保记录") && text.contains("参数还没设置齐")),
        "0 人 0 行给的是提醒：{notice:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 无障碍
// ---------------------------------------------------------------------------

/// 覆盖对话框、恢复确认框、补差清单叠在页面上时，激活无障碍画帧不撞号
/// （照 `tests/a11y_ids.rs` 的做法：`simulate_accessibility_activation` 之后画帧）。
#[gpui_kit::test]
fn dialogs_over_the_payroll_page_build_a_unique_accessibility_tree(cx: &mut TestAppContext) {
    let env = setup(cx, "300.00");
    let mut visual = VisualTestContext::from_window(env.window, cx);
    visual.simulate_accessibility_activation();
    let draw = |window: AnyWindowHandle, cx: &mut TestAppContext| {
        let _unused = cx.update_window(window, |_, window, cx| {
            for _ in 0..3 {
                window.render_frame(cx);
            }
        });
    };
    draw(env.window, cx);

    // 选中计算格（工具条多出两个按钮）、打开覆盖对话框、保存成功
    let row = row_of(&env.page, "测试甲", cx);
    let pension = column_of(&env.page, pay_item::SOCIAL_PENSION, cx);
    select_cell(env.window, &env.page, row, pension, cx);
    draw(env.window, cx);
    click(env.window, "payroll-social-override", cx);
    settle(env.window, &env.page, cx);
    draw(env.window, cx);
    let _unused = cx.update_window(env.window, |_, window, cx| {
        let form = env
            .page
            .read(cx)
            .social_override_form()
            .expect("对话框开着")
            .clone();
        form.update(cx, |form, cx| {
            form.set_amount("300.00", window, cx);
            form.set_reason("补缴分摊（编造）", window, cx);
        });
    });
    click(env.window, "social-override-confirm", cx);
    settle(env.window, &env.page, cx);
    draw(env.window, cx);

    // "恢复系统数"的确认框（带原因输入）
    select_cell(env.window, &env.page, row, pension, cx);
    click(env.window, "payroll-social-restore", cx);
    settle(env.window, &env.page, cx);
    draw(env.window, cx);
    click(env.window, "dialog-cancel", cx);
    settle(env.window, &env.page, cx);

    // 补差清单里选中系统生成的补扣（"系统生成"的标签和不能作废的灰按钮一起画）
    click(env.window, "payroll-adjust", cx);
    settle(env.window, &env.page, cx);
    draw(env.window, cx);
    let _unused = cx.update_window(env.window, |_, window, cx| {
        window.click("dialog-close", cx);
    });
    settle(env.window, &env.page, cx);
}
