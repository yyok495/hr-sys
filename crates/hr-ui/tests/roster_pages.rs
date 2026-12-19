//! 四张名册页和"我的视图"页的界面测试：预览里敏感信息是掩码、导出前二次确认、
//! 选列和排序会被记住、"我的视图"页能打开名册和恢复默认、截止日写错就地提示。
//!
//! 每个用例在自己的临时目录里建一个带编造示例数据的服务（`common::sample_service`），
//! 导出的文件也写在临时目录里，测完留给下一次运行清。

#![cfg(windows)]

use std::path::PathBuf;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, Entity, TestAppContext};
use hr_app::RosterKind;
use hr_ui::pages::my_views::MyViewsPage;
use hr_ui::pages::roster::RosterPage;
use hr_ui::{AppShell, Page};

mod common;

use common::open_shell;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_roster_";

/// 本用例的临时目录（放导出的文件）。
fn temp_dir() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "{PREFIX}{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

fn roster_page(shell: &Entity<AppShell>, kind: RosterKind, cx: &App) -> Entity<RosterPage> {
    shell.read(cx).pages().roster(kind).clone()
}

fn views_page(shell: &Entity<AppShell>, cx: &App) -> Entity<MyViewsPage> {
    shell.read(cx).pages().my_views.clone()
}

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn state<T>(
    page: &Entity<RosterPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&RosterPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

/// 把后台的导出跑完再画一帧。
fn settle(window: AnyWindowHandle, page: &Entity<RosterPage>, cx: &mut TestAppContext) {
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!page.read(cx).busy(), "导出跑完之后不该还在忙");
    });
}

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 在职名册：按截止日算出每个人，预览里身份证号是掩码，导出之前先列清内容并二次确认。
#[gpui_kit::test]
fn the_roster_shows_masked_values_and_asks_before_exporting(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| roster_page(&shell, RosterKind::Active, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::RosterActive, cx));
        window.render_frame(cx);
    });
    assert_eq!(cx.update(|cx| shell.read(cx).page()), Page::RosterActive);

    let count = state(&page, cx, |page, _| page.people_count());
    assert!(count > 0, "示例数据里应有在职的人");
    assert!(state(&page, cx, |page, _| page.load_error().is_none()));
    let title = state(&page, cx, |page, _| page.title());
    assert!(title.contains("名册"), "名册标题由系统生成：{title}");
    let headers = state(&page, cx, |page, _| page.shown_headers());
    let total = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .roster_columns(RosterKind::Active)
            .expect("名册的列")
            .len()
    });
    assert_eq!(
        headers.len(),
        total,
        "没保存过视图时显示全部列：{headers:?}"
    );

    // 预览里的身份证号是掩码
    let id = state(&page, cx, |page, _| page.cell(0, "身份证号")).expect("有身份证号这一格");
    assert!(id.contains('*'), "预览里身份证号应是掩码：{id}");

    // 点"导出 Excel"先确认；取消什么都不导出
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.ask_export(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "导出之前要确认");
        window.click("cancel", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx));
        assert!(page.read(cx).exported().is_none(), "取消之后没有导出");
    });

    // 确认之后写文件（界面测试直接给路径，不弹"另存为"）
    let dir = temp_dir();
    let target = dir.join("在职名册.xlsx");
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.export_to(target.clone(), window, cx));
        assert!(page.read(cx).busy(), "导出期间是忙的");
    });
    settle(window, &page, cx);
    assert!(target.is_file(), "导出的文件要写出来：{}", target.display());
    assert_eq!(
        state(&page, cx, |page, _| page
            .exported()
            .map(|p| p.to_path_buf())),
        Some(target.clone())
    );
    let audits = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .audit_log(None, 10)
            .expect("操作日志")
    });
    assert!(
        audits
            .iter()
            .any(|entry| entry.action == "export" && entry.summary.contains("导出")),
        "导出要记进操作日志：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );

    // 勾了导出完整值：确认按钮是红色这类的事在对话框里，这里只看结果和日志
    let _unused = cx.update_window(window, |_, _, cx| {
        page.update(cx, |page, cx| page.set_reveal_sensitive(true, cx));
        assert!(page.read(cx).reveal_sensitive());
    });
    frame(window, cx);
    let revealed = dir.join("在职名册-完整值.xlsx");
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.export_to(revealed.clone(), window, cx))
    });
    settle(window, &page, cx);
    assert!(revealed.is_file());
    let audits = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .audit_log(None, 10)
            .expect("操作日志")
    });
    assert!(
        audits.iter().any(|entry| entry.summary.contains("完整值")),
        "导出完整值要在日志里写明：{:?}",
        audits
            .iter()
            .map(|entry| &entry.summary)
            .collect::<Vec<_>>()
    );

    // 点一行到这个人的档案
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.open(0, window, cx))
    });
    assert_eq!(cx.update(|cx| shell.read(cx).page()), Page::Employees);
}

/// 选列：去掉一列、调换先后，保存后名册跟着变；重建页面（相当于下次打开）还是这样；
/// "我的视图"页能打开名册、恢复默认，名册页跟着回到全部列。
#[gpui_kit::test]
fn chosen_columns_are_remembered_and_can_be_reset(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| roster_page(&shell, RosterKind::Active, cx));
    let views = cx.update(|cx| views_page(&shell, cx));
    let before = state(&page, cx, |page, _| page.shown_headers());
    let all = before.len();

    // 打开选列对话框：去掉"年龄"，把"姓名"往上挪一位
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.open_columns(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "选列在对话框里");
        let form = page.read(cx).columns_form().expect("对话框内容").clone();
        form.update(cx, |form, cx| {
            form.toggle("age", cx);
            form.move_column("name", true, cx);
        });
        window.click("roster-columns-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "保存之后对话框关掉");
    });
    let after = state(&page, cx, |page, _| page.shown_headers());
    assert_eq!(after.len(), all - 1, "去掉了一列：{after:?}");
    assert!(!after.iter().any(|header| header == "年龄"));
    let name_at = after
        .iter()
        .position(|header| header == "姓名")
        .expect("有姓名列");
    let position_before = before
        .iter()
        .position(|header| header == "姓名")
        .expect("有姓名列");
    assert_eq!(name_at + 1, position_before, "姓名往上挪了一位：{after:?}");
    assert!(
        state(&page, cx, |page, _| page.people_count()) > 0,
        "改了列之后人还在"
    );

    // "我的视图"页看得到
    cx.update(|cx| views.update(cx, |views, cx| views.reload(cx)));
    let descriptions = cx.update(|cx| views.read(cx).descriptions());
    assert!(
        descriptions[0].contains(&format!("显示 {} 列", all - 1)),
        "{descriptions:?}"
    );

    // 相当于下次打开：新建的页面按保存的视图显示
    let reopened = cx
        .update_window(window, |_, window, cx| {
            let hub = shell.read(cx).hub().clone();
            let service = shell.read(cx).service().clone();
            cx.new(|cx| RosterPage::new(RosterKind::Active, service, &hub, window, cx))
        })
        .expect("新建名册页");
    assert_eq!(state(&reopened, cx, |page, _| page.shown_headers()), after);

    // 恢复默认：视图清掉，名册页跟着回到全部列
    let _unused = cx.update_window(window, |_, window, cx| {
        views.update(cx, |views, cx| views.reset(0, window, cx));
    });
    frame(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.view_columns()),
        Vec::<String>::new()
    );
    assert_eq!(state(&page, cx, |page, _| page.shown_headers()), before);
    let saved = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .roster_view(RosterKind::Active)
            .expect("读视图")
    });
    assert!(saved.is_none_or(|view| view.columns.is_empty() && view.widths.is_empty()));

    // "打开名册"跳到那张名册页
    cx.update(|cx| shell.update(cx, |shell, cx| shell.navigate(Page::MyViews, cx)));
    let _unused = cx.update_window(window, |_, window, cx| {
        views.update(cx, |views, cx| views.open(0, window, cx))
    });
    assert_eq!(cx.update(|cx| shell.read(cx).page()), Page::RosterActive);
}

/// 截止日：改了按新的日期重算（标题里的日期跟着变）；写错时就地提示，名册保持原样。
#[gpui_kit::test]
fn the_cutoff_date_is_applied_and_a_bad_one_is_explained(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| roster_page(&shell, RosterKind::EarlyRetired, cx));
    let title_before = state(&page, cx, |page, _| page.title());
    let count_before = state(&page, cx, |page, _| page.people_count());

    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.set_cutoff("2025-06-30", window, cx);
            page.apply_cutoff(window, cx);
        });
    });
    assert_eq!(
        state(&page, cx, |page, cx| page.cutoff_text(cx)),
        "2025-06-30"
    );
    let title_after = state(&page, cx, |page, _| page.title());
    assert_ne!(
        title_before, title_after,
        "标题里有截止日：{title_before} → {title_after}"
    );
    assert!(
        title_after.contains("2025")
            || title_after.contains("2025-06-30")
            || title_after.contains("2025年6月30日"),
        "标题里的截止日应跟着变：{title_after}"
    );

    // 写错的日期：留在筛选区提示，名册不动
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.set_cutoff("2025-02-30", window, cx);
            page.apply_cutoff(window, cx);
            assert!(
                page.problem()
                    .is_some_and(|problem| problem.contains("截止日"))
            );
            assert_eq!(
                page.people_count(),
                count_before,
                "日期写错时保留上一次的名册"
            );
        });
    });
    frame(window, cx);

    // 改回正确的日期，提示消失
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.set_cutoff("2025-06-30", window, cx);
            page.apply_cutoff(window, cx);
            assert!(page.problem().is_none());
        });
    });
}
