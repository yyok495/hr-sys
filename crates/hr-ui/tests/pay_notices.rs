//! 工资表页的提醒收成一行（使用者 2026-12-26 同意）。
//!
//! 提醒两条以上时，工具行下面先只画一行"提醒 N 条，点开看"，点了"展开"才逐条画各条横幅——
//! 正文、"去处理""去核对"这些按钮和关闭小按钮都还在各自那一条上；再点一下（按钮换成"收起"）又收成一行。
//! 只有一条时没有这一行，照旧直接画那条横幅。目的是让 1366 × 768 下的表格多露几行，
//! 所以这里量的是表格的高度：收着的时候真的比展开时高。
//!
//! 用示例库（编造的数据）：编辑中的 2026-12 本来就带着几条提醒。

#![cfg(windows)]

mod common;

use std::sync::Arc;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, Entity, TestAppContext};
use hr_app::HrService;
use hr_ui::pages::pay::payroll::PayrollPage;
use hr_ui::{AppShell, Page};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_notices_";

/// 两条横幅的高度：展开之后多画的那几条至少占这么高，表格才真的矮下去。
const TWO_BANNERS: f32 = 72.;

/// 读页面的状态。
fn state<T>(
    page: &Entity<PayrollPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&PayrollPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 把后台的事跑完，再画两帧（横幅、表格跟着页面状态重画）。
fn settle(window: AnyWindowHandle, page: &Entity<PayrollPage>, cx: &mut TestAppContext) {
    cx.executor().run_until_parked();
    frame(window, cx);
    frame(window, cx);
    assert!(
        !state(page, cx, |page, _| page.busy()),
        "后台的事跑完之后不该还在忙"
    );
}

/// 点页面上的一个按钮。
fn click(window: AnyWindowHandle, id: impl Into<ElementId>, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.click(id, cx));
}

/// 画出来的工资表格有多高（组件库把表格根节点登记成 `table`）。
fn table_height(window: &gpui_kit::Window) -> f32 {
    let tables = window.find_all("table");
    assert_eq!(tables.len(), 1, "工资表页只有一张表");
    f32::from(tables[0].bounds().size.height)
}

/// 打开外壳，停在工资表页最近的一个月份上（页面打开时默认停的那个）。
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

#[gpui_kit::test]
fn two_or_more_notices_fold_into_one_line_until_expanded(cx: &mut TestAppContext) {
    let service = common::sample_service(PREFIX);
    let (window, _shell, page) = open_payroll(Arc::clone(&service), cx);
    settle(window, &page, cx);

    // 场景本身：示例库里编辑中的月份带着几条提醒
    let banners = state(&page, cx, |page, _| page.banner_texts());
    let ids: Vec<&str> = banners.iter().map(|(id, _)| *id).collect();
    assert!(banners.len() >= 3, "示例库里本来的提醒：{ids:?}");
    assert!(
        ids.contains(&"payroll-banner-arrears-charged") && ids.contains(&"payroll-banner-negative"),
        "示例库里本来的提醒：{ids:?}"
    );
    assert!(!state(&page, cx, |page, _| page.notices_expanded()));
    assert_eq!(
        state(&page, cx, |page, _| page.notice_summary_text()),
        Some(format!("提醒 {} 条，点开看。", banners.len()))
    );

    // 默认收起：只有那一行，各条横幅和它们上面的按钮都没有画；表格高
    let folded_height = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.find("payroll-notices").visible(),
                "收成的那一行画出来"
            );
            assert_eq!(
                window.find("payroll-notices-toggle").label(),
                Some("展开"),
                "按钮是「展开」"
            );
            for id in &ids {
                assert!(
                    window.try_find(ElementId::from(*id)).is_none(),
                    "{id} 不该画：收着的时候只有一行"
                );
            }
            assert!(window.try_find("payroll-negative-open").is_none());
            table_height(window)
        })
        .expect("读界面");

    // 点"展开"：那一行留在最上面（按钮换成"收起"），各条横幅逐条画出来，表格矮下去
    click(window, "payroll-notices-toggle", cx);
    settle(window, &page, cx);
    assert!(state(&page, cx, |page, _| page.notices_expanded()));
    assert_eq!(
        state(&page, cx, |page, _| page.notice_summary_text()),
        Some(format!("提醒 {} 条。", banners.len()))
    );
    let expanded_height = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("payroll-notices").visible());
            assert_eq!(
                window.find("payroll-notices-toggle").label(),
                Some("收起"),
                "按钮换成「收起」"
            );
            for id in &ids {
                assert!(
                    window.find(ElementId::from(*id)).visible(),
                    "{id} 展开后画出来"
                );
            }
            assert_ne!(
                window.find("payroll-negative-open").disabled(),
                Some(true),
                "横幅上的按钮照旧能点"
            );
            table_height(window)
        })
        .expect("读界面");
    assert!(
        folded_height - expanded_height >= TWO_BANNERS,
        "收着时表格 {folded_height}px，展开后 {expanded_height}px：展开多画的横幅应把表格压矮至少 {TWO_BANNERS}px"
    );

    // 再点一下收起：回到只有一行
    click(window, "payroll-notices-toggle", cx);
    settle(window, &page, cx);
    assert!(!state(&page, cx, |page, _| page.notices_expanded()));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("payroll-banner-arrears-charged").is_none());
        assert_eq!(window.find("payroll-notices-toggle").label(), Some("展开"));
    });
}

#[gpui_kit::test]
fn a_single_notice_is_drawn_directly(cx: &mut TestAppContext) {
    let service = common::sample_service(PREFIX);
    let (window, shell, page) = open_payroll(Arc::clone(&service), cx);
    settle(window, &page, cx);
    let month = state(&page, cx, |page, _| page.displayed_month()).expect("停在一个月份上");

    // 提醒少到只剩一条的过程：先展开，把两条可收起的（欠款、补扣）逐条关掉……
    click(window, "payroll-notices-toggle", cx);
    settle(window, &page, cx);
    for id in [
        "payroll-banner-arrears-charged",
        "payroll-banner-arrears-recovered",
    ] {
        let _unused = cx.update_window(window, |_, window, cx| {
            window.within(id).click("close", cx);
        });
        settle(window, &page, cx);
    }
    // ……再给实发为负、还没写处理说明的那一行写上说明（经服务层，和"去处理"对话框保存是同一个用例）
    // （已自动记欠款的那种——陶二十六——本来就不在这一条横幅里，不用管）
    let view = service.payroll(month).expect("取工资表视图");
    let pending: Vec<_> = view
        .warnings
        .iter()
        .filter(|warning| {
            warning.kind == hr_app::pay::view::WarningKind::NegativeNet
                && warning.negative_note.is_empty()
        })
        .collect();
    assert!(
        !pending.is_empty(),
        "场景本身：示例里有一行实发为负没写说明"
    );
    for warning in pending {
        service
            .set_negative_note(month, warning.employee, "测试：已核对，下月补发（编造）")
            .expect("写处理说明");
    }
    sync_page(window, &shell, &page, cx);

    // 只剩一条：没有"提醒 N 条"那一行，这条横幅直接画出来，连它上面的按钮
    let banners = state(&page, cx, |page, _| page.banner_texts());
    assert_eq!(banners.len(), 1, "{banners:?}");
    assert_eq!(state(&page, cx, |page, _| page.notice_summary_text()), None);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("payroll-notices").is_none(), "一条不收");
        assert!(window.find(ElementId::from(banners[0].0)).visible());
    });
}
