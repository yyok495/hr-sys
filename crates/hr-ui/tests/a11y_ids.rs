//! 回归测试：模拟读屏软件接入后，每个页面的无障碍树里都不得有重复的节点编号。
//!
//! 起因：引擎只在无障碍激活时才构建这棵树并检查重复编号，无头测试默认不激活，
//! 所以 2026-12-19 使用者在真实窗口一启动就崩溃（调试版断言）——触发者是中文
//! 输入法这类 UIA 客户端接入时的窗口查询；发布版不崩，但会把重复的节点静默丢掉。
//! 当时找到的具体原因有两个：组件库把表格根节点编号写死成 "table"，同屏两张表
//! 就撞号（组织与岗位页有三张表）；上游还有"同一帧里重试排版不回滚无障碍节点"
//! 的已知问题（gpui#176），那种撞号只能等上游修。这里在激活之后把启动帧、每个
//! 页面和登记表单对话框各画几帧，谁的界面里有重复编号，谁就在引擎里当场 panic。

#![cfg(windows)]

mod common;

use std::path::PathBuf;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, TestAppContext, VisualTestContext};
use hr_ui::Page;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_a11y_";

/// 激活无障碍之后画几帧；有重复编号时引擎里会 panic。
fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
}

#[gpui_kit::test]
fn every_page_builds_a_unique_accessibility_tree(cx: &mut TestAppContext) {
    let (window, shell) = common::open_shell(PREFIX, cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    // 先模拟读屏接入再画启动帧：使用者就是在这一帧崩的
    visual.simulate_accessibility_activation();
    draw(window, cx);

    let pages = [
        Page::Employees,
        Page::Organization,
        Page::Contracts,
        Page::StatusChanges,
        Page::Reminders,
        Page::DataImport,
        Page::RosterActive,
        Page::RosterLeft,
        Page::RosterEarlyRetired,
        Page::RosterNotJoined,
        // "报表"组新登记的两页（2026-12-26，共用底座）；此刻是空壳，逐页画一遍确认不撞号，
        // 有内容的界面测试归各自的界面文件
        Page::PayReport,
        Page::Charts,
        Page::MyViews,
        Page::Dictionary,
        Page::SystemParams,
        Page::Backup,
        Page::AuditLog,
        // 二期"工资"组的四个页面（WP20 登记）；此刻都是空壳，
        // 对话框的叠画测试不在这里，归各界面包自己的 tests/pay_*_ui.rs
        Page::Payroll,
        Page::SalaryStandards,
        Page::TaxData,
        Page::PayRules,
        // 二期第 2 步"社保"组的三个页面（2026-12-26 登记）；对话框的叠画测试同样归各界面包自己
        Page::SocialEnrollment,
        Page::SocialBase,
        Page::SocialParams,
    ];
    for page in pages {
        let _unused = cx.update_window(window, |_, _, cx| {
            shell.update(cx, |shell, cx| shell.navigate(page, cx));
        });
        draw(window, cx);
    }

    // 员工登记表单的对话框也要过一遍：它叠在员工档案页上，两层界面一起画
    let employees = cx.update(|cx| shell.read(cx).pages().employees.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::Employees, cx));
        employees.update(cx, |page, cx| page.open_add(window, cx));
    });
    draw(window, cx);

    // 识别入职表做完之后的样子也要过一遍：带关闭按钮的说明条、几行说明、栏目下面的提醒
    let recognized = hr_app::ocr::Recognition {
        fields: vec![hr_app::ocr::RecognizedField {
            field: hr_app::ocr::Field::Name,
            text: "李明远".to_string(),
            confidence: 0.6,
            note: Some("识别的把握不大（约 60%），请对照原件核对".to_string()),
        }],
        labels_found: 12,
        missing: Vec::new(),
        unplaced: vec![("联系电话".to_string(), "13800002222".to_string())],
        notes: vec![
            "这些内容认出来了，但登记表单里没有对应的栏目，需要的话请另外记下：联系电话 13800002222。"
                .to_string(),
            "有 1 项把握不够大（那一栏下面有橙色提示），请对照原件重点核对；其余填入的项也请过目一遍。"
                .to_string(),
        ],
    };
    let _unused = cx.update_window(window, |_, window, cx| {
        employees.update(cx, |page, cx| {
            page.apply_recognition(&recognized, window, cx)
        });
    });
    draw(window, cx);
}

/// 贴近使用者的第一次启动：空数据库（不是示例数据）加几条启动通知（迁移、备份）。
/// 这些通知会同时叠在屏幕上，也是撞号的高危场景。
#[gpui_kit::test]
fn the_first_real_startup_builds_a_unique_accessibility_tree(cx: &mut TestAppContext) {
    let dir: PathBuf = std::env::temp_dir().join(format!("{PREFIX}{}_first", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (service, report) = hr_app::HrService::open(dir.clone(), "界面测试").expect("建空库");
    // 按 `Startup::notices` 的口径拼一份启动通知：迁移了一条、警告照抄
    let mut notes = Vec::new();
    if !report.migrated.is_empty() {
        notes.push("数据结构已更新到本程序的版本".to_string());
    }
    notes.extend(report.warnings.iter().cloned());
    let _unused = std::fs::remove_dir_all(&dir);

    cx.update(hr_ui::init);
    let window = cx.open_window(
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
        |window, cx| {
            let view = cx.new(|cx| hr_ui::AppShell::new(service, notes, window, cx));
            gpui_kit::base::Root::new(view, window, cx)
        },
    );
    cx.executor().run_until_parked();

    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.simulate_accessibility_activation();
    draw(window.into(), cx);
}
