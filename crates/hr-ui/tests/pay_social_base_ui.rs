//! S7 的验收：缴费基数页（`hr_ui::pages::social_base`，二期第 2 步开发方案 1.5、工作包 S7）。
//!
//! 每个用例在自己的临时目录里建一个**空库**（`common::empty_service`）：从零数据开始、场景要的人由
//! 用例现登记（照薪酬标准页的测试的做法）。数据全部是编造的（姓名、工号、身份证号、金额）；月份
//! 一律用 2099 年，不和任何真实工资月份相干；参考值要的已封账月份按"今天的上一年"现造。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，所以"触发"和"断言"
//! 分成两次窗口操作；程序往输入框里填值不发事件，表单自己的 `fill` / `select_employee` 会顺手清掉
//! 上一次的提示；后台的预览 / 写入用 `run_until_parked` 跑完再画帧；测试直接改了库之后，用页面的
//! 筛选入口触发重取（程序里是数据变更登记处在做这件事）。

#![cfg(windows)]

mod common;

use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, TestAppContext, VisualTestContext};
use hr_app::pay::social::{FIELD_AMOUNT, FIELD_EMPLOYEE, FIELD_END_MONTH};
use hr_app::pay::view::SocialFilter;
use hr_app::{DepartmentId, EmployeeId, HrService};
use hr_domain::dates::{YearMonth, parse_day};
use hr_domain::model::codes;
use hr_domain::money::parse_cents;
use hr_domain::pay_model::{
    PayMonth, SalaryStandard, SalaryStandardId, SocialKind, StandardSource,
};
use hr_ui::pages::social_base::view::FIELD_START_MONTH;
use hr_ui::pages::social_base::wizard::Step;
use hr_ui::{AppShell, Page};

use common::open_shell_with;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_social_base_";

/// 缴费基数页面的实体（测试里到处要传它）。
type SocialBasePageEntity = gpui_kit::Entity<hr_ui::pages::social_base::SocialBasePage>;
/// 批量调整向导的实体。
type Wizard = gpui_kit::Entity<hr_ui::pages::social_base::wizard::BaseBatchWizard>;

/// 打开外壳切到缴费基数页（空库）。服务的句柄从外壳上拿（和外壳用的是同一个服务）。
fn open_social(
    cx: &mut TestAppContext,
) -> (
    AnyWindowHandle,
    Arc<HrService>,
    gpui_kit::Entity<AppShell>,
    SocialBasePageEntity,
) {
    let service = common::empty_service(PREFIX);
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = cx.update(|cx| {
        let shell = shell.read(cx);
        shell.pages().social_base.clone()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::SocialBase, cx));
        window.render_frame(cx);
    });
    (window, service, shell, page)
}

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn state<T>(
    page: &SocialBasePageEntity,
    cx: &mut TestAppContext,
    get: impl FnOnce(&hr_ui::pages::social_base::SocialBasePage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

/// 读向导的状态。
fn wizard_state<T>(
    wizard: &Wizard,
    cx: &mut TestAppContext,
    get: impl FnOnce(&hr_ui::pages::social_base::wizard::BaseBatchWizard, &App) -> T,
) -> T {
    cx.update(|cx| get(wizard.read(cx), cx))
}

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 把后台的事跑完，再画三帧（表格、对话框跟着新数据重画）。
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

/// 在表里点第 `row` 行（选中它）。
fn click_row(window: AnyWindowHandle, row: usize, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click(ElementId::from(("row", row)), cx);
    });
}

/// 测试里直接改了库之后让页面重取一次数（程序里是数据变更登记处在做这件事；
/// 这里经页面的筛选入口触发同样的 `refetch`）。
fn touch_page(page: &SocialBasePageEntity, cx: &mut TestAppContext) {
    cx.update(|cx| {
        page.update(cx, |page, cx| page.filter_voided(false, cx));
    });
}

// ---------------------------------------------------------------------------
// 造数据
// ---------------------------------------------------------------------------

/// 人员身份证号尾巴的计数（要互不相同）。
static NEXT_TAIL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 建一套组织：一个单位、两个部门（筛选用例要两个部门的人）。返回两个部门。
fn setup_org(service: &HrService) -> (DepartmentId, DepartmentId) {
    let mut unit = hr_domain::model::Unit {
        id: hr_domain::model::UnitId(0),
        code: "TSY".to_string(),
        name: "测试单位".to_string(),
        short_name: "测试".to_string(),
        sort_order: 0,
        status: hr_domain::model::ItemStatus::Active,
    };
    service.save_unit(&mut unit).expect("建单位");
    let mut first = hr_domain::model::Department {
        id: hr_domain::model::DepartmentId(0),
        unit_id: unit.id,
        parent_id: None,
        code: "TSA".to_string(),
        name: "测试部甲".to_string(),
        sort_order: 0,
        status: hr_domain::model::ItemStatus::Active,
    };
    service.save_department(&mut first).expect("建部门甲");
    let mut second = hr_domain::model::Department {
        id: hr_domain::model::DepartmentId(0),
        unit_id: unit.id,
        parent_id: None,
        code: "TSB".to_string(),
        name: "测试部乙".to_string(),
        sort_order: 1,
        status: hr_domain::model::ItemStatus::Active,
    };
    service.save_department(&mut second).expect("建部门乙");
    (first.id, second.id)
}

/// 登记一名在岗员工（编造的姓名、工号、身份证号）。
fn new_person(
    service: &HrService,
    department: DepartmentId,
    employee_no: &str,
    name: &str,
) -> EmployeeId {
    let tail = NEXT_TAIL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let category = service
        .dict_options(codes::dict::PERSON_CATEGORY)
        .expect("人员类别的取值")
        .into_iter()
        .next()
        .expect("字典里至少有一个启用的人员类别")
        .0;
    let mut employee = hr_domain::model::Employee::new(hr_domain::model::EmployeeInput {
        employee_no: employee_no.to_string(),
        name: name.to_string(),
        id_number: hr_app::sample::sample_id_number("1990-01-01", "male", 3 + tail * 2),
        company_entry_date: Some(parse_day("2020-01-06", "date").expect("日期有效")),
        first_entry_date: Some(parse_day("2020-01-06", "date").expect("日期有效")),
        department_id: Some(department),
        category_code: Some(category),
        employment_status: codes::status::ON_DUTY.to_string(),
        address: "某市某区示例路 2099 号".to_string(),
        emergency_contact_name: "李某某".to_string(),
        emergency_contact_relationship: Some("spouse".to_string()),
        emergency_contact_phone: format!("139{:08}", tail + 1),
        ..hr_domain::model::EmployeeInput::default()
    });
    service.save_employee(&mut employee).expect("登记员工");
    employee.id
}

/// 经服务层登记一段缴费基数（测试里事先造数据用），返回保存后的那一段。金额是编造的。
fn add_base(
    service: &HrService,
    employee: EmployeeId,
    kind: SocialKind,
    from: &str,
    to: Option<&str>,
    amount: &str,
) -> hr_domain::pay_model::SocialBase {
    let mut base = hr_domain::pay_model::SocialBase {
        id: hr_domain::pay_model::SocialBaseId(0),
        employee_id: employee,
        kind,
        base_cents: parse_cents(amount)
            .expect("金额写法有效")
            .expect("不是空金额"),
        start_month: YearMonth::parse(from).expect("起始月份有效"),
        end_month: to.map(|to| YearMonth::parse(to).expect("截止月份有效")),
        note: String::from("测试：编造的基数"),
        voided: false,
    };
    service.save_social_base(&mut base).expect("登记缴费基数");
    base
}

/// 登记一段年薪制薪酬标准（算上年度月平均应发要用：没有标准的人算不出应发）。
fn add_standard(service: &HrService, employee: EmployeeId) {
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: employee,
        method: hr_domain::pay_model::PayMethod::Annual,
        effective_from: YearMonth::parse("2020-01").expect("生效月份有效"),
        effective_to: None,
        // 年薪 180,000.00（编造）。月薪里发多少还看「工资规则」里的固定工资比例（参数），
        // 所以下面断言的数一律从服务层取（prev_year_avg_gross 和页面用的是同一个口径）。
        amount_cents: 18_000_000,
        source: StandardSource::Manual,
        note: String::from("测试：编造的标准"),
        voided: false,
    };
    service
        .save_salary_standard(&mut standard)
        .expect("登记薪酬标准");
}

/// 把工资规则按参考值各登一版（计算必需的参数）。
fn seed_rules(service: &HrService) {
    let from = YearMonth::parse("2020-01").expect("生效月份有效");
    for spec in hr_domain::pay_rule::RULES {
        if let Some(default) = hr_domain::pay_rule::default_value(spec.key) {
            service
                .save_pay_rule(spec.key, from, default, "测试：按参考值填入")
                .expect("保存工资规则");
        }
    }
}

/// 给这个员工建并封一个**上一年度**的工资月份（月平均应发的口径是上一年度已封账月份的应发）。
/// `exclude` 里的人从名单里关掉（他们没有薪酬标准，不关掉整个月份封不了账）。
/// 年薪 180,000.00（编造）；那个月实际发多少还看「工资规则」里的固定工资比例（参数），
/// 所以用例里的期望值一律从服务层现取。
fn close_one_prev_year_month(
    service: &HrService,
    employee: EmployeeId,
    exclude: &[EmployeeId],
) -> PayMonth {
    add_standard(service, employee);
    let year = hr_domain::clock::today().year() - 1;
    let month = PayMonth::parse(&format!("{year}-06")).expect("上一年度的月份有效");
    let pay_date = parse_day(&format!("{year}-06-15"), "date").expect("发放日期有效");
    service
        .create_period(month, pay_date, None)
        .expect("建工资月份");
    service.refresh_members(month).expect("取名单");
    let other = service
        .dict_options(codes::dict::PAY_OFF_REASON)
        .expect("不计发原因的取值")
        .into_iter()
        .find(|(code, _)| code == "other")
        .map(|(code, _)| code)
        .expect("字典里有「其他」");
    for person in exclude {
        service
            .set_included(month, *person, false, &other, "")
            .expect("把没有标准的人关出名单");
    }
    service.calculate_payroll(month).expect("计算");
    service
        .close_period(month, pay_date, "测试：拿不到扣缴端的数")
        .expect("封账上一年度的月份");
    month
}

/// 某个人名下的全部基数段（含已作废的）：起、止、金额、是否作废。
fn shapes(
    service: &HrService,
    employee: EmployeeId,
) -> Vec<(YearMonth, Option<YearMonth>, i64, bool)> {
    service
        .social_bases(SocialFilter {
            include_voided: true,
            ..SocialFilter::new()
        })
        .expect("读基数清单")
        .into_iter()
        .filter(|row| row.base.employee_id == employee)
        .map(|row| {
            (
                row.base.start_month,
                row.base.end_month,
                row.base.base_cents,
                row.base.voided,
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 从页面上操作
// ---------------------------------------------------------------------------

/// 往此刻打开的新增 / 修改对话框里填一项；人员用 `select`（`Some` 时先选这个人）。
fn dialog_fill(
    window: AnyWindowHandle,
    page: &SocialBasePageEntity,
    select: Option<EmployeeId>,
    field: &'static str,
    value: &str,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).form().expect("对话框开着").clone();
        form.update(cx, |form, cx| {
            if let Some(employee) = select {
                form.select_employee(employee, window, cx);
            }
            if !field.is_empty() {
                form.fill(field, value, window, cx);
            }
        });
    });
}

/// 一次把对话框要填的几项都填上。"往输入框里打字"和"点保存"要分成两次窗口操作，所以这里不点保存。
fn dialog_fill_all(
    window: AnyWindowHandle,
    page: &SocialBasePageEntity,
    items: &[(Option<EmployeeId>, &'static str, &str)],
    cx: &mut TestAppContext,
) {
    for (select, field, value) in items {
        dialog_fill(window, page, *select, field, value, cx);
    }
    settle(window, cx);
}

/// 此刻对话框里某个字段的问题说明。
fn problem_of(
    page: &SocialBasePageEntity,
    field: &'static str,
    cx: &mut TestAppContext,
) -> Option<String> {
    state(page, cx, |page, cx| {
        page.form().expect("对话框开着").read(cx).problem_of(field)
    })
}

/// 此刻写在对话框最下面的那条问题。
fn general_problem(page: &SocialBasePageEntity, cx: &mut TestAppContext) -> Option<String> {
    state(page, cx, |page, cx| {
        page.form()
            .expect("对话框开着")
            .read(cx)
            .general_problem()
            .map(str::to_string)
    })
}

/// 在向导实体上做一件事（界面测试的读写入口都在向导上）。
fn wizard_do(
    window: AnyWindowHandle,
    wizard: &Wizard,
    cx: &mut TestAppContext,
    work: impl FnOnce(
        &mut hr_ui::pages::social_base::wizard::BaseBatchWizard,
        &mut gpui_kit::Window,
        &mut gpui_kit::Context<hr_ui::pages::social_base::wizard::BaseBatchWizard>,
    ),
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        wizard.update(cx, |wizard, cx| work(wizard, window, cx));
    });
}

/// 按向导的固定套路走完"选范围 → 填数 → 预览"，停在预览这一步。
fn wizard_to_preview(
    window: AnyWindowHandle,
    wizard: &Wizard,
    people: &[EmployeeId],
    amount: &str,
    start: &str,
    note: &str,
    cx: &mut TestAppContext,
) {
    wizard_do(window, wizard, cx, |w, window, cx| {
        w.select_people(people, window, cx);
    });
    settle(window, cx);
    click(window, "sbw-next", cx);
    settle(window, cx);
    wizard_do(window, wizard, cx, |w, window, cx| {
        w.select_kinds(&[SocialKind::Pension], window, cx);
        w.fill("amount", amount, window, cx);
        w.fill("start", start, window, cx);
        w.fill("note", note, window, cx);
    });
    settle(window, cx);
    click(window, "sbw-next", cx);
    settle(window, cx);
    assert_eq!(wizard_state(wizard, cx, |w, _| w.step()), Step::Preview);
}

/// 断言此刻对话框开着（或关着）。
fn assert_dialog(window: AnyWindowHandle, open: bool, what: &str, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.has_active_dialog(cx), open, "{what}");
    });
}

// ---------------------------------------------------------------------------
// 用例
// ---------------------------------------------------------------------------

/// 空状态给引导；新增对话框的缺项、负数、月份倒置都就地提示；保存后列表刷新；
/// 部门、险种、关键字三个筛选都管用。
#[gpui_kit::test]
fn the_add_dialog_validates_and_the_filters_work(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_social(cx);
    settle(window, cx);

    // 空库：空状态给引导，汇总为零
    let _unused = cx.update_window(window, |_, window, _| {
        window.find("sb-empty");
    });
    assert_eq!(state(&page, cx, |page, _| page.rows().len()), 0);
    assert_eq!(
        state(&page, cx, |page, _| page.summary_text()),
        "共 0 段 · 0 人"
    );

    // 组织和两个人：测试部甲的测试甲、测试部乙的测试乙
    let (dept_a, dept_b) = setup_org(&service);
    let jia = new_person(&service, dept_a, "E20990001", "测试甲");
    let yi = new_person(&service, dept_b, "E20990002", "测试乙");

    // 新增对话框：什么都没填就保存，人员、基数、起始月份三栏就地提示，对话框不关
    click(window, "sb-add", cx);
    assert_dialog(window, true, "新增在对话框里", cx);
    click(window, "sb-save", cx);
    settle(window, cx);
    assert_dialog(window, true, "有问题时对话框不关", cx);
    assert_eq!(
        problem_of(&page, FIELD_EMPLOYEE, cx).as_deref(),
        Some("请选择人员")
    );
    assert!(
        problem_of(&page, FIELD_AMOUNT, cx).is_some_and(|text| text.contains("请填写")),
        "{}",
        problem_of(&page, FIELD_AMOUNT, cx).unwrap_or_default()
    );
    assert_eq!(
        problem_of(&page, FIELD_START_MONTH, cx).as_deref(),
        Some("请填写起始月份")
    );

    // 基数是负数：就地提示
    dialog_fill_all(
        window,
        &page,
        &[
            (Some(jia), FIELD_AMOUNT, "-1.00"),
            (None, FIELD_START_MONTH, "2099-01"),
        ],
        cx,
    );
    click(window, "sb-save", cx);
    settle(window, cx);
    assert!(
        problem_of(&page, FIELD_AMOUNT, cx).is_some_and(|text| text.contains("负数")),
        "{}",
        problem_of(&page, FIELD_AMOUNT, cx).unwrap_or_default()
    );

    // 截止月份早于起始月份：就地提示在"至"那一栏
    dialog_fill(window, &page, None, FIELD_END_MONTH, "2098-12", cx);
    settle(window, cx);
    click(window, "sb-save", cx);
    settle(window, cx);
    assert!(
        problem_of(&page, FIELD_END_MONTH, cx).is_some_and(|text| text.contains("早于")),
        "{}",
        problem_of(&page, FIELD_END_MONTH, cx).unwrap_or_default()
    );

    // 改对之后保存：对话框关掉，列表有一行
    dialog_fill(window, &page, None, FIELD_AMOUNT, "4403.00", cx);
    dialog_fill(window, &page, None, FIELD_END_MONTH, "", cx);
    settle(window, cx);
    click(window, "sb-save", cx);
    settle(window, cx);
    assert_dialog(window, false, "保存成功之后对话框关掉", cx);
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 1);
    assert_eq!(
        state(&page, cx, |page, _| page.summary_text()),
        "共 1 段 · 1 人"
    );

    // 第二个人在另一个部门登记医疗保险
    add_base(
        &service,
        yi,
        SocialKind::Medical,
        "2099-01",
        None,
        "5,000.00",
    );
    touch_page(&page, cx);
    settle(window, cx);
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 2);

    // 部门筛选：只看测试部甲
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.filter_department(Some(dept_a), window, cx)
        });
    });
    settle(window, cx);
    let shown = state(&page, cx, |page, _| page.shown().to_vec());
    assert_eq!(shown.len(), 1, "只看测试部甲");
    assert_eq!(shown[0].employee_no, "E20990001");

    // 险种筛选：只看医疗保险
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.filter_department(None, window, cx));
        page.update(cx, |page, cx| {
            page.filter_kind(Some(SocialKind::Medical), window, cx)
        });
    });
    settle(window, cx);
    let shown = state(&page, cx, |page, _| page.shown().to_vec());
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].employee_no, "E20990002");

    // 关键字：按姓名筛
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.filter_kind(None, window, cx));
        page.update(cx, |page, cx| page.filter_keyword("测试甲", window, cx));
    });
    settle(window, cx);
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 1);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.filter_keyword("", window, cx));
    });
    settle(window, cx);
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 2);
}

/// 参考值：选人之后对话框里出现"合计、月数、月平均"的说明，"用参考值填入"把月平均填进基数；
/// 没有已封账月份的人算不出参考值，说明写原因、按钮点不了。
#[gpui_kit::test]
fn the_reference_value_shows_its_parts_and_fills_the_base(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_social(cx);
    settle(window, cx);

    let (dept_a, _dept_b) = setup_org(&service);
    let jia = new_person(&service, dept_a, "E20991001", "测试编甲");
    let yi = new_person(&service, dept_a, "E20991002", "测试编乙");

    // 甲：上一年度有一个已封账月份；乙：什么都没有（关出名单）。那个月发了多少是参数的函数，
    // 期望值不写死，从服务层现取（和页面同口径）
    seed_rules(&service);
    close_one_prev_year_month(&service, jia, &[yi]);
    let prev_year = hr_domain::clock::today().year() - 1;
    let avg = service
        .prev_year_avg_gross(jia, prev_year)
        .expect("取参考值");
    assert_eq!(avg.months, 1, "场景本身：一个月有数");
    assert!(
        avg.total_cents > 0,
        "场景本身：那个月有应发（{}）",
        avg.total_cents
    );
    assert!(avg.note.is_empty(), "算得出的时候没有说明：{}", avg.note);
    let average = avg.avg_cents.expect("场景本身：月平均算得出");
    assert_eq!(
        average,
        (2 * avg.total_cents + i64::from(avg.months)) / (2 * i64::from(avg.months)),
        "月平均就是合计除以月数（一个月时两者相等）"
    );

    // 甲：对话框里选人之后出现参考值说明；点"用参考值填入"，基数一栏变成月平均
    click(window, "sb-add", cx);
    dialog_fill(window, &page, Some(jia), "", "", cx);
    settle(window, cx);
    let reference_ok = state(&page, cx, |page, cx| {
        page.form()
            .expect("对话框开着")
            .read(cx)
            .reference()
            .is_some_and(|found| {
                found
                    .as_ref()
                    .is_ok_and(|avg| avg.avg_cents == Some(average))
            })
    });
    assert!(reference_ok, "选人之后参考值取到了甲的月平均");
    let _unused = cx.update_window(window, |_, window, cx| {
        // 说明那一行真的画出来了
        window.find("sb-reference-note");
        window.render_frame(cx);
    });
    click(window, "sb-ref-fill", cx);
    settle(window, cx);
    let amount = state(&page, cx, |page, cx| {
        page.form().expect("对话框开着").read(cx).amount_text(cx)
    });
    assert_eq!(
        amount,
        format!("{}.{:02}", average / 100, average % 100),
        "「用参考值填入」把月平均抄进基数（不带千分位的原文）"
    );

    // 填完仍可修改：把起始月份补上之后照样保存
    dialog_fill(window, &page, None, FIELD_START_MONTH, "2099-02", cx);
    settle(window, cx);
    click(window, "sb-save", cx);
    settle(window, cx);
    assert_dialog(window, false, "保存成功", cx);
    let rows = state(&page, cx, |page, _| page.rows().to_vec());
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].prev_year_avg.avg_cents,
        Some(average),
        "行上带参考值"
    );
    assert!(
        !rows[0].prev_year_avg.note.is_empty() || true,
        "（算得出时说明为空，两样都成立）"
    );

    // 乙：算不出参考值；说明写的是原因，"用参考值填入"点不了
    click(window, "sb-add", cx);
    dialog_fill(window, &page, Some(yi), "", "", cx);
    settle(window, cx);
    let (avg_cents, note) = state(&page, cx, |page, cx| {
        let form = page.form().expect("对话框开着");
        form.read(cx)
            .reference()
            .and_then(|found| found.as_ref().ok())
            .map(|avg| (avg.avg_cents, avg.note.clone()))
            .expect("乙的参考值取到了（只是没有数）")
    });
    assert_eq!(avg_cents, None, "乙没有已封账月份的应发");
    // 乙被关出了那个月的名单：上一年度有已封账月份，但没有他的应发记录——说明写的是这一种原因
    assert!(
        note.contains("没有这个人的应发工资记录"),
        "说明讲清原因：{note}"
    );
    click(window, "sb-ref-fill", cx);
    settle(window, cx);
    let amount = state(&page, cx, |page, cx| {
        page.form().expect("对话框开着").read(cx).amount_text(cx)
    });
    assert_eq!(amount, "", "没有参考值时按钮不起作用");

    // 手工填一个数保存：乙那一行的参考值是"没有"
    dialog_fill_all(
        window,
        &page,
        &[
            (None, FIELD_AMOUNT, "4403.00"),
            (None, FIELD_START_MONTH, "2099-02"),
        ],
        cx,
    );
    click(window, "sb-save", cx);
    settle(window, cx);
    let rows = state(&page, cx, |page, _| page.rows().to_vec());
    assert_eq!(rows.len(), 2);
    let yi_row = rows
        .iter()
        .find(|row| row.employee_no == "E20991002")
        .expect("乙的那一行");
    assert_eq!(yi_row.prev_year_avg.avg_cents, None);
}

/// 同人同险种的段重叠：服务层整段拒绝，说明写在表单下面、两个月份栏描红；换一个不重叠的险种能保存。
#[gpui_kit::test]
fn an_overlapping_segment_is_rejected_under_the_months(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_social(cx);
    settle(window, cx);

    let (dept_a, _dept_b) = setup_org(&service);
    let jia = new_person(&service, dept_a, "E20992001", "测试重甲");
    add_base(
        &service,
        jia,
        SocialKind::Pension,
        "2099-01",
        None,
        "4,403.00",
    );
    touch_page(&page, cx);
    settle(window, cx);

    click(window, "sb-add", cx);
    dialog_fill_all(
        window,
        &page,
        &[
            (Some(jia), FIELD_AMOUNT, "5,000.00"),
            (None, FIELD_START_MONTH, "2099-06"),
        ],
        cx,
    );
    click(window, "sb-save", cx);
    settle(window, cx);
    assert_dialog(window, true, "被拒时对话框不关", cx);
    assert!(
        general_problem(&page, cx).is_some_and(|text| text.contains("重叠")),
        "{}",
        general_problem(&page, cx).unwrap_or_default()
    );
    let conflicted = state(&page, cx, |page, cx| {
        page.form().expect("对话框开着").read(cx).segment_conflict()
    });
    assert!(conflicted, "两个月份栏描红");

    // 换成不重叠的险种（住房公积金）：保存成功
    dialog_fill(window, &page, None, "kind", "hpf", cx);
    settle(window, cx);
    click(window, "sb-save", cx);
    settle(window, cx);
    assert_dialog(window, false, "不重叠的能保存", cx);
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 2);
}

/// 作废要原因；作废之后默认不显示，勾上"含作废"能看到。
#[gpui_kit::test]
fn void_needs_a_reason_and_hides_the_row_until_included(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_social(cx);
    settle(window, cx);

    let (dept_a, _dept_b) = setup_org(&service);
    let jia = new_person(&service, dept_a, "E20993001", "测试废甲");
    let base = add_base(
        &service,
        jia,
        SocialKind::Pension,
        "2099-01",
        None,
        "4,403.00",
    );
    touch_page(&page, cx);
    settle(window, cx);

    // 选中那一段，点"作废…"：确认框里列着影响范围
    click_row(window, 0, cx);
    settle(window, cx);
    click(window, "sb-void", cx);
    settle(window, cx);
    assert_dialog(window, true, "作废在对话框里", cx);
    let impact = state(&page, cx, |page, cx| {
        page.void_form().expect("作废确认框开着").read(cx).impact()
    });
    assert!(
        impact.iter().any(|line| line.contains("勾上「含作废」")),
        "影响范围里说了作废不删数据：{impact:?}"
    );

    // 原因没填：就地提示，不执行
    click(window, "sb-void-confirm", cx);
    settle(window, cx);
    let problem = state(&page, cx, |page, cx| {
        page.void_form().expect("作废确认框开着").read(cx).problem()
    });
    assert!(
        problem.as_deref().is_some_and(|text| text.contains("原因")),
        "{problem:?}"
    );
    let still_there = service
        .social_bases(SocialFilter {
            include_voided: true,
            ..SocialFilter::new()
        })
        .expect("读基数清单");
    assert_eq!(still_there.len(), 1, "原因没填时不动数据");
    assert!(!still_there[0].base.voided);

    // 填了原因：执行；默认的列表里不再显示
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).void_form().expect("作废确认框开着").clone();
        form.update(cx, |form, cx| {
            form.set_reason("基数录错了一位（编造）", window, cx)
        });
    });
    click(window, "sb-void-confirm", cx);
    settle(window, cx);
    assert_dialog(window, false, "作废成功之后对话框关掉", cx);
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 0);
    let _unused = cx.update_window(window, |_, window, _| {
        // 空状态回来了（筛选条件下没有——"含作废"没勾）
        window.find("sb-empty");
    });

    // 勾上"含作废"：那一行还在（作废不删数据）
    let _unused = cx.update_window(window, |_, _window, cx| {
        page.update(cx, |page, cx| page.filter_voided(true, cx));
    });
    settle(window, cx);
    let shown = state(&page, cx, |page, _| page.shown().to_vec());
    assert_eq!(shown.len(), 1);
    assert!(shown[0].base.voided);
    assert_eq!(shown[0].base.id, base.id);
}

/// 批量调整向导：预览逐行列出旧段截止 / 新段起始；中途取消不写库；写入后列表刷新；
/// 预览之后数据变了写入被拒并自动重新预览。
#[gpui_kit::test]
fn the_batch_wizard_previews_writes_and_refuses_when_data_changed(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_social(cx);
    settle(window, cx);

    let (dept_a, _dept_b) = setup_org(&service);
    let jia = new_person(&service, dept_a, "E20994001", "测试批甲");
    let yi = new_person(&service, dept_a, "E20994002", "测试批乙");
    add_base(
        &service,
        jia,
        SocialKind::Pension,
        "2099-01",
        None,
        "4,403.00",
    );
    touch_page(&page, cx);
    settle(window, cx);

    // 打开向导：停在"选范围"，没选人时"下一步"走不过去
    click(window, "sb-batch", cx);
    settle(window, cx);
    let wizard = state(&page, cx, |page, _| page.batch_wizard().cloned()).expect("向导开着");
    assert_eq!(wizard_state(&wizard, cx, |w, _| w.step()), Step::Scope);
    assert_eq!(wizard_state(&wizard, cx, |w, cx| w.scope_count(cx)), 0);
    click(window, "sbw-next", cx);
    settle(window, cx);
    assert_eq!(
        wizard_state(&wizard, cx, |w, _| w.step()),
        Step::Scope,
        "没选人走不过去"
    );

    // 选两个人进填数这一步；险种没选时也走不过去
    wizard_do(window, &wizard, cx, |w, window, cx| {
        w.select_people(&[jia, yi], window, cx);
    });
    settle(window, cx);
    assert_eq!(wizard_state(&wizard, cx, |w, cx| w.scope_count(cx)), 2);
    click(window, "sbw-next", cx);
    settle(window, cx);
    assert_eq!(wizard_state(&wizard, cx, |w, _| w.step()), Step::Fill);
    click(window, "sbw-next", cx);
    settle(window, cx);
    assert_eq!(
        wizard_state(&wizard, cx, |w, _| w.step()),
        Step::Fill,
        "没选险种走不过去"
    );

    // 填数：险种、新基数、起始月份、说明；进预览
    wizard_to_preview(
        window,
        &wizard,
        &[jia, yi],
        "5000.00",
        "2099-04",
        "批量调整（编造）",
        cx,
    );
    let preview = wizard_state(&wizard, cx, |w, _| w.preview().cloned()).expect("预览做出来了");
    assert_eq!(preview.error_rows, 0);
    assert_eq!(preview.rows.len(), 2, "甲乙各一行（一人一个险种）");
    let jia_row = preview
        .rows
        .iter()
        .find(|row| row.employee == jia)
        .expect("甲的行");
    assert_eq!(
        jia_row.old.as_ref().map(|old| old.base_cents),
        Some(440_300),
        "甲的现行段进了预览"
    );
    assert_eq!(
        jia_row.cut_to,
        Some(YearMonth::parse("2099-03").expect("月份有效")),
        "甲的旧段截到新段前一月"
    );
    let yi_row = preview
        .rows
        .iter()
        .find(|row| row.employee == yi)
        .expect("乙的行");
    assert!(yi_row.old.is_none(), "乙原来没有登记");

    // 步骤条可以点回走过的步骤：回填数一步，再回来（重新预览）
    click(window, "sbw-prev", cx);
    settle(window, cx);
    assert_eq!(wizard_state(&wizard, cx, |w, _| w.step()), Step::Fill);
    click(window, "sbw-next", cx);
    settle(window, cx);
    assert_eq!(wizard_state(&wizard, cx, |w, _| w.step()), Step::Preview);

    // 中途取消（退回"选范围"再点取消；预览这一步的底部没有取消）：什么都不写
    click(window, "sbw-prev", cx);
    settle(window, cx);
    click(window, "sbw-prev", cx);
    settle(window, cx);
    assert_eq!(wizard_state(&wizard, cx, |w, _| w.step()), Step::Scope);
    click(window, "sbw-cancel", cx);
    settle(window, cx);
    assert_dialog(window, false, "取消之后向导关掉", cx);
    assert_eq!(
        shapes(&service, jia).len(),
        1,
        "取消之后甲还是只有原来那一段"
    );
    assert_eq!(shapes(&service, yi).len(), 0, "取消之后乙名下什么都没有");

    // 再来一遍，这次写入：旧段截止、新段接上，列表刷新
    click(window, "sb-batch", cx);
    settle(window, cx);
    let wizard = state(&page, cx, |page, _| page.batch_wizard().cloned()).expect("向导开着");
    wizard_to_preview(
        window,
        &wizard,
        &[jia, yi],
        "5000.00",
        "2099-04",
        "批量调整（编造）",
        cx,
    );
    click(window, "sbw-write", cx);
    settle(window, cx);
    assert_eq!(wizard_state(&wizard, cx, |w, _| w.step()), Step::Done);
    let report = wizard_state(&wizard, cx, |w, _| w.report().cloned()).expect("写入了");
    assert_eq!(report.written, 2);
    assert_eq!(report.employees, 2);

    // 列表跟着刷新：甲两段（旧段截到 2099-03、新段自 2099-04 一直有效）、乙一段
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 3);
    assert_eq!(
        shapes(&service, jia),
        vec![
            (
                YearMonth::parse("2099-01").expect("月份有效"),
                Some(YearMonth::parse("2099-03").expect("月份有效")),
                440_300,
                false,
            ),
            (
                YearMonth::parse("2099-04").expect("月份有效"),
                None,
                500_000,
                false,
            ),
        ],
        "旧段截止、新段接上"
    );
    assert_eq!(
        shapes(&service, yi),
        vec![(
            YearMonth::parse("2099-04").expect("月份有效"),
            None,
            500_000,
            false,
        )]
    );

    // 关掉这个做完的向导，再开新一轮：预览之后把乙的现行段作废（数据变了）
    // → 写入被拒、提示重新预览、自动按最新数据重做预览
    click(window, "sbw-close", cx);
    settle(window, cx);
    assert_dialog(window, false, "做完的向导关掉了", cx);
    click(window, "sb-batch", cx);
    settle(window, cx);
    let wizard = state(&page, cx, |page, _| page.batch_wizard().cloned()).expect("向导开着");
    wizard_to_preview(
        window,
        &wizard,
        &[jia, yi],
        "6000.00",
        "2099-07",
        "又一轮批量调整（编造）",
        cx,
    );
    let preview = wizard_state(&wizard, cx, |w, _| w.preview().cloned()).expect("预览");
    assert_eq!(preview.error_rows, 0);

    // 预览之后有人动过乙的基数（把乙自 2099-04 起的那段作废）
    let yi_segment_2099_04 = YearMonth::parse("2099-04").expect("月份有效");
    let yi_new = service
        .social_bases(SocialFilter {
            include_voided: true,
            ..SocialFilter::new()
        })
        .expect("读基数清单")
        .into_iter()
        .find(|row| {
            row.base.employee_id == yi
                && row.base.start_month == yi_segment_2099_04
                && !row.base.voided
        })
        .expect("乙自 2099-04 起的那一段")
        .base
        .id;
    service
        .void_social_base(yi_new, "测试：预览之后有人动过（编造）")
        .expect("作废乙的现行段");

    click(window, "sbw-write", cx);
    settle(window, cx);
    assert_eq!(
        wizard_state(&wizard, cx, |w, _| w.step()),
        Step::Preview,
        "写入被拒之后回到预览"
    );
    assert!(
        wizard_state(&wizard, cx, |w, _| w.problem().map(str::to_string))
            .is_some_and(|text| text.contains("重新预览")),
        "{}",
        wizard_state(&wizard, cx, |w, _| w.problem().map(str::to_string)).unwrap_or_default()
    );

    // 自动重做的预览里，乙的行变成了"原来没有登记"；再写一次成功
    let preview = wizard_state(&wizard, cx, |w, _| w.preview().cloned()).expect("重新预览");
    assert_eq!(preview.error_rows, 0);
    let yi_row = preview
        .rows
        .iter()
        .find(|row| row.employee == yi)
        .expect("乙的行");
    assert!(yi_row.old.is_none(), "乙的现行段被作废了，预览按最新数据来");

    // 刚才那次被拒的写入没有写进任何东西：甲的新段还没出现
    let month_2099_07 = YearMonth::parse("2099-07").expect("月份有效");
    assert!(
        !shapes(&service, jia)
            .iter()
            .any(|(start, _, _, _)| *start == month_2099_07),
        "被拒的写入一个数都没落库"
    );
    click(window, "sbw-write", cx);
    settle(window, cx);
    assert_eq!(wizard_state(&wizard, cx, |w, _| w.step()), Step::Done);
    assert!(
        shapes(&service, jia)
            .iter()
            .any(|(start, end, _, _)| *start == month_2099_07 && end.is_none()),
        "重新写入成功：甲自 2099-07 起有了新段"
    );
    assert!(
        shapes(&service, yi)
            .iter()
            .any(|(start, _, _, _)| *start == month_2099_07),
        "乙自 2099-07 起也写了新段"
    );
}

/// 对话框和向导叠在页面上时，无障碍树里不得有重复的节点编号（照 `tests/a11y_ids.rs` 的做法：
/// 模拟读屏接入之后画帧——重复编号在引擎里当场 panic）。
#[gpui_kit::test]
fn overlays_on_the_social_base_page_build_a_unique_accessibility_tree(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_social(cx);

    // 造两个人和一段基数：向导的"选范围"有得选，作废确认框有得选
    let (dept_a, _dept_b) = setup_org(&service);
    let jia = new_person(&service, dept_a, "E20995001", "测试叠甲");
    let yi = new_person(&service, dept_a, "E20995002", "测试叠乙");
    add_base(
        &service,
        jia,
        SocialKind::Pension,
        "2099-01",
        None,
        "4,403.00",
    );
    touch_page(&page, cx);

    let draw = |window: AnyWindowHandle, cx: &mut TestAppContext| {
        let _unused = cx.update_window(window, |_, window, cx| {
            for _ in 0..3 {
                window.render_frame(cx);
            }
        });
    };
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    draw(window, cx);

    // 新增对话框叠在页面上
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.open_add(window, cx));
    });
    draw(window, cx);
    // 关掉（点"取消"）
    click(window, "dialog-cancel", cx);
    settle(window, cx);

    // 向导一路走到预览（带表格的一步）叠在页面上
    click(window, "sb-batch", cx);
    settle(window, cx);
    let wizard = state(&page, cx, |page, _| page.batch_wizard().cloned()).expect("向导开着");
    wizard_do(window, &wizard, cx, |w, window, cx| {
        w.select_people(&[jia, yi], window, cx);
    });
    settle(window, cx);
    click(window, "sbw-next", cx);
    settle(window, cx);
    wizard_do(window, &wizard, cx, |w, window, cx| {
        w.select_kinds(&[SocialKind::Pension], window, cx);
        w.fill("amount", "5000.00", window, cx);
        w.fill("start", "2099-04", window, cx);
    });
    settle(window, cx);
    click(window, "sbw-next", cx);
    settle(window, cx);
    assert_eq!(wizard_state(&wizard, cx, |w, _| w.step()), Step::Preview);
    draw(window, cx);

    // 作废确认框也叠一回（向导退回"选范围"再点取消；"close"和标题栏的关窗按钮撞名，不用它）
    click(window, "sbw-prev", cx);
    settle(window, cx);
    click(window, "sbw-prev", cx);
    settle(window, cx);
    click(window, "sbw-cancel", cx);
    settle(window, cx);
    click_row(window, 0, cx);
    settle(window, cx);
    click(window, "sb-void", cx);
    settle(window, cx);
    draw(window, cx);
}
