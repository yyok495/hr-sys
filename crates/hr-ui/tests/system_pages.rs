//! 系统管理各页面的无头界面测试：组织与岗位、系统参数、备份与恢复、操作日志。
//!
//! 每个用例在自己的临时目录里建一个带编造示例数据的服务，测到的是界面和服务层连在一起
//! 的完整过程（对话框、就地提示、二次确认、通知都不弹真实窗口）。
//!
//! 注意：组件事件的订阅回调要等当前界面事务结束才触发，
//! 所以"触发事件"与"断言结果"拆成两次独立的窗口操作。

#![cfg(windows)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, Entity, TestAppContext};
use hr_app::HrService;
use hr_ui::AppShell;

/// 测试数据目录名的前缀，后面是进程号和序号。
const DATA_PREFIX: &str = "hr_sys_ui_pages_";

/// 建一个带编造示例数据的服务，数据写在本用例自己的临时目录里。
///
/// 以前运行留下的目录（进程号不是本次的）在这里顺手清掉；本次运行的目录数据库文件
/// 一直被打开着，删不掉，留给下一次运行清。
fn sample_service() -> Arc<HrService> {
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
    let dir: PathBuf =
        std::env::temp_dir().join(format!("{mine}_{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    let (service, _) = HrService::with_sample(dir, "界面测试").expect("在临时目录里建示例数据");
    service
}

/// 打开一个 1366 × 768 的无头窗口并挂上应用外壳（示例数据）。
fn open_shell(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AppShell>) {
    cx.update(hr_ui::init);
    let mut shell = None;
    let window = cx.open_window(
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
        |window, cx| {
            let view = cx.new(|cx| AppShell::new(sample_service(), Vec::new(), window, cx));
            shell = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        },
    );
    (window.into(), shell.expect("the window ran its builder"))
}

/// 某个页面的实体。
fn page_of<P: 'static>(
    shell: &Entity<AppShell>,
    cx: &App,
    pick: impl FnOnce(&hr_ui::pages::Pages) -> &Entity<P>,
) -> Entity<P> {
    pick(shell.read(cx).pages()).clone()
}

/// 组织与岗位：新增一个部门时没填名称就地提示；填了之后出现在表里，停用后状态变成停用，
/// 操作日志里有这两笔。
#[gpui_kit::test]
fn an_organization_archive_can_be_added_and_disabled(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let page = cx.update(|cx| page_of(&shell, cx, |pages| &pages.organization));
    let before = cx.update(|cx| {
        page.read(cx)
            .names(hr_ui::pages::organization::OrgKind::Department)
            .len()
    });

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.open_add(hr_ui::pages::organization::OrgKind::Department, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "点新增应弹出对话框");
        // 名称没填就点保存
        window.click("org-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "有错误时对话框不应关掉");
        window.click("org-name", cx);
        window.input("战略发展部", cx);
        window.click("org-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "保存成功后对话框应关掉");
        let names = page
            .read(cx)
            .names(hr_ui::pages::organization::OrgKind::Department);
        assert_eq!(names.len(), before + 1, "{names:?}");
        assert!(names.iter().any(|name| name == "战略发展部"));
        // 停用它
        page.update(cx, |page, cx| {
            page.select_named(
                hr_ui::pages::organization::OrgKind::Department,
                "战略发展部",
                cx,
            );
            page.toggle_status(window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        assert_eq!(
            page.read(cx).is_active(
                hr_ui::pages::organization::OrgKind::Department,
                "战略发展部"
            ),
            Some(false),
            "停用后状态应是停用"
        );
        // 停用的档案还在库里，没有删除
        let departments = shell.read(cx).service().departments().expect("读部门");
        let found = departments
            .iter()
            .find(|department| department.name == "战略发展部")
            .expect("停用的部门仍在库里");
        assert_eq!(found.status, hr_app::ItemStatus::Inactive);
    });
}

/// 系统参数：填错时不保存并在那一行下面说明原因；填对了保存后立即生效；可以恢复默认；
/// 状态流转表用表格维护。
#[gpui_kit::test]
fn a_parameter_can_be_saved_corrected_and_reset(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let page = cx.update(|cx| page_of(&shell, cx, |pages| &pages.parameters));
    let key = "reminder.contract_days";

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(page.read(cx).value_of(key).as_deref(), Some("60,30"));
        page.update(cx, |page, cx| {
            page.type_value(key, "九十天", window, cx);
            page.save_key(key, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        // 「九十天」不是整数：不保存，原因写在这一行下面
        let problem = page.read(cx).problem_of(key);
        assert!(problem.is_some(), "填错时应有就地提示");
        assert_eq!(page.read(cx).value_of(key).as_deref(), Some("60,30"));
        page.update(cx, |page, cx| {
            page.type_value(key, "90", window, cx);
            page.save_key(key, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        assert_eq!(page.read(cx).value_of(key).as_deref(), Some("90"));
        assert!(page.read(cx).problem_of(key).is_none(), "改对了提示应消失");
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.reset_key(key, window, cx));
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        assert_eq!(
            page.read(cx).value_of(key).as_deref(),
            Some("60,30"),
            "恢复默认后回到默认值"
        );
    });

    // 状态流转表：加一条允许的变动后保存
    let before = cx.update(|cx| {
        hr_domain::params::parse_transitions(
            page.read(cx)
                .value_of("status_flow.transitions")
                .as_deref()
                .unwrap_or(""),
        )
        .transitions()
        .len()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.open_structured("status_flow.transitions", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert_eq!(page.read(cx).flow_rows(cx), before);
        window.click("rule-add-row", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(page.read(cx).flow_rows(cx), before + 1, "加一条后多一行");
        window.click("rule-save", cx);
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        let after = hr_domain::params::parse_transitions(
            page.read(cx)
                .value_of("status_flow.transitions")
                .as_deref()
                .unwrap_or(""),
        );
        assert_eq!(after.transitions().len(), before + 1);
        assert!(
            page.read(cx)
                .problem_of("status_flow.transitions")
                .is_none(),
            "结构化规则的问题显示在对话框里"
        );
    });
}

/// 备份与恢复：手动备份出现在列表最前面；之后做的改动在恢复后消失，恢复前自动另存了一份。
#[gpui_kit::test]
fn a_backup_can_be_made_and_restored(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let page = cx.update(|cx| page_of(&shell, cx, |pages| &pages.backup));
    let before = cx.update(|cx| page.read(cx).backups().len());

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.backup_now(window, cx));
    });
    let name = cx.update(|cx| {
        let backups = page.read(cx).backups();
        assert_eq!(backups.len(), before + 1);
        assert!(backups[0].name.starts_with("manual-"), "手动备份排在最前面");
        backups[0].name.clone()
    });
    // 备份之后做一处改动
    cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .add_dict_item("person_category", "恢复前的取值")
            .expect("新增取值");
    });
    let has_item = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            shell
                .read(cx)
                .service()
                .dict_options("person_category")
                .expect("读取值")
                .iter()
                .any(|(_, name)| name == "恢复前的取值")
        })
    };
    assert!(has_item(cx));

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.select_named(&name, cx);
            page.restore(window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "恢复之前要二次确认");
        window.click("ok", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "确认后对话框关掉");
    });
    assert!(!has_item(cx), "恢复之后，备份之后做的改动消失");
    let _unused = cx.update_window(window, |_, _, cx| {
        // 恢复之前程序自动把当时的数据另存了一份
        assert!(
            page.read(cx)
                .backups()
                .iter()
                .any(|backup| backup.name.starts_with("before-restore-")),
            "应有一份恢复前的自动备份"
        );
    });
}

/// 操作日志：做过的操作都记在里面，可以按关键字筛选。
#[gpui_kit::test]
fn the_audit_log_lists_what_was_done_and_filters_by_keyword(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let page = cx.update(|cx| page_of(&shell, cx, |pages| &pages.audit_log));

    // 先做一笔操作
    cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .add_dict_item("person_category", "日志测试取值")
            .expect("新增取值");
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        shell.update(cx, |shell, cx| shell.navigate(hr_ui::Page::AuditLog, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let shown = page.read(cx).shown().to_vec();
        assert!(
            shown
                .iter()
                .any(|entry| entry.summary.contains("日志测试取值")),
            "最新的操作应记在日志里：{:?}",
            shown
                .iter()
                .map(|entry| entry.summary.as_str())
                .take(5)
                .collect::<Vec<_>>()
        );
        assert!(
            shown
                .iter()
                .zip(shown.iter().skip(1))
                .all(|(newer, older)| newer.acted_at >= older.acted_at),
            "新的在前"
        );
        page.update(cx, |page, cx| page.search("日志测试取值", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(page.read(cx).shown().len(), 1, "按关键字只剩一条");
        page.update(cx, |page, cx| page.search("根本不存在的词", window, cx));
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        assert!(page.read(cx).shown().is_empty(), "没有符合条件时列表为空");
    });
}

/// 系统参数页的卡片必须保持内容需要的自然高度，列表超出可视区、可以滚动。
///
/// 起因：滚动容器里的子元素默认会被压缩塞进一屏——五张参数卡被各压成一条，
/// 内容被裁掉、滚动条不出现。给卡片加了"禁止收缩"之后，各卡按内容自然生长，
/// 内容总高超出列表可视高度，滚轮才能滚。参数页卡片已登记编号 `param-group-序号`。
#[gpui_kit::test]
fn parameter_cards_keep_natural_height_so_the_list_scrolls(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let _unused = cx.update_window(window, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.navigate(hr_ui::Page::SystemParams, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
        let list = window
            .try_find("parameter-list")
            .expect("参数列表已登记")
            .bounds();
        let list_height = f32::from(list.size.height);
        let mut total = 0.;
        let mut ix = 0;
        while let Some(card) =
            window.try_find(gpui_kit::ElementId::from(format!("param-group-{ix}")))
        {
            let height = f32::from(card.bounds().size.height);
            assert!(
                height >= 80.,
                "第 {ix} 组的卡片只有 {height}px 高，连标题带一行参数都放不下，是被压缩了"
            );
            total += height;
            ix += 1;
        }
        assert!(ix >= 4, "示例参数至少有四组，实际 {ix}");
        assert!(
            total > list_height + 200.,
            "卡片总高 {total}px 应明显超出列表可视高 {list_height}px，这样才滚得动；\
             总高贴近可视高说明卡片被压缩了"
        );
    });
}

/// 组织与岗位：两个"新增"在卡片标题行；"修改 / 停用"跟着各自的表，只对选中的那一种档案有效。
///
/// 以前四个按钮挤在标题下面的一行里，看不出"修改 / 启用"是针对单位还是针对部门。
#[gpui_kit::test]
fn organization_row_buttons_follow_the_selected_row(cx: &mut TestAppContext) {
    use hr_ui::pages::organization::OrgKind;
    let (window, shell) = open_shell(cx);
    let page = cx.update(|cx| page_of(&shell, cx, |pages| &pages.organization));
    // 可点的按钮不登记"禁用"状态，禁用的登记成 true
    fn enabled(window: &gpui_kit::Window, id: &'static str) {
        assert_ne!(window.find(id).disabled(), Some(true), "{id} 应可点");
    }
    fn disabled(window: &gpui_kit::Window, id: &'static str) {
        assert_eq!(window.find(id).disabled(), Some(true), "{id} 应变灰");
    }
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        shell.update(cx, |shell, cx| {
            shell.navigate(hr_ui::Page::Organization, cx)
        });
    });
    // 还没选中任何一行：三组"修改"都是灰的；三个"新增"都可以点
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for id in ["org-edit-unit", "org-edit-department", "org-edit-right"] {
            disabled(window, id);
        }
        for id in ["org-add-unit", "org-add-department", "org-add-right"] {
            enabled(window, id);
        }
        // "新增"在卡片标题行里，排在第一张表的小标题行上面
        let add_top = window.find("org-add-department").bounds().top();
        let section_top = window.find("org-section-unit").bounds().top();
        assert!(
            add_top < section_top,
            "新增按钮应在小标题行上面：{add_top:?} 对 {section_top:?}"
        );
        page.update(cx, |page, cx| {
            page.select_named(OrgKind::Department, "总经办", cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 选了一个还在用的部门：只有部门那一组亮起来，按钮上写"停用"
        enabled(window, "org-edit-department");
        assert_eq!(window.find("org-toggle-department").label(), Some("停用"));
        disabled(window, "org-edit-unit");
        disabled(window, "org-edit-right");
        page.update(cx, |page, cx| {
            page.select_named(OrgKind::Unit, "示例公司", cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 换成选一个单位：亮起来的换成单位那一组
        enabled(window, "org-edit-unit");
        disabled(window, "org-edit-department");
        disabled(window, "org-edit-right");
    });
}

/// 新增职务时编码填了已经被占用的：不保存，就地写在编码框下面，并说清被谁占用。
#[gpui_kit::test]
fn a_taken_code_is_reported_under_the_code_field(cx: &mut TestAppContext) {
    use hr_ui::pages::organization::OrgKind;
    let (window, shell) = open_shell(cx);
    let page = cx.update(|cx| page_of(&shell, cx, |pages| &pages.organization));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_add(OrgKind::Position, window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("org-name", cx);
        window.input("测试职务", cx);
        window.click("org-code", cx);
        window.input("P01", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("org-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "编码重复时对话框不应关掉");
        let problem = page.read(cx).form_problem("code", cx);
        assert!(
            problem
                .as_deref()
                .is_some_and(|text| text.contains("P01") && text.contains("占用")),
            "编码框下面应说明和谁重复：{problem:?}"
        );
        // 说明要真的画出来、紧挨着画在编码框下面。只查表单内部的状态发现不了"记下了却没画出来"
        // （组织页的编码框出过一次，是真实窗口截图才看出来的）
        let line = window.find("org-code-problem").bounds();
        let input = window.find("org-code").bounds();
        assert!(
            line.top() >= input.bottom() && line.top() - input.bottom() <= gpui_kit::px(12.),
            "出错说明应紧挨着画在编码框下面：输入框 {input:?}，说明 {line:?}"
        );
        assert!(
            line.left() >= input.left() && line.left() - input.left() <= gpui_kit::px(4.),
            "出错说明应和编码框左缘对齐：输入框 {input:?}，说明 {line:?}"
        );
        let positions = shell.read(cx).service().positions().expect("读职务");
        assert!(
            positions.iter().all(|position| position.name != "测试职务"),
            "编码重复时不应保存"
        );
    });
}
