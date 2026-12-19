//! 劳动合同、状态变动、到期提醒三个页面的界面测试，以及首页的到期提醒横幅。
//!
//! 每个用例在自己的临时目录里建一个带编造示例数据的服务，测的是界面和服务层连在一起的完整过程。

#![cfg(windows)]

mod common;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, AppContext, Entity, TestAppContext};
use hr_app::{ContractRow, EmployeeFilter, EmployeeId};
use hr_domain::contract::ReminderLevel;
use hr_ui::pages::contracts::ContractState;
use hr_ui::{AppShell, Page};

use common::open_shell;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_people_";

fn contracts_page(
    shell: &Entity<AppShell>,
    cx: &App,
) -> Entity<hr_ui::pages::contracts::ContractsPage> {
    shell.read(cx).pages().contracts.clone()
}

fn status_page(
    shell: &Entity<AppShell>,
    cx: &App,
) -> Entity<hr_ui::pages::status_change::StatusChangePage> {
    shell.read(cx).pages().status_change.clone()
}

fn reminders_page(
    shell: &Entity<AppShell>,
    cx: &App,
) -> Entity<hr_ui::pages::reminders::RemindersPage> {
    shell.read(cx).pages().reminders.clone()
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

/// 缓急的先后：已过期 0、紧急 1、即将到期 2、不在提醒里 3。
fn rank(row: &ContractRow) -> u8 {
    match row.reminder {
        Some(ReminderLevel::Expired) => 0,
        Some(ReminderLevel::Urgent) => 1,
        Some(ReminderLevel::Upcoming) => 2,
        None => 3,
    }
}

/// 劳动合同页：默认只列算作在职的人，急的排前面，可以按到期情况筛选；点一行到这个人的档案。
#[gpui_kit::test]
fn the_contract_list_puts_urgent_contracts_first_and_opens_the_person(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| contracts_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
    let shown = cx.update(|cx| page.read(cx).shown().to_vec());
    assert!(!shown.is_empty(), "示例数据里应有合同");
    assert!(shown.iter().all(|row| row.active), "默认只列算作在职的人");
    for pair in shown.iter().zip(shown.iter().skip(1)) {
        assert!(rank(pair.0) <= rank(pair.1), "急的排前面：{:?}", pair.0);
    }
    for row in &shown {
        assert_eq!(
            row.current.is_none(),
            row.total == 0,
            "没登记合同的人一份都没有：{row:?}"
        );
    }

    // 按第一行的到期情况筛选：留下的都是同一种情况
    let first_state = shown[0].reminder.map(|level| match level {
        ReminderLevel::Expired => ContractState::Expired,
        ReminderLevel::Urgent => ContractState::Urgent,
        ReminderLevel::Upcoming => ContractState::Upcoming,
    });
    if let Some(state) = first_state {
        let _unused = cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            page.update(cx, |page, cx| page.filter_state(Some(state), window, cx));
        });
        let filtered = cx.update(|cx| page.read(cx).shown().to_vec());
        assert!(!filtered.is_empty());
        assert!(
            filtered.iter().all(|row| row.reminder == shown[0].reminder),
            "{filtered:?}"
        );
    }
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.filter_state(None, window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 把不算在职的人也列出来：不会比刚才少
        page.update(cx, |page, cx| page.include_inactive(true, cx));
    });
    let everyone = cx.update(|cx| page.read(cx).shown().len());
    assert!(everyone >= shown.len(), "{everyone} 对比 {}", shown.len());

    // 点第一行：跳到员工档案，选中的就是这个人
    let first = shown[0].id;
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open(0, window, cx));
    });
    cx.update(|cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.page(),
            Page::Employees,
            "点合同清单的一行应跳到员工档案"
        );
        assert_eq!(
            shell.pages().employees.read(cx).selected_id(),
            Some(first),
            "选中的就是这一行的人"
        );
    });
}

/// 状态变动：能变更为哪些状态由流转表决定；对话框里写明办理后的结果和同时登记的信息；
/// 生效日期没填就地提示；确认后状态变了、离职信息登记了、履历和日志里都有了。
#[gpui_kit::test]
fn a_status_change_lists_its_impact_is_confirmed_and_written_to_the_history(
    cx: &mut TestAppContext,
) {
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
        let targets = page.read(cx).target_names();
        assert_eq!(
            targets,
            ["内退", "待岗", "离职"],
            "在岗的人可以变更为这几项"
        );
        let history = page.read(cx).history();
        assert!(
            history.iter().all(|title| title == "入职"),
            "示例员工只有入职时的履历：{history:?}"
        );
        page.update(cx, |page, cx| page.open_status(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "点办理应弹出对话框");
        // 默认停在第一个目标上；"办理后"的说明写明会变成什么
        let impact = page.read(cx).impact(cx);
        assert!(impact[0].contains("由「在岗」变为「内退」"), "{impact:?}");
        page.update(cx, |page, cx| page.fill("to", "left", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let impact = page.read(cx).impact(cx);
        assert!(impact[0].contains("「离职」"), "{impact:?}");
        assert!(
            impact.iter().any(|line| line.contains("同时登记离职信息")),
            "办离职要说明会同时登记离职信息：{impact:?}"
        );
        page.update(cx, |page, cx| page.fill("effective_date", "", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("change-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "生效日期没填不应办理");
        assert!(
            page.read(cx).problem_of("effective_date", cx).is_some(),
            "生效日期没填应就地提示"
        );
        page.update(cx, |page, cx| {
            page.fill("effective_date", "2026-12-31", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("change-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "办理之后对话框关掉");
    });
    let after = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .employee_detail(id)
            .expect("读档案")
            .expect("办了离职的人仍在库里")
    });
    assert_eq!(after.row.status, "离职");
    assert!(after.departure.is_some(), "同时登记了离职信息");
    assert!(after.changes.iter().any(|change| change.title == "离职"));
    let history = cx.update(|cx| page.read(cx).history());
    assert!(
        history.iter().filter(|title| *title == "离职").count() == 1,
        "履历里多了离职这一次变动：{history:?}"
    );
    let logged = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .audit_log(None, 50)
            .expect("读日志")
            .iter()
            .any(|entry| entry.action == "status_change" && entry.summary.contains("离职"))
    });
    assert!(logged, "状态变动应记进操作日志");
    // 已离职的人不能再调整：按钮对应的对话框里说明原因
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            page.read(cx).target_names().is_empty(),
            "离职的人没有可以再办理的状态变动"
        );
        page.update(cx, |page, cx| page.open_adjust(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        page.update(cx, |page, cx| {
            page.fill("effective_date", "2026-12-31", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("change-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "一项都没改不应办理");
        let problem = page.read(cx).form_problem(cx);
        assert!(
            problem
                .as_deref()
                .is_some_and(|text| text.contains("还没有改动任何一项")),
            "{problem:?}"
        );
    });
}

/// 调整部门、职务、职级、类别：状态不变，只登记改了的项，写进展历。
#[gpui_kit::test]
fn an_adjustment_changes_only_what_was_picked_and_leaves_a_history(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = cx.update(|cx| employee_named(&shell, cx, "何二二"));
    let page = cx.update(|cx| status_page(&shell, cx));
    let (before, other) = cx.update(|cx| {
        let service = shell.read(cx).service();
        let before = service
            .employee_detail(id)
            .expect("读档案")
            .expect("示例员工");
        // 换成另一个人员类别
        let other = service
            .dict_options("person_category")
            .expect("人员类别")
            .into_iter()
            .find(|(_, name)| *name != before.row.category)
            .expect("有别的类别可以换")
            .0;
        (before, other)
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        shell.update(cx, |shell, cx| shell.navigate(Page::StatusChanges, cx));
        page.update(cx, |page, cx| page.pick(id, window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_adjust(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let impact = page.read(cx).impact(cx);
        assert!(
            impact[0].contains("还没有改动任何一项"),
            "刚打开时一项都没改：{impact:?}"
        );
        page.update(cx, |page, cx| page.fill("category", &other, window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let impact = page.read(cx).impact(cx);
        assert!(
            impact[0].contains(&format!("类别：{} →", before.row.category)),
            "说明里写明类别从什么变成什么：{impact:?}"
        );
        page.update(cx, |page, cx| {
            page.fill("effective_date", "2026-12-31", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("change-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "办理之后对话框关掉");
    });
    let after = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .employee_detail(id)
            .expect("读档案")
            .expect("仍在")
    });
    assert_eq!(after.row.status, before.row.status, "状态不变");
    assert_ne!(after.row.category, before.row.category, "类别变了");
    assert_eq!(after.row.department, before.row.department, "没选的项不变");
    assert_eq!(
        after.changes.len(),
        before.changes.len() + 1,
        "履历里多一条"
    );
}

/// 到期提醒：按缓急从急到缓列出，可以按缓急筛选；点一行到这个人的档案。
#[gpui_kit::test]
fn reminders_are_listed_by_urgency_and_open_the_person(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| reminders_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
    let shown = cx.update(|cx| page.read(cx).shown().to_vec());
    assert!(!shown.is_empty(), "示例数据里有到期提醒");
    let level_rank = |level: ReminderLevel| match level {
        ReminderLevel::Expired => 0,
        ReminderLevel::Urgent => 1,
        ReminderLevel::Upcoming => 2,
    };
    for pair in shown.iter().zip(shown.iter().skip(1)) {
        assert!(
            level_rank(pair.0.level) <= level_rank(pair.1.level),
            "急的排前面：{:?}",
            pair.0
        );
    }
    let wanted = shown[0].level;
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.filter_level(Some(wanted), window, cx));
    });
    let filtered = cx.update(|cx| page.read(cx).shown().to_vec());
    assert!(!filtered.is_empty());
    assert!(
        filtered.iter().all(|reminder| reminder.level == wanted),
        "{filtered:?}"
    );

    // 点一行：跳到这个人的档案
    let target = shown[0].employee;
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open(0, window, cx));
    });
    cx.update(|cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.page(), Page::Employees);
        assert_eq!(shell.pages().employees.read(cx).selected_id(), Some(target));
    });
}

/// 首页的到期提醒横幅：有提醒时出现，点"查看提醒"进入列表；关掉之后不再出现。
#[gpui_kit::test]
fn the_home_page_shows_a_reminder_banner_until_it_is_dismissed(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    assert!(
        cx.update(|cx| shell.read(cx).reminder_banner_shown()),
        "示例数据里有提醒，首页应有横幅"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("reminder-banner-row").bounds().top() >= gpui_kit::px(86.),
            "横幅在面包屑栏下方"
        );
        window.click("reminder-banner-open", cx);
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        assert_eq!(shell.read(cx).page(), Page::Reminders, "点查看提醒进入列表");
        shell.update(cx, |shell, cx| shell.navigate(Page::Employees, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(shell.read(cx).reminder_banner_shown(), "回到首页横幅还在");
        // 提示条自带的关闭按钮（标题栏上也有一个叫 close 的，要限定在横幅里找）
        window.within("reminder-banner-row").click("close", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !shell.read(cx).reminder_banner_shown(),
            "关掉之后这次不再出现"
        );
    });
}
