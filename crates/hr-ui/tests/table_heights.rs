//! 回归测试：每个用通用表格的页面，表格都要拿到真正的高度并画出数据行。
//!
//! 起因：`table_fit::host` 外面又套了一层块容器时，表格只剩表头那么高（36px），数据行一条也画不出来；
//! 无头测试只看页面里的数据，没看画出来的表格，所以一直没发现，直到真实窗口截图才暴露。
//! 这里逐页检查画出来的表格高度和第 0 行的元素。示例数据里没有内容的页面（例如一张内退名册都没有人）
//! 显示的是空状态，没有表格，这样的页面跳过；备份和操作日志先做一次手动备份，让它们有内容可列；
//! 二期的四个工资页面（工资表、薪酬标准、个税资料、工资规则）在检查之前造出数据（参数、薪酬标准、
//! 一个算过的工资月份、一条扣除记录），让四张表都有行可画。

#![cfg(windows)]

mod common;

use std::path::{Path, PathBuf};

use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, ElementId, TestAppContext};
use hr_app::pay::standards_import::{StandardsImportRow, write_standards_workbook};
use hr_app::{HrService, RosterKind};
use hr_domain::dates::YearMonth;
use hr_domain::pay_model::PayMethod;
use hr_domain::report::{ReportDimension, ReportFilter};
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
        // 二期的四个工资页面：工资表页看最近的一个月份（页面打开时也停在它上面），
        // 薪酬标准、个税资料各自数清单，工资规则页数工资项目那一栏的清单（参数本身是行卡片，不是表格）
        Page::Payroll => count(service.pay_periods().map(|periods| {
            periods
                .first()
                .and_then(|period| service.payroll(period.month).ok())
                .map(|view| view.lines.len())
                .unwrap_or(0)
        })),
        Page::SalaryStandards => count(service.salary_standards(None).map(|rows| rows.len())),
        Page::TaxData => count(service.tax_deductions(None).map(|rows| rows.len())),
        Page::PayRules => count(service.pay_items().map(|items| items.len())),
        // 二期第 2 步"社保"组（S7）：缴费基数页数基数清单（S10 起示例库自带各人的缴费基数）
        Page::SocialBase => count(
            service
                .social_bases(hr_app::pay::view::SocialFilter::new())
                .map(|rows| rows.len()),
        ),
        // 二期第 2 步"社保"组：参保信息页数参保清单（欠款块是行卡片，不是表格；S10 起示例库自带参保信息）
        Page::SocialEnrollment => count(
            service
                .enrollments(hr_app::pay::view::SocialFilter::new())
                .map(|rows| rows.len()),
        ),
        // 工资及社保报表页：默认的按部门汇总，末行是合计、不算数据行（库里没有工资月份时是空状态）
        Page::PayReport => count(
            service
                .pay_report(ReportFilter::default(), ReportDimension::Department, None)
                .map(|table| table.rows.len().saturating_sub(1)),
        ),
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

/// 给二期的工资页面造出"表里有行"的数据。S10 起示例库自己就带着工资页和社保页要的一切：
/// 参数、每个人的薪酬标准和扣除记录、三个月份的工资表（2026-08、2026-11 已封账，2026-12 编辑中）、
/// 每个人的参保和基数，各页本来就有行，不用再造——再造（登记标准、扣除、存参数）反而会改动示例月份算出的数，
/// 工资表页要亮"结果不是最新的"，1366 × 768 下多出来的横幅会把表格压到只剩表头（S10 实测）。
/// 这里只剩一件事：把示例故意留着的"实发为负没处理"的说明填上，收掉负实发的横幅。
fn prepare_pay_rows(service: &HrService) {
    // 示例的编辑中月份（页面正停在那个月上）故意留着一行"实发为负没处理"（封账演练用），页顶因此
    // 有一条负实发的横幅。1366 × 768 下工资表页的纵向预算本来就紧，这条横幅会把表格压到只剩一行；
    // 给它填一句处理说明（走服务层，和封账演练里"确认下个月扣回"同一做法），横幅收掉，表格才有两行
    // 数据的地方（S9 时代是收起"去启用"的横幅，S10 起示例库已启用、那条横幅没有了，换这条）。
    // 上面新建的月份也是编辑中的（它没有负实发行），编辑中的月份挨个看一遍
    let open_months = service
        .pay_periods()
        .expect("工资月份")
        .into_iter()
        .filter(|period| period.status == hr_domain::pay_model::PeriodStatus::Open)
        .map(|period| period.month)
        .collect::<Vec<_>>();
    for month in open_months {
        let view = service.payroll(month).expect("工资表");
        for warning in view
            .warnings
            .iter()
            .filter(|warning| warning.kind == hr_app::pay::view::WarningKind::NegativeNet)
        {
            service
                .set_negative_note(month, warning.employee, "测试：确认下个月扣回")
                .expect("填实发为负的处理说明");
        }
    }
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
    // 二期的四个工资页面要有行可画：先造参数、薪酬标准、一个算过的月份和一条扣除记录
    cx.update(|cx| prepare_pay_rows(shell.read(cx).service()));
    cx.update(|cx| {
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
        Page::Payroll,
        Page::SalaryStandards,
        Page::TaxData,
        Page::PayRules,
        Page::SocialBase,
        Page::SocialEnrollment,
        // 工资及社保报表页（示例库自带三个月份，按部门汇总有行可画）
        Page::PayReport,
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
        // 上面的准备是直接经服务层改库的，各页面要等 hub 的通知送到才重新取数；
        // 把后台的事跑完，页面上的数据（和它带出的横幅）才是准备之后的样子
        cx.executor().run_until_parked();
        // 工资表页在没启用社保自动计算的库里有一条可收起的"去启用"横幅（二期第 2 步 S9）。
        // 示例库 S10 起自带启用好的社保数据，这条横幅不出现，这里的收起动作就找不到它（try_find 跳过）；
        // 留着这段是为了保住"手工库"场景下的量法：1366 × 768 下这一页的纵向预算紧，
        // 横幅会把表格压到只剩一行，先像使用者那样把它收起，再量表格的高度
        if matches!(page, Page::Payroll) {
            let _unused = cx.update_window(window, |_, window, cx| {
                if window.try_find("payroll-banner-social-disabled").is_some() {
                    window
                        .within("payroll-banner-social-disabled")
                        .click("close", cx);
                }
            });
        }
        assert_tables_are_drawn(window, &format!("{page:?}（{rows} 行）"), cx);
    }
    assert!(checked >= 12, "至少检查了十二个有数据的页面：{checked}");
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

/// 薪酬标准导入向导第二步的问题表：文件里有一行工号在库里找不到时，预览的问题表也要有真正的高度、
/// 第 0 行画出来了（WP28，`std-import-problems`；表只在有问题时画）。
#[gpui_kit::test]
fn the_standards_import_problem_table_gets_real_height(cx: &mut TestAppContext) {
    let (window, shell) = common::open_shell(PREFIX, cx);
    let service = cx.update(|cx| shell.read(cx).service().clone());
    let dir: PathBuf = std::env::temp_dir().join(format!("{PREFIX}{}_std", std::process::id()));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    // 一行编造的标准：工号在示例库里不存在，预览把它列进问题表
    let file = standards_workbook(
        &dir.join("薪酬标准.xlsx"),
        &[StandardsImportRow {
            employee_no: String::from("T0000"),
            name: String::from("测试甲"),
            method: PayMethod::Annual,
            amount_cents: 180_000_000,
            effective_from: YearMonth::parse("2027-01").expect("生效月份"),
            note: String::new(),
        }],
    );
    let wizard = cx
        .update_window(window, |_, window, cx| {
            let hub = shell.read(cx).hub().clone();
            hr_ui::pages::pay::standards_import::StandardsImportWizard::open(
                service, &hub, None, window, cx,
            )
        })
        .expect("打开向导");
    let _unused = cx.update_window(window, |_, _, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::SalaryStandards, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        wizard.update(cx, |wizard, cx| {
            assert!(!wizard.busy(), "打开向导的那一会儿不该在忙");
            wizard.use_file(file, window, cx);
            assert!(wizard.busy(), "读文件、核对期间是忙的");
        });
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!wizard.read(cx).busy(), "后台任务跑完之后不该还在忙");
    });
    // 选了文件之后还停在"选文件"这一步，点"下一步"进预览（有问题的文件进得去，"确认写入"才被拦）
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("std-import-next", cx);
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        use hr_ui::pages::pay::standards_import::Step;
        assert_eq!(wizard.read(cx).step(), Step::Preview, "停在校验与预览");
        assert!(
            wizard.read(cx).preview().expect("有预览").has_errors,
            "场景本身：这一行有问题"
        );
        // 问题表要真的画出来：容器里得有表格，表格有高度，第 0 行画了
        let drawn = window.within("std-import-problems").find("table");
        let height = f32::from(drawn.bounds().size.height);
        assert!(
            height >= MIN_TABLE_HEIGHT,
            "薪酬标准导入的问题表没有画出来：表格只有 {height}px 高"
        );
        window
            .within("std-import-problems")
            .find(ElementId::from(("row", 0usize)));
    });
}

/// 写一个编造的薪酬标准导入文件，返回它的位置（`hr_app::pay::standards_import` 的夹具写法）。
fn standards_workbook(path: &Path, rows: &[StandardsImportRow]) -> PathBuf {
    write_standards_workbook(path, rows).expect("写出导入文件");
    path.to_path_buf()
}
