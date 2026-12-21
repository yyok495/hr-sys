//! 回归测试：每个用通用表格的页面，表格都要拿到真正的高度并画出数据行。
//!
//! 起因：`table_fit::host` 外面又套了一层块容器时，表格只剩表头那么高（36px），数据行一条也画不出来；
//! 无头测试只看页面里的数据，没看画出来的表格，所以一直没发现，直到真实窗口截图才暴露。
//! 这里逐页检查画出来的表格高度和第 0 行的元素。示例数据里没有内容的页面（例如一张内退名册都没有人）
//! 显示的是空状态，没有表格，这样的页面跳过；备份和操作日志先做一次手动备份，让它们有内容可列。

#![cfg(windows)]

mod common;

use std::path::PathBuf;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, ElementId, TestAppContext};
use hr_app::{HrService, RosterKind};
use hr_ui::Page;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_tables_";

/// 表头 36px 加两行 44px：表格至少要有这么高才算给数据行留了地方。
const MIN_TABLE_HEIGHT: f32 = 36. + 2. * 44.;

/// 每个页面的表格里有多少行；行数为 0 的页面显示空状态，没有表格。
fn rows_of(page: Page, service: &HrService) -> usize {
    let count = |result: Result<usize, hr_app::AppError>| result.unwrap_or(0);
    match page {
        Page::Contracts => count(service.contract_rows().map(|rows| rows.len())),
        Page::Reminders => count(service.reminders().map(|rows| rows.len())),
        Page::Backup => count(service.backups().map(|rows| rows.len())),
        Page::AuditLog => count(service.audit_log(None, 10).map(|rows| rows.len())),
        Page::Organization => count(service.departments().map(|rows| rows.len())),
        Page::RosterActive => roster_rows(RosterKind::Active, service),
        Page::RosterLeft => roster_rows(RosterKind::Left, service),
        Page::RosterEarlyRetired => roster_rows(RosterKind::EarlyRetired, service),
        Page::RosterNotJoined => roster_rows(RosterKind::NotJoined, service),
        _ => 0,
    }
}

fn roster_rows(kind: RosterKind, service: &HrService) -> usize {
    service
        .roster(kind, hr_domain::clock::today(), false)
        .map(|roster| roster.rows.len())
        .unwrap_or(0)
}

/// 检查当前页面画出来的每一张表格（组件库把表格根节点登记成 `table`）：有真正的高度，第 0 行画出来了。
fn assert_tables_are_drawn(window: AnyWindowHandle, what: &str, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..4 {
            window.render_frame(cx);
        }
    });
    cx.update_window(window, |_, window, _| {
        let tables = window.find_all("table");
        assert!(!tables.is_empty(), "{what}：应有表格");
        for table in &tables {
            let height = f32::from(table.bounds().size.height);
            assert!(
                height >= MIN_TABLE_HEIGHT,
                "{what}：画出来的表格只有 {height}px 高，数据行没有地方画"
            );
        }
        // 一页里有好几张表时（组织与岗位）"第 0 行"不止一个，只要求至少画出来一个
        let rows = window.find_all(ElementId::from(("row", 0usize)));
        assert!(!rows.is_empty(), "{what}：第 0 行没有画出来");
    })
    .expect("读界面");
}

#[gpui_kit::test]
fn every_list_table_gets_real_height_and_draws_its_rows(cx: &mut TestAppContext) {
    let (window, shell) = common::open_shell(PREFIX, cx);
    // 做一次手动备份并通知各页面重新取数：备份页有备份可列，操作日志里也有了记录
    cx.update(|cx| {
        shell.read(cx).service().backup_now(None).expect("手动备份");
        shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx));
    });
    let pages = [
        Page::Contracts,
        Page::Reminders,
        Page::Backup,
        Page::AuditLog,
        Page::Organization,
        Page::RosterActive,
        Page::RosterLeft,
        Page::RosterEarlyRetired,
        Page::RosterNotJoined,
    ];
    let mut checked = 0;
    for page in pages {
        let rows = cx.update(|cx| rows_of(page, shell.read(cx).service()));
        if rows == 0 {
            continue;
        }
        checked += 1;
        let _unused = cx.update_window(window, |_, _, cx| {
            shell.update(cx, |shell, cx| shell.navigate(page, cx));
        });
        assert_tables_are_drawn(window, &format!("{page:?}（{rows} 行）"), cx);
    }
    assert!(checked >= 6, "至少检查了六个有数据的页面：{checked}");
}

/// 导入向导第四步的校验结果表：读完文件、走到校验这一步之后，表格也要有真正的高度。
#[gpui_kit::test]
fn the_import_preview_table_gets_real_height(cx: &mut TestAppContext) {
    let (window, shell) = common::open_shell(PREFIX, cx);
    let dir: PathBuf = std::env::temp_dir().join(format!("{PREFIX}{}_file", std::process::id()));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let file = hr_app::sample::write_roster_workbook(&dir.join("花名册.xlsx"), false);
    let page = cx.update(|cx| shell.read(cx).pages().data_import.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::DataImport, cx));
        page.update(cx, |page, cx| page.use_file(file, window, cx));
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            for _ in 0..3 {
                page.next(window, cx);
            }
            assert_eq!(page.step_no(), 3, "停在校验与预览");
            // 示例库里没有文件里的那些部门，先勾上"自动新增"
            page.set_add_missing(true, window, cx);
            page.check(window, cx);
        });
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, _, cx| {
        assert_eq!(
            page.read(cx).preview_counts().map(|counts| counts.3),
            Some(0),
            "校验没有错误"
        );
    });
    assert_tables_are_drawn(window, "导入向导的校验结果表", cx);
}
