//! 员工档案页"列表 | 详情"分栏的无头界面测试：分隔条可以拖、拖过的宽度记进界面设置、
//! 重新打开沿用、窗口变窄时详情让位、变宽后回到拖过的宽度。
//!
//! 分隔条本身测试框架登记不到，所以从详情面板左边缘往右 2px 处起拖：分隔条是跨在两栏分界线上
//! 的一条 9px 宽的带子，详情面板的左边缘正在其中。往左拖是详情变宽、列表变窄。
//! 注意：组件事件的订阅回调要等当前界面事务结束才触发，
//! 所以"触发事件"与"断言结果"必须拆成两次独立的窗口操作。

#![cfg(windows)]

use std::sync::Arc;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, ElementId, Entity, Pixels, TestAppContext, Window,
    point, px, size,
};
use hr_app::HrService;
use hr_ui::pages::employees::{DETAIL_WIDTH_SETTING, EmployeesPage};

mod common;

// 详情分栏的默认宽度、最小宽度，列表卡片的最小宽度和两栏之间的空隙，
// 与 `metrics` 里的同名常量一致（那个模块不对测试公开）。
const DETAIL_WIDTH: f32 = 360.;
const DETAIL_MIN_WIDTH: f32 = 280.;
const LIST_MIN_WIDTH: f32 = 380.;
const SPLIT_GAP: f32 = 12.;

/// 画几帧：分栏的宽度在排版之后才报上来，变了要再下一帧才画出来。
fn settle(window: &mut Window, cx: &mut App) {
    for _ in 0..5 {
        window.render_frame(cx);
    }
}

/// 列表面板、详情面板此刻画出来的位置和大小。
fn panes(window: &Window) -> (Bounds<Pixels>, Bounds<Pixels>) {
    (
        window.find("employee-list-pane").bounds(),
        window.find("employee-detail-pane").bounds(),
    )
}

/// 画几帧后量两栏。
fn settled_panes(
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> (Bounds<Pixels>, Bounds<Pixels>) {
    cx.update_window(window, |_, window, cx| {
        settle(window, cx);
        panes(window)
    })
    .unwrap()
}

/// 打开窗口、点第 0 行选中一名员工（详情里才有内容），返回服务、窗口、页面和两栏此刻的大小。
fn open_with_an_employee(
    cx: &mut TestAppContext,
) -> (
    Arc<HrService>,
    AnyWindowHandle,
    Entity<EmployeesPage>,
    Bounds<Pixels>,
    Bounds<Pixels>,
) {
    let (window, shell) = common::open_shell("hr_sys_split_", cx);
    let service = cx.update(|cx| shell.read(cx).service().clone());
    let page = cx.update(|cx| shell.read(cx).pages().employees.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        settle(window, cx);
        window.click(ElementId::from(("row", 0usize)), cx);
    });
    let (list, detail) = settled_panes(window, cx);
    (service, window, page, list, detail)
}

/// 把分隔条从两栏的分界线拖到 `to_x`（窗口坐标）。
fn drag_divider_to(
    window: AnyWindowHandle,
    detail: Bounds<Pixels>,
    to_x: Pixels,
    cx: &mut TestAppContext,
) {
    let from = point(detail.left() + px(2.), detail.center().y);
    let to = point(to_x, from.y);
    let _unused = cx.update_window(window, |_, window, cx| window.drag(from, to, cx));
}

/// 读出记下来的详情宽度（没存过是 `None`）。
fn saved_width(service: &HrService) -> Option<String> {
    service.setting(DETAIL_WIDTH_SETTING).expect("读界面设置")
}

/// 没拖过时详情是默认宽度；分隔条往左拖 200px 后详情变宽 200px、列表让出同样的宽度，
/// 拖完的宽度记进界面设置，重新打开的窗口沿用这个宽度。
#[gpui_kit::test]
fn dragging_the_divider_widens_the_detail_and_the_width_is_remembered(cx: &mut TestAppContext) {
    let (service, window, _page, list_before, detail_before) = open_with_an_employee(cx);
    assert!(
        (f32::from(detail_before.size.width) - DETAIL_WIDTH).abs() < 1.,
        "没拖过时详情应是默认宽度 {DETAIL_WIDTH}：{detail_before:?}"
    );
    assert_eq!(saved_width(&service), None, "没拖过时不该有保存的宽度");

    drag_divider_to(window, detail_before, detail_before.left() - px(200.), cx);

    let (list_after, detail_after) = settled_panes(window, cx);
    let grown = f32::from(detail_after.size.width) - f32::from(detail_before.size.width);
    assert!(
        (grown - 200.).abs() < 1.5,
        "拖动后详情应加宽 200px，实际加了 {grown}px"
    );
    let yielded = f32::from(list_before.size.width) - f32::from(list_after.size.width);
    assert!(
        (yielded - 200.).abs() < 1.5,
        "列表应让出 200px，实际让了 {yielded}px"
    );
    assert!(
        f32::from(detail_after.left() - list_after.right()).abs() < 1.5,
        "拖动后两栏应仍然紧挨着：{list_after:?} {detail_after:?}"
    );
    assert_eq!(
        saved_width(&service).as_deref(),
        Some("560"),
        "拖完的宽度应记进界面设置"
    );

    // 同一个数据库再开一个窗口：详情按记下来的宽度显示
    let (second, _shell) = common::open_shell_with(service.clone(), cx);
    let (_list, detail) = settled_panes(second, cx);
    assert!(
        (f32::from(detail.size.width) - 560.).abs() < 1.5,
        "重新打开的窗口应沿用拖过的宽度 560px：{detail:?}"
    );
}

/// 分隔条往右拖得很远：详情停在最小宽度，不会更窄。
#[gpui_kit::test]
fn the_detail_stops_at_its_minimum_width(cx: &mut TestAppContext) {
    let (service, window, _page, _list, detail_before) = open_with_an_employee(cx);

    drag_divider_to(window, detail_before, detail_before.right() + px(600.), cx);

    let (_list, detail) = settled_panes(window, cx);
    assert!(
        (f32::from(detail.size.width) - DETAIL_MIN_WIDTH).abs() < 1.5,
        "详情不应窄于最小宽度 {DETAIL_MIN_WIDTH}：{detail:?}"
    );
    assert_eq!(
        saved_width(&service).as_deref(),
        Some("280"),
        "拖到最小宽度也应记下来"
    );
}

/// 窗口变窄时详情让位（列表保住最小宽度），让位不改变记下来的宽度；窗口拉宽后详情回到
/// 拖过的宽度，多出来的都给列表。
#[gpui_kit::test]
fn a_narrow_window_makes_the_detail_yield_and_a_wide_one_gives_the_width_back(
    cx: &mut TestAppContext,
) {
    let (service, window, _page, _list, detail_before) = open_with_an_employee(cx);
    drag_divider_to(window, detail_before, detail_before.left() - px(200.), cx);
    let (_list, detail) = settled_panes(window, cx);
    assert!(
        (f32::from(detail.size.width) - 560.).abs() < 1.5,
        "拖动后详情应是 560px：{detail:?}"
    );

    // 窄到放不下"列表最小宽度 + 560"：详情让位
    cx.simulate_window_resize(window, size(px(1024.), px(640.)));
    let (list, detail) = settled_panes(window, cx);
    let detail_width = f32::from(detail.size.width);
    assert!(
        (DETAIL_MIN_WIDTH - 1. ..560. - 20.).contains(&detail_width),
        "窗口变窄后详情应让位（不窄于最小宽度 {DETAIL_MIN_WIDTH}）：{detail:?}"
    );
    assert!(
        f32::from(list.size.width) >= LIST_MIN_WIDTH + SPLIT_GAP - 1.5,
        "让位之后列表面板应不窄于最小宽度加空隙：{list:?}"
    );
    assert!(
        f32::from(detail.left() - list.right()).abs() < 1.5 && detail.right() <= px(1024.),
        "让位之后两栏应紧挨着、都在窗口里：{list:?} {detail:?}"
    );
    assert_eq!(
        saved_width(&service).as_deref(),
        Some("560"),
        "让位只是临时的，不该改写记下来的宽度"
    );

    // 拉宽：详情回到拖过的宽度
    cx.simulate_window_resize(window, size(px(1680.), px(1050.)));
    let (list, detail) = settled_panes(window, cx);
    assert!(
        (f32::from(detail.size.width) - 560.).abs() < 1.5,
        "窗口拉宽后详情应回到 560px：{detail:?}"
    );
    assert!(
        f32::from(list.size.width) > 700.,
        "窗口拉宽后多出来的宽度应给列表：{list:?}"
    );
}

/// 规范约定的最小窗口（1024 × 640）里，默认宽度的详情不用让位；窗口还原后一切照旧。
#[gpui_kit::test]
fn the_default_width_fits_in_the_smallest_window(cx: &mut TestAppContext) {
    let (service, window, _page, _list, _detail) = open_with_an_employee(cx);

    cx.simulate_window_resize(window, size(px(1024.), px(640.)));
    let (list, detail) = settled_panes(window, cx);
    assert!(
        (f32::from(detail.size.width) - DETAIL_WIDTH).abs() < 1.5,
        "最小窗口里默认宽度应保持不变：{detail:?}"
    );
    assert!(
        f32::from(list.size.width) >= LIST_MIN_WIDTH + SPLIT_GAP - 1.5,
        "最小窗口里列表应保住最小宽度：{list:?}"
    );
    assert!(
        f32::from(detail.left() - list.right()).abs() < 1.5 && detail.right() <= px(1024.),
        "两栏应紧挨着、都在窗口里：{list:?} {detail:?}"
    );
    assert_eq!(saved_width(&service), None, "没拖过就不该有保存的宽度");

    cx.simulate_window_resize(window, size(px(1366.), px(768.)));
    let (_list, detail) = settled_panes(window, cx);
    assert!(
        (f32::from(detail.size.width) - DETAIL_WIDTH).abs() < 1.5,
        "窗口还原后详情应还是默认宽度：{detail:?}"
    );
}
