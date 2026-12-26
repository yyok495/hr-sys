//! 可编辑表格小验证的无头界面测试（gpui-kit 的 `test-support`）：不开真实窗口，驱动真实的界面逻辑。
//!
//! 逐条对应界面分册 4.2 的清单：单格编辑、Tab / Enter 跳格、整块粘贴先预览、撤销重做、固定列和表格高度、
//! 无障碍编号；另加合计行和列的对齐、编辑中的格被滚出视野（4.2 第 7、8 项）。
//!
//! 注意：组件事件（回车、双击、失焦）的订阅回调要等当前界面事务结束才触发，所以"触发"和"断言"分开
//! （见 [`press`]、[`act`]、[`look`]）。"一行放得下""字有没有被截断"这类结论这里下不了，靠真实窗口截图。

#![cfg(windows)]

mod common;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, ClipboardItem, Context, ElementId, Entity, Pixels,
    TestAppContext, VisualTestContext, Window, px, size,
};
use p0_validation::editable::{
    self, COL_ATTENDANCE, COL_EMPLOYEE_NO, COL_GROSS_PAY, COL_HOUSING_FUND, COL_NAME, COL_PENSION,
    COL_REMARK, COL_VILLAGE, COLUMNS, EditableApp, FIXED_COLUMNS, ROW_COUNT, SAMPLE_PASTE,
    cell_input_id,
};

/// 表头 36px 加两行 44px：表格至少要有这么高才算给数据行留了地方。
const MIN_TABLE_HEIGHT: f32 = 36. + 2. * 44.;
/// 最后一行的行号。
const LAST_ROW: usize = ROW_COUNT - 1;
/// 最后一列的列号。
const LAST_COL: usize = COLUMNS.len() - 1;

/// 组件库给第 (行, 列) 格的编号（gpui-component 1.0.0 `src/table/state.rs:37-44`）。
fn cell_id(row: usize, col: usize) -> ElementId {
    let row = u32::try_from(row).expect("行号太大");
    let col = u32::try_from(col).expect("列号太大");
    ElementId::from(("table-cell", (u64::from(row) << 32) | u64::from(col)))
}

/// 组件库给第 `col` 列表头的编号。
fn header_id(col: usize) -> ElementId {
    ElementId::from(("col-header", col))
}

/// 合计行里第 `col` 列那一格的编号。
fn total_id(col: usize) -> ElementId {
    ElementId::from(("total", col))
}

/// 打开一个 1366 × 768 的无头窗口，挂上可编辑表格页面。
fn open_app(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<EditableApp>) {
    cx.update(gpui_kit::init);
    // 快捷键绑定与真实程序共用同一处注册
    cx.update(editable::init);
    // 组件库自带语言包；不设置的话控件的文案是英文
    cx.update(|_| gpui_kit::component::set_locale("zh-CN"));
    let (window, app) = common::open_window(cx, Some(size(px(1366.), px(768.))), |window, cx| {
        cx.new(|cx| EditableApp::new(window, cx))
    });
    (window.into(), app)
}

/// 画几帧：列宽、滚动、对话框这些要几帧才稳。
fn settle(window: &mut Window, cx: &mut App) {
    for _ in 0..5 {
        window.render_frame(cx);
    }
}

/// 让页面做一件事，然后画几帧。
fn act(
    app: &Entity<EditableApp>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    action: impl FnOnce(&mut EditableApp, &mut Window, &mut Context<EditableApp>),
) {
    cx.update_window(window, |_, window, cx| {
        app.update(cx, |app, cx| action(app, window, cx));
        settle(window, cx);
    })
    .expect("窗口还在");
}

/// 读窗口里的东西（先画几帧）。
fn look<R>(
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    read: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    cx.update_window(window, |_, window, cx| {
        settle(window, cx);
        read(window, cx)
    })
    .expect("窗口还在")
}

/// 按一个键：和真人按键走同一条路（按键绑定、动作派发）。
fn press(window: AnyWindowHandle, cx: &mut TestAppContext, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .expect("窗口还在");
    // 事件回调要等事务结束才到：把排到后面的跑完，再画几帧把结果摆出来
    cx.executor().run_until_parked();
    look(window, cx, settle);
}

/// 第 `cell` 格现在存着的文字。
fn value(
    app: &Entity<EditableApp>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    cell: (usize, usize),
) -> String {
    look(window, cx, |_, cx| {
        app.read(cx).cell_value(cell.0, cell.1, cx)
    })
}

/// 正在编辑的格。
fn editing(
    app: &Entity<EditableApp>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> Option<(usize, usize)> {
    look(window, cx, |_, cx| app.read(cx).editing_cell(cx))
}

/// 撤销栈、重做栈各有几批。
fn depths(
    app: &Entity<EditableApp>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> (usize, usize) {
    look(window, cx, |_, cx| app.read(cx).stack_depths())
}

/// 横向滚了多远（像素）。
fn scroll(app: &Entity<EditableApp>, window: AnyWindowHandle, cx: &mut TestAppContext) -> Pixels {
    look(window, cx, |_, cx| app.read(cx).horizontal_scroll(cx))
}

/// 往剪贴板放一段文本（和从 Excel 复制出来的一样）。
fn copy(cx: &mut TestAppContext, text: &str) {
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_string())));
}

/// 单击表格让它拿到键盘焦点（和真人按 Ctrl+V 之前先点一下表格一样）。
fn focus_table(app: &Entity<EditableApp>, window: AnyWindowHandle, cx: &mut TestAppContext) {
    look(window, cx, |window, cx| window.click("table", cx));
    look(window, cx, |window, cx| {
        assert!(
            app.read(cx).table_is_focused(window, cx),
            "单击之后键盘焦点应在表格上"
        );
    });
}

/// 进入某一格的编辑并填上文字（两次独立的事务，和真人"双击再打字"一样）。
fn edit(
    app: &Entity<EditableApp>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    cell: (usize, usize),
    text: &str,
) {
    act(app, window, cx, |app, window, cx| {
        app.begin_edit(cell.0, cell.1, window, cx)
    });
    act(app, window, cx, |app, window, cx| {
        app.set_editing_value(text, window, cx)
    });
}

// ---------------------------------------------------------------------------
// 第 1 项：单格编辑
// ---------------------------------------------------------------------------

/// 双击可编辑的格：这一格变成输入框，光标在框里，内容是原值。
#[gpui_kit::test]
fn double_click_opens_an_editor_with_the_original_value(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let before = value(&app, window, cx, (0, COL_ATTENDANCE));
    look(window, cx, |window, cx| {
        assert!(window.try_find(cell_input_id(0, COL_ATTENDANCE)).is_none());
        window.double_click(cell_id(0, COL_ATTENDANCE), cx);
    });
    look(window, cx, |window, cx| {
        let editor = window.find(cell_input_id(0, COL_ATTENDANCE));
        assert_eq!(editor.focused(), Some(true), "进入编辑后光标应在输入框里");
        assert_eq!(app.read(cx).editing_cell(cx), Some((0, COL_ATTENDANCE)));
        assert_eq!(app.read(cx).editing_value(cx), before, "输入框里应是原值");
        assert_eq!(app.read(cx).selected_cell(cx), Some((0, COL_ATTENDANCE)));
    });
}

/// 双击只读的格：没有任何反应，不出现编辑框。
#[gpui_kit::test]
fn double_click_on_a_read_only_cell_does_nothing(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    // 一个是滚动区里的公式列，一个是固定列
    for col in [COL_GROSS_PAY, COL_NAME] {
        look(window, cx, |window, cx| {
            window.double_click(cell_id(0, col), cx)
        });
        look(window, cx, |window, cx| {
            assert!(
                window.try_find(cell_input_id(0, col)).is_none(),
                "第 {col} 列是只读的"
            );
            assert_eq!(app.read(cx).editing_cell(cx), None);
        });
    }
    // 程序直接要求编辑只读格也不进
    act(&app, window, cx, |app, window, cx| {
        app.begin_edit(0, COL_GROSS_PAY, window, cx)
    });
    assert_eq!(editing(&app, window, cx), None);
}

/// 打字后按 Esc：值不变，编辑结束，这一格仍是选中的格，光标回到表格。
#[gpui_kit::test]
fn escape_discards_the_edit_and_keeps_the_cell_selected(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let before = value(&app, window, cx, (0, COL_ATTENDANCE));
    edit(&app, window, cx, (0, COL_ATTENDANCE), "999.99");
    assert_eq!(
        editing(&app, window, cx),
        Some((0, COL_ATTENDANCE)),
        "按 Esc 之前应在编辑"
    );
    press(window, cx, "escape");
    look(window, cx, |window, cx| {
        assert_eq!(app.read(cx).editing_cell(cx), None, "Esc 应结束编辑");
        assert_eq!(
            app.read(cx).cell_value(0, COL_ATTENDANCE, cx),
            before,
            "Esc 应恢复原值"
        );
        assert_eq!(
            app.read(cx).selected_cell(cx),
            Some((0, COL_ATTENDANCE)),
            "Esc 应保持选中"
        );
        assert!(
            app.read(cx).table_is_focused(window, cx),
            "Esc 之后光标应回到表格"
        );
        assert!(window.try_find(cell_input_id(0, COL_ATTENDANCE)).is_none());
    });
}

/// 填了不是金额的文字按回车：不写入，留在编辑状态，原因写在底部状态行，不弹窗。
#[gpui_kit::test]
fn an_invalid_value_stays_in_the_editor_with_the_reason_below(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let before = value(&app, window, cx, (0, COL_ATTENDANCE));
    edit(&app, window, cx, (0, COL_ATTENDANCE), "abc");
    press(window, cx, "enter");
    look(window, cx, |window, cx| {
        assert_eq!(
            app.read(cx).editing_cell(cx),
            Some((0, COL_ATTENDANCE)),
            "填错应留在编辑"
        );
        assert_eq!(
            app.read(cx).cell_value(0, COL_ATTENDANCE, cx),
            before,
            "填错不应写入"
        );
        let status = app.read(cx).status();
        assert!(
            status.contains(COLUMNS[COL_ATTENDANCE].title) && status.contains("不是金额"),
            "状态行应写清哪一项、为什么：{status}"
        );
        assert!(window.find("grid-status").visible(), "状态行应画在窗口里");
        assert_eq!(
            app.read(cx).stack_depths(),
            (0, 0),
            "被拦下的改动不进撤销栈"
        );
    });
}

/// 焦点离开编辑框（点到表格别处）也保存（第 0 期的做法，照搬过来，确认还在）。
/// 这里故意点只读格：组件库对不可选中的列点了不抢焦点（gpui-component 1.0.0 `src/table/state.rs:1257-1267`），
/// 输入框不失焦，所以保存靠的是编辑框宿主层上"外面按下"的监听，不是失焦事件。
#[gpui_kit::test]
fn leaving_the_editor_saves_a_valid_value(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    edit(&app, window, cx, (0, COL_ATTENDANCE), "1500.50");
    // 点编辑框自己：鼠标落在宿主层里面，"外面按下"不触发，仍在编辑（真人才好在框里挪光标）
    look(window, cx, |window, cx| {
        window.click(cell_input_id(0, COL_ATTENDANCE), cx)
    });
    look(window, cx, |_, cx| {
        assert_eq!(
            app.read(cx).editing_cell(cx),
            Some((0, COL_ATTENDANCE)),
            "点编辑框里面不应结束编辑"
        );
        assert_eq!(app.read(cx).stack_depths(), (0, 0));
    });
    // 点固定列的一个只读格：结束编辑并保存
    look(window, cx, |window, cx| {
        window.click(cell_id(1, COL_EMPLOYEE_NO), cx)
    });
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).editing_cell(cx), None, "点到别处应结束编辑");
        assert_eq!(app.read(cx).cell_value(0, COL_ATTENDANCE, cx), "1500.50");
        assert_eq!(
            app.read(cx).stack_depths(),
            (1, 0),
            "保存下来的那格进撤销栈"
        );
    });
}

/// 正在编辑时点工具栏的按钮：先把这一格存下来，按钮照常起作用（点"粘贴"，从刚存下的那格起弹预览）。
/// 注意"撤销"按钮不在此列：栈空时它是灰的，按下那一下只保存了这一格，要再点一下才撤销。
#[gpui_kit::test]
fn clicking_a_toolbar_button_saves_the_cell_first(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let before = value(&app, window, cx, (0, COL_ATTENDANCE));
    edit(&app, window, cx, (0, COL_ATTENDANCE), "1500.50");
    copy(cx, "11.11\t22.22\n");
    look(window, cx, |window, cx| window.click("paste", cx));
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).editing_cell(cx), None, "点按钮应先结束编辑");
        assert_eq!(app.read(cx).cell_value(0, COL_ATTENDANCE, cx), "1500.50");
        assert_eq!(
            app.read(cx).stack_depths(),
            (1, 0),
            "保存下来的那格进撤销栈"
        );
        assert!(app.read(cx).paste_is_open(), "按钮应在保存之后照常起作用");
        assert!(
            app.read(cx).paste_summary(cx).starts_with("将写入 2 格"),
            "锚点还是刚才那一格：{}",
            app.read(cx).paste_summary(cx)
        );
    });
    // 撤销按钮：第一下按下只是保存（按钮那时是灰的），保存后它才亮；第二下才撤销
    act(&app, window, cx, |app, window, cx| {
        app.dismiss_paste(window, cx)
    });
    assert_eq!(value(&app, window, cx, (0, COL_ATTENDANCE)), "1500.50");
    look(window, cx, |window, _| {
        assert_ne!(window.find("undo").disabled(), Some(true))
    });
    look(window, cx, |window, cx| window.click("undo", cx));
    assert_eq!(
        value(&app, window, cx, (0, COL_ATTENDANCE)),
        before,
        "第二下才撤销"
    );

    // 正在编辑时点"撤销"：那一下只是保存（按钮那时是灰的，抬起时不算点击），没有撤销
    edit(&app, window, cx, (0, COL_VILLAGE), "9.99");
    look(window, cx, |window, cx| window.click("undo", cx));
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).editing_cell(cx), None, "按下那一下结束了编辑");
        assert_eq!(
            app.read(cx).cell_value(0, COL_VILLAGE, cx),
            "9.99",
            "保存了这一格"
        );
        assert_eq!(
            app.read(cx).stack_depths(),
            (1, 0),
            "刚保存的这一批还在栈里：没有被撤销"
        );
    });
}

// ---------------------------------------------------------------------------
// 第 2 项：Tab / Enter 跳格
// ---------------------------------------------------------------------------

/// Tab 确认并跳到右边下一个可编辑的格（跳过只读列），一路到行尾再转到下一行。
#[gpui_kit::test]
fn tab_confirms_and_skips_read_only_columns_to_the_end_of_the_row(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let before_attendance = value(&app, window, cx, (0, COL_ATTENDANCE));
    assert_ne!(before_attendance, "1500.50");
    edit(&app, window, cx, (0, COL_ATTENDANCE), "1500.50");
    press(window, cx, "tab");
    assert_eq!(
        editing(&app, window, cx),
        Some((0, COL_VILLAGE)),
        "Tab 应到驻村补贴"
    );
    assert_eq!(
        value(&app, window, cx, (0, COL_ATTENDANCE)),
        "1500.50",
        "Tab 应确认刚才的格"
    );
    act(&app, window, cx, |app, window, cx| {
        app.set_editing_value("280.00", window, cx)
    });
    press(window, cx, "tab");
    // 驻村补贴右边是只读的应发工资，应跳过去到代扣养老
    assert_eq!(
        editing(&app, window, cx),
        Some((0, COL_PENSION)),
        "Tab 应跳过只读的应发工资"
    );
    assert_eq!(value(&app, window, cx, (0, COL_VILLAGE)), "280.00");
    assert_eq!(depths(&app, window, cx), (2, 0), "两次确认各是一批");
    // 往后：代扣其他单位养老、失业、其他单位失业、医疗、公积金，再跳过一串只读列到备注和三个后加项目
    for expected in [
        12,
        13,
        14,
        15,
        COL_HOUSING_FUND,
        COL_REMARK,
        24,
        25,
        LAST_COL,
    ] {
        press(window, cx, "tab");
        assert_eq!(
            editing(&app, window, cx),
            Some((0, expected)),
            "Tab 应到第 {expected} 列"
        );
    }
    // 行尾：转到下一行第一个可编辑的格
    press(window, cx, "tab");
    assert_eq!(
        editing(&app, window, cx),
        Some((1, COL_ATTENDANCE)),
        "行尾应转到下一行"
    );
}

/// Shift+Tab 反着走，行首转到上一行最后一个可编辑的格。
#[gpui_kit::test]
fn shift_tab_goes_backwards_and_wraps_to_the_previous_row(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    act(&app, window, cx, |app, window, cx| {
        app.begin_edit(1, COL_ATTENDANCE, window, cx)
    });
    press(window, cx, "shift-tab");
    assert_eq!(
        editing(&app, window, cx),
        Some((0, LAST_COL)),
        "第一行第一个可编辑格之前应转到上一行最后一格"
    );
    press(window, cx, "shift-tab");
    assert_eq!(editing(&app, window, cx), Some((0, 25)));
    // 从公积金（16）往左：医疗（15）、其他单位失业（14）、失业（13）都是可编辑的列，一格一格停
    act(&app, window, cx, |app, window, cx| {
        app.cancel_edit(window, cx)
    });
    act(&app, window, cx, |app, window, cx| {
        app.begin_edit(0, COL_HOUSING_FUND, window, cx)
    });
    press(window, cx, "shift-tab");
    assert_eq!(editing(&app, window, cx), Some((0, 15)));
    press(window, cx, "shift-tab");
    assert_eq!(editing(&app, window, cx), Some((0, 14)));
    press(window, cx, "shift-tab");
    assert_eq!(editing(&app, window, cx), Some((0, 13)));
    // 反向也要跳过只读列：代扣养老（11）左边是只读的应发工资（10），应落到驻村补贴（9）
    act(&app, window, cx, |app, window, cx| {
        app.cancel_edit(window, cx)
    });
    act(&app, window, cx, |app, window, cx| {
        app.begin_edit(0, COL_PENSION, window, cx)
    });
    press(window, cx, "shift-tab");
    assert_eq!(
        editing(&app, window, cx),
        Some((0, COL_VILLAGE)),
        "Shift+Tab 应跳过只读的应发工资"
    );
    // 备注左边一串只读列（17～22），一路跳到公积金
    act(&app, window, cx, |app, window, cx| {
        app.cancel_edit(window, cx)
    });
    act(&app, window, cx, |app, window, cx| {
        app.begin_edit(0, COL_REMARK, window, cx)
    });
    press(window, cx, "shift-tab");
    assert_eq!(editing(&app, window, cx), Some((0, COL_HOUSING_FUND)));
}

/// 回车确认并到下一行同一列；最后一行按回车到底了，结束编辑。
#[gpui_kit::test]
fn enter_confirms_and_moves_down_the_same_column(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    edit(&app, window, cx, (0, COL_ATTENDANCE), "1");
    press(window, cx, "enter");
    assert_eq!(
        editing(&app, window, cx),
        Some((1, COL_ATTENDANCE)),
        "回车应到下一行同一列"
    );
    assert_eq!(value(&app, window, cx, (0, COL_ATTENDANCE)), "1.00");
    act(&app, window, cx, |app, window, cx| {
        app.cancel_edit(window, cx)
    });
    act(&app, window, cx, |app, window, cx| {
        app.begin_edit(LAST_ROW, COL_ATTENDANCE, window, cx)
    });
    press(window, cx, "enter");
    look(window, cx, |window, cx| {
        assert_eq!(
            app.read(cx).editing_cell(cx),
            None,
            "最后一行按回车应结束编辑"
        );
        assert!(app.read(cx).table_is_focused(window, cx));
    });
}

/// 最后一行最后一格之后按 Tab：结束编辑，光标回到表格。
#[gpui_kit::test]
fn tab_at_the_last_cell_ends_editing_and_returns_focus_to_the_table(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    act(&app, window, cx, |app, window, cx| {
        app.begin_edit(LAST_ROW, LAST_COL, window, cx)
    });
    press(window, cx, "tab");
    look(window, cx, |window, cx| {
        assert_eq!(
            app.read(cx).editing_cell(cx),
            None,
            "最后一格之后应结束编辑"
        );
        assert!(app.read(cx).table_is_focused(window, cx), "光标应回到表格");
        assert!(window.try_find(cell_input_id(LAST_ROW, LAST_COL)).is_none());
    });
}

/// 跳到的列被横向滚动遮住时自动滚进视野，编辑框落在格子里。
#[gpui_kit::test]
fn tabbing_into_a_scrolled_away_column_scrolls_it_into_view(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let visible = look(window, cx, |_, cx| app.read(cx).visible_columns(cx));
    assert!(
        visible.end < COL_HOUSING_FUND + 1,
        "一开始后面的列应在视野外：{visible:?}"
    );
    assert_eq!(scroll(&app, window, cx), px(0.));
    // 从看得见的最后一格附近一路 Tab 到公积金（16）
    act(&app, window, cx, |app, window, cx| {
        app.begin_edit(0, 13, window, cx)
    });
    press(window, cx, "tab");
    assert_eq!(editing(&app, window, cx), Some((0, 14)));
    press(window, cx, "tab");
    assert_eq!(editing(&app, window, cx), Some((0, 15)));
    press(window, cx, "tab");
    assert_eq!(editing(&app, window, cx), Some((0, COL_HOUSING_FUND)));
    look(window, cx, |window, cx| {
        assert!(app.read(cx).visible_columns(cx).contains(&COL_HOUSING_FUND));
        assert!(
            f32::from(app.read(cx).horizontal_scroll(cx)) > 0.,
            "应横向滚动过"
        );
        let editor = window.find(cell_input_id(0, COL_HOUSING_FUND));
        assert!(
            editor.visible(),
            "编辑框应画在视野里：{:?}",
            editor.bounds()
        );
        let cell = window.find(cell_id(0, COL_HOUSING_FUND));
        let (editor, cell) = (editor.bounds(), cell.bounds());
        assert!(
            editor.left() >= cell.left()
                && editor.right() <= cell.right() + px(1.)
                && editor.top() >= cell.top()
                && editor.bottom() <= cell.bottom() + px(1.),
            "编辑框应落在格子里：编辑框 {editor:?}，格子 {cell:?}"
        );
    });
    // 跳回去时同样滚进视野：16 → 15 → 14，三次之后到 13（这些列都可编辑，一格一格停）
    press(window, cx, "shift-tab");
    press(window, cx, "shift-tab");
    assert_eq!(editing(&app, window, cx), Some((0, 14)));
    press(window, cx, "shift-tab");
    look(window, cx, |window, cx| {
        assert_eq!(app.read(cx).editing_cell(cx), Some((0, 13)));
        assert!(
            window.find(cell_input_id(0, 13)).visible(),
            "跳回去的编辑框也应画在视野里"
        );
    });
}

/// 没在编辑时按 Tab：不被表格接住，交给根节点做焦点遍历（键盘用户才走得出去）。
#[gpui_kit::test]
fn tab_while_not_editing_is_left_to_the_root_focus_traversal(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    focus_table(&app, window, cx);
    press(window, cx, "tab");
    look(window, cx, |window, cx| {
        assert_eq!(
            app.read(cx).editing_cell(cx),
            None,
            "没在编辑时 Tab 不应进入编辑"
        );
        assert!(
            !app.read(cx).table_is_focused(window, cx),
            "焦点应离开表格，走到下一个控件"
        );
    });
}

/// 表格拿到焦点后，方向键在可编辑的格之间移动、跳过只读列（组件库自带的行为，确认一遍）。
#[gpui_kit::test]
fn arrow_keys_move_the_selection_skipping_read_only_columns(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    focus_table(&app, window, cx);
    act(&app, window, cx, |app, _, cx| {
        app.select_cell(0, COL_VILLAGE, cx)
    });
    press(window, cx, "right");
    look(window, cx, |_, cx| {
        assert_eq!(
            app.read(cx).selected_cell(cx),
            Some((0, COL_PENSION)),
            "右方向键应跳过只读的应发工资"
        );
    });
    press(window, cx, "left");
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).selected_cell(cx), Some((0, COL_VILLAGE)))
    });
    press(window, cx, "down");
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).selected_cell(cx), Some((1, COL_VILLAGE)))
    });
}

// ---------------------------------------------------------------------------
// 第 3 项：从 Excel 整块粘贴，先预览
// ---------------------------------------------------------------------------

/// 选中一格按 Ctrl+V：先弹预览，写清将写入几格、跳过几格；这会儿表格一个字没动，
/// 有一格有问题时"确认写入"不能点。
#[gpui_kit::test]
fn ctrl_v_shows_a_preview_before_anything_is_written(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    copy(cx, SAMPLE_PASTE);
    focus_table(&app, window, cx);
    act(&app, window, cx, |app, _, cx| {
        app.select_cell(0, COL_VILLAGE, cx)
    });
    // 第一行从固定列起的全部值，用来证明"预览打开时什么都没写"
    let first_row = |cx: &mut TestAppContext| {
        look(window, cx, |_, cx| {
            (FIXED_COLUMNS..COLUMNS.len())
                .map(|col| app.read(cx).cell_value(0, col, cx))
                .collect::<Vec<String>>()
        })
    };
    let before = first_row(cx);
    press(window, cx, "ctrl-v");
    look(window, cx, |window, cx| {
        assert!(app.read(cx).paste_is_open(), "Ctrl+V 应先弹预览");
        let summary = app.read(cx).paste_summary(cx);
        assert!(
            summary.starts_with("将写入 8 格（3 人 × 4 项），从某一（S0001）的「驻村补贴」起铺开")
                && summary.contains("跳过 3 格"),
            "汇总应写清格数、人数、起点和跳过几格：{summary}"
        );
        // 汇总、预览表、按钮都画在对话框里
        assert!(window.find("paste-summary").visible());
        let table_host = window.find("paste-table");
        assert!(
            f32::from(table_host.bounds().size.height) > 200.,
            "预览表应有地方画：{:?}",
            table_host.bounds()
        );
        let row = window
            .within("paste-table")
            .find(ElementId::from(("row", 0usize)));
        assert!(
            row.visible() && row.bounds().size.height > px(0.),
            "预览表的第一行应画出来"
        );
        // 组件库把表格根节点的编号写死成 "table"，预览打开后同屏两张表：按主表所在的页面根节点限定
        assert!(
            window.within("grid-root").find("table").visible(),
            "主表应还在底下"
        );
        // 样例里有一格是 abc：确认按钮不能点，取消能点
        assert_eq!(window.find("paste-confirm").disabled(), Some(true));
        assert_ne!(
            window.find("paste-cancel").disabled(),
            Some(true),
            "取消应能点"
        );
    });
    assert_eq!(first_row(cx), before, "预览打开时什么都不能写");
    assert_eq!(depths(&app, window, cx), (0, 0));
}

/// 点"确认写入"才写入，整块进撤销栈；点"取消"什么都不写。
#[gpui_kit::test]
fn confirming_the_preview_writes_the_block_and_cancelling_writes_nothing(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    // 2 行 × 2 列，正好落在考勤扣款、驻村补贴两列上，都没有问题
    const BLOCK: &str = "11.11\t22.22\n33.33\t44.44\n";
    let cells = [
        (1, COL_ATTENDANCE),
        (1, COL_VILLAGE),
        (2, COL_ATTENDANCE),
        (2, COL_VILLAGE),
    ];
    let values = |cx: &mut TestAppContext| {
        cells
            .iter()
            .map(|&cell| value(&app, window, cx, cell))
            .collect::<Vec<String>>()
    };
    let before = values(cx);

    // 先取消一次
    copy(cx, BLOCK);
    focus_table(&app, window, cx);
    act(&app, window, cx, |app, _, cx| {
        app.select_cell(1, COL_ATTENDANCE, cx)
    });
    press(window, cx, "ctrl-v");
    assert!(look(window, cx, |_, cx| app.read(cx).paste_is_open()));
    look(window, cx, |window, cx| window.click("paste-cancel", cx));
    look(window, cx, |window, cx| {
        assert!(!app.read(cx).paste_is_open(), "点取消应关掉预览");
        assert_eq!(app.read(cx).stack_depths(), (0, 0));
        assert!(
            app.read(cx).table_is_focused(window, cx),
            "关掉预览后光标应回到表格"
        );
    });
    assert_eq!(values(cx), before, "取消不应写入");

    // 再来一次，这回确认（焦点已经回到表格上，Ctrl+V 能再弹预览）
    press(window, cx, "ctrl-v");
    assert!(look(window, cx, |_, cx| app.read(cx).paste_is_open()));
    look(window, cx, |window, cx| {
        assert_ne!(
            window.find("paste-confirm").disabled(),
            Some(true),
            "没有问题时确认应能点"
        );
        window.click("paste-confirm", cx);
    });
    look(window, cx, |_, cx| {
        assert!(!app.read(cx).paste_is_open());
        assert_eq!(app.read(cx).status(), "已提交 4 格（粘贴）");
        assert_eq!(app.read(cx).stack_depths(), (1, 0), "整块粘贴是一批");
        assert_eq!(app.read(cx).committed_cells(), 4);
    });
    assert_eq!(
        values(cx),
        ["11.11", "22.22", "33.33", "44.44"],
        "确认后整块写入"
    );
}

/// 起点落在只读格上时落到右边第一个可编辑格；越出右边界的部分丢弃。
#[gpui_kit::test]
fn paste_onto_a_read_only_cell_starts_at_the_next_editable_one_and_drops_what_overflows(
    cx: &mut TestAppContext,
) {
    let (window, app) = open_app(cx);
    copy(cx, "1\t2\n");
    focus_table(&app, window, cx);
    // 起点在只读的应发工资上
    act(&app, window, cx, |app, _, cx| {
        app.select_cell(0, COL_GROSS_PAY, cx)
    });
    press(window, cx, "ctrl-v");
    let summary = look(window, cx, |_, cx| {
        assert!(app.read(cx).paste_is_open());
        app.read(cx).paste_summary(cx)
    });
    assert!(
        summary.starts_with("将写入 2 格")
            && summary.contains("从某一（S0001）的「代扣养老」起铺开"),
        "起点应落到右边第一个可编辑的格：{summary}"
    );
    act(&app, window, cx, |app, window, cx| {
        app.dismiss_paste(window, cx)
    });

    // 起点在固定列的姓名上：同样落到第一个可编辑的格
    act(&app, window, cx, |app, _, cx| {
        app.select_cell(0, COL_NAME, cx)
    });
    press(window, cx, "ctrl-v");
    let summary = look(window, cx, |_, cx| {
        assert!(app.read(cx).paste_is_open());
        app.read(cx).paste_summary(cx)
    });
    assert!(summary.contains("的「考勤扣款」起铺开"), "{summary}");
    act(&app, window, cx, |app, window, cx| {
        app.dismiss_paste(window, cx)
    });

    // 从倒数第二列起铺三列：最后一格越出右边界，丢弃
    copy(cx, "5\t6\t7\n");
    act(&app, window, cx, |app, _, cx| {
        app.select_cell(0, LAST_COL - 1, cx)
    });
    press(window, cx, "ctrl-v");
    look(window, cx, |window, cx| {
        let summary = app.read(cx).paste_summary(cx);
        assert!(
            summary.starts_with("将写入 2 格") && summary.contains("跳过 1 格"),
            "越出右边界的一格应丢弃：{summary}"
        );
        window.click("paste-confirm", cx);
    });
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).cell_value(0, LAST_COL - 1, cx), "5.00");
        assert_eq!(app.read(cx).cell_value(0, LAST_COL, cx), "6.00");
    });
}

/// 剪贴板里没有文本时按 Ctrl+V：状态行说明原因，不弹预览。
#[gpui_kit::test]
fn ctrl_v_without_text_in_the_clipboard_says_so(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    focus_table(&app, window, cx);
    press(window, cx, "ctrl-v");
    look(window, cx, |_, cx| {
        assert!(!app.read(cx).paste_is_open());
        assert!(
            app.read(cx).status().starts_with("剪贴板里没有文本"),
            "{}",
            app.read(cx).status()
        );
    });
}

// ---------------------------------------------------------------------------
// 第 4 项：撤销 / 重做
// ---------------------------------------------------------------------------

/// 每按一次 Ctrl+Z 撤销一批（整块一批、单格一批），Ctrl+Y 重做；栈空时不动。
#[gpui_kit::test]
fn ctrl_z_undoes_one_batch_at_a_time_and_ctrl_y_redoes(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    const BLOCK: &str = "11.11\t22.22\n33.33\t44.44\n";
    let single = (0, COL_ATTENDANCE);
    let block = [
        (1, COL_ATTENDANCE),
        (1, COL_VILLAGE),
        (2, COL_ATTENDANCE),
        (2, COL_VILLAGE),
    ];
    let block_values = |cx: &mut TestAppContext| {
        block
            .iter()
            .map(|&cell| value(&app, window, cx, cell))
            .collect::<Vec<String>>()
    };
    let single_before = value(&app, window, cx, single);
    let block_before = block_values(cx);
    assert_ne!(single_before, "1500.50");

    // 第一批：改一格
    edit(&app, window, cx, single, "1500.50");
    press(window, cx, "enter");
    press(window, cx, "escape");
    assert_eq!(value(&app, window, cx, single), "1500.50");
    // 第二批：粘一块
    copy(cx, BLOCK);
    focus_table(&app, window, cx);
    act(&app, window, cx, |app, _, cx| {
        app.select_cell(1, COL_ATTENDANCE, cx)
    });
    press(window, cx, "ctrl-v");
    look(window, cx, |window, cx| window.click("paste-confirm", cx));
    assert_eq!(depths(&app, window, cx), (2, 0));

    // 第一次 Ctrl+Z：只撤销粘贴那一批
    press(window, cx, "ctrl-z");
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).status(), "已撤销 4 格");
        assert_eq!(
            app.read(cx).cell_value(0, COL_ATTENDANCE, cx),
            "1500.50",
            "更早的那一批不动"
        );
    });
    assert_eq!(block_values(cx), block_before, "整块回到原值");
    assert_eq!(depths(&app, window, cx), (1, 1));
    // 第二次 Ctrl+Z：撤销单格那一批
    press(window, cx, "ctrl-z");
    assert_eq!(value(&app, window, cx, single), single_before);
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).status(), "已撤销 1 格")
    });
    assert_eq!(depths(&app, window, cx), (0, 2));
    // Ctrl+Y：先重做单格，再重做粘贴
    press(window, cx, "ctrl-y");
    assert_eq!(value(&app, window, cx, single), "1500.50");
    assert_eq!(depths(&app, window, cx), (1, 1));
    press(window, cx, "ctrl-y");
    assert_eq!(
        block_values(cx),
        ["11.11", "22.22", "33.33", "44.44"],
        "重做应把整块写回来"
    );
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).status(), "已重做 4 格");
        assert_eq!(app.read(cx).stack_depths(), (2, 0));
    });
    // 重做栈空了之后再按 Ctrl+Y：不动
    press(window, cx, "ctrl-y");
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).stack_depths(), (2, 0));
        assert_eq!(app.read(cx).status(), "没有可重做的");
    });
    // 撤销一批之后做新的改动：重做栈清空
    press(window, cx, "ctrl-z");
    assert_eq!(depths(&app, window, cx), (1, 1));
    edit(&app, window, cx, (5, COL_REMARK), "测试备注");
    press(window, cx, "enter");
    press(window, cx, "escape");
    assert_eq!(value(&app, window, cx, (5, COL_REMARK)), "测试备注");
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).stack_depths(), (2, 0), "新的改动应清空重做栈")
    });
}

/// 一开始撤销栈是空的：按 Ctrl+Z 不动，撤销、重做按钮是灰的；有了改动之后按钮跟着亮、跟着灰。
#[gpui_kit::test]
fn ctrl_z_on_an_empty_stack_changes_nothing_and_the_button_is_disabled(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let before = value(&app, window, cx, (0, COL_ATTENDANCE));
    focus_table(&app, window, cx);
    look(window, cx, |window, _| {
        assert_eq!(window.find("undo").disabled(), Some(true));
        assert_eq!(window.find("redo").disabled(), Some(true));
    });
    press(window, cx, "ctrl-z");
    assert_eq!(
        value(&app, window, cx, (0, COL_ATTENDANCE)),
        before,
        "栈空时 Ctrl+Z 应不动"
    );
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).status(), "没有可撤销的")
    });

    // 改一格之后：撤销能点，重做还灰
    edit(&app, window, cx, (0, COL_ATTENDANCE), "7");
    press(window, cx, "enter");
    press(window, cx, "escape");
    assert_eq!(value(&app, window, cx, (0, COL_ATTENDANCE)), "7.00");
    look(window, cx, |window, cx| {
        assert_ne!(
            window.find("undo").disabled(),
            Some(true),
            "有改动时撤销应能点"
        );
        assert_eq!(window.find("redo").disabled(), Some(true));
        // 点按钮和按快捷键一样
        window.click("undo", cx);
    });
    look(window, cx, |window, cx| {
        assert_eq!(
            app.read(cx).cell_value(0, COL_ATTENDANCE, cx),
            before,
            "点撤销按钮应回到原值"
        );
        assert_ne!(
            window.find("redo").disabled(),
            Some(true),
            "撤销之后重做应能点"
        );
        window.click("redo", cx);
    });
    assert_eq!(value(&app, window, cx, (0, COL_ATTENDANCE)), "7.00");
}

/// 正在编辑时按 Ctrl+Z：是输入框自己的撤销，页面的撤销栈和表格里的值都不动。
#[gpui_kit::test]
fn ctrl_z_while_editing_is_the_input_s_own_undo(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let before = value(&app, window, cx, (0, COL_ATTENDANCE));
    // 先做一批已提交的改动，才看得出页面的栈动没动
    edit(&app, window, cx, (1, COL_ATTENDANCE), "3");
    press(window, cx, "enter");
    press(window, cx, "escape");
    assert_eq!(depths(&app, window, cx), (1, 0));

    act(&app, window, cx, |app, window, cx| {
        app.begin_edit(0, COL_ATTENDANCE, window, cx)
    });
    // 真人打字走输入框自己的路径，这样它才有自己的撤销记录
    look(window, cx, |window, cx| window.input("159", cx));
    let typed = format!("{before}159");
    assert_eq!(
        look(window, cx, |_, cx| app.read(cx).editing_value(cx)),
        typed,
        "打字之后输入框里是原值加上新打的字"
    );
    // 多按几次 Ctrl+Z，直到输入框回到原值
    for _ in 0..6 {
        press(window, cx, "ctrl-z");
        if look(window, cx, |_, cx| app.read(cx).editing_value(cx)) == before {
            break;
        }
    }
    look(window, cx, |_, cx| {
        assert_eq!(
            app.read(cx).editing_value(cx),
            before,
            "Ctrl+Z 应逐步撤销刚打的字"
        );
        assert_eq!(
            app.read(cx).editing_cell(cx),
            Some((0, COL_ATTENDANCE)),
            "仍在编辑"
        );
        assert_eq!(app.read(cx).stack_depths(), (1, 0), "页面的撤销栈不应动");
        assert_eq!(
            app.read(cx).cell_value(1, COL_ATTENDANCE, cx),
            "3.00",
            "已提交的改动应还在"
        );
    });
    // Ctrl+Y 同理是输入框的重做
    press(window, cx, "ctrl-y");
    assert_eq!(
        look(window, cx, |_, cx| app.read(cx).editing_value(cx)),
        typed
    );
    assert_eq!(depths(&app, window, cx), (1, 0));
}

// ---------------------------------------------------------------------------
// 第 5 项：固定列、横向滚动、表格高度
// ---------------------------------------------------------------------------

/// 表格放在和一期 `table_fit::host` 同构的容器里有真正的高度，画出数据行；窗口大小变了还是这样。
#[gpui_kit::test]
fn the_table_gets_real_height_inside_the_grid_host_at_every_window_size(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let mut heights: Vec<f32> = Vec::new();
    for (width, height) in [(1366., 768.), (2560., 1400.), (1024., 640.)] {
        cx.simulate_window_resize(window, size(px(width), px(height)));
        look(window, cx, |window, cx| {
            let table = window.find("table");
            let (table, row) = (
                table.bounds(),
                window.find(ElementId::from(("row", 0usize))).bounds(),
            );
            let drawn = f32::from(table.size.height);
            assert!(
                drawn >= MIN_TABLE_HEIGHT,
                "{width} × {height} 的窗口里表格只有 {drawn}px 高，数据行没有地方画"
            );
            assert!(
                row.top() >= table.top()
                    && row.bottom() <= table.bottom()
                    && row.size.height > px(0.),
                "第 0 行应画在表格里：{row:?} {table:?}"
            );
            // 表格吃掉卡片里剩下的高度：底下只剩合计行和状态行
            assert!(
                table.bottom() <= px(height) && table.bottom() >= px(height - 160.),
                "表格应一直排到状态行上面：{table:?}"
            );
            // 各列保持基准宽度（这张表比任何窗口都宽，不铺满）
            assert_eq!(app.read(cx).column_width(0, cx), Some(px(COLUMNS[0].width)));
            assert_eq!(
                app.read(cx).column_width(LAST_COL, cx),
                Some(px(COLUMNS[LAST_COL].width))
            );
            heights.push(drawn);
        });
    }
    assert!(heights[1] > heights[0], "窗口变大表格应变高：{heights:?}");
    assert!(heights[2] < heights[0], "窗口变小表格应变矮：{heights:?}");
}

/// 前四列固定：横向滚动时它们不动，其余列滚走；滚到最右边最后一列露出来、贴着表格的右边缘。
#[gpui_kit::test]
fn the_left_columns_stay_put_while_the_rest_scrolls_sideways(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let fixed_before: Vec<Pixels> = look(window, cx, |window, _| {
        (0..FIXED_COLUMNS)
            .map(|col| window.find(header_id(col)).bounds().left())
            .collect()
    });
    assert_eq!(scroll(&app, window, cx), px(0.));
    look(window, cx, |window, _| {
        // 没滚之前最后一列在视野外：表头要么没画、要么不可见
        let last = window.try_find(header_id(LAST_COL));
        assert!(
            last.as_ref().is_none_or(|header| !header.visible()),
            "{last:?}"
        );
    });

    act(&app, window, cx, |app, _, cx| app.scroll_to_far_right(cx));
    look(window, cx, |window, cx| {
        let fixed_after: Vec<Pixels> = (0..FIXED_COLUMNS)
            .map(|col| window.find(header_id(col)).bounds().left())
            .collect();
        assert_eq!(fixed_after, fixed_before, "固定列不应跟着滚");
        assert!(
            f32::from(app.read(cx).horizontal_scroll(cx)) > 0.,
            "其余列应滚动了"
        );
        assert_eq!(app.read(cx).visible_columns(cx).end, COLUMNS.len());
        let last = window.find(header_id(LAST_COL));
        assert!(last.visible(), "滚到最右边时最后一列应露出来");
        let fifth = window.try_find(header_id(FIXED_COLUMNS));
        assert!(
            fifth.as_ref().is_none_or(|header| !header.visible()),
            "第 5 列应滚出视野：{fifth:?}"
        );
        // 最后一列的右边缘贴着表格的右边缘
        let (last, table) = (last.bounds(), window.find("table").bounds());
        assert!(
            (last.right() - table.right()).abs() <= px(2.),
            "滚到最右边时最后一列应贴着表格右边缘：{last:?} {table:?}"
        );
        // 固定列还在最左边：第一个表头的左边缘就是表格的左边缘
        let first = window.find(header_id(0)).bounds();
        assert_eq!(first.left(), table.left());
    });
}

// ---------------------------------------------------------------------------
// 第 6 项：无障碍编号
// ---------------------------------------------------------------------------

/// 模拟读屏软件接入后画几帧：启动帧、选中一格、正在编辑、滚到最右、粘贴预览（同屏两张表）。
/// 有重复的编号时引擎在调试版里直接 panic。
#[gpui_kit::test]
fn the_accessibility_tree_has_no_duplicate_ids(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    // 先模拟读屏接入再画启动帧：使用者就是在这一帧崩的
    visual.simulate_accessibility_activation();
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).editing_cell(cx), None)
    });
    // 选中一格、正在编辑
    act(&app, window, cx, |app, _, cx| {
        app.select_cell(3, COL_VILLAGE, cx)
    });
    look(window, cx, |window, _| {
        assert!(window.find(cell_id(3, COL_VILLAGE)).visible())
    });
    edit(&app, window, cx, (3, COL_ATTENDANCE), "12");
    look(window, cx, |window, _| {
        assert!(
            window
                .find(cell_input_id(3, COL_ATTENDANCE))
                .focused()
                .is_some()
        );
    });
    act(&app, window, cx, |app, window, cx| {
        app.cancel_edit(window, cx)
    });
    // 滚到最右边，在最右边的格里编辑
    act(&app, window, cx, |app, _, cx| app.scroll_to_far_right(cx));
    look(window, cx, |window, _| {
        assert!(window.find(header_id(LAST_COL)).visible())
    });
    edit(&app, window, cx, (5, LAST_COL), "5");
    look(window, cx, |window, _| {
        assert!(window.find(cell_input_id(5, LAST_COL)).visible())
    });
    act(&app, window, cx, |app, window, cx| {
        app.cancel_edit(window, cx)
    });
    // 粘贴预览：对话框里的表和主表同屏
    act(&app, window, cx, |app, window, cx| {
        app.paste_text(SAMPLE_PASTE, window, cx)
    });
    look(window, cx, |window, cx| {
        assert!(app.read(cx).paste_is_open());
        assert!(window.find("paste-confirm").visible());
        assert!(
            window.within("grid-root").find("table").visible(),
            "主表应还在"
        );
        assert!(
            window.within("paste-table").find("table").visible(),
            "预览表也应在"
        );
    });
    act(&app, window, cx, |app, window, cx| {
        app.dismiss_paste(window, cx)
    });
    look(window, cx, |_, cx| assert!(!app.read(cx).paste_is_open()));
}

// ---------------------------------------------------------------------------
// 第 7 项：合计行和列对齐
// ---------------------------------------------------------------------------

/// 比得了的列里，合计格和上面的表头左边缘、宽度都对得上；返回比了几列。
fn assert_totals_line_up(window: &mut Window, when: &str) -> usize {
    let mut compared = 0;
    for col in 0..COLUMNS.len() {
        let (Some(header), Some(total)) = (
            window.try_find(header_id(col)),
            window.try_find(total_id(col)),
        ) else {
            continue;
        };
        if !header.visible() {
            continue;
        }
        let (header, total) = (header.bounds(), total.bounds());
        assert!(
            (header.left() - total.left()).abs() <= px(1.),
            "{when}：第 {col} 列对不上，表头 {header:?}，合计 {total:?}"
        );
        assert!(
            (header.size.width - total.size.width).abs() <= px(1.),
            "{when}：第 {col} 列宽度不一样，表头 {header:?}，合计 {total:?}"
        );
        compared += 1;
    }
    assert!(compared >= 8, "{when}：只比了 {compared} 列，太少了");
    compared
}

/// 合计行画在表格下面：不滚、滚到中间、滚到最右边，每一格都和上面的列对齐。
#[gpui_kit::test]
fn the_totals_row_stays_aligned_with_the_columns_while_scrolling(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    assert_eq!(scroll(&app, window, cx), px(0.));
    look(window, cx, |window, _| {
        let table = window.find("table").bounds();
        let totals = window.find("grid-totals").bounds();
        assert!(
            (totals.top() - table.bottom()).abs() <= px(1.) && totals.left() == table.left(),
            "合计行应紧贴在表格下面、和表格同一条左边：{table:?} {totals:?}"
        );
        assert_totals_line_up(window, "没滚的时候");
    });
    // 滚到中间
    act(&app, window, cx, |app, _, cx| {
        app.scroll_to_column(COL_REMARK, cx)
    });
    look(window, cx, |window, cx| {
        assert!(
            f32::from(app.read(cx).horizontal_scroll(cx)) > 0.,
            "应滚动了"
        );
        assert!(app.read(cx).visible_columns(cx).contains(&COL_REMARK));
        assert_totals_line_up(window, "滚到中间");
        // 固定列的合计格不动
        assert_eq!(
            window.find(total_id(0)).bounds().left(),
            window.find(header_id(0)).bounds().left()
        );
    });
    // 滚到最右边
    act(&app, window, cx, |app, _, cx| app.scroll_to_far_right(cx));
    look(window, cx, |window, _| {
        assert_totals_line_up(window, "滚到最右边")
    });
}

/// 滚到最右边之后的第一帧合计行就得对。组件库要到滚动容器排版时才把超界的偏移夹回来、而且不通知，
/// 合计行在页面的渲染里先画：原来"滚到最右"设的是超界偏移，合计行按它画出一行空的、之后没人再触发重画
/// （2026-12-22 真实窗口最大化后截图看到的；无头测试每步画 5 帧，所以看不出来）。
#[gpui_kit::test]
fn totals_line_up_on_the_first_frame_after_scrolling_far_right(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    // 先画几帧：最大偏移是上一帧记下的
    look(window, cx, |_, cx| {
        assert!(
            f32::from(app.read(cx).max_horizontal_scroll(cx)) > 0.,
            "表格比窗口宽，应能横向滚动"
        )
    });
    // 窗口变宽之后再滚：最大偏移跟着变，仍然只用一帧
    cx.simulate_window_resize(window, size(px(1680.), px(979.)));
    look(window, cx, |_, cx| {
        assert!(f32::from(app.read(cx).max_horizontal_scroll(cx)) > 0.)
    });
    cx.update_window(window, |_, window, cx| {
        app.update(cx, |app, cx| app.scroll_to_far_right(cx));
        window.render_frame(cx);
        assert!(
            f32::from(app.read(cx).horizontal_scroll(cx)) > 0.,
            "应已滚到最右边"
        );
        assert_totals_line_up(window, "滚到最右边之后的第一帧");
    })
    .expect("窗口还在");
}

/// 1366 宽时表格可视区的右边落在"代扣养老"列中间：表格那一列露出的左边一截是右边对齐的文字、看不出来，
/// 合计的数字比单元格里的长，原来在这里露出半个数字的开头（2026-12-22 真实窗口截图看到的）。
/// 半露的列不画合计，整列可见的照画。
#[gpui_kit::test]
fn a_half_visible_column_has_no_total(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    look(window, cx, |window, _| {
        let table = window.find("table").bounds();
        let gross = window.find(header_id(COL_GROSS_PAY)).bounds();
        let pension = window.find(header_id(COL_PENSION)).bounds();
        assert!(
            gross.right() <= table.right(),
            "应发工资整列可见：{gross:?} {table:?}"
        );
        assert!(
            pension.left() < table.right() && pension.right() > table.right(),
            "代扣养老只露出左边一截：{pension:?} {table:?}"
        );
        assert!(
            window.try_find(total_id(COL_GROSS_PAY)).is_some(),
            "整列可见的有合计"
        );
        assert!(
            window.try_find(total_id(COL_PENSION)).is_none(),
            "半露的列不画合计"
        );
    });
    // 让代扣养老整列滚进视野之后，它的合计就出来了
    act(&app, window, cx, |app, _, cx| {
        app.scroll_to_column(COL_PENSION, cx)
    });
    look(window, cx, |window, cx| {
        assert!(app.read(cx).visible_columns(cx).contains(&COL_PENSION));
        let pension = window.find(header_id(COL_PENSION)).bounds();
        let table = window.find("table").bounds();
        assert!(
            pension.right() <= table.right(),
            "滚进来之后整列可见：{pension:?} {table:?}"
        );
        assert!(window.find(total_id(COL_PENSION)).visible());
    });
}

/// 合计只加计发的人。
#[gpui_kit::test]
fn totals_only_count_people_who_are_paid(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let (total, first) = look(window, cx, |_, cx| {
        (
            app.read(cx).column_total(COL_ATTENDANCE, cx),
            app.read(cx).cell_value(0, COL_ATTENDANCE, cx),
        )
    });
    let first = editable::parse_cents(&first).expect("示例金额");
    look(window, cx, |_, cx| {
        assert_eq!(app.read(cx).included_count(cx), 29, "示例里有一个人不计发")
    });
    act(&app, window, cx, |app, _, cx| {
        app.set_included(0, false, cx)
    });
    look(window, cx, |_, cx| {
        assert_eq!(
            app.read(cx).column_total(COL_ATTENDANCE, cx),
            total.map(|total| total - first)
        );
        assert_eq!(app.read(cx).included_count(cx), 28);
    });
}

// ---------------------------------------------------------------------------
// 第 8 项：编辑中的格被滚出视野
// ---------------------------------------------------------------------------

/// 规则：正在编辑的格被滚出视野就确认。原来不是这样——输入框元素不再画出来，值还在里面、
/// 按键却没有去处（回车没有反应，滚回来才恢复）；2026-12-22 无头测试看到的。这里横向滚到最右边。
#[gpui_kit::test]
fn an_editor_scrolled_out_of_view_is_committed(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let before = value(&app, window, cx, (0, COL_ATTENDANCE));
    assert_ne!(before, "1500.50");
    edit(&app, window, cx, (0, COL_ATTENDANCE), "1500.50");
    act(&app, window, cx, |app, _, cx| app.scroll_to_far_right(cx));
    look(window, cx, |window, cx| {
        assert!(!app.read(cx).visible_columns(cx).contains(&COL_ATTENDANCE));
        assert!(
            window.try_find(cell_input_id(0, COL_ATTENDANCE)).is_none(),
            "编辑框不再画出来"
        );
        assert_eq!(app.read(cx).editing_cell(cx), None, "滚出视野就结束编辑");
        assert_eq!(
            app.read(cx).cell_value(0, COL_ATTENDANCE, cx),
            "1500.50",
            "值在滚走的那一刻写进了原来那一格"
        );
        assert_eq!(app.read(cx).stack_depths(), (1, 0));
        assert!(
            app.read(cx).table_is_focused(window, cx),
            "结束后光标回到表格"
        );
    });
}

/// 纵向同理：编辑第 1 行时把表格滚到最后一行，这一格就确认了；视野里的行不会被误写。
#[gpui_kit::test]
fn an_editor_scrolled_away_vertically_is_committed(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    let last_before = value(&app, window, cx, (LAST_ROW, COL_ATTENDANCE));
    edit(&app, window, cx, (0, COL_ATTENDANCE), "77.77");
    act(&app, window, cx, |app, _, cx| app.scroll_to_bottom(cx));
    look(window, cx, |window, cx| {
        assert!(
            window.find(cell_id(LAST_ROW, COL_NAME)).visible(),
            "应滚到最后一行"
        );
        assert_eq!(app.read(cx).editing_cell(cx), None, "滚出视野就结束编辑");
        assert_eq!(app.read(cx).cell_value(0, COL_ATTENDANCE, cx), "77.77");
        assert_eq!(
            app.read(cx).status(),
            "已提交 1 格（某一（S0001）的「考勤扣款」）"
        );
    });
    assert_eq!(
        value(&app, window, cx, (LAST_ROW, COL_ATTENDANCE)),
        last_before,
        "视野里的行没被误写"
    );
    // 已经不在编辑了：再按回车不会打开别的格
    press(window, cx, "enter");
    assert_eq!(editing(&app, window, cx), None);
    assert_eq!(depths(&app, window, cx), (1, 0));
}

/// 只露出一半的格不算滚出视野：编辑框还画得出来，仍在编辑，回车照常写进这一格。
#[gpui_kit::test]
fn a_half_scrolled_editor_stays_in_edit(cx: &mut TestAppContext) {
    let (window, app) = open_app(cx);
    edit(&app, window, cx, (0, COL_ATTENDANCE), "66.66");
    // 考勤扣款在滚动区里的起点，加上 60px：滚这么多之后它只剩右边 60px 露在视口的左边
    let scrolled = look(window, cx, |_, cx| {
        (FIXED_COLUMNS..COL_ATTENDANCE)
            .map(|col| f32::from(app.read(cx).column_width(col, cx).unwrap_or(px(120.))))
            .sum::<f32>()
            + 60.
    });
    act(&app, window, cx, |app, _, cx| {
        app.scroll_horizontally_to(scrolled, cx)
    });
    look(window, cx, |window, cx| {
        let editor = window.try_find(cell_input_id(0, COL_ATTENDANCE));
        let drawn = editor.as_ref().is_some_and(|editor| editor.visible());
        let bounds = editor.map(|editor| editor.bounds());
        assert!(drawn, "半露的编辑框应还画着：{bounds:?}");
        assert_eq!(
            app.read(cx).editing_cell(cx),
            Some((0, COL_ATTENDANCE)),
            "半露不算滚出视野"
        );
        assert_eq!(app.read(cx).stack_depths(), (0, 0));
    });
    press(window, cx, "enter");
    assert_eq!(value(&app, window, cx, (0, COL_ATTENDANCE)), "66.66");
    assert_eq!(editing(&app, window, cx), Some((1, COL_ATTENDANCE)));
}
