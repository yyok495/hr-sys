//! 自动巡航：在真实窗口里依次走一遍各验证页，逐步截图并把结果写入报告。
//!
//! 它能替代人工完成：不依赖界面的自检、WM_CHAR 字符消息注入中文、剪贴板 → 表格粘贴、
//! 单元格编辑、表单入库、图表渲染。**不能**替代真实输入法的组合输入测试。
//!
//! 剪贴板内容由外部事先准备好（真实 Excel 复制，或本模块的回退文本）；
//! 如果启动时剪贴板里没有文本，就写入一段制表符分隔的回退文本，并在报告里注明。

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{AnyWindowHandle, AsyncApp, ClipboardItem, Entity};

use p0_validation::app::{Page, ValidationApp};
use p0_validation::checks::{self, CheckResult};
use p0_validation::win;

/// WM_CHAR 注入用的中英混排样例。
const IME_SAMPLE: &str = "张三 工资表 2026（元）";

/// 剪贴板没有内容时使用的回退文本（与 Excel 复制 3 行 × 4 列的文本格式一致）。
const FALLBACK_TSV: &str =
    "E101\t张三\t财务部\t8500.5\r\nE102\t李四\t生产部\t9200\r\nE103\t王五\t销售部\t7800.25\r\n";

/// 向报告追加一行并立即落盘（即使中途卡住也能看到已完成的步骤）。
fn step(report: &mut String, path: &Path, name: &str, ok: bool, detail: &str) {
    let tag = if ok { "通过" } else { "失败" };
    report.push_str(&format!("[{tag}] {name}: {detail}\n"));
    let _unused = std::fs::write(path, report);
}

async fn pause(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

/// 写完报告、打印到标准输出并退出；3 秒后仍有残留线程则强制结束进程。
fn finish(cx: &mut AsyncApp, report: String, path: PathBuf) {
    report.lines().for_each(|line| println!("{line}"));
    let _unused = std::fs::write(&path, &report);
    cx.update(|app| app.quit());
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(3));
        std::process::exit(0);
    });
}

/// 自动巡航：在窗口打开后按步骤执行并把结果写入 `<out_dir>/report.txt`。
pub fn run(cx: AsyncApp, view: Entity<ValidationApp>, handle: AnyWindowHandle, out_dir: PathBuf) {
    cx.spawn(async move |cx| {
        let _unused = std::fs::create_dir_all(&out_dir);
        let report_path = out_dir.join("report.txt");
        let mut report = String::from("HR_SYS 第 0 期技术验证（自动巡航）\n");
        let _unused = std::fs::write(&report_path, &report);
        pause(cx, 1200).await;

        // AsyncApp 上更新窗口返回 Result，更新实体则直接返回闭包结果
        let hwnd = match handle.update(cx, |_, window, _| win::hwnd_of(window)) {
            Ok(Ok(hwnd)) => Some(hwnd),
            Ok(Err(error)) => {
                step(&mut report, &report_path, "取窗口句柄", false, &error);
                None
            }
            Err(error) => {
                step(
                    &mut report,
                    &report_path,
                    "取窗口句柄",
                    false,
                    &error.to_string(),
                );
                None
            }
        };
        let Some(hwnd) = hwnd else {
            step(
                &mut report,
                &report_path,
                "取窗口句柄",
                false,
                "hwnd_of 失败",
            );
            finish(cx, report, report_path);
            return;
        };
        step(
            &mut report,
            &report_path,
            "窗口创建",
            true,
            &format!("HWND = {hwnd:#x}，窗口 1280 × 860，字体 Microsoft YaHei"),
        );

        // 截图助手：强制刷新一帧后用 PrintWindow 落盘
        let shot = |cx: &mut AsyncApp, name: &str| -> Result<(u32, u32), String> {
            handle
                .update(cx, |_, window, _| {
                    window.refresh();
                    win::capture_window(hwnd, &out_dir.join(name))
                })
                .map_err(|error| error.to_string())?
        };
        let show = |cx: &mut AsyncApp, page: Page| {
            view.update(cx, |app, cx| app.show_page(page, cx));
        };
        let record =
            |report: &mut String, name: &str, result: Result<(u32, u32), String>| match result {
                Ok((width, height)) => step(
                    report,
                    &report_path,
                    name,
                    true,
                    &format!("截图 {width} × {height}"),
                ),
                Err(error) => step(report, &report_path, name, false, &error),
            };

        // 1. 自检总览
        show(cx, Page::Overview);
        pause(cx, 900).await;
        record(&mut report, "自检总览页截图", shot(cx, "01-overview.png"));
        let initial_checks: Vec<CheckResult> = cx.update(|cx| view.read(cx).checks().to_vec());
        for check in initial_checks {
            step(
                &mut report,
                &report_path,
                check.name,
                check.ok,
                &check.detail,
            );
        }

        // 2. 中文输入：聚焦姓名框后投递 WM_CHAR 字符消息
        show(cx, Page::Ime);
        pause(cx, 700).await;
        handle
            .update(cx, |_, window, cx| {
                view.update(cx, |app, cx| {
                    app.reset_ime_page(window, cx);
                    app.focus_ime_name(window, cx);
                })
            })
            .ok();
        pause(cx, 300).await;
        win::post_chars(hwnd, IME_SAMPLE);
        pause(cx, 800).await;
        let ime_value = cx.update(|cx| view.read(cx).ime_value(cx));
        step(
            &mut report,
            &report_path,
            "WM_CHAR 字符消息注入中文",
            ime_value == IME_SAMPLE,
            &format!(
                "期望 {IME_SAMPLE:?}，实际 {ime_value:?}；\
                 这只覆盖“文字已组好、以字符消息送达”的链路，真实输入法组合须人工实测"
            ),
        );
        record(&mut report, "中文输入页截图", shot(cx, "02-ime-wmchar.png"));

        // 3. 表格与 Excel 粘贴
        show(cx, Page::Table);
        pause(cx, 700).await;
        record(&mut report, "表格页截图", shot(cx, "03-table.png"));
        let clipboard = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        let used_fallback = clipboard.is_none();
        if used_fallback {
            cx.update(|cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(FALLBACK_TSV.to_string()))
            });
        }
        let clipboard = cx
            .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
            .unwrap_or_default();
        let first_line = clipboard.lines().next().unwrap_or_default().to_string();
        let expected: Vec<String> = first_line
            .split('\t')
            .map(|cell| cell.trim().to_string())
            .collect();
        view.update(cx, |app, cx| app.select_cell(0, 1, cx));
        handle
            .update(cx, |_, window, cx| {
                view.update(cx, |app, cx| app.paste_from_clipboard(window, cx))
            })
            .ok();
        pause(cx, 600).await;
        let rows = cx.update(|cx| view.read(cx).table_summary(cx, 3));
        let paste_status = cx.update(|cx| view.read(cx).table_status());
        let first_pasted = rows.first().cloned().unwrap_or_default();
        let matched = expected.len() >= 2
            && expected
                .iter()
                .all(|cell| first_pasted.contains(cell.as_str()));
        step(
            &mut report,
            &report_path,
            "剪贴板 → 表格粘贴",
            matched,
            &format!(
                "来源：{}；首行首格 {:?}；{}；粘贴后首行 = {}",
                if used_fallback {
                    "回退文本（启动时剪贴板为空）"
                } else {
                    "系统剪贴板"
                },
                expected.first(),
                paste_status,
                first_pasted
            ),
        );
        record(
            &mut report,
            "表格粘贴后截图",
            shot(cx, "04-table-pasted.png"),
        );

        // 3b. 单元格编辑：进入编辑 → 改值 → 保存
        handle
            .update(cx, |_, window, cx| {
                view.update(cx, |app, cx| app.begin_edit(2, 4, window, cx))
            })
            .ok();
        pause(cx, 500).await;
        record(
            &mut report,
            "单元格编辑中截图",
            shot(cx, "05-table-editing.png"),
        );
        handle
            .update(cx, |_, window, cx| {
                view.update(cx, |app, cx| app.set_editing_value("9999.99", window, cx))
            })
            .ok();
        view.update(cx, |app, cx| app.end_edit(cx));
        pause(cx, 300).await;
        let edited = cx.update(|cx| view.read(cx).table_summary(cx, 3));
        let edit_ok = edited
            .get(2)
            .is_some_and(|row| row.contains("基本工资 9999.99"));
        step(
            &mut report,
            &report_path,
            "单元格编辑并保存",
            edit_ok,
            &format!(
                "第 3 行改为 9999.99 后 = {}",
                edited.get(2).cloned().unwrap_or_default()
            ),
        );

        // 4. 表单控件 → SQLite
        show(cx, Page::Form);
        pause(cx, 700).await;
        handle
            .update(cx, |_, window, cx| {
                view.update(cx, |app, cx| {
                    app.fill_form("E9001", "赵六", "12345.67", 1, window, cx)
                })
            })
            .ok();
        pause(cx, 500).await;
        record(
            &mut report,
            "表单填写后截图",
            shot(cx, "06-form-filled.png"),
        );
        handle
            .update(cx, |_, window, cx| {
                view.update(cx, |app, cx| app.save_form(window, cx))
            })
            .ok();
        pause(cx, 500).await;
        let form_status = cx.update(|cx| view.read(cx).form_status());
        // 必须用界面自己的产物目录查库：界面的数据库在 --out 目录，而不是本报告所在的目录
        let data_dir = cx.update(|cx| view.read(cx).out_dir().to_path_buf());
        let stored = checks::find_form_row(&data_dir, "E9001");
        let stored_text = stored
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .map(|row| {
                format!(
                    "{} {} {} 分 {} 入职 {}",
                    row.emp_no, row.name, row.base_pay_cents, row.dept, row.hire_date
                )
            })
            .unwrap_or_else(|| format!("未查到（{:?}）", stored.as_ref().err()));
        let stored_ok = stored.as_ref().is_ok_and(|row| {
            row.as_ref().is_some_and(|row| {
                row.name == "赵六" && row.base_pay_cents == 1_234_567 && row.dept == "人事部"
            })
        });
        step(
            &mut report,
            &report_path,
            "表单控件 → SQLite 入库",
            form_status.starts_with("已保存") && stored_ok,
            &format!("界面状态：{form_status}；按工号查回：{stored_text}"),
        );
        record(&mut report, "表单保存后截图", shot(cx, "07-form-saved.png"));

        // 5. 数据库页
        show(cx, Page::Db);
        view.update(cx, |app, cx| app.rerun_sqlite(cx));
        pause(cx, 600).await;
        record(&mut report, "数据库页截图", shot(cx, "08-db.png"));

        // 6. Excel 页
        show(cx, Page::Excel);
        view.update(cx, |app, cx| app.rerun_excel(cx));
        pause(cx, 600).await;
        record(&mut report, "Excel 页截图", shot(cx, "09-excel.png"));

        // 7. 图表
        show(cx, Page::Chart);
        pause(cx, 900).await;
        record(&mut report, "图表页截图", shot(cx, "10-chart.png"));

        report.push_str("=== 自动巡航结束（真实输入法组合输入仍需人工实测）===\n");
        finish(cx, report, report_path);
    })
    .detach();
}
