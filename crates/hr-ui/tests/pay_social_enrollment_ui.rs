//! S6 的验收：参保信息页面（`hr_ui::pages::social_enrollment`，二期第 2 步开发方案 1.5 的
//! "参保信息页"和"欠款余额块"两行）。
//!
//! 每个用例在自己的临时目录里建一个**空库**（`common::empty_service`）：场景要的人、参保信息、
//! 基数、参数、欠款都经服务层的公开方法现造（数据全部编造；欠款由完整的工资计算产生——
//! 参保和基数照"按现行政策填入"的参考参数登记，给一个人登记一笔大额考勤扣款让实发为负、
//! 差额自动记他名下的欠款）。人名、工号、身份证号都是编造的。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，所以"触发"和
//! "断言"分成两次窗口操作；程序往输入框里填值不发事件，表单自己的 `fill` / `select_employee`
//! 会顺手清掉上一次的提示。

#![cfg(windows)]

mod common;

use std::sync::Arc;

use gpui_kit::VisualTestContext;
use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, TestAppContext};
use hr_app::pay::social::{FIELD_EMPLOYEE, FIELD_END_MONTH};
use hr_app::pay::view::EntryChange;
use hr_app::pay::view::EntrySource;
use hr_app::{EmployeeFilter, EmployeeId, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{EnrollStatus, PayMonth, SocialKind};
use hr_domain::pay_rule;
use hr_ui::pages::social_enrollment::SocialEnrollmentPage;
use hr_ui::{AppShell, Page};

use common::open_shell_with;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_social_enrollment_";

/// 表头 36px 加两行 44px：表格至少要有这么高才算给数据行留了地方。
const MIN_TABLE_HEIGHT: f32 = 36. + 2. * 44.;

/// 参保信息页面的实体（测试里到处要传它）。
type Enrollment = gpui_kit::Entity<SocialEnrollmentPage>;

/// 打开外壳切到参保信息页。用的是**空库**（`common::empty_service`）：场景要的人由用例现登记，
/// 登记之后碰数据登记处让页面重新取数。
fn open_enrollment(
    cx: &mut TestAppContext,
) -> (
    AnyWindowHandle,
    Arc<HrService>,
    gpui_kit::Entity<AppShell>,
    Enrollment,
) {
    let service = common::empty_service(PREFIX);
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = cx.update(|cx| {
        let shell = shell.read(cx);
        shell.pages().social_enrollment.clone()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::SocialEnrollment, cx));
        window.render_frame(cx);
    });
    (window, service, shell, page)
}

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn state<T>(
    page: &Enrollment,
    cx: &mut TestAppContext,
    get: impl FnOnce(&SocialEnrollmentPage, &App) -> T,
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

/// 让数据变更登记处通知各页面（测试里直接调了服务层之后用它）。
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
// 造数据（都在服务层做，页面不参与）
// ---------------------------------------------------------------------------

/// 登记几个在岗的新员工作为场景里的人：工号、姓名、身份证号都是编造的（身份证号用不存在的地址码）。
/// 序号在一个进程里递增，同一个测试里多次调用也不会重号。
fn people(service: &HrService, count: usize) -> Vec<EmployeeId> {
    const NAMES: [&str; 5] = ["测试社甲", "测试社乙", "测试社丙", "测试社丁", "测试社戊"];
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
                employee_no: format!("E3001{:04}", n + 1),
                name: NAMES[(n as usize) % NAMES.len()].to_string(),
                id_number: hr_app::sample::sample_id_number("1990-01-01", "male", 31 + n * 2),
                company_entry_date: Some(
                    hr_domain::dates::parse_day("2020-01-06", "date").expect("日期有效"),
                ),
                first_entry_date: Some(
                    hr_domain::dates::parse_day("2020-01-06", "date").expect("日期有效"),
                ),
                department_id: Some(department),
                category_code: Some(category.clone()),
                employment_status: codes::status::ON_DUTY.to_string(),
                address: "某市某区示例路 3001 号".to_string(),
                emergency_contact_name: "李某某".to_string(),
                emergency_contact_relationship: Some("spouse".to_string()),
                emergency_contact_phone: format!("139{:08}", 21 + n),
                ..hr_domain::model::EmployeeInput::default()
            });
            service.save_employee(&mut employee).expect("登记员工");
            employee.id
        })
        .collect()
}

/// 给一个人登记全部险种的参保（本单位缴，自 `from` 起一直有效；编造场景用）。
fn enroll_all(service: &HrService, employee: EmployeeId, from: &str) {
    for kind in SocialKind::ALL {
        let mut segment = hr_domain::pay_model::SocialEnrollment {
            id: hr_domain::pay_model::SocialEnrollmentId(0),
            employee_id: employee,
            kind,
            status: EnrollStatus::Own,
            start_month: YearMonth::parse(from).expect("起始月份"),
            end_month: None,
            note: String::from("测试：编造的参保"),
            voided: false,
        };
        service.save_enrollment(&mut segment).expect("登记参保");
    }
}

/// 给一个人登记全部险种的基数（同一个数；低于下限按下限截断，编造场景用）。
fn base_all(service: &HrService, employee: EmployeeId, from: &str, amount: &str) {
    let cents = hr_domain::money::parse_cents(amount)
        .expect("金额写法有效")
        .expect("不是空金额");
    for kind in SocialKind::ALL {
        let mut segment = hr_domain::pay_model::SocialBase {
            id: hr_domain::pay_model::SocialBaseId(0),
            employee_id: employee,
            kind,
            base_cents: cents,
            start_month: YearMonth::parse(from).expect("起始月份"),
            end_month: None,
            note: String::new(),
            voided: false,
        };
        service.save_social_base(&mut segment).expect("登记基数");
    }
}

/// 给一个人登记一段年薪制标准（金额是编造的数），从 2020-01 起一直有效。
fn annual_standard(service: &HrService, employee: EmployeeId, annual: &str) {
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

/// 把计算要用的参数按参考值填上（工资规则和社保的键都在 `RULES` 里），从 2020-01 起生效。
/// 公积金的缴存比例参考值是空的（本单位执行的比 例由使用者录），测试按 5% 填
/// （照 `hr-app` 的 `pay_arrears` 测试的做法）。
fn fill_rules(service: &HrService) {
    let from = YearMonth::parse("2020-01").expect("生效月份");
    for spec in pay_rule::RULES {
        let value: Option<&str> = if spec.key == pay_rule::keys::RATE_HPF {
            Some(r#"{"rate":"0.05"}"#)
        } else {
            pay_rule::default_value(spec.key)
        };
        if let Some(value) = value {
            service
                .save_pay_rule(spec.key, from, value, "测试：按参考值填入")
                .expect("保存工资规则");
        }
    }
}

/// 建下一个工资月份、算出这个人的社保欠款（照 `hr-app` 的 `pay_arrears` 测试的数：年薪 180,000，
/// 月发固定工资 6,000 + 预发绩效 2,700 = 8,700；社保五项合计 674.51；考勤扣款 8,600 → 应发 +100.00、
/// 实发 −574.51，差额是社保压出来的，记他名下的欠款）。返回这个月份。
fn make_arrears(service: &HrService, employee: EmployeeId) -> PayMonth {
    fill_rules(service);
    annual_standard(service, employee, "180000.00");
    enroll_all(service, employee, "2020-01");
    base_all(service, employee, "2020-01", "4403.00");
    // 六项代扣切到按基数和比例算（启用前参保、基数、参数已经录好）
    service.enable_social_auto().expect("启用自动计算");
    let month = service.next_period_defaults().expect("预填值").month;
    let pay_date =
        hr_domain::dates::parse_day(&format!("{}-10", month.display()), "date").expect("发放日期");
    service
        .create_period(month, pay_date, None)
        .expect("新建月份");
    service.refresh_members(month).expect("重新取名单");
    service.calculate_payroll(month).expect("第一遍计算");
    // 大额考勤扣款把实发压成负数（社保造成的：扣社保之前是 +100.00）
    service
        .set_entries(
            month,
            &[EntryChange {
                employee,
                item_code: pay_item::ATTENDANCE_DEDUCTION.to_string(),
                amount_text: Some("8600.00".to_string()),
                text: None,
            }],
            EntrySource::Single,
        )
        .expect("登记考勤扣款");
    service.calculate_payroll(month).expect("重算");
    assert!(
        !service.arrears_list().expect("欠款清单").is_empty(),
        "场景本身：社保欠款应该记上了"
    );
    month
}

// ---------------------------------------------------------------------------
// 对话框操作
// ---------------------------------------------------------------------------

/// 往此刻打开的新增 / 修改对话框里填一项：`employee` 有值就先选这个人，`field` 非空就填那一栏。
fn fill(
    window: AnyWindowHandle,
    page: &Enrollment,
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
    page: &Enrollment,
    items: &[(Option<EmployeeId>, &'static str, &str)],
    cx: &mut TestAppContext,
) {
    for (employee, field, value) in items {
        fill(window, page, *employee, field, value, cx);
    }
    settle(window, cx);
}

/// 此刻对话框里某个字段的问题说明。
fn problem_of(page: &Enrollment, field: &'static str, cx: &mut TestAppContext) -> Option<String> {
    state(page, cx, |page, cx| {
        page.form().expect("对话框开着").read(cx).problem_of(field)
    })
}

/// 此刻写在对话框最下面的那条问题。
fn general_problem(page: &Enrollment, cx: &mut TestAppContext) -> Option<String> {
    state(page, cx, |page, cx| {
        page.form()
            .expect("对话框开着")
            .read(cx)
            .general_problem()
            .map(str::to_string)
    })
}

/// 此刻对话框是不是"日期段冲突"的状态（两个月份栏描红）。
fn dates_conflict(page: &Enrollment, cx: &mut TestAppContext) -> bool {
    state(page, cx, |page, cx| {
        page.form().expect("对话框开着").read(cx).dates_conflict()
    })
}

/// 点对话框里的"保存"，回来之后对话框已经关掉。
fn save_and_close(window: AnyWindowHandle, page: &Enrollment, cx: &mut TestAppContext) {
    click(window, "se-save", cx);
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
// 用例
// ---------------------------------------------------------------------------

/// 空状态引导、新增对话框的就地校验（缺项、月份倒置）、保存后列表刷新、段重叠被服务层拒、
/// 修改参保状态、筛选。
#[gpui_kit::test]
fn enrollment_add_validation_overlap_edit_and_filters(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_enrollment(cx);
    settle(window, cx);

    // 空状态：引导文案在（启用自动计算之前要先登记、基数和比例在另外两页）
    let subtitle = state(&page, cx, |page, _| page.subtitle().to_string());
    assert!(state(&page, cx, |page, _| page.rows().is_empty()));
    assert!(subtitle.contains("启用自动计算"), "{subtitle}");
    in_window(&window, cx, |window, _| {
        assert!(window.find("se-empty").visible(), "空状态画在卡片中间");
    });

    // 场景的人
    let folks = people(&service, 2);
    let (jia, yi) = (folks[0], folks[1]);
    touch_hub(&shell, cx);
    settle(window, cx);

    // 新增对话框：什么都不填点保存，人员、起始月份两栏就地提示
    click(window, "se-add", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(window.has_active_dialog(cx), "新增在对话框里");
    });
    click(window, "se-save", cx);
    settle(window, cx);
    assert!(
        problem_of(&page, FIELD_EMPLOYEE, cx).is_some(),
        "没选人有就地提示"
    );
    assert!(
        problem_of(&page, "start_month", cx).is_some(),
        "没填起始月份有就地提示"
    );

    // 月份倒置：截止早于起始，提示挂在截止栏下面
    fill_all(
        window,
        &page,
        &[
            (Some(jia), "", ""),
            (None, "start_month", "2027-04"),
            (None, FIELD_END_MONTH, "2027-01"),
        ],
        cx,
    );
    click(window, "se-save", cx);
    settle(window, cx);
    let end_problem = problem_of(&page, FIELD_END_MONTH, cx);
    assert!(
        end_problem
            .as_deref()
            .is_some_and(|text| text.contains("截止")),
        "月份倒置的就地提示挂在截止栏：{end_problem:?}"
    );
    // 出错说明要真的画出来、紧挨着画在控件下面（只查表单内部的状态发现不了"记下了却没画出来"）
    in_window(&window, cx, |window, _| {
        let line = window.find("se-end-problem").bounds();
        let target = window.find("se-end").bounds();
        assert!(
            line.top() >= target.bottom() && line.top() - target.bottom() <= gpui_kit::px(16.),
            "出错说明应画在截止栏下面：控件 {target:?}，说明 {line:?}"
        );
    });

    // 改对之后保存成功，列表里出现这一行
    fill(window, &page, None, FIELD_END_MONTH, "", cx);
    settle(window, cx);
    save_and_close(window, &page, cx);
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 1);
    let first = state(&page, cx, |page, _| {
        let row = &page.shown()[0];
        (row.enrollment.kind, row.enrollment.status, row.name.clone())
    });
    assert_eq!(first.0, SocialKind::Pension, "默认险种是养老");
    assert_eq!(first.1, EnrollStatus::Own, "默认状态是本单位缴");

    // 段重叠被服务层拒：同一个人同一险种再来一段自 2027-06 起（覆盖在一直有效的那段里）
    click(window, "se-add", cx);
    settle(window, cx);
    fill_all(
        window,
        &page,
        &[
            (Some(jia), "", ""),
            (None, "kind", "pension"),
            (None, "start_month", "2027-06"),
        ],
        cx,
    );
    click(window, "se-save", cx);
    settle(window, cx);
    assert!(dates_conflict(&page, cx), "段重叠时两个月份栏描红");
    let conflict = general_problem(&page, cx);
    assert!(
        conflict
            .as_deref()
            .is_some_and(|text| text.contains("重叠")),
        "段重叠的说明写在表单下面：{conflict:?}"
    );
    cancel_dialog(window, cx);

    // 修改：选中一段 → 修改 → 状态换成"其他单位缴" → 保存后列表刷新
    click_row(window, 0, cx);
    click(window, "se-edit", cx);
    settle(window, cx);
    fill(window, &page, None, "status", "other_unit", cx);
    settle(window, cx);
    save_and_close(window, &page, cx);
    let edited = state(&page, cx, |page, _| page.shown()[0].enrollment.status);
    assert_eq!(edited, EnrollStatus::OtherUnit);

    // 筛选：险种选"住房公积金"没有行（这个人只登记了养老），搜索框按工号找人
    let yi_no = service
        .employees(&EmployeeFilter {
            include_voided: true,
            ..EmployeeFilter::default()
        })
        .expect("员工的清单")
        .into_iter()
        .find(|row| row.id == yi)
        .expect("乙在档案里")
        .employee_no;
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.fill_search(&yi_no, window, cx));
    });
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.shown().len()),
        0,
        "搜索工号筛掉了没有参保的人"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.fill_search("", window, cx));
    });
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.set_kind_filter(Some(SocialKind::Hpf), window, cx)
        });
    });
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.shown().len()),
        0,
        "按险种筛：住房公积金没有行"
    );
}

/// 作废要原因、作废后默认不显示、勾"显示已作废"才出现。
#[gpui_kit::test]
fn void_requires_reason_and_voided_rows_are_hidden_by_default(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_enrollment(cx);
    let jia = people(&service, 1)[0];
    touch_hub(&shell, cx);
    settle(window, cx);

    // 登记一段（走对话框）
    click(window, "se-add", cx);
    settle(window, cx);
    fill_all(
        window,
        &page,
        &[
            (Some(jia), "", ""),
            (None, "kind", "medical"),
            (None, "start_month", "2027-04"),
        ],
        cx,
    );
    save_and_close(window, &page, cx);
    assert_eq!(state(&page, cx, |page, _| page.shown().len()), 1);

    // 选中 → 作废：空原因被拦
    click_row(window, 0, cx);
    click(window, "se-void", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(window.has_active_dialog(cx), "作废要二次确认");
    });
    // 影响范围里写明了这个人、这个险种、从哪个月起不再按本单位缴计算
    let impact = state(&page, cx, |page, cx| {
        page.void_form()
            .expect("作废框开着")
            .read(cx)
            .impact()
            .join("|")
    });
    assert!(impact.contains("2027-04"), "{impact}");
    assert!(impact.contains("医疗保险"), "{impact}");
    click(window, "se-void-confirm", cx);
    settle(window, cx);
    let problem = state(&page, cx, |page, cx| {
        page.void_form().expect("作废框开着").read(cx).problem()
    });
    assert!(
        problem.as_deref().is_some_and(|text| text.contains("原因")),
        "空原因被拦：{problem:?}"
    );

    // 填了原因才作废；作废后默认不显示，勾"显示已作废"才出现
    let _unused = cx.update_window(window, |_, window, cx| {
        page.read(cx)
            .void_form()
            .expect("作废框开着")
            .clone()
            .update(cx, |form, cx| {
                form.set_reason("登记错了这个人不该参保（编造）", window, cx)
            });
    });
    click(window, "se-void-confirm", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx), "作废成功后确认框关掉");
    });
    assert_eq!(
        state(&page, cx, |page, _| page.shown().len()),
        0,
        "作废后默认不显示"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("se-show-voided", cx);
    });
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.shown().len()),
        1,
        "勾上「显示已作废」之后行回来"
    );
    assert!(
        state(&page, cx, |page, _| page.shown()[0].enrollment.voided),
        "行上标了作废"
    );
    // 日志：作废的原因进了操作日志
    let log = service
        .audit_log(None, 50)
        .expect("操作日志")
        .into_iter()
        .find(|entry| {
            entry.action == codes::audit::VOID
                && entry.entity_type == hr_domain::model::codes::entity::SOCIAL_ENROLLMENT
        })
        .expect("有作废日志");
    assert!(log.summary.contains("登记错了"), "{}", log.summary);
}

/// 批量登记向导：选范围 → 预览 → 中途取消不写库；再走一遍写入后列表出现新行；
/// 已登记过的再批量登记全部跳过、一个人都加不进去被拒。
#[gpui_kit::test]
fn batch_wizard_previews_writes_and_cancels(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_enrollment(cx);
    people(&service, 2);
    touch_hub(&shell, cx);
    settle(window, cx);

    let department = service
        .departments()
        .expect("部门的清单")
        .into_iter()
        .next()
        .expect("刚建好的部门")
        .id
        .0
        .to_string();

    // 打开向导；险种默认全选。填了起始月份、没选部门就点预览：范围没人，红字留在这一步
    click(window, "se-batch", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(window.has_active_dialog(cx), "批量登记在对话框里");
    });
    let step = state(&page, cx, |page, cx| {
        page.batch_wizard().expect("向导开着").read(cx).step()
    });
    assert_eq!(step, hr_ui::pages::social_enrollment::batch::Step::Scope);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.read(cx)
            .batch_wizard()
            .expect("向导开着")
            .clone()
            .update(cx, |wizard, cx| wizard.set_start("2027-04", window, cx));
    });
    open_wizard_action(window, &page, "se-batch-preview", cx);
    settle(window, cx);
    let problem = state(&page, cx, |page, cx| {
        page.batch_wizard()
            .expect("向导开着")
            .read(cx)
            .problem()
            .map(str::to_string)
    });
    assert!(
        problem
            .as_deref()
            .is_some_and(|text| text.contains("没有人")),
        "范围里没有人时红字留在这一步：{problem:?}"
    );

    // 选上部门 → 预览：两个人 × 六个险种全部新增
    let _unused = cx.update_window(window, |_, window, cx| {
        page.read(cx)
            .batch_wizard()
            .expect("向导开着")
            .clone()
            .update(cx, |wizard, cx| {
                wizard.set_departments(std::slice::from_ref(&department), window, cx);
                wizard.set_start("2027-04", window, cx);
            });
    });
    open_wizard_action(window, &page, "se-batch-preview", cx);
    settle(window, cx);
    let (step, added, skipped) = state(&page, cx, |page, cx| {
        let wizard = page.batch_wizard().expect("向导开着").read(cx);
        let preview = wizard.preview().expect("有预览");
        (wizard.step(), preview.added, preview.skipped)
    });
    assert_eq!(step, hr_ui::pages::social_enrollment::batch::Step::Preview);
    assert_eq!(added, 12, "两人 × 六险种全部新增");
    assert_eq!(skipped, 0);

    // 中途取消（预览这一步先点"上一步"回范围，范围这一步才有"取消"）：库里什么都没写
    open_wizard_action(window, &page, "se-batch-back", cx);
    settle(window, cx);
    click(window, "se-batch-cancel", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "取消之后向导关掉");
    });
    assert!(
        service
            .enrollments(hr_app::pay::view::SocialFilter::new())
            .expect("读参保清单")
            .is_empty(),
        "取消之后没有写入"
    );

    // 再走一遍：预览 → 确认写入 → 列表里出现新行
    click(window, "se-batch", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.read(cx)
            .batch_wizard()
            .expect("向导开着")
            .clone()
            .update(cx, |wizard, cx| {
                wizard.set_departments(std::slice::from_ref(&department), window, cx);
                wizard.set_start("2027-04", window, cx);
                wizard.set_note("批量登记（编造）", window, cx);
            });
    });
    open_wizard_action(window, &page, "se-batch-preview", cx);
    settle(window, cx);
    open_wizard_action(window, &page, "se-batch-confirm", cx);
    settle(window, cx);
    let (step, report) = state(&page, cx, |page, cx| {
        let wizard = page.batch_wizard().expect("向导开着").read(cx);
        (wizard.step(), wizard.report().expect("写入完成").added)
    });
    assert_eq!(step, hr_ui::pages::social_enrollment::batch::Step::Done);
    assert_eq!(report, 12);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("se-batch-close", cx);
    });
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.shown().len()),
        12,
        "写入之后列表里出现新行"
    );
    // 说明写进了每一段
    assert!(
        state(&page, cx, |page, _| page.shown()[0]
            .enrollment
            .note
            .contains("批量登记")),
        "说明写进了每一段"
    );

    // 已登记过的再批量登记：全部跳过，写入被拒（一个人都加不进去）
    click(window, "se-batch", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.read(cx)
            .batch_wizard()
            .expect("向导开着")
            .clone()
            .update(cx, |wizard, cx| {
                wizard.set_departments(&[department], window, cx);
                wizard.set_start("2027-04", window, cx);
            });
    });
    open_wizard_action(window, &page, "se-batch-preview", cx);
    settle(window, cx);
    let skipped = state(&page, cx, |page, cx| {
        page.batch_wizard()
            .expect("向导开着")
            .read(cx)
            .preview()
            .expect("有预览")
            .skipped
    });
    assert_eq!(skipped, 12, "已登记的全部跳过");
    open_wizard_action(window, &page, "se-batch-confirm", cx);
    settle(window, cx);
    let problem = state(&page, cx, |page, cx| {
        page.batch_wizard()
            .expect("向导开着")
            .read(cx)
            .problem()
            .map(str::to_string)
    });
    assert!(
        problem
            .as_deref()
            .is_some_and(|text| text.contains("没有要新增")),
        "一个人都加不进去时写入被拒：{problem:?}"
    );
    open_wizard_action(window, &page, "se-batch-back", cx);
    settle(window, cx);
    click(window, "se-batch-cancel", cx);
    settle(window, cx);
}

/// 欠款余额块：有欠款时列出、点开能看到构成、"登记收回"后余额减少、作废手工收回的行要原因。
#[gpui_kit::test]
fn arrears_block_lists_recovers_and_voids(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_enrollment(cx);
    let jia = people(&service, 1)[0];
    // 场景：完整的工资计算把一笔社保欠款记到甲名下
    make_arrears(&service, jia);
    touch_hub(&shell, cx);
    settle(window, cx);

    // 欠款块列出这个人
    let (balance, entries) = state(&page, cx, |page, _| {
        let rows = page.arrears();
        assert_eq!(rows.len(), 1, "欠款块只有甲一行");
        (rows[0].balance_cents, rows[0].entries.len())
    });
    assert!(balance > 0, "余额是正数：{balance}");
    assert_eq!(entries, 1, "一笔自动记的欠款");

    // 点开构成（按钮在行上）
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click(ElementId::from(format!("se-arrears-toggle-{}", jia.0)), cx);
    });
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.arrears_open_employee()),
        Some(jia),
        "点开之后构成展开"
    );

    // 登记收回：金额 300.00（少于余额）
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click(ElementId::from(format!("se-arrears-recover-{}", jia.0)), cx);
    });
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(window.has_active_dialog(cx), "登记收回在对话框里");
    });
    // 空金额、空原因被拦
    click(window, "se-recover-save", cx);
    settle(window, cx);
    let problem = state(&page, cx, |page, cx| {
        page.recover_form()
            .expect("收回框开着")
            .read(cx)
            .general_problem()
            .map(str::to_string)
    });
    assert!(
        problem.as_deref().is_some_and(|text| text.contains("金额")),
        "空金额被拦：{problem:?}"
    );
    // 超过余额被拒（服务层的话写回表单）
    let _unused = cx.update_window(window, |_, window, cx| {
        page.read(cx)
            .recover_form()
            .expect("收回框开着")
            .clone()
            .update(cx, |form, cx| {
                form.fill("amount", "99999999.00", window, cx);
                form.fill("reason", "全部还清（编造）", window, cx);
            });
    });
    click(window, "se-recover-save", cx);
    settle(window, cx);
    let problem = state(&page, cx, |page, cx| {
        page.recover_form()
            .expect("收回框开着")
            .read(cx)
            .general_problem()
            .map(str::to_string)
    });
    assert!(
        problem.as_deref().is_some_and(|text| text.contains("余额")),
        "超过余额被拒：{problem:?}"
    );
    // 正常收回
    let _unused = cx.update_window(window, |_, window, cx| {
        page.read(cx)
            .recover_form()
            .expect("收回框开着")
            .clone()
            .update(cx, |form, cx| {
                form.fill("amount", "300.00", window, cx);
            });
    });
    click(window, "se-recover-save", cx);
    settle(window, cx);
    let (balance_after, entries_after) = state(&page, cx, |page, _| {
        let rows = page.arrears();
        assert_eq!(rows.len(), 1);
        (rows[0].balance_cents, rows[0].entries.len())
    });
    assert_eq!(
        balance_after,
        balance - 30_000,
        "登记收回 300.00 之后余额减少"
    );
    assert_eq!(entries_after, 2, "构成里多了一笔手工收回");

    // 作废那笔手工收回：要原因；作废之后余额恢复
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click(ElementId::from(format!("se-arrears-void-{}-1", jia.0)), cx);
    });
    settle(window, cx);
    click(window, "se-arrears-void-confirm", cx);
    settle(window, cx);
    let problem = state(&page, cx, |page, cx| {
        page.arrears_void_form()
            .expect("作废框开着")
            .read(cx)
            .problem()
    });
    assert!(
        problem.as_deref().is_some_and(|text| text.contains("原因")),
        "空原因被拦：{problem:?}"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        page.read(cx)
            .arrears_void_form()
            .expect("作废框开着")
            .clone()
            .update(cx, |form, cx| {
                form.set_reason("收回登记错了（编造）", window, cx)
            });
    });
    click(window, "se-arrears-void-confirm", cx);
    settle(window, cx);
    let balance_restored = state(&page, cx, |page, _| page.arrears()[0].balance_cents);
    assert_eq!(balance_restored, balance, "作废收回之后余额恢复");
    let entries_restored = state(&page, cx, |page, _| page.arrears()[0].entries.len());
    assert_eq!(entries_restored, 1, "作废的行不再出现在构成里");
}

/// 表格拿得到真正的高度（照 `table_heights` 的口径，供这一页自己的检查）。
#[gpui_kit::test]
fn the_list_table_gets_real_height(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_enrollment(cx);
    let jia = people(&service, 1)[0];
    enroll_all(&service, jia, "2027-04");
    touch_hub(&shell, cx);
    settle(window, cx);
    assert!(state(&page, cx, |page, _| page.shown().len()) > 0);
    let _unused = cx.update_window(window, |_, window, _| {
        let table = window.find("table");
        let height = f32::from(table.bounds().size.height);
        assert!(
            height >= MIN_TABLE_HEIGHT,
            "画出来的表格只有 {height}px 高，数据行没有地方画"
        );
        window.find(ElementId::from(("row", 0usize)));
    });
}

/// 对话框叠在页面上时无障碍编号不重复（照 `tests/a11y_ids.rs` 的做法：激活之后画帧）。
#[gpui_kit::test]
fn dialogs_build_a_unique_accessibility_tree(cx: &mut TestAppContext) {
    let (window, service, shell, _page) = open_enrollment(cx);
    let jia = people(&service, 2)[0];
    // 把欠款造出来（完整的工资计算，参保顺带登记了）：欠款块、登记收回框也叠进来验一遍
    make_arrears(&service, jia);
    touch_hub(&shell, cx);
    settle(window, cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    for _ in 0..3 {
        frame(window, cx);
    }

    // 新增对话框
    click(window, "se-add", cx);
    settle(window, cx);
    for _ in 0..3 {
        frame(window, cx);
    }
    cancel_dialog(window, cx);

    // 作废确认框（要先选中一行）
    click_row(window, 0, cx);
    click(window, "se-void", cx);
    settle(window, cx);
    for _ in 0..3 {
        frame(window, cx);
    }
    cancel_dialog(window, cx);

    // 登记收回框（欠款块那行上的按钮；收起状态下也在）
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click(ElementId::from(format!("se-arrears-recover-{}", jia.0)), cx);
    });
    settle(window, cx);
    for _ in 0..3 {
        frame(window, cx);
    }
    cancel_dialog(window, cx);

    // 批量登记向导
    click(window, "se-batch", cx);
    settle(window, cx);
    for _ in 0..3 {
        frame(window, cx);
    }
    click(window, "se-batch-cancel", cx);
    settle(window, cx);
}

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

/// 在窗口里做一段断言（借 `&Window` 找元素）。
fn in_window<T>(
    window: &AnyWindowHandle,
    cx: &mut TestAppContext,
    work: impl FnOnce(&mut gpui_kit::Window, &mut App) -> T,
) -> T {
    let handle = *window;
    cx.update_window(handle, |_, window, cx| work(window, cx))
        .expect("读界面")
}

/// 点向导对话框底部的一个按钮（编号带 `se-batch-` 前缀，向导自己的按钮不经过页面的 listener）。
fn open_wizard_action(
    window: AnyWindowHandle,
    _page: &Enrollment,
    id: &'static str,
    cx: &mut TestAppContext,
) {
    click(window, id, cx);
}

// ---------------------------------------------------------------------------
// 版面：欠款余额块收起、窗口矮时整页滚动（使用者 2026-12-26 同意）
// ---------------------------------------------------------------------------

/// 欠款余额块收起过没有（界面设置）。
const FOLDED_SETTING: &str = "ui.social_enrollment.arrears_folded";

/// 欠款余额块可以整个收起（使用者 2026-12-26 同意）：收起后只剩标题那一行，下面的参保登记表往上挪、
/// 露出更多行；收起过这件事记进界面设置，同一个数据文件上重新建这一页时还是收起的；再点一下又展开。
#[gpui_kit::test]
fn the_arrears_block_folds_away_and_stays_folded(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_enrollment(cx);
    let jia = people(&service, 1)[0];
    // 场景：甲名下有一笔社保欠款（欠款块有他一行）；造欠款的那次计算已经给他登记过参保（下面的表有行可量）
    make_arrears(&service, jia);
    touch_hub(&shell, cx);
    settle(window, cx);
    assert!(!state(&page, cx, |page, _| page.arrears_block_folded()));
    assert_eq!(
        service.setting(FOLDED_SETTING).expect("读界面设置"),
        None,
        "没点过收起：界面设置里没有这一项"
    );

    // 展开时：标题行下面是欠款的行；记下参保登记卡片的位置和表格的高度
    let (list_top, table_height) = in_window(&window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.find("se-arrears-list").visible(), "欠款的行画出来");
        assert_eq!(
            window.find("se-arrears-fold").label(),
            Some("收起"),
            "按钮是「收起」"
        );
        (
            f32::from(window.find("se-summary").bounds().origin.y),
            f32::from(window.find("table").bounds().size.height),
        )
    });

    // 点"收起"：只剩标题那一行，卡片往上挪、表格变高；设置记成 1
    click(window, "se-arrears-fold", cx);
    settle(window, cx);
    assert!(state(&page, cx, |page, _| page.arrears_block_folded()));
    assert_eq!(
        service.setting(FOLDED_SETTING).expect("读界面设置"),
        Some("1".to_string()),
        "收起过记进界面设置"
    );
    let (folded_top, folded_table) = in_window(&window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("se-arrears-list").is_none(),
            "收起后不画欠款的行"
        );
        assert_eq!(
            window.find("se-arrears-fold").label(),
            Some("展开"),
            "按钮换成「展开」"
        );
        (
            f32::from(window.find("se-summary").bounds().origin.y),
            f32::from(window.find("table").bounds().size.height),
        )
    });
    assert!(
        folded_top < list_top - 30.,
        "收起后参保登记的卡片应往上挪：{list_top}px → {folded_top}px"
    );
    assert!(
        folded_table > table_height + 20.,
        "收起后表格应变高：{table_height}px → {folded_table}px"
    );

    // 同一个数据文件上重新建这一页：一建出来就是收起的
    let hub = cx.update(|cx| shell.read(cx).hub().clone());
    let reopened = in_window(&window, cx, |window, cx| {
        cx.new(|cx| SocialEnrollmentPage::new(Arc::clone(&service), &hub, window, cx))
    });
    assert!(
        state(&reopened, cx, |page, _| page.arrears_block_folded()),
        "重新打开参保信息页，欠款块还是收起的"
    );

    // 再点一下：展开，设置改回 0
    click(window, "se-arrears-fold", cx);
    settle(window, cx);
    assert!(!state(&page, cx, |page, _| page.arrears_block_folded()));
    assert_eq!(
        service.setting(FOLDED_SETTING).expect("读界面设置"),
        Some("0".to_string())
    );
    in_window(&window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("se-arrears-list").visible(),
            "展开后欠款的行又画出来"
        );
    });
}

/// 窗口矮的时候（1024 × 640：筛选条折成两行，顶上还有欠款余额块）参保登记的表格不再被挤得一行都露不出：
/// 卡片保持最小高度，整页可以滚动；窗口够高时（1366 × 768）一屏放满、没有可滚的地方。
/// 用示例库：欠款块里有人、登记表的行数多，和使用者看到的一样（数据是编造的）。
#[gpui_kit::test]
fn a_short_window_scrolls_the_whole_page_instead_of_squashing_the_table(cx: &mut TestAppContext) {
    use std::time::Duration;

    use gpui_kit::{ScrollDelta, point, px, size};

    let service = common::sample_service(PREFIX);
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let _unused = cx.update_window(window, |_, _, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::SocialEnrollment, cx));
    });
    settle(window, cx);

    // 场景本身：示例库的欠款块里有欠款的人，登记表有行
    let page = cx.update(|cx| shell.read(cx).pages().social_enrollment.clone());
    assert!(
        state(&page, cx, |page, _| !page.arrears().is_empty()),
        "示例库的欠款块里应该有人"
    );
    assert!(
        state(&page, cx, |page, _| !page.shown().is_empty()),
        "示例库的登记表里应该有行"
    );

    // 1366 × 768：一屏放得下——底部操作行在滚动区的范围之内，表格至少有表头加两行的高度
    in_window(&window, cx, |window, cx| {
        for _ in 0..4 {
            window.render_frame(cx);
        }
        let scroll = window.find("se-scroll").bounds();
        let footer = window.find("se-footer").bounds();
        assert!(
            f32::from(footer.origin.y + footer.size.height)
                <= f32::from(scroll.origin.y + scroll.size.height) + 1.,
            "1366 × 768 下一屏放得下：底部操作行 {footer:?} 应在滚动区 {scroll:?} 之内"
        );
        let table = f32::from(window.find("table").bounds().size.height);
        assert!(
            table >= MIN_TABLE_HEIGHT - 1.,
            "1366 × 768 下表格至少要有表头加两行的高度，实际 {table}px"
        );
    });

    // 缩到 1024 × 640：表格仍有表头加两行的高度；底部操作行落到滚动区之外（所以整页能往下滚）
    cx.simulate_window_resize(window, size(px(1024.), px(640.)));
    settle(window, cx);
    let (scroll_bottom, title_top, footer_bottom, short_table) =
        in_window(&window, cx, |window, cx| {
            for _ in 0..5 {
                window.render_frame(cx);
            }
            let scroll = window.find("se-scroll").bounds();
            let title = window.find("se-title").bounds();
            let footer = window.find("se-footer").bounds();
            (
                f32::from(scroll.origin.y + scroll.size.height),
                f32::from(title.origin.y),
                f32::from(footer.origin.y + footer.size.height),
                f32::from(window.find("table").bounds().size.height),
            )
        });
    assert!(
        short_table >= MIN_TABLE_HEIGHT - 1.,
        "1024 × 640 下表格只有 {short_table}px 高，连表头加两行都不够"
    );
    assert!(
        footer_bottom > scroll_bottom + 1.,
        "1024 × 640 下底部操作行应落到滚动区之外（{footer_bottom}px > {scroll_bottom}px），整页才需要滚动"
    );

    // 往下滚：页头往上挪出去，底部操作行进到滚动区里
    in_window(&window, cx, |window, cx| {
        window.scroll(
            "se-scroll",
            ScrollDelta::Pixels(point(px(0.), px(-600.))),
            cx,
        );
    });
    cx.executor().advance_clock(Duration::from_millis(600));
    settle(window, cx);
    let (title_after, footer_after) = in_window(&window, cx, |window, cx| {
        window.render_frame(cx);
        (
            f32::from(window.find("se-title").bounds().origin.y),
            f32::from(
                window.find("se-footer").bounds().origin.y
                    + window.find("se-footer").bounds().size.height,
            ),
        )
    });
    assert!(
        title_after < title_top - 20.,
        "滚动之后页头应往上挪：{title_top}px → {title_after}px"
    );
    assert!(
        footer_after <= scroll_bottom + 1.,
        "滚到底之后底部操作行应在滚动区之内：{footer_after}px ≤ {scroll_bottom}px"
    );

    // 滚回顶上，把欠款余额块收起：卡片还是最小高度（表格仍有两行），但整页要滚的距离短了一截
    in_window(&window, cx, |window, cx| {
        window.scroll(
            "se-scroll",
            ScrollDelta::Pixels(point(px(0.), px(600.))),
            cx,
        );
    });
    cx.executor().advance_clock(Duration::from_millis(600));
    settle(window, cx);
    assert!(
        state(&page, cx, |page, _| !page.arrears_block_folded()),
        "示例库没点过收起（示例数据不带界面设置）"
    );
    in_window(&window, cx, |window, cx| {
        window.click("se-arrears-fold", cx)
    });
    settle(window, cx);
    assert!(state(&page, cx, |page, _| page.arrears_block_folded()));
    let (folded_footer, folded_table) = in_window(&window, cx, |window, cx| {
        window.render_frame(cx);
        let footer = window.find("se-footer").bounds();
        (
            f32::from(footer.origin.y + footer.size.height),
            f32::from(window.find("table").bounds().size.height),
        )
    });
    assert!(
        folded_footer < footer_bottom - 100.,
        "收起欠款块之后要滚的距离应短一截：{footer_bottom}px → {folded_footer}px"
    );
    assert!(
        folded_table >= MIN_TABLE_HEIGHT - 1.,
        "收起欠款块之后表格仍要有表头加两行的高度，实际 {folded_table}px"
    );
}
