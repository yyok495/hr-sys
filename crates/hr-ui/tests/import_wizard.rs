//! 数据导入向导的界面测试：五步从头走到尾、有错误不能往下走、取消确认不写入、
//! 对应关系有重复或漏了姓名会被拦住、不导入的工作表被跳过、改完文件重新读。
//!
//! 每个用例在自己的临时目录里建一个空库，再写一个编造的花名册文件（`hr-app` 的 `sample`
//! 模块生成，全部是假姓名、假身份证号），测的是界面和服务层连在一起的完整过程。
//! 读文件、校验、写入都在后台线程里做，每一步之后要把后台的任务跑完再断言。

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::component::select::SelectEvent;
use gpui_kit::component::{IndexPath, WindowExt};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, Entity, TestAppContext};
use hr_app::{EmployeeFilter, HrService, RosterKind};
use hr_ui::pages::data_import::DataImportPage;
use hr_ui::{AppShell, Page};

/// 测试数据目录名的前缀，后面是进程号和序号。
const DATA_PREFIX: &str = "hr_sys_ui_import_";

/// 本用例专属的临时目录（名字带进程号）。以前运行留下的目录在这里顺手清掉；
/// 本次运行的目录里数据库文件一直被打开着，删不掉，留给下一次运行清。
fn temp_dir() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let mine = format!("{DATA_PREFIX}{}", std::process::id());
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(DATA_PREFIX) && !name.starts_with(&mine) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    std::env::temp_dir().join(format!("{mine}_{}", NEXT.fetch_add(1, Ordering::Relaxed)))
}

/// 建一个空库的服务，数据写在本用例自己的临时目录里；公司名称先设好（库里一个单位都没有时
/// 导入要拿它建单位）。
fn empty_service() -> Arc<HrService> {
    let dir = temp_dir();
    let (service, _) = HrService::open(&dir, "界面测试").expect("在临时目录里建空库");
    service
        .set_parameter("company.name", "示例公司", None, "")
        .expect("设置公司名称");
    service
}

/// 写一个编造的花名册文件：三个名册工作表加一个说明表。`broken_id` 为真时有一个人的
/// 身份证号校验位是错的。返回文件的位置。
fn workbook(broken_id: bool) -> PathBuf {
    let dir = temp_dir();
    std::fs::create_dir_all(&dir).expect("建目录");
    hr_app::sample::write_roster_workbook(&dir.join("花名册.xlsx"), broken_id)
}

/// 打开一个 1366 × 768 的无头窗口并挂上应用外壳（空库），停在数据导入页。
fn open_import(
    cx: &mut TestAppContext,
) -> (
    AnyWindowHandle,
    Entity<AppShell>,
    Entity<DataImportPage>,
    Arc<HrService>,
) {
    let service = empty_service();
    cx.update(hr_ui::init);
    let mut shell = None;
    let window = cx.open_window(
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
        |window, cx| {
            let view = cx.new(|cx| AppShell::new(Arc::clone(&service), Vec::new(), window, cx));
            shell = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        },
    );
    let shell = shell.expect("the window ran its builder");
    let page = cx.update(|cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::DataImport, cx));
        shell.read(cx).pages().data_import.clone()
    });
    (window.into(), shell, page, service)
}

/// 把后台线程上的任务跑完（读文件、校验、写入），再画一帧。
fn settle(window: AnyWindowHandle, page: &Entity<DataImportPage>, cx: &mut TestAppContext) {
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!page.read(cx).busy(), "后台任务跑完之后不该还在忙");
    });
}

/// 画一帧。
fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 读页面的状态。`TestAppContext` 不能直接当 `&App` 用，要经 `update` 进去再读。
fn state<T>(
    page: &Entity<DataImportPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&DataImportPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

/// 点"下一步"，要求这一步本来就能往下走。
fn advance(window: AnyWindowHandle, page: &Entity<DataImportPage>, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            assert!(page.can_advance(), "这一步应能往下走：{:?}", page.problem());
            page.next(window, cx)
        })
    });
    frame(window, cx);
}

/// 在职名册里某一列表头的下标。
fn column_of(
    page: &Entity<DataImportPage>,
    sheet: usize,
    header: &str,
    cx: &mut TestAppContext,
) -> usize {
    let headers = state(page, cx, |page, _| page.headers(sheet));
    headers
        .iter()
        .position(|found| found == header)
        .unwrap_or_else(|| panic!("第 {sheet} 张表里应有「{header}」这一列：{headers:?}"))
}

/// 读文件并走完前三步，停在校验与预览（还没校验）。
fn walk_to_checking(
    window: AnyWindowHandle,
    page: &Entity<DataImportPage>,
    file: &Path,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            assert_eq!(page.step_no(), 0, "一开始停在选文件");
            assert!(!page.can_advance(), "没选文件不能往下走");
            page.use_file(file.to_path_buf(), window, cx);
            assert!(page.busy(), "读文件期间是忙的");
        })
    });
    settle(window, page, cx);
    for _ in 0..3 {
        advance(window, page, cx);
    }
    assert_eq!(
        state(page, cx, |page, _| page.step_no()),
        3,
        "走完前三步停在校验与预览"
    );
}

/// 点"开始校验"并等它做完。空库里一个部门都没有，先勾上"自动新增"：不勾的话每一行都因为
/// 部门、职务不在库里而报错（这是校验规则里的错误，不是提醒）。
fn check(window: AnyWindowHandle, page: &Entity<DataImportPage>, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.set_add_missing(true, window, cx))
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.check(window, cx))
    });
    settle(window, page, cx);
}

/// 库里的人数。
fn employees(service: &HrService) -> usize {
    service
        .employees(&EmployeeFilter::default())
        .expect("员工列表")
        .len()
}

/// 第四步表格上面的内容（标题、选项、自动新增的数量）从内容区顶边量起最多这么高；多一行
/// "勾上自动新增"的提醒时再加一行（[`HINT_LINE`]）。实测分别是 148px 和 167px，留了一点余量。
/// 以前把自动新增的几十项全列出来，再加上一条红色的提示条，校验结果表只剩两三行
/// （使用者 2026-12-19 指出"占得太高、表格显示太少"）。
const HEADER_MAX: f32 = 160.;
const HINT_LINE: f32 = 20.;

/// 表头加五行数据：1366 × 768 下校验结果表至少要有这么高，才看得下几行结果。
const MIN_PREVIEW_TABLE: f32 = 36. + 5. * 44.;

/// 第四步：表格上面的内容够矮、表格拿得到高度。`with_hint` 为真表示表格上面还多一行提醒。
fn assert_the_table_gets_the_height(
    window: AnyWindowHandle,
    with_hint: bool,
    cx: &mut TestAppContext,
) {
    let header_max = HEADER_MAX + if with_hint { HINT_LINE } else { 0. };
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
        let body = window.find("import-body").bounds();
        let tables = window.find_all("table");
        let table = tables.first().expect("校验结果表").bounds();
        let above = f32::from(table.top() - body.top());
        assert!(
            above <= header_max,
            "表格上面的内容占得太多：{above}px，应不超过 {header_max}px"
        );
        let height = f32::from(table.size.height);
        assert!(
            height >= MIN_PREVIEW_TABLE,
            "校验结果表太矮：{height}px，应至少 {MIN_PREVIEW_TABLE}px"
        );
    });
}

/// 五步从头走到尾：读文件、认出名册、自动对应、校验没有错误、二次确认后写入并自动备份。
#[gpui_kit::test]
fn the_wizard_walks_through_all_five_steps_and_imports_after_confirmation(cx: &mut TestAppContext) {
    let (window, shell, page, service) = open_import(cx);
    frame(window, cx);
    let file = workbook(false);

    // 第一步：列出工作表，系统猜出的名册先选上，猜不出的选在"不导入"上
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.use_file(file, window, cx))
    });
    settle(window, &page, cx);
    let names = state(&page, cx, |page, _| page.sheet_names());
    assert_eq!(names, ["在职", "离职", "内退", "说明"], "{names:?}");
    let kinds: Vec<Option<RosterKind>> = (0..names.len())
        .map(|ix| state(&page, cx, |page, cx| page.sheet_kind(ix, cx)))
        .collect();
    assert_eq!(
        kinds,
        [
            Some(RosterKind::Active),
            Some(RosterKind::Left),
            Some(RosterKind::EarlyRetired),
            None
        ]
    );

    // 第二步：两列同名的"毕业院校和专业"按左边的学历列区分开
    advance(window, &page, cx);
    assert_eq!(state(&page, cx, |page, _| page.step_no()), 1);
    let id_column = column_of(&page, 0, "身份证号", cx);
    assert_eq!(
        state(&page, cx, |page, cx| page.mapping_name(0, id_column, cx)).as_deref(),
        Some("身份证号")
    );
    let headers = state(&page, cx, |page, _| page.headers(0));
    let schools: Vec<Option<String>> = headers
        .iter()
        .enumerate()
        .filter(|(_, header)| header.as_str() == "毕业院校和专业")
        .map(|(ix, _)| state(&page, cx, |page, cx| page.mapping_name(0, ix, cx)))
        .collect();
    assert_eq!(schools.len(), 2, "两列院校都应对上：{schools:?}");
    assert_ne!(schools[0], schools[1], "两列同名的不该对到同一项");
    let joined = format!("{:?} {:?}", schools[0], schools[1]);
    assert!(
        joined.contains("全日制学历学位") && joined.contains("在职学历学位"),
        "两列同名的「毕业院校和专业」在下拉里要能用学历类型区分开：{joined}"
    );

    // 第三步只是说明；第四步校验：没有错误，逐行列出结果
    advance(window, &page, cx);
    assert_eq!(state(&page, cx, |page, _| page.step_no()), 2);
    advance(window, &page, cx);
    assert_eq!(state(&page, cx, |page, _| page.step_no()), 3);
    check(window, &page, cx);
    let counts = state(&page, cx, |page, _| page.preview_counts()).expect("校验之后有汇总");
    assert_eq!(counts, (6, 0, 0, 0), "将新增 6 人，没有错误");
    assert_eq!(state(&page, cx, |page, _| page.shown_rows()), 6);
    assert!(state(&page, cx, |page, _| page.problem().is_none()));
    let items = state(&page, cx, |page, _| page.new_items());
    assert!(
        items.iter().any(|item| item.contains("部门「财务部」")),
        "自动新增的部门要列出来：{items:?}"
    );
    // 清单默认收起，只给一行按类别的数量；点"查看清单"才展开，再点收起
    let counts = state(&page, cx, |page, _| page.new_item_counts());
    assert_eq!(
        counts.iter().map(|(_, count)| count).sum::<usize>(),
        items.len(),
        "按类别的数量应和清单对得上：{counts:?}"
    );
    assert!(
        counts.iter().any(|(kind, _)| kind == "部门"),
        "清单里要有部门这一类：{counts:?}"
    );
    assert_the_table_gets_the_height(window, false, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("import-error-count").is_none(),
            "没有错误时不画那句红字"
        );
        assert!(
            window.try_find("import-new-items-list").is_none(),
            "默认不画整份清单"
        );
        window.click("import-new-items-toggle", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(page.read(cx).shows_new_items(), "点「查看清单」之后展开");
        assert!(
            window.try_find("import-new-items-list").is_some(),
            "展开后画出整份清单"
        );
        window.click("import-new-items-toggle", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("import-new-items-list").is_none(),
            "再点一次收起"
        );
    });

    // 第五步：点"开始导入"先弹二次确认；取消什么都不写
    advance(window, &page, cx);
    assert_eq!(state(&page, cx, |page, _| page.step_no()), 4);
    assert!(
        !state(&page, cx, |page, _| page.can_advance()),
        "最后一步没有下一步"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.ask_apply(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "写入之前要二次确认");
        window.click("cancel", cx);
    });
    settle(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx), "取消之后对话框关掉");
    });
    assert!(
        state(&page, cx, |page, _| page.result_counts()).is_none(),
        "取消之后没有导入"
    );
    assert_eq!(employees(&service), 0, "取消不写入");

    // 再点一次并确认：后台写入，导入前自动备份
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.ask_apply(window, cx))
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("ok", cx);
    });
    settle(window, &page, cx);
    let result = state(&page, cx, |page, _| page.result_counts()).expect("导入完成");
    assert_eq!(result, (6, 0, 0));
    let backup = state(&page, cx, |page, _| page.result_backup()).expect("备份位置");
    assert!(Path::new(&backup).is_file(), "导入前自动备份：{backup}");
    assert_eq!(employees(&service), 6);

    // 完成后：可以去看操作日志；"再导入一个文件"回到第一步
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.go_audit_log(window, cx))
    });
    assert_eq!(
        cx.update(|cx| shell.read(cx).page()),
        Page::AuditLog,
        "经外壳跳到操作日志"
    );
    let _unused = cx.update_window(window, |_, _, cx| {
        page.update(cx, |page, cx| page.restart(cx));
        let page = page.read(cx);
        assert_eq!(page.step_no(), 0);
        assert!(page.sheet_names().is_empty(), "回到第一步，清掉上次的文件");
        assert!(page.result_counts().is_none());
    });
}

/// 有错误的行拦住最后一步；改完文件点"重新读"会接着重新校验。
#[gpui_kit::test]
fn errors_block_the_last_step_until_the_file_is_fixed(cx: &mut TestAppContext) {
    let (window, _shell, page, service) = open_import(cx);
    let file = workbook(true);
    walk_to_checking(window, &page, &file, cx);
    check(window, &page, cx);

    let (_, _, _, errors) =
        state(&page, cx, |page, _| page.preview_counts()).expect("校验之后有汇总");
    assert!(errors > 0, "身份证号校验位不对的行是错误");
    assert!(
        state(&page, cx, |page, _| {
            page.problem()
                .is_some_and(|problem| problem.contains("不能导入"))
        }),
        "页面上要说明有错误不能导入"
    );
    // 说明写在标题里（红色的"有 N 行有错误"），不再在表格上面另画一条提示条占高度；
    // 勾了"自动新增"时也没有"勾上自动新增"的那句提醒
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 那句红字（"有 N 行有错误，不能导入"）画在标题行里：它的底边不超出下面的选项行
        let notice = window.find("import-error-count").bounds();
        let options = window.find("import-check-options").bounds();
        assert!(
            notice.bottom() <= options.top(),
            "有错误的那句红字要写在标题行里，不另占一行：{notice:?} / {options:?}"
        );
        assert!(
            window.try_find("import-problem").is_none(),
            "有错误的行不再另画一条提示条"
        );
        assert!(
            window.try_find("import-add-missing-hint").is_none(),
            "已经勾了自动新增，就不必再提醒"
        );
    });
    assert_the_table_gets_the_height(window, false, cx);
    assert!(
        !state(&page, cx, |page, _| page.can_advance()),
        "有错误时「下一步」不能点"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.next(window, cx);
            assert_eq!(page.step_no(), 3, "留在校验这一步");
            page.ask_apply(window, cx);
        })
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx), "有错误时不该走到确认那一步");
    });

    // 只看有问题的行：行数变少，留下的每一行都带着错误或提醒
    let _unused = cx.update_window(window, |_, _, cx| {
        let before = page.read(cx).shown_rows();
        page.update(cx, |page, cx| page.set_only_problems(true, cx));
        let after = page.read(cx).shown_rows();
        assert!(
            after > 0 && after < before,
            "只列有问题的行：{before} → {after}"
        );
    });

    // 改正文件后重新读：已经做好的对应留着，并且接着重新校验
    hr_app::sample::write_roster_workbook(&file, false);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.reload_file(window, cx))
    });
    settle(window, &page, cx);
    let counts = state(&page, cx, |page, _| page.preview_counts()).expect("重新校验");
    assert_eq!(counts.3, 0, "改正之后没有错误");
    assert_eq!(counts.0, 6, "对应关系还在：仍是 6 个人");
    assert!(state(&page, cx, |page, _| page.can_advance()));
    assert_eq!(employees(&service), 0, "校验不写入");
}

/// 没勾"自动新增"就校验：空库里的部门、职务都不在，每一行都报错。这时表格上面只用一行
/// 提醒怎么办，表格照常拿得到高度；勾上以后这行提醒不再出现。
#[gpui_kit::test]
fn checking_without_add_missing_leaves_one_line_hint_above_the_table(cx: &mut TestAppContext) {
    let (window, _shell, page, _service) = open_import(cx);
    let file = workbook(false);
    walk_to_checking(window, &page, &file, cx);

    // 不勾"自动新增"，直接校验
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.check(window, cx))
    });
    settle(window, &page, cx);
    let (_, _, _, errors) =
        state(&page, cx, |page, _| page.preview_counts()).expect("校验之后有汇总");
    assert!(errors > 0, "库里没有的部门、职务不自动新增时是错误");
    assert!(
        state(&page, cx, |page, _| page.add_missing_hint().is_some()),
        "有错误、又没勾自动新增：要提醒怎么办"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("import-add-missing-hint").is_some(),
            "提醒要画出来"
        );
    });
    assert_the_table_gets_the_height(window, true, cx);

    // 错误里写的是名册里这一列的表头，不是校验里用的字段名（"department：…"）
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click(ElementId::from(("row", 0usize)), cx);
    });
    let detail = state(&page, cx, |page, _| page.selected_detail()).expect("选中了一行");
    assert!(
        detail.iter().any(|line| line.starts_with("错误 · 部门：")),
        "第一条错误是部门不在库里，写的是名册里的列名：{detail:?}"
    );
    assert!(
        !detail.join("\n").contains("department"),
        "不该露出校验里的字段名：{detail:?}"
    );

    // 勾上"自动新增"：不用再点按钮，马上按新的选项重新校验
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("import-add-missing", cx);
    });
    assert!(
        state(&page, cx, |page, _| page.busy()),
        "勾上就开始重新校验"
    );
    settle(window, &page, cx);
    let counts = state(&page, cx, |page, _| page.preview_counts()).expect("重新校验");
    assert_eq!(counts, (6, 0, 0, 0), "勾上自动新增后没有错误");
    assert!(
        state(&page, cx, |page, _| page.add_missing_hint().is_none()),
        "没有错误就不提醒"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("import-add-missing-hint").is_none(),
            "提醒不再画"
        );
    });

    // 下拉里换了"已经在库里的人怎么办"，同样马上重新校验：之后写入按的是下拉里当时的选项，
    // 留在屏幕上的旧结果和它对不上就危险了
    let _unused = cx.update_window(window, |_, window, cx| {
        let control = page.read(cx).existing_control().clone();
        control.update(cx, |state, cx| {
            state.set_selected_index(Some(IndexPath::new(2)), window, cx);
            cx.emit(SelectEvent::Confirm(None));
        });
    });
    assert!(
        state(&page, cx, |page, _| page.busy()),
        "换了下拉里的选项就开始重新校验"
    );
    settle(window, &page, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.preview_counts()),
        Some((6, 0, 0, 0)),
        "重新校验之后有新的结果"
    );
}

/// 两列对应到名册的同一列、或者没有对上"姓名"，都拦在第二步并说明怎么改。
#[gpui_kit::test]
fn duplicate_or_missing_name_mappings_are_caught_before_checking(cx: &mut TestAppContext) {
    let (window, _shell, page, service) = open_import(cx);
    let file = workbook(false);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.use_file(file, window, cx))
    });
    settle(window, &page, cx);
    advance(window, &page, cx);
    assert_eq!(state(&page, cx, |page, _| page.step_no()), 1);

    // 把"部门"这一列也对应到"姓名"：两列重复
    let department = column_of(&page, 0, "部门", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.set_mapping(0, department, Some("name"), window, cx);
            page.next(window, cx);
            assert_eq!(page.step_no(), 1, "有重复时留在第二步");
            assert!(
                page.problem()
                    .is_some_and(|problem| problem.contains("两列都对应到「姓名」")),
                "{:?}",
                page.problem()
            );
        })
    });

    // 改回"部门"，再把"姓名"这一列改成不导入：缺姓名
    let name_column = column_of(&page, 0, "姓名", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.set_mapping(0, department, Some("department"), window, cx);
            page.set_mapping(0, name_column, None, window, cx);
            assert_eq!(
                page.mapping_name(0, name_column, cx).as_deref(),
                Some("（不导入）")
            );
            page.next(window, cx);
            assert_eq!(page.step_no(), 1);
            assert!(
                page.problem()
                    .is_some_and(|problem| problem.contains("姓名")),
                "{:?}",
                page.problem()
            );
        })
    });

    // 对好之后能往下走；调整过的对应可以记住
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.set_mapping(0, name_column, Some("name"), window, cx);
            page.save_template(window, cx);
            page.next(window, cx);
            assert_eq!(page.step_no(), 2);
            assert!(page.problem().is_none(), "过了检查就不再显示问题");
        })
    });
    let saved = service
        .import_template(RosterKind::Active)
        .expect("读模板")
        .expect("对应关系已存成模板");
    assert!(
        saved
            .pairs
            .iter()
            .any(|(header, key)| header == "姓名" && key == "name"),
        "模板记下了姓名列的对应：{:?}",
        saved.pairs
    );
}

/// 选成"不导入"的工作表被跳过：只有选了名册的表进入校验和写入。
#[gpui_kit::test]
fn a_sheet_set_to_skip_is_left_out(cx: &mut TestAppContext) {
    let (window, _shell, page, service) = open_import(cx);
    let file = workbook(false);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.use_file(file, window, cx))
    });
    settle(window, &page, cx);

    // 三张名册都不导入：第一步就不让往下走
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            for ix in 0..3 {
                page.set_sheet_kind(ix, None, window, cx);
            }
            page.next(window, cx);
            assert_eq!(page.step_no(), 0, "一张表都没选时留在第一步");
            assert!(
                page.problem()
                    .is_some_and(|problem| problem.contains("至少")),
                "{:?}",
                page.problem()
            );
            // 只导入在职名册
            page.set_sheet_kind(0, Some(RosterKind::Active), window, cx);
            assert_eq!(page.sheet_kind(0, cx), Some(RosterKind::Active));
            page.next(window, cx);
            assert_eq!(page.step_no(), 1);
        })
    });
    assert!(
        state(&page, cx, |page, _| page.headers(1)).is_empty(),
        "不导入的表不做字段对应"
    );
    advance(window, &page, cx);
    advance(window, &page, cx);
    check(window, &page, cx);
    let counts = state(&page, cx, |page, _| page.preview_counts()).expect("校验");
    assert_eq!(counts, (3, 0, 0, 0), "只算在职名册的 3 个人");
    assert_eq!(state(&page, cx, |page, _| page.shown_rows()), 3);

    advance(window, &page, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.ask_apply(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("ok", cx);
    });
    settle(window, &page, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.result_counts()),
        Some((3, 0, 0))
    );
    assert_eq!(employees(&service), 3, "只写进了在职名册的人");
}
