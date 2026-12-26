//! 内退生活费改由薪酬标准来（WP34）的界面用例：办内退的表单只填税前一个金额；详情"内退"一栏
//! 显示"现行生活费（薪酬标准）"（带"去修改…"跳转）和"最近一期实发"；内退记录的表单里两个
//! 金额只读。用编造的示例数据，测的是界面和服务层连在一起的完整过程。

#![cfg(windows)]

mod common;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, AppContext, Entity, TestAppContext};
use hr_app::{EmployeeFilter, EmployeeId};
use hr_domain::pay_model::{PayMethod, StandardSource};
use hr_ui::pages::employees::{DetailTab, EmployeesPage, RecordKind};
use hr_ui::{AppShell, Page};

use common::open_shell;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_early_";

fn employees_page(shell: &Entity<AppShell>, cx: &App) -> Entity<EmployeesPage> {
    shell.read(cx).pages().employees.clone()
}

fn status_page(
    shell: &Entity<AppShell>,
    cx: &App,
) -> Entity<hr_ui::pages::status_change::StatusChangePage> {
    shell.read(cx).pages().status_change.clone()
}

/// 按姓名找一名示例员工的编号。
fn employee_named(shell: &Entity<AppShell>, cx: &App, name: &str) -> EmployeeId {
    shell
        .read(cx)
        .service()
        .employees(&EmployeeFilter::default())
        .expect("员工列表")
        .into_iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("示例数据里应有「{name}」"))
        .id
}

fn detail_of(shell: &Entity<AppShell>, id: EmployeeId, cx: &App) -> hr_app::EmployeeDetail {
    shell
        .read(cx)
        .service()
        .employee_detail(id)
        .expect("读取档案")
        .unwrap_or_else(|| panic!("编号 {id} 的员工应存在且未作废"))
}

/// 办内退的表单只留税前一个金额（税后不再登记）；不填办不了，填了之后系统按它生成薪酬标准，
/// "办理后"写明发放由系统按月计算。
#[gpui_kit::test]
fn the_early_retirement_form_asks_for_one_amount_only(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = cx.update(|cx| employee_named(&shell, cx, "郑一一"));
    let page = cx.update(|cx| status_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        shell.update(cx, |shell, cx| shell.navigate(Page::StatusChanges, cx));
        page.update(cx, |page, cx| page.pick(id, window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_status(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        page.update(cx, |page, cx| page.fill("to", "early_retired", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 只有税前一栏；税后那栏没有了（WP34）
        assert!(
            window.try_find("change-allowance-before").is_some(),
            "办内退的表单要有税前生活费一栏"
        );
        assert!(
            window.try_find("change-allowance-after").is_none(),
            "税后生活费一栏应该去掉了"
        );
        let impact = page.read(cx).impact(cx);
        assert!(
            impact
                .iter()
                .any(|line| line.contains("发的时候由系统按月计算")),
            "「办理后」要写明发放由系统按月计算：{impact:?}"
        );
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 不填税前生活费办不了（服务层按它生成薪酬标准）
        window.click("change-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "税前生活费没填不应办理");
        assert!(
            page.read(cx)
                .problem_of("allowance_before_tax_cents", cx)
                .is_some(),
            "没填税前生活费应就地提示"
        );
        page.update(cx, |page, cx| {
            page.fill("allowance_before_tax_cents", "3,000", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("change-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "填了税前生活费应能办理");
    });
    // 办完之后：状态变了，税前数生成了一条"固定月金额"的薪酬标准（来源 early_retirement）
    cx.update(|cx| {
        let service = shell.read(cx).service();
        let detail = service.employee_detail(id).expect("读详情").expect("在");
        assert_eq!(detail.row.status_code, "early_retired");
        assert!(detail.early_retirement.is_some());
        let standards = service
            .salary_standards(Some(id))
            .expect("薪酬标准")
            .into_iter()
            .find(|row| row.standard.source == StandardSource::EarlyRetirement)
            .expect("办内退应生成一段薪酬标准");
        assert_eq!(standards.standard.method, PayMethod::Monthly);
        assert_eq!(standards.standard.amount_cents, 300_000);
        assert_eq!(
            detail.early_current_cents,
            Some(300_000),
            "详情的「现行生活费」就是这个数"
        );
    });
}

/// 详情"内退"一栏：两个"办内退时的"金额之外，多"现行生活费（薪酬标准）"（带"去修改…"，
/// 跳到薪酬标准页并选中这个人）和"最近一期实发"；示例库里有已封账的工资月份，都有数。
#[gpui_kit::test]
fn the_detail_shows_the_current_allowance_the_last_net_and_jumps_to_standards(
    cx: &mut TestAppContext,
) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = cx.update(|cx| employee_named(&shell, cx, "陶二十六"));
    let page = cx.update(|cx| employees_page(&shell, cx));
    let current = cx.update(|cx| detail_of(&shell, id, cx).early_current_cents);
    assert_eq!(
        current,
        Some(380_000),
        "陶二十六的现行生活费是薪酬标准上的 3,800.00"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.open(id, DetailTab::Leave, cx);
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let current_line = window.find("employee-early-current");
        assert!(current_line.visible(), "现行生活费这一行要画出来");
        assert_eq!(
            current_line.label(),
            Some("3,800.00 元"),
            "现行生活费来自薪酬标准"
        );
        assert!(
            window.find("employee-early-go").visible(),
            "旁边要有「去修改…」按钮"
        );
        let last_net = window.find("employee-early-last-net");
        assert!(last_net.visible(), "最近一期实发这一行要画出来");
        let net_text = last_net.label().unwrap_or_default();
        assert!(
            net_text.ends_with(" 元") && net_text != "—",
            "示例库里已封账了一个月，实发应有数：{net_text}"
        );
        window.click("employee-early-go", cx);
    });
    // 跳到薪酬标准页，选中这个人
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(shell.read(cx).page(), Page::SalaryStandards);
    });
    cx.update(|cx| {
        let standards = shell.read(cx).pages().salary_standards.clone();
        assert_eq!(
            standards.read(cx).picked(),
            Some(id),
            "跳过去之后薪酬标准页停在这一个人上"
        );
    });
}

/// 内退记录的表单：开始日期还能改，两个"办内退时的标准"只能看——打字改不动，
/// 下面一行小字指去「工资 › 薪酬标准」。
#[gpui_kit::test]
fn the_early_retirement_record_amounts_are_read_only(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = cx.update(|cx| employee_named(&shell, cx, "陶二十六"));
    let page = cx.update(|cx| employees_page(&shell, cx));
    let record_id = cx.update(|cx| {
        detail_of(&shell, id, cx)
            .early_retirement
            .expect("陶二十六办过内退")
            .id
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.open(id, DetailTab::Leave, cx);
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.open_record_edit(RecordKind::EarlyRetirement, record_id, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "应弹出内退记录的修改对话框");
        let before = window.find("rec-allowance-before");
        assert_eq!(before.value(), Some("3,800.00"), "办内退时的税前数");
        let after = window.find("rec-allowance-after");
        assert_eq!(after.value(), Some(""), "示例里税后没有登记");
        // 只读：点进去打字改不动
        window.click("rec-allowance-before", cx);
        window.input("XYZ", cx);
        window.click("rec-allowance-after", cx);
        window.input("XYZ", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("rec-allowance-before").value(),
            Some("3,800.00"),
            "税前一栏只读：打字改不动"
        );
        assert_eq!(
            window.find("rec-allowance-after").value(),
            Some(""),
            "税后一栏只读：打字改不动"
        );
        let note = window.find("rec-allowance-before-note");
        assert!(
            note.visible(),
            "下面一行小字要写明发放由系统按月计算、改生活费去薪酬标准"
        );
    });
}
