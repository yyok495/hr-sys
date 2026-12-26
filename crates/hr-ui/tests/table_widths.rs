//! 回归测试：列数不多、本该一屏看得全的列表，在默认窗口（1366 × 768）下不该出横向滚动条。
//!
//! 起因：`table_fit` 只在表格比各列基准宽度之和**更宽**时把多出来的宽度分给各列；更窄时各列不缩、横向滚动，
//! 最右的几列被挤出可视区。薪酬标准、个税资料、数据字典三张表都出过（基准宽度之和超过表格宽度），无头测试里
//! 中文字形比真实窗口窄得多，看内容看不出问题，直到 2026-12-25 的真实窗口截图才发现。
//! 这里逐页量：第 0 行的宽度（各列宽度之和）不超过表格的宽度。
//!
//! 有意横向滚动的表不在这里：工资表（26 列）、工资项目表（12 列）、四张名册和员工档案的列表（列多，
//! 默认分栏下列表只有约 710px 宽，一期的截图里就带着横向滚动条）。
//! 示例数据里没有内容的页面显示的是空状态、没有表格，这样的页面跳过。

#![cfg(windows)]

mod common;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AnyWindowHandle, AppContext, Role, TestAppContext};
use hr_ui::Page;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_widths_";

/// 检查当前页面画出来的每一张表格：最右边一列表头的右缘不超过表格的右缘（超过了就是各列宽度之和大于表格宽度，
/// 表格横向滚动、最右的列被挤出可视区）。数据行的宽度被表格的可视宽度限住，量它看不出溢出，所以量表头。
/// 返回这一页有几张表格（显示空状态时是 0，调用方跳过）。
///
/// 一页里有好几张表时（组织与岗位）表头不止一组：按位置挑出落在这张表格顶部那一条里的列标题。
fn assert_no_horizontal_scroll(
    window: AnyWindowHandle,
    what: &str,
    cx: &mut TestAppContext,
) -> usize {
    // 页面切过去之后数据在后台取，先让后台任务跑完、多画几帧，表格才画得出来
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..6 {
            window.render_frame(cx);
        }
    });
    cx.update_window(window, |_, window, _| {
        let tables = window.find_all("table");
        let headers = window.find_all_by_role(Role::ColumnHeader);
        for table in &tables {
            let bounds = table.bounds();
            let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let right = left + f32::from(bounds.size.width);
            // 列标题在表格顶部（表头行高 36px），左缘落在表格里——右边另起一张表（员工档案的详情）的表头不算；
            // 没有文字的一栏可能是"全选"之类的空表头，只看有文字的
            let mut rightmost: Option<f32> = None;
            for header in &headers {
                let cell = header.bounds();
                let (x, y) = (f32::from(cell.origin.x), f32::from(cell.origin.y));
                if x >= left && x < right && y >= top && y <= top + 40. && header.label().is_some()
                {
                    let edge = x + f32::from(cell.size.width);
                    rightmost = Some(rightmost.map_or(edge, |previous| previous.max(edge)));
                }
            }
            // 没有带文字的列标题的表（只剩一个空表头）量不出各列之和，跳过
            let Some(edge) = rightmost else {
                continue;
            };
            assert!(
                edge <= right + 0.5,
                "{what}：最右一列表头画到 {edge}px，超过了表格的右缘（表格宽 {}px，右缘在 {right}px），最右的列被挤出可视区、出了横向滚动条",
                right - left
            );
        }
        tables.len()
    })
    .expect("读界面")
}

#[gpui_kit::test]
fn list_tables_fit_the_default_window_without_scrolling_sideways(cx: &mut TestAppContext) {
    let (window, shell) = common::open_shell(PREFIX, cx);
    // 做一次手动备份：备份页有备份可列，操作日志里也有了记录
    cx.update(|cx| {
        shell.read(cx).service().backup_now(None).expect("手动备份");
        shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx));
    });
    let pages = [
        Page::Organization,
        Page::Contracts,
        Page::StatusChanges,
        Page::Reminders,
        Page::MyViews,
        Page::Dictionary,
        Page::SystemParams,
        Page::Backup,
        Page::AuditLog,
        // 示例库里还没有薪酬标准和扣除记录（等演示数据补上）时这两页是空状态，会自动跳过
        Page::SalaryStandards,
        Page::TaxData,
        // 二期第 2 步"社保"组（S7）：缴费基数页一屏看得全（S10 起示例库自带缴费基数，这页真的量到）
        Page::SocialBase,
        // 二期第 2 步"社保"组：参保信息页（S10 起示例库自带参保信息，这页真的量到）
        Page::SocialEnrollment,
        // 工资及社保报表页：汇总模式 9～10 列，基准宽度之和不到 1000px，1366 × 768 下应一屏看得全
        // （分月模式月份多时有意横向滚动，不在这里量）
        Page::PayReport,
    ];
    let mut checked: Vec<String> = Vec::new();
    for page in pages {
        let _unused = cx.update_window(window, |_, _, cx| {
            shell.update(cx, |shell, cx| shell.navigate(page, cx));
        });
        if assert_no_horizontal_scroll(window, &format!("{page:?}"), cx) > 0 {
            checked.push(format!("{page:?}"));
        }
    }
    // 示例库里一定有数据的两页必须量到（薪酬标准页要等演示数据补上才有表；其余页面示例数据变了可能显示空状态）
    for required in ["Organization", "Dictionary"] {
        assert!(
            checked.iter().any(|name| name == required),
            "{required} 这一页应有表格可量；实际量了：{checked:?}"
        );
    }
}
