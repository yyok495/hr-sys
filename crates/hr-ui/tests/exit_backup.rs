//! 退出程序前的备份询问、配色切换（无头界面测试）。
//!
//! 覆盖：关窗口先弹询问而不是直接关；取消（点按钮或按 Esc）留在程序里；直接退出不留备份；
//! 备份并退出留下一份 `exit-` 备份再关窗口；状态栏记着上次备份的时间；
//! 点标题栏的配色按钮弹出菜单、点菜单项就换配色；配色换成蓝色后浅色、深色两套主题都跟着换，
//! 选择存进界面设置，重新打开还是它。
//!
//! 数据全部是编造的示例数据，写在本进程专属的临时目录里。

#![cfg(windows)]

mod common;

use std::sync::Arc;

use common::open_shell;
use gpui_kit::component::{Theme, WindowExt};
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{AnyWindowHandle, AppContext, Entity, MouseButton, Role, TestAppContext};
use hr_app::HrService;
use hr_ui::theme::{ACCENT_SETTING, Accent, Appearance, decode};
use hr_ui::{AppShell, Page};

const PREFIX: &str = "hr_sys_exit_";

/// 替外壳"关窗口"：弹出退出的询问。
fn ask_to_exit(shell: &Entity<AppShell>, window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.ask_before_exit(window, cx));
    })
    .expect("问的时候窗口还在");
}

fn backup_names(service: &HrService) -> Vec<String> {
    service
        .backups()
        .expect("列备份")
        .into_iter()
        .map(|backup| backup.name)
        .collect()
}

fn window_is_open(window: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
    cx.update_window(window, |_, _, _| ()).is_ok()
}

fn service_of(shell: &Entity<AppShell>, cx: &mut TestAppContext) -> Arc<HrService> {
    cx.update(|cx| Arc::clone(shell.read(cx).service()))
}

/// 关窗口先问：三个按钮都在；取消（点按钮、按 Esc）都留在程序里，下次关还会再问；不留下备份。
#[gpui_kit::test]
fn closing_the_window_asks_first_and_cancel_stays(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let service = service_of(&shell, cx);
    assert!(
        backup_names(&service).is_empty(),
        "启动不再自动备份，打开程序之后还没有备份"
    );
    assert_eq!(
        cx.read(|cx| shell.read(cx).last_backup_text().map(str::to_string)),
        None,
        "还没做过备份"
    );

    ask_to_exit(&shell, window, cx);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "关窗口应先弹询问");
        assert!(shell.read(cx).exit_prompt_shown());
        for id in ["exit-backup", "exit-leave", "exit-cancel"] {
            assert!(window.try_find(id).is_some(), "询问里应有「{id}」按钮");
        }
        // 询问已经开着时再关一次窗口：不重复弹
        shell.update(cx, |shell, cx| shell.ask_before_exit(window, cx));
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("exit-cancel", cx);
    })
    .unwrap();
    cx.executor().run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "取消后询问关掉");
        assert!(!shell.read(cx).exit_prompt_shown());
        assert!(!shell.read(cx).exiting());
        shell.update(cx, |shell, cx| shell.ask_before_exit(window, cx));
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "取消之后，再关窗口还会问");
        window.press("escape", cx);
    })
    .unwrap();
    cx.executor().run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!shell.read(cx).exit_prompt_shown(), "按 Esc 等于取消");
        assert!(!shell.read(cx).exiting());
    })
    .unwrap();
    assert!(window_is_open(window, cx), "取消后程序还在");
    assert!(backup_names(&service).is_empty(), "取消不做备份");
}

/// 选"直接退出"：不留备份，窗口关掉。
#[gpui_kit::test]
fn leaving_without_backup_closes_the_window_and_makes_no_backup(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let service = service_of(&shell, cx);

    ask_to_exit(&shell, window, cx);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("exit-leave", cx);
    })
    .unwrap();
    cx.executor().run_until_parked();

    assert!(!window_is_open(window, cx), "直接退出后窗口应关掉");
    assert!(backup_names(&service).is_empty(), "直接退出不做备份");
}

/// 选"备份并退出"：留下一份退出时做的备份（参与轮转的那种），然后窗口关掉。
#[gpui_kit::test]
fn backup_and_exit_makes_an_exit_backup_then_closes_the_window(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let service = service_of(&shell, cx);

    ask_to_exit(&shell, window, cx);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("exit-backup", cx);
    })
    .unwrap();
    cx.executor().run_until_parked();

    let names = backup_names(&service);
    assert_eq!(names.len(), 1, "退出时做了一份备份：{names:?}");
    assert!(names[0].starts_with("exit-"), "{names:?}");
    let logs = service.audit_log(None, 10).expect("读操作日志");
    assert!(
        logs.iter()
            .any(|entry| entry.summary.contains("退出时备份")),
        "操作日志里应有这一笔：{logs:?}"
    );
    assert!(!window_is_open(window, cx), "备份做完窗口应关掉");
}

/// 状态栏记着上次备份的时间；做过备份之后马上更新，离开首页时到期提醒横幅收起。
#[gpui_kit::test]
fn the_status_bar_tracks_the_last_backup(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let service = service_of(&shell, cx);
    assert_eq!(
        cx.read(|cx| shell.read(cx).last_backup_text().map(str::to_string)),
        None
    );

    service.backup_now(None).expect("手动备份");
    // 备份页做完备份会登记变更，外壳跟着重新取数
    cx.update(|cx| {
        shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx))
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let last = shell
            .read(cx)
            .last_backup_text()
            .expect("做过备份之后有上次备份的时间");
        assert!(last.starts_with("今天"), "刚做的备份是今天的：{last}");
        assert!(
            window.try_find("status-data-path").is_some(),
            "状态栏应有数据文件位置那一格"
        );
        assert!(
            window.try_find("accent-picker").is_some(),
            "标题栏应有配色按钮"
        );
    })
    .unwrap();
}

/// 配色：换成蓝色后浅色主题跟着换；再换深色，用的是蓝色系的深色；选择存进界面设置，
/// 重新打开外壳（相当于下次启动）还是蓝色。
#[gpui_kit::test]
fn the_accent_switches_to_blue_and_is_remembered(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            Theme::global(cx).theme_name().as_ref(),
            "HR_SYS 浅色",
            "默认青绿"
        );
        shell.update(cx, |shell, cx| shell.set_accent(Accent::Blue, window, cx));
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(shell.read(cx).accent(cx), Accent::Blue);
        assert_eq!(
            shell.read(cx).appearance(cx),
            Appearance::Light,
            "换配色不改变外观"
        );
        assert_eq!(Theme::global(cx).theme_name().as_ref(), "HR_SYS 浅色·蓝");
        shell.update(cx, |shell, cx| {
            shell.set_appearance(Appearance::Dark, window, cx)
        });
    })
    .unwrap();
    cx.update_window(window, |_, _, cx| {
        assert_eq!(Theme::global(cx).theme_name().as_ref(), "HR_SYS 深色·蓝");
        let stored = shell
            .read(cx)
            .service()
            .setting(ACCENT_SETTING)
            .expect("读界面设置")
            .expect("配色的选择存进了设置");
        assert_eq!(decode(&stored), Some(Accent::Blue));
    })
    .unwrap();

    // 重新打开外壳（相当于下次启动）：深色 + 蓝色
    let service = service_of(&shell, cx);
    let mut reopened = None;
    let second = cx.open_window(
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
        |window, cx| {
            let view = cx.new(|cx| AppShell::new(Arc::clone(&service), Vec::new(), window, cx));
            reopened = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        },
    );
    let reopened = reopened.expect("the window ran its builder");
    cx.update_window(second.into(), |_, _, cx| {
        assert_eq!(
            reopened.read(cx).accent(cx),
            Accent::Blue,
            "启动时按存下来的配色"
        );
        assert_eq!(reopened.read(cx).appearance(cx), Appearance::Dark);
    })
    .unwrap();
}

/// 离开首页再回来：到期提醒横幅收起，不占内容区的高度。
#[gpui_kit::test]
fn leaving_the_home_page_collapses_the_reminder_banner(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let shown_at_start = cx.update(|cx| shell.read(cx).reminder_banner_shown());
    if !shown_at_start {
        // 示例数据的到期日是写死的，离现在太远时没有提醒，这个用例验证不了
        // （不是悄悄通过：示例数据应当随时带着提醒，没有了要在这里暴露出来）
        panic!("示例数据里应当有到期提醒，首页应有横幅");
    }
    cx.update_window(window, |_, _, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::Dictionary, cx));
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        shell.update(cx, |shell, cx| shell.navigate(Page::Employees, cx));
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !shell.read(cx).reminder_banner_shown(),
            "离开首页之后横幅收起"
        );
    })
    .unwrap();
}

/// 点标题栏的配色按钮弹出菜单，点"蓝色"那一项就换过去。
///
/// 菜单项必须是真正的菜单项：组件库的 `PopupMenuItem::label` 建的是不可点的说明文字，
/// 看上去一样、点了没反应（真实窗口截图 2026-12-19 发现）。
#[gpui_kit::test]
fn the_accent_menu_switches_the_accent_when_an_item_is_clicked(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("accent-picker", cx);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let items = window.find_all_by_role(Role::MenuItem);
        let names: Vec<_> = items
            .iter()
            .map(|item| item.label().map(|label| label.to_string()))
            .collect();
        assert_eq!(
            names,
            vec![Some("青绿".to_string()), Some("蓝色".to_string())]
        );
        let blue = items
            .iter()
            .find(|item| item.label() == Some("蓝色"))
            .expect("菜单里有「蓝色」");
        assert_eq!(
            items[0].checked(),
            Some(true),
            "当前是青绿，青绿那一项应打勾"
        );
        let position = blue.bounds().center();
        window.pointer_move(position, None, cx);
        window.pointer_down(position, MouseButton::Left, cx);
        window.pointer_up(position, MouseButton::Left, cx);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            shell.read(cx).accent(cx),
            Accent::Blue,
            "点菜单项后换成蓝色"
        );
        assert_eq!(Theme::global(cx).theme_name().as_ref(), "HR_SYS 浅色·蓝");
    })
    .unwrap();
}
