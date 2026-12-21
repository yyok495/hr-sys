//! 退休计划在界面上的全过程：详情"退休"一栏、设置退休计划的对话框（范围说明、就地提示）、
//! 年龄表编辑器的"按现行政策填入"。
//!
//! 测的是界面和服务层连在一起的完整过程（对话框、就地提示、通知都不弹真实窗口）。
//! 示例数据是编造的：张三丰 1985 年出生（男职工，现行法定退休日期 2048-09-11）、
//! 沈七七 1991 年出生（女职工，类别没设置时按退休最早的一类估算）。

#![cfg(windows)]

mod common;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, Entity, TestAppContext};
use hr_app::EmployeeId;
use hr_ui::AppShell;

use common::open_shell;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_retire_";

fn page_of<P: 'static>(
    shell: &Entity<AppShell>,
    cx: &App,
    pick: impl FnOnce(&hr_ui::pages::Pages) -> &Entity<P>,
) -> Entity<P> {
    pick(shell.read(cx).pages()).clone()
}

/// 在员工列表里选中一名示例员工（按姓名），返回编号。
fn select_named(shell: &Entity<AppShell>, name: &str, cx: &mut TestAppContext) -> EmployeeId {
    cx.update(|cx| {
        let page = page_of(shell, cx, |pages| &pages.employees);
        let id = page
            .read(cx)
            .visible_rows()
            .iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("示例数据里应有「{name}」"))
            .id;
        page.update(cx, |page, cx| page.select(id, cx));
        id
    })
}

/// 选中员工详情里"退休"一栏的某一项的值。
fn retirement_value(shell: &Entity<AppShell>, name: &str, cx: &mut TestAppContext) -> String {
    cx.update(|cx| {
        let page = page_of(shell, cx, |pages| &pages.employees);
        page.read(cx)
            .retirement_lines()
            .into_iter()
            .flatten()
            .find(|(label, _)| label == name)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("退休一栏里应有「{name}」"))
    })
}

/// 打开选中员工的"设置退休计划"对话框。
fn open_plan_dialog(shell: &Entity<AppShell>, window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        let page = page_of(shell, cx, |pages| &pages.employees);
        page.update(cx, |page, cx| page.open_retirement_plan(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 对话框的表单此刻的类别说明、是不是提醒、范围说明。
fn plan_notes(shell: &Entity<AppShell>, cx: &mut TestAppContext) -> (String, bool, String) {
    cx.update(|cx| {
        let page = page_of(shell, cx, |pages| &pages.employees);
        let form = page.read(cx).retirement_form().expect("对话框开着").clone();
        let form = form.read(cx);
        (
            form.category_note(cx),
            form.category_is_warning(cx),
            form.range_note(cx),
        )
    })
}

/// 在对话框的表单上做一件事（选类别、填日期）。
fn edit_plan(
    shell: &Entity<AppShell>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    edit: impl FnOnce(
        &mut hr_ui::pages::employees::RetirementPlanForm,
        &mut gpui_kit::Window,
        &mut gpui_kit::Context<hr_ui::pages::employees::RetirementPlanForm>,
    ),
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        let page = page_of(shell, cx, |pages| &pages.employees);
        let form = page.read(cx).retirement_form().expect("对话框开着").clone();
        form.update(cx, |form, cx| edit(form, window, cx));
    });
}

fn click(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

fn dialog_open(window: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.has_active_dialog(cx)
    })
    .expect("窗口还在")
}

/// 退休计划对话框里的那条问题说明（界面测试用）。
fn plan_problem(shell: &Entity<AppShell>, cx: &mut TestAppContext) -> Option<String> {
    cx.update(|cx| {
        let page = page_of(shell, cx, |pages| &pages.employees);
        page.read(cx).retirement_form()?.read(cx).problem()
    })
}

/// 详情"退休"一栏：男职工只有一类，写明法定退休日期和计划退休日期（没设置时按法定）；
/// "设置退休计划…"的对话框写明范围，计划日期太早就地说明原因，改对了才保存并记日志。
#[gpui_kit::test]
fn a_retirement_plan_is_set_in_a_dialog_that_explains_the_range(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = select_named(&shell, "张三丰", cx);
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
    assert_eq!(retirement_value(&shell, "退休年龄类别", cx), "男职工");
    assert_eq!(retirement_value(&shell, "法定退休日期", cx), "2048-09-11");
    assert_eq!(
        retirement_value(&shell, "改革前法定退休日期", cx),
        "2045-09-11"
    );
    assert_eq!(
        retirement_value(&shell, "计划退休日期", cx),
        "未设置，按法定退休日期"
    );

    open_plan_dialog(&shell, window, cx);
    assert!(dialog_open(window, cx), "点按钮之后对话框打开");
    let (note, warning, range) = plan_notes(&shell, cx);
    assert_eq!(
        note,
        "按男职工算：法定退休日期 2048-09-11（改革前 2045-09-11）。"
    );
    assert!(!warning, "男职工只有一类，不用提醒核对");
    assert!(
        range.starts_with("可以填 2045-09-11 到 2051-09-11 之间的日期"),
        "{range}"
    );
    let _unused = cx.update_window(window, |_, window, _cx| {
        // 两行说明都画在字段下面（不只是记在表单里）
        window.find("retire-plan-category-note");
        window.find("retire-plan-range");
    });

    // 早于改革前的法定退休日期：不保存，原因写在表单最下面
    edit_plan(&shell, window, cx, |form, window, cx| {
        form.set_planned("2044-09-11", window, cx)
    });
    click(window, "retire-plan-save", cx);
    assert!(dialog_open(window, cx), "计划日期不在范围里，对话框不关");
    assert_eq!(
        plan_problem(&shell, cx).as_deref(),
        Some(
            "计划退休日期不能早于 2045-09-11：弹性提前最多 3 年，而且不能低于改革前的法定退休年龄"
        )
    );
    let _unused = cx.update_window(window, |_, window, _cx| {
        window.find("retire-plan-problem");
    });

    // 日期写得不认得（13 月 40 日不存在；"2045年9月11日"这类中文写法是认得的）：不保存，
    // 问题画在日期栏下面（点保存时才检查）
    edit_plan(&shell, window, cx, |form, window, cx| {
        form.set_planned("2045-13-40", window, cx)
    });
    click(window, "retire-plan-save", cx);
    assert!(dialog_open(window, cx), "日期认不出来，对话框不关");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.find("retire-plan-date-problem");
    });

    // 改对之后保存：对话框关掉，详情和日志都是新的
    edit_plan(&shell, window, cx, |form, window, cx| {
        form.set_planned("2045-09-11", window, cx);
        form.set_confirmed("2026-12-01", window, cx)
    });
    click(window, "retire-plan-save", cx);
    assert!(!dialog_open(window, cx), "保存之后对话框关掉");
    assert_eq!(
        retirement_value(&shell, "计划退休日期", cx),
        "2045-09-11（弹性提前）"
    );
    assert_eq!(retirement_value(&shell, "确认日期", cx), "2026-12-01");
    let stored = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .employee_detail(id)
            .expect("读取档案")
            .expect("档案")
    });
    assert_eq!(stored.retirement.plan_kind, "弹性提前");
    // 对话框里类别停在"未设置"上（男职工只有一类，不用特意选）：保存后类别仍是未设置
    assert!(!stored.retirement.category_set && !stored.retirement.estimated);
    let logged = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .audit_log(None, 50)
            .expect("读取日志")
            .into_iter()
            .any(|entry| entry.action == "retire_plan" && entry.summary.contains("张三丰"))
    });
    assert!(logged, "设置退休计划应记进操作日志");
}

/// 女职工在年龄表里有两类：没设置时按退休最早的一类估算，详情和对话框都用橙色提醒核对；
/// 选定类别之后范围按那一类算，提醒消失。
#[gpui_kit::test]
fn a_womans_category_is_an_estimate_until_she_is_given_one(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = select_named(&shell, "沈七七", cx);
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
    assert_eq!(
        retirement_value(&shell, "退休年龄类别", cx),
        "未设置（按女职工（原法定 50 岁）估算，请核对）"
    );
    assert_eq!(retirement_value(&shell, "法定退休日期", cx), "2046-03-25");

    open_plan_dialog(&shell, window, cx);
    let (note, warning, range) = plan_notes(&shell, cx);
    assert!(
        note.starts_with("还没设置类别，先按退休最早的一类（女职工（原法定 50 岁））估算"),
        "{note}"
    );
    assert!(warning, "估算的要提醒核对");
    // 按原 50 岁那一类算：改革前 50 岁是 2041-03-25，现行 55 岁是 2046-03-25，最晚再往后 3 年
    assert!(
        range.starts_with("可以填 2041-03-25 到 2049-03-25 之间的日期"),
        "{range}"
    );

    // 选成原 55 岁那一类：范围按它算，不再是估算
    edit_plan(&shell, window, cx, |form, window, cx| {
        form.set_category(Some("female_55"), window, cx)
    });
    let (note, warning, range) = plan_notes(&shell, cx);
    assert_eq!(note, "现行法定退休日期 2049-03-25（改革前 2046-03-25）。");
    assert!(!warning);
    assert!(
        range.starts_with("可以填 2046-03-25 到 2052-03-25 之间的日期"),
        "{range}"
    );
    click(window, "retire-plan-save", cx);
    assert!(!dialog_open(window, cx));
    assert_eq!(
        retirement_value(&shell, "退休年龄类别", cx),
        "女职工（原法定 55 岁）"
    );
    assert_eq!(retirement_value(&shell, "法定退休日期", cx), "2049-03-25");
    let stored = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .employee_detail(id)
            .expect("读取档案")
            .expect("档案")
    });
    assert!(stored.retirement.category_set && !stored.retirement.estimated);
}

/// 已经退休的人看得到退休一栏，但没有"设置退休计划…"（不办理）。
#[gpui_kit::test]
fn people_who_have_retired_see_the_dates_but_cannot_set_a_plan(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    select_named(&shell, "邓五五", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("employee-retire-plan").is_none(),
            "退休的人没有设置退休计划的按钮"
        );
    });
    assert_eq!(
        retirement_value(&shell, "退休年龄类别", cx),
        "未设置（按女职工（原法定 50 岁）估算，请核对）"
    );
}

/// 年龄表编辑器："按现行政策填入"一键填好三行（男职工、原 55 岁、原 50 岁的女职工），
/// 各行带着渐进式延迟的规则；保存后按现行政策算得出来。
#[gpui_kit::test]
fn the_age_table_editor_fills_in_the_current_policy(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| page_of(&shell, cx, |pages| &pages.parameters));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.open_structured("retirement.age_table", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert_eq!(
            page.read(cx).flow_rows(cx),
            3,
            "示例数据是按现行政策填的三行"
        );
        // 新版面的每一格都画出来了
        window.find("retire-name-0");
        window.find("retire-code-0");
        window.find("retire-delay-step-0");
        window.find("retire-max-delay-0");
    });
    click(window, "rule-remove-row-0", cx);
    click(window, "rule-remove-row-0", cx);
    let rows = cx.update(|cx| page.read(cx).flow_rows(cx));
    assert_eq!(rows, 1, "移除两行后剩一行");
    click(window, "rule-fill-policy", cx);
    let rows = cx.update(|cx| page.read(cx).flow_rows(cx));
    assert_eq!(rows, 3, "按现行政策填入之后是三行");
    click(window, "rule-save", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx), "保存之后对话框关掉");
    });
    let rules = cx.update(|cx| {
        hr_domain::params::parse_retirement_rules(
            page.read(cx)
                .value_of("retirement.age_table")
                .as_deref()
                .unwrap_or(""),
        )
    });
    assert_eq!(rules, hr_domain::retirement::current_policy_rules());
}
