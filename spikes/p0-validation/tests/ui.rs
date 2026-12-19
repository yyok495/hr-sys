//! 无头界面集成测试（gpui-kit 的 `test-support`）：不开真实窗口，验证界面逻辑。
//!
//! 覆盖：中文输入（按 Windows 平台层处理输入法消息的调用顺序，模拟"拼音预编辑 → 上屏"）、
//! 表格页 Ctrl+V 快捷键粘贴、单元格编辑后回车保存、表单的数字框与入库校验。
//! 真实输入法引擎与系统的交互（候选窗位置、按键是否被输入法吃掉等）仍需人工实测。
//!
//! 注意：组件事件（回车、选中单元格等）的订阅回调要等当前这次界面事务结束才触发，
//! 所以"触发事件"与"断言结果"必须拆成两次独立的窗口操作。

#![cfg(windows)]

mod common;

use std::path::PathBuf;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, ClipboardItem, Entity, TestAppContext, px, size};

use common::temp_out_dir;
use p0_validation::app::{Page, ValidationApp};
use p0_validation::checks;

/// 打开一个 1280 × 860 的无头窗口并挂上验证界面。
fn open_app(
    cx: &mut TestAppContext,
    tag: &str,
) -> (AnyWindowHandle, Entity<ValidationApp>, PathBuf) {
    cx.update(gpui_kit::init);
    // 快捷键绑定与真实程序共用同一处注册
    cx.update(p0_validation::app::init);
    // 组件库自带语言包；不设置的话日期选择器等控件的占位文字是英文
    cx.update(|_| gpui_kit::component::set_locale("zh-CN"));
    let out_dir = temp_out_dir(tag);
    let (window, app) = common::open_window(cx, Some(size(px(1280.), px(860.))), |window, cx| {
        cx.new(|cx| ValidationApp::new(window, cx, Vec::new(), out_dir.clone()))
    });
    (window.into(), app, out_dir)
}

#[gpui_kit::test]
fn ime_pinyin_then_commit_leaves_only_final_text(cx: &mut TestAppContext) {
    let (window, app, _out_dir) = open_app(cx, "ui-ime");
    let _unused = cx.update_window(window, |_, window, cx| {
        app.update(cx, |app, cx| app.show_page(Page::Ime, cx));
        window.render_frame(cx);
        window.click("ime-name", cx);

        // 逐个字母输入拼音 "zhangsan"：每一步都只是更新预编辑串，不上屏
        for prefix in [
            "z", "zh", "zha", "zhan", "zhang", "zhangs", "zhangsa", "zhangsan",
        ] {
            app.update(cx, |app, cx| app.ime_mark(prefix, window, cx));
            assert!(app.read(cx).ime_is_composing(cx), "输入拼音时应处于组合中");
            assert_eq!(app.read(cx).ime_value(cx), prefix);
        }
        // 选字上屏：框里应只剩最终文字，没有残留拼音，也没有重复的字
        app.update(cx, |app, cx| app.ime_commit("张三丰", window, cx));
        assert!(!app.read(cx).ime_is_composing(cx));
        assert_eq!(app.read(cx).ime_value(cx), "张三丰");

        // 中英混排：第二段拼音上屏后，数字按字符消息送达，再接着输入法上屏
        app.update(cx, |app, cx| app.ime_mark("gongzi", window, cx));
        app.update(cx, |app, cx| app.ime_commit("工资", window, cx));
        window.input("2026", cx);
        app.update(cx, |app, cx| app.ime_mark("nian", window, cx));
        app.update(cx, |app, cx| app.ime_commit("年", window, cx));
        window.input("12", cx);
        app.update(cx, |app, cx| app.ime_mark("yue", window, cx));
        app.update(cx, |app, cx| app.ime_commit("月", window, cx));
        window.input("（元）", cx);
        assert_eq!(app.read(cx).ime_value(cx), "张三丰工资2026年12月（元）");
    });
}

#[gpui_kit::test]
fn ctrl_v_pastes_clipboard_block_into_grid(cx: &mut TestAppContext) {
    // 与 Excel 复制 3 行 × 4 列得到的文本格式一致
    const TSV: &str =
        "E201\t孙七\t财务部\t8500.5\r\nE202\t周八\t生产部\t9200\r\nE203\t吴九\t销售部\t7800.25\r\n";

    let (window, app, _out_dir) = open_app(cx, "ui-paste");
    cx.update(|app| app.write_to_clipboard(ClipboardItem::new_string(TSV.to_string())));
    let _unused = cx.update_window(window, |_, window, cx| {
        app.update(cx, |app, cx| app.show_page(Page::Table, cx));
        window.render_frame(cx);
        // 与真人操作一致：先单击表格，表格因此获得键盘焦点
        window.click("table", cx);
        assert_eq!(
            window.try_find("table").map(|table| table.focused()),
            Some(Some(true)),
            "单击后表格应获得键盘焦点"
        );
        app.update(cx, |app, cx| app.select_cell(0, 1, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| window.press("ctrl-v", cx));
    let _unused = cx.update_window(window, |_, _window, cx| {
        let status = app.read(cx).table_status();
        assert!(
            status.starts_with("已粘贴 3 行 × 4 列"),
            "快捷键没有触发粘贴：{status}"
        );
        let rows = app.read(cx).table_summary(cx, 3);
        assert!(rows[0].contains("E201 孙七 财务部"), "{}", rows[0]);
        assert!(rows[0].contains("基本工资 8500.5"), "{}", rows[0]);
        assert!(rows[2].contains("E203 吴九 销售部"), "{}", rows[2]);
    });
}

#[gpui_kit::test]
fn enter_in_cell_editor_saves_and_moves_down(cx: &mut TestAppContext) {
    let (window, app, _out_dir) = open_app(cx, "ui-edit");
    let _unused = cx.update_window(window, |_, window, cx| {
        app.update(cx, |app, cx| app.show_page(Page::Table, cx));
        window.render_frame(cx);
        app.update(cx, |app, cx| app.begin_edit(0, 4, window, cx));
        window.render_frame(cx);
        assert_eq!(
            window.try_find("cell-0-4").map(|cell| cell.focused()),
            Some(Some(true)),
            "进入编辑后单元格输入框应获得焦点"
        );
        app.update(cx, |app, cx| app.set_editing_value("9999.99", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| window.press("enter", cx));
    let _unused = cx.update_window(window, |_, _window, cx| {
        let rows = app.read(cx).table_summary(cx, 1);
        assert!(rows[0].contains("基本工资 9999.99"), "{}", rows[0]);
        // 回车保存后自动进入下一行同一列
        let status = app.read(cx).table_status();
        assert!(
            status.starts_with("正在编辑 (行 1, 列 基本工资)"),
            "{status}"
        );
    });
}

#[gpui_kit::test]
fn form_number_input_guards_amounts_and_saves_cents(cx: &mut TestAppContext) {
    let (window, app, out_dir) = open_app(cx, "ui-form");
    let _unused = cx.update_window(window, |_, window, cx| {
        app.update(cx, |app, cx| app.show_page(Page::Form, cx));
        window.render_frame(cx);

        // 数字框在组件层面就拒绝非数字文本：整字母写不进去，原值不变
        app.update(cx, |app, cx| {
            app.fill_form("E9002", "钱七", "abc", 2, window, cx)
        });
        assert_eq!(app.read(cx).form_pay_value(cx), "8500.50");

        // 全角数字和句号（中文输入法下常见）键入后自动转成半角
        app.update(cx, |app, cx| app.focus_form_pay(window, cx));
        window.press("ctrl-a", cx);
        window.input("１２３４５。６７", cx);
        assert_eq!(app.read(cx).form_pay_value(cx), "12345.67");

        // 金额为空：点"保存"应被拒绝
        app.update(cx, |app, cx| {
            app.fill_form("E9002", "钱七", "", 2, window, cx)
        });
        window.click("form-save", cx);
        let status = app.read(cx).form_status();
        assert!(status.contains("不是合法金额"), "{status}");

        // 姓名为空：应被拒绝
        app.update(cx, |app, cx| {
            app.fill_form("E9002", "", "12345.67", 2, window, cx)
        });
        app.update(cx, |app, cx| app.save_form(window, cx));
        assert_eq!(app.read(cx).form_status(), "工号和姓名不能为空");
    });

    // 前面几次都应被拒绝：此时库里不应有记录
    assert_eq!(
        checks::load_form_rows(&out_dir).expect("读库失败").len(),
        0,
        "被拒绝的表单不应写库"
    );

    let _unused = cx.update_window(window, |_, window, cx| {
        // 合法金额：入库为分
        app.update(cx, |app, cx| {
            app.fill_form("E9002", "钱七", "12345.67", 2, window, cx)
        });
        app.update(cx, |app, cx| app.save_form(window, cx));
        let status = app.read(cx).form_status();
        assert!(
            status.starts_with("已保存：E9002 钱七 生产部 12345.67"),
            "{status}"
        );
    });

    let stored = checks::find_form_row(&out_dir, "E9002")
        .expect("查询失败")
        .expect("应已入库");
    assert_eq!(stored.base_pay_cents, 1_234_567);
    assert_eq!(stored.dept, "生产部");
    let _unused = std::fs::remove_dir_all(&out_dir);
}
