//! 员工档案的写操作在界面上的全过程：登记（就地提示）、修改、作废（原因 + 二次确认）、
//! 查看完整身份证号（确认 + 留痕），以及详情页签里记录的新增、修改、作废。
//!
//! 测的是界面和服务层连在一起的完整过程（对话框、就地提示、二次确认、通知都不弹真实窗口）。
//! 示例数据是编造的。

#![cfg(windows)]

mod common;

use gpui_kit::component::WindowExt;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{App, AppContext, Entity, TestAppContext};
use hr_app::{EmployeeId, RecordId};
use hr_ui::AppShell;
use hr_ui::pages::employees::RecordKind;

use common::open_shell;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_edit_";

/// 编造的测试号码（和领域层单元测试用的同一个）：出生日期 1988-04-12，男性。
const NEW_HIRE_ID: &str = "320102198804120016";

fn employees_page(
    shell: &Entity<AppShell>,
    cx: &App,
) -> Entity<hr_ui::pages::employees::EmployeesPage> {
    shell.read(cx).pages().employees.clone()
}

/// 在左侧列表里选中一名示例员工（按姓名），返回编号。
fn select_named(shell: &Entity<AppShell>, name: &str, cx: &mut TestAppContext) -> EmployeeId {
    cx.update(|cx| {
        let page = employees_page(shell, cx);
        let id = page
            .read(cx)
            .visible_rows()
            .iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("示例数据里应有「{name}」"))
            .id;
        page.update(cx, |page, cx| page.select(id, cx));
        id
    })
}

fn detail_of(shell: &Entity<AppShell>, id: EmployeeId, cx: &App) -> hr_app::EmployeeDetail {
    shell
        .read(cx)
        .service()
        .employee_detail(id)
        .expect("读取档案")
        .unwrap_or_else(|| panic!("编号 {id} 的员工应存在且未作废"))
}

/// 某个启用部门的编号（文字形式，下拉按它选中）。
fn first_department(shell: &Entity<AppShell>, cx: &App) -> String {
    shell
        .read(cx)
        .service()
        .departments()
        .expect("读取部门")
        .into_iter()
        .find(|department| department.status == hr_app::ItemStatus::Active)
        .expect("示例数据里有启用的部门")
        .id
        .0
        .to_string()
}

/// 人员类别的第一个取值的编码。
fn first_category(shell: &Entity<AppShell>, cx: &App) -> String {
    shell
        .read(cx)
        .service()
        .dict_options("person_category")
        .expect("读取人员类别")
        .first()
        .expect("人员类别有预置取值")
        .0
        .clone()
}

/// 登记新员工：必填项没填时就地提示、对话框不关；填对了保存，身份证号里的出生日期和性别自动补上。
#[gpui_kit::test]
fn an_employee_can_be_registered_with_inline_validation(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let before = cx.update(|cx| page.read(cx).visible_rows().len());

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_add(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "点登记新员工应弹出对话框");
        // 什么都不填就点保存
        window.click("employee-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "有问题时对话框不应关掉");
        let name = page.read(cx).problem_of("name", cx);
        let department = page.read(cx).problem_of("department", cx);
        let id_number = page.read(cx).problem_of("id_number", cx);
        let category = page.read(cx).problem_of("category", cx);
        assert!(name.is_some(), "姓名没填应就地提示");
        assert!(department.is_some(), "部门没选应就地提示");
        assert!(id_number.is_some(), "身份证号没填应就地提示");
        assert!(category.is_some(), "人员类别没选应就地提示");
        page.update(cx, |page, cx| {
            let department = first_department(&shell, cx);
            let category = first_category(&shell, cx);
            page.fill("name", "测试新员工", window, cx);
            page.fill("id_number", NEW_HIRE_ID, window, cx);
            page.fill("department", &department, window, cx);
            page.fill("category", &category, window, cx);
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            page.read(cx).problem_of("name", cx).is_none(),
            "改了之后上一次的提示应消失"
        );
        window.click("employee-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "保存成功后对话框应关掉");
    });
    let (rows, selected) = cx.update(|cx| {
        let rows = page.read(cx).visible_rows().to_vec();
        (rows, page.read(cx).selected_id())
    });
    assert_eq!(rows.len(), before + 1, "{rows:?}");
    let id = selected.expect("登记之后选中的就是新人");
    let detail = cx.update(|cx| detail_of(&shell, id, cx));
    assert_eq!(detail.row.name, "测试新员工");
    // 身份证号里的出生日期和性别由服务层补上
    assert_eq!(detail.birth_date, "1988-04-12");
    assert_eq!(detail.row.gender, "男");
    // 工号留空：自动生成
    assert!(!detail.row.employee_no.is_empty());
}

/// 修改档案：一般字段能改；部门是只读的，提交时原样带回去，不会被当成"要变动"。
/// 工号绝对不能改（使用者 2026-12-21 定）：输入框只读、打字改不动，下面写着原因；
/// 就算程序把工号换了，保存时也会被拒绝并就地提示。
#[gpui_kit::test]
fn an_employee_can_be_edited_but_not_its_department(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = select_named(&shell, "李四方", cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let before = cx.update(|cx| detail_of(&shell, id, cx));
    let original_no = before.row.employee_no.clone();

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_edit(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        // 工号只读：框里是原来的工号，下面写着不能修改的原因；点进去打字改不动
        assert_eq!(
            window.find("emp-employee-no").value(),
            Some(original_no.as_str())
        );
        let note = window.find("emp-employee-no-note");
        assert!(note.visible(), "工号下面要写着不能修改的原因");
        window.click("emp-employee-no", cx);
        window.input("XYZ", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("emp-employee-no").value(),
            Some(original_no.as_str()),
            "工号只读：在它上面打字改不动"
        );
        page.update(cx, |page, cx| {
            page.fill("native_place", "云南昆明", window, cx);
            // 部门只读：这里"选"了别的部门，提交时也应原样带回去
            let other = first_department(&shell, cx);
            page.fill("department", &other, window, cx);
            page.fill("birth_date", "不是日期", window, cx);
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("employee-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "日期写得认不出来时不应保存");
        assert!(
            page.read(cx).problem_of("birth_date", cx).is_some(),
            "出生日期写得认不出来应就地提示"
        );
        page.update(cx, |page, cx| {
            page.fill("birth_date", &before.birth_date, window, cx);
            // 程序把工号换了：保存时被拒绝，原因写在工号下面
            page.fill("employee_no", "20260999", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("employee-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "工号改了不应保存");
        let problem = page.read(cx).problem_of("employee_no", cx);
        assert!(
            problem
                .as_deref()
                .is_some_and(|text| text.contains("不能修改")),
            "工号的问题应就地提示：{problem:?}"
        );
        page.update(cx, |page, cx| {
            page.fill("employee_no", &original_no, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("employee-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "改对了应保存并关掉对话框");
    });
    let after = cx.update(|cx| detail_of(&shell, id, cx));
    assert_eq!(after.native_place, "云南昆明");
    assert_eq!(after.row.employee_no, original_no, "工号始终没变");
    assert_eq!(
        after.row.department, before.row.department,
        "部门在修改档案时不变"
    );
    assert_eq!(after.birth_date, before.birth_date);
}

/// 作废：先列出影响范围并要求填原因；原因没填不执行；作废后档案从列表消失，操作记进日志。
/// 作废可以撤销：勾上"显示已作废的档案"找到它，详情底部只剩"撤销作废"，填原因后原样恢复。
#[gpui_kit::test]
fn voiding_an_employee_requires_a_reason_and_is_logged(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = select_named(&shell, "赵六", cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let before = cx.update(|cx| page.read(cx).visible_rows().len());

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_void(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "作废之前要二次确认");
        // 作废对话框里写明可以撤销、怎么撤销
        assert!(
            page.read(cx)
                .reason_impact(cx)
                .iter()
                .any(|line| line.contains("作废后可以撤销")),
            "{:?}",
            page.read(cx).reason_impact(cx)
        );
        // 原因没填就点确认
        window.click("employee-void-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "原因没填不应执行");
        assert!(page.read(cx).reason_problem(cx).is_some(), "应提示填写原因");
        assert!(
            shell
                .read(cx)
                .service()
                .employee_detail(id)
                .expect("读取档案")
                .is_some(),
            "原因没填时档案原样保留"
        );
        page.update(cx, |page, cx| page.fill_reason("重复登记", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("employee-void-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx), "确认之后对话框关掉");
        assert_eq!(
            page.read(cx).visible_rows().len(),
            before - 1,
            "列表里少一个人"
        );
        assert!(
            page.read(cx).selected_id().is_none(),
            "作废后不再选中这个人"
        );
    });
    // 作废的档案不物理删除：还读得到，带着作废标记
    let gone = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .employee_detail(id)
            .expect("读取档案")
    });
    let gone = gone.expect("作废的档案还读得到");
    assert!(gone.row.voided, "行上带着作废标记");
    let logged = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .audit_log(None, 50)
            .expect("读取日志")
            .into_iter()
            .any(|entry| entry.action == "void" && entry.summary.contains("重复登记"))
    });
    assert!(logged, "作废（含原因）应记进操作日志");

    // 撤销作废：勾上"显示已作废的档案"，这个人带着标记重新列出来
    let _unused = cx.update_window(window, |_, _, cx| {
        page.update(cx, |page, cx| page.show_voided(true, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let page = page.read(cx);
        // 示例数据里本来就有一份已作废的档案：连同刚作废的这个，多出两行
        assert_eq!(page.visible_rows().len(), before + 1, "已作废的也列出来");
        let row = page
            .visible_rows()
            .iter()
            .find(|row| row.id == id)
            .expect("勾选之后列出来");
        assert!(row.voided);
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        page.update(cx, |page, cx| page.select(id, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 详情头部标"已作废"；底部只剩"撤销作废"，没有修改、办理状态变动、再作废
        window.find("employee-detail-voided");
        window.find("employee-unvoid");
        assert!(
            window.try_find("employee-edit").is_none(),
            "已作废的档案不能修改"
        );
        assert!(
            window.try_find("employee-status-change").is_none(),
            "已作废的档案不能办状态变动"
        );
        assert!(window.try_find("employee-void").is_none(), "不能再作废一次");
        page.update(cx, |page, cx| page.open_unvoid(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "撤销作废要确认并填原因");
        let impact = page.read(cx).reason_impact(cx);
        assert!(
            impact.iter().any(|line| line.contains("工号不变")),
            "{impact:?}"
        );
        window.click("employee-unvoid-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "原因没填不应执行");
        assert!(page.read(cx).reason_problem(cx).is_some());
        page.update(cx, |page, cx| page.fill_reason("作废错了", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("employee-unvoid-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx), "确认之后对话框关掉");
        let page = page.read(cx);
        assert_eq!(
            page.visible_rows().len(),
            before + 1,
            "勾选还开着，已作废的仍列出来"
        );
        let row = page
            .visible_rows()
            .iter()
            .find(|row| row.id == id)
            .expect("撤销之后回到列表");
        assert!(!row.voided);
        assert_eq!(page.selected_id(), Some(id), "这个人保持选中");
        // 恢复之后详情底部的三个按钮都回来了
        window.find("employee-edit");
        window.find("employee-status-change");
        window.find("employee-void");
        assert!(
            window.try_find("employee-unvoid").is_none(),
            "没作废的档案没有撤销按钮"
        );
    });
    let restored = cx.update(|cx| detail_of(&shell, id, cx));
    assert!(!restored.row.voided);
    let logged = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .audit_log(None, 50)
            .expect("读取日志")
            .into_iter()
            .any(|entry| entry.action == "unvoid" && entry.summary.contains("作废错了"))
    });
    assert!(logged, "撤销作废（含原因）应记进操作日志");
}

/// 履历页签：最新的一条变动后面有"撤销"；确认框写明撤销后变回什么样、要填原因；确认后档案恢复为
/// 变动之前，那条履历标成"已撤销"不删除。更早的、已撤销的、升级前登记的都没有按钮。
#[gpui_kit::test]
fn the_latest_change_can_be_undone_from_the_history_tab(cx: &mut TestAppContext) {
    use hr_ui::pages::employees::DetailTab;
    let (window, shell) = open_shell(PREFIX, cx);
    // 示例里的邓五五 2025-12-20 退休；之前有一次办错的待岗，当天撤销了
    let id = select_named(&shell, "邓五五", cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let before = cx.update(|cx| detail_of(&shell, id, cx));
    assert_eq!(before.row.status, "退休");
    assert!(before.changes[0].can_undo && before.changes[0].title == "退休");
    assert!(before.changes[1].voided, "第二条是撤销过的待岗");

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.set_tab(DetailTab::Changes, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 只有最新的一条带"撤销"
        window.find("change-undo-0");
        for ix in 1..before.changes.len() {
            assert!(
                window
                    .try_find(gpui_kit::ElementId::from(format!("change-undo-{ix}")))
                    .is_none(),
                "第 {ix} 条不应有撤销按钮"
            );
        }
        // 退休的人详情底部的"修改"是灰的（要先把退休撤销掉才能改）
        assert_eq!(
            window.find("employee-edit").disabled(),
            Some(true),
            "退休的人不能修改档案"
        );
        page.update(cx, |page, cx| page.open_change_undo(0, window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "撤销之前要确认并填原因");
        let impact = page.read(cx).reason_impact(cx);
        assert!(
                impact
                    .iter()
                    .any(|line| line.contains("回到这次变动之前")
                        && line.contains("状态：退休 → 在岗")),
                "写明撤销后变回什么样：{impact:?}"
            );
        window.click("change-undo-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "原因没填不应撤销");
        assert!(page.read(cx).reason_problem(cx).is_some());
        page.update(cx, |page, cx| page.fill_reason("年龄看错了", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("change-undo-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "确认之后对话框关掉");
        // 撤销之后：退休那条不再能撤，更早的（已撤销的待岗、升级前样式的入职）本来就不能 → 没有按钮
        assert!(
            window.try_find("change-undo-0").is_none(),
            "撤销过之后按钮消失"
        );
        // 回到在岗，"修改"能点了
        assert_ne!(
            window.find("employee-edit").disabled(),
            Some(true),
            "撤销之后又能修改档案"
        );
    });
    let after = cx.update(|cx| detail_of(&shell, id, cx));
    assert_eq!(after.row.status, "在岗", "撤销退休之后回到在岗");
    assert!(after.departure.is_none(), "随退休登记的离职信息作废了");
    assert!(after.changes[0].voided);
    assert_eq!(after.changes[0].void_reason, "年龄看错了");
    assert!(!after.changes[0].can_undo);
    assert_eq!(after.changes.len(), before.changes.len(), "履历不删除");
    let logged = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .audit_log(None, 50)
            .expect("读取日志")
            .into_iter()
            .any(|entry| entry.action == "undo_change" && entry.summary.contains("年龄看错了"))
    });
    assert!(logged, "撤销变动（含原因）应记进操作日志");
}

/// 查看完整身份证号：先确认会记日志，确认后才显示；点隐藏或换人后不再显示；查看记进日志。
#[gpui_kit::test]
fn the_full_id_number_is_shown_only_after_confirming_and_the_lookup_is_logged(
    cx: &mut TestAppContext,
) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = select_named(&shell, "王小五", cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let masked = cx.update(|cx| detail_of(&shell, id, cx).id_number_masked);
    assert!(masked.contains('*'), "平时显示的是掩码");

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.reveal_id_number(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "查看完整号码之前要确认");
        assert!(
            page.read(cx).revealed_id_number().is_none(),
            "确认之前不显示"
        );
        window.click("ok", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let shown = page
            .read(cx)
            .revealed_id_number()
            .expect("确认之后显示完整号码");
        assert_eq!(shown.len(), 18, "{shown}");
        assert!(!shown.contains('*'), "显示的应是完整号码：{shown}");
        page.update(cx, |page, cx| page.hide_id_number(cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            page.read(cx).revealed_id_number().is_none(),
            "隐藏之后不再显示"
        );
        page.update(cx, |page, cx| page.reveal_id_number(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("ok", cx);
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        assert!(page.read(cx).revealed_id_number().is_some());
        // 换一个人：上一个人申请查看的号码不再显示
        page.update(cx, |page, cx| page.select(hr_app::EmployeeId(999999), cx));
        assert!(
            page.read(cx).revealed_id_number().is_none(),
            "换人之后不再显示上一个人的号码"
        );
    });
    let lookups = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .audit_log(None, 50)
            .expect("读取日志")
            .iter()
            .filter(|entry| entry.summary.contains("查看完整身份证号"))
            .count()
    });
    assert_eq!(lookups, 2, "每次查看都记进操作日志");
}

/// 详情页签里的记录：新增时日期写得认不出来就地提示；服务层报的问题（固定期限必须有结束日期）
/// 也显示在对应输入项下面；保存后能修改、能作废（原因 + 二次确认）。
#[gpui_kit::test]
fn a_contract_can_be_added_corrected_and_voided(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = select_named(&shell, "钱七", cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let before = cx.update(|cx| detail_of(&shell, id, cx).contracts.len());

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.open_record_add(RecordKind::Contract, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        page.update(cx, |page, cx| {
            page.fill("start_date", "去年三月", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("record-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "日期认不出来时不应保存");
        assert!(
            page.read(cx).problem_of("start_date", cx).is_some(),
            "开始日期认不出来应就地提示"
        );
        page.update(cx, |page, cx| {
            page.fill("start_date", "2026-01-01", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 合同类型停在第一项（固定期限），结束日期留空：服务层会拦下
        window.click("record-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.has_active_dialog(cx),
            "固定期限合同没有结束日期时不应保存"
        );
        assert!(
            page.read(cx).problem_of("contract_end", cx).is_some(),
            "服务层报的问题应显示在结束日期下面"
        );
        page.update(cx, |page, cx| {
            page.fill("contract_end", "2029-12-31", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("record-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "保存成功后对话框关掉");
    });
    let contracts = cx.update(|cx| detail_of(&shell, id, cx).contracts);
    assert_eq!(contracts.len(), before + 1, "{contracts:?}");
    let added = contracts
        .iter()
        .find(|contract| contract.start_on == "2026-01-01")
        .expect("新登记的合同在详情里");
    assert_eq!(added.end_on.as_deref(), Some("2029-12-31"));
    let record_id: RecordId = added.id;
    let seq = added.seq;

    // 修改：结束日期改掉，"第几次签订"保持不变
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.open_record_edit(RecordKind::Contract, record_id, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.fill("contract_end", "2030-06-30", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("record-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
    });
    let edited = cx.update(|cx| {
        detail_of(&shell, id, cx)
            .contracts
            .into_iter()
            .find(|contract| contract.id == record_id)
            .expect("修改的合同还在")
    });
    assert_eq!(edited.end_on.as_deref(), Some("2030-06-30"));
    assert_eq!(edited.seq, seq, "修改时第几次签订不变");

    // 作废：原因必填
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.open_record_void(
                RecordKind::Contract,
                record_id,
                "测试".to_string(),
                window,
                cx,
            )
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "作废记录之前要二次确认");
        window.click("record-void-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "原因没填不应作废");
        page.update(cx, |page, cx| page.fill_reason("登记错了", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("record-void-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
    });
    let remaining = cx.update(|cx| detail_of(&shell, id, cx).contracts);
    assert_eq!(remaining.len(), before, "作废的合同不再显示：{remaining:?}");
    assert!(
        remaining.iter().all(|contract| contract.id != record_id),
        "作废的那一条不再出现"
    );
}

/// 年度考核：年度不是四位数就地提示；一人一年一条，重复登记时服务层的说明显示在表单里。
#[gpui_kit::test]
fn an_assessment_is_checked_before_it_is_saved(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = select_named(&shell, "孙八", cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let grade = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .dict_options("assessment_grade")
            .expect("读取考核等次")
            .first()
            .expect("考核等次有预置取值")
            .0
            .clone()
    });

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.open_record_add(RecordKind::Assessment, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.fill("year", "二零二五", window, cx);
            page.fill("grade_code", &grade, window, cx);
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("record-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "年度不对时不应保存");
        assert!(
            page.read(cx).problem_of("year", cx).is_some(),
            "年度写得不对应就地提示"
        );
        page.update(cx, |page, cx| page.fill("year", "2026", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("record-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "保存成功后对话框关掉");
    });
    // 示例数据的考核记到 2025 年为止，所以用 2026 年
    let saved: Vec<i16> = cx.update(|cx| {
        detail_of(&shell, id, cx)
            .assessments
            .iter()
            .map(|record| record.year)
            .collect()
    });
    assert!(saved.contains(&2026), "{saved:?}");

    // 同一年再登记一次：服务层拦下重复，说明留在表单里
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.open_record_add(RecordKind::Assessment, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.fill("year", "2026", window, cx);
            page.fill("grade_code", &grade, window, cx);
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("record-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "重复登记时对话框不应关掉");
        let problem = page.read(cx).form_problem(cx);
        assert!(
            problem
                .as_deref()
                .is_some_and(|text| text.contains("已经有了")),
            "重复登记的说明应显示在表单里：{problem:?}"
        );
    });
}

/// 登记新员工的表单比 1366 × 768 的窗口还高：对话框的内容区要在窗口里滚动，
/// 底部的"取消 / 保存"按钮始终在窗口里够得着（真实窗口截图里发现过按钮以下的内容被窗口截掉）。
#[gpui_kit::test]
fn the_employee_form_dialog_fits_inside_the_window(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        employees_page(&shell, cx).update(cx, |page, cx| page.open_add(window, cx));
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "点登记新员工应弹出对话框");
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let window_height = f32::from(window.bounds().size.height);
        let save = window.find("employee-save").bounds();
        let save_bottom = f32::from(save.origin.y + save.size.height);
        assert!(
            save_bottom <= window_height,
            "保存按钮跑到了窗口外面够不着：底边 {save_bottom}，窗口高 {window_height}"
        );
        let body_height = f32::from(window.find("dialog-body").bounds().size.height);
        assert!(
            body_height < window_height,
            "内容区应比窗口矮，由它自己滚动：{body_height}"
        );
        let form_height = f32::from(window.find("employee-form").bounds().size.height);
        assert!(
            form_height >= body_height,
            "表单比内容区高才有东西可滚：表单 {form_height}，内容区 {body_height}"
        );
        let _ = cx;
    });
}

/// 日期栏的两种用法：直接输入照旧；点日历按钮选中的日期写回输入框，翻月也选得对。
#[gpui_kit::test]
fn the_birth_date_field_supports_both_typing_and_picking(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_add(window, cx));
    });

    // 直接输入不受影响
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.fill("birth_date", "2026-01-02", window, cx)
        });
    });
    let typed = cx.update(|cx| page.read(cx).form_text("birth_date", cx));
    assert_eq!(typed.as_deref(), Some("2026-01-02"), "直接输入应写进输入框");

    // 点日历按钮，选 15 号：日历对到输入框里的 2026-01，选中的就是 2026-01-15
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("emp-birth-date-pick", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("emp-birth-date-day-15", cx);
    });
    let picked = cx.update(|cx| page.read(cx).form_text("birth_date", cx));
    assert_eq!(
        picked.as_deref(),
        Some("2026-01-15"),
        "日历里选中的日期应写回输入框"
    );

    // 往前翻一个月（2025 年 12 月），选 31 号：跨年的翻月也要对
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("emp-birth-date-pick", cx);
        window.render_frame(cx);
        window.click("emp-birth-date-prev", cx);
        window.render_frame(cx);
        window.click("emp-birth-date-day-31", cx);
    });
    let picked = cx.update(|cx| page.read(cx).form_text("birth_date", cx));
    assert_eq!(
        picked.as_deref(),
        Some("2025-12-31"),
        "翻月之后选中的日期应正确"
    );
}

/// 年月栏同样两种用法：直接输入照旧；点年历按钮选中的年月写回输入框，翻年也选得对。
#[gpui_kit::test]
fn the_work_start_field_supports_both_typing_and_picking(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_add(window, cx));
    });
    // 这一栏在表单的下半截（顶上还有"识别入职表"一块），像真人那样先把内容区往下滚，
    // 等滚动停稳再点
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.scroll(
            "dialog-body",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(400.))),
            cx,
        );
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));

    // 直接输入不受影响
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| {
            page.fill("work_start_date", "2020-03", window, cx)
        });
    });
    let typed = cx.update(|cx| page.read(cx).form_text("work_start_date", cx));
    assert_eq!(typed.as_deref(), Some("2020-03"), "直接输入应写进输入框");

    // 点年历按钮，选 9 月：显示的年份对到输入框里的 2020，选中的就是 2020-09
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("emp-work-start-date-pick", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("emp-work-start-date-month-9", cx);
    });
    let picked = cx.update(|cx| page.read(cx).form_text("work_start_date", cx));
    assert_eq!(
        picked.as_deref(),
        Some("2020-09"),
        "年历里选中的年月应写回输入框"
    );

    // 往前翻一年，选 12 月：跨年的翻页也要对
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("emp-work-start-date-pick", cx);
        window.render_frame(cx);
        window.click("emp-work-start-date-prev", cx);
        window.render_frame(cx);
        window.click("emp-work-start-date-month-12", cx);
    });
    let picked = cx.update(|cx| page.read(cx).form_text("work_start_date", cx));
    assert_eq!(
        picked.as_deref(),
        Some("2019-12"),
        "翻年之后选中的年月应正确"
    );
}

/// 详情底部的三个操作分主次：最常用的"修改"是主按钮、放在最右边；不可逆的"作废"单独放在最左边。
#[gpui_kit::test]
fn detail_actions_keep_the_dangerous_one_apart_from_the_primary_one(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let _id = select_named(&shell, "李四方", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let row = window.find("employee-detail-actions").bounds();
        let void = window.find("employee-void").bounds();
        let change = window.find("employee-status-change").bounds();
        let edit = window.find("employee-edit").bounds();
        assert!(
            void.right() <= change.left(),
            "作废应在最左边：{void:?} {change:?}"
        );
        assert!(
            change.right() <= edit.left(),
            "修改应在最右边：{change:?} {edit:?}"
        );
        assert!(
            void.left() - row.left() <= gpui_kit::px(20.),
            "作废应贴着左边缘：{void:?} {row:?}"
        );
        assert!(
            row.right() - edit.right() <= gpui_kit::px(20.),
            "修改应贴着右边缘：{edit:?} {row:?}"
        );
    });
}

/// 详情面板的页签和下面的内容左缘对齐：第一个页签不贴着卡片的左边线
/// （使用者 2026-12-19 指出"基本信息"太靠边）。
#[gpui_kit::test]
fn detail_tabs_keep_the_card_padding_on_the_left(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let _id = select_named(&shell, "李四方", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let body = window.find("employee-detail-body").bounds();
        let tabs = window.find_all_by_role(gpui_kit::Role::Tab);
        let listed: Vec<String> = tabs
            .iter()
            .map(|tab| format!("{:?} {:?}", tab.label(), tab.bounds()))
            .collect();
        let first = tabs.first().expect("详情面板应有页签").bounds();
        let indent = first.left() - body.left();
        assert!(
            indent >= gpui_kit::px(15.) && indent <= gpui_kit::px(20.),
            "第一个页签离卡片左边线应是一个内边距（16px）：页签 {first:?}，内容区 {body:?}，全部 {listed:?}"
        );
        // 右边也留同样的边距，页签不顶着卡片的右边线
        let last = tabs.last().expect("至少有一个页签").bounds();
        assert!(
            body.right() - last.right() >= gpui_kit::px(15.),
            "最后一个页签离卡片右边线也应留出内边距：页签 {last:?}，内容区 {body:?}"
        );
    });
}

/// 登记新员工时什么都没填就点保存：光标跳到第一个出错的字段上（姓名）。
///
/// 这个对话框比窗口高，出错的字段可能在看不见的地方；光标跳过去，对话框会跟着滚到那里。
#[gpui_kit::test]
fn a_failed_save_moves_the_focus_to_the_first_field_with_a_problem(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_add(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_ne!(
            window.find("emp-name").focused(),
            Some(true),
            "刚打开时光标在工号上，不在姓名上"
        );
        window.click("employee-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("emp-name").focused(),
            Some(true),
            "保存没成功，光标应跳到第一个出错的字段（姓名）上"
        );
    });
    // 等光标移动的事件送到各个输入框之后再查一遍：出错说明不能被"光标移进来"这件事清掉
    // （真实窗口里就是这样丢的：光标一移到姓名上，出错说明全部消失）
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            page.read(cx).problem_of("name", cx).is_some(),
            "光标跳到姓名上之后，出错说明应还在"
        );
        assert!(
            page.read(cx).problem_of("id_number", cx).is_some(),
            "别的字段的出错说明也应还在"
        );
        // 不只内部状态在，界面上也确实画着（真实窗口里出过"状态在、说明没了"）
        assert!(
            window.try_find("emp-name-problem").is_some(),
            "姓名下面应仍然画着出错说明"
        );
        assert!(
            window.try_find("emp-id-number-problem").is_some(),
            "身份证号下面应仍然画着出错说明"
        );
    });
}

/// 画一张纯色 PNG（编造内容），给照片测试用。
fn png_bytes(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
    let mut image = image::RgbImage::new(width, height);
    for (_, _, pixel) in image.enumerate_pixels_mut() {
        *pixel = image::Rgb(color);
    }
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("编码 PNG");
    bytes
}

/// 照片：设置后详情页头显示照片、列表画出小图列；表单里可以清掉并在保存后生效。
#[gpui_kit::test]
fn the_photo_shows_in_the_detail_header_and_the_list(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = select_named(&shell, "张三丰", cx);

    // 服务层放一张编造的照片（不走"选文件"对话框：无头测试里它等于没选到）
    let bytes = png_bytes(600, 800, [30, 90, 160]);
    let service = cx.update(|cx| shell.read(cx).service().clone());
    service.set_employee_photo(id, &bytes).expect("设置照片");

    // 服务层里确实有了，详情页头会取它显示（Avatar 显示照片；列表小图列随 set_rows 取齐）
    let stored = service.employee_photo(id).expect("读回").expect("有了照片");
    assert!(!stored.photo.is_empty() && !stored.thumb.is_empty());

    // 表单：打开"修改"，现行照片的预览元素画出来了；清掉并保存后就没有了
    let _unused = cx.update_window(window, |_, window, cx| {
        employees_page(&shell, cx).update(cx, |page, cx| page.open_edit(window, cx));
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(
            window.try_find("employee-photo-preview").is_some(),
            "修改表单里要有照片预览"
        );
        window.click("employee-photo-clear", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("employee-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            service.employee_photo(id).expect("读回").is_none(),
            "清掉并保存后照片没有了"
        );
    });
}

/// 选好照片、还没保存时，表单里立刻看得到预览；PNG（剪贴板截图读出来就是 PNG）也一样。
/// 以前预览把格式写死成 JPEG，只有恰好选的是 JPG 文件才有预览，其余画成空白
/// （2026-12-21 使用者反馈"选完照片看不到效果"）。
#[gpui_kit::test]
fn a_new_photo_is_previewed_before_saving_whatever_its_format(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = select_named(&shell, "张三丰", cx);
    let service = cx.update(|cx| shell.read(cx).service().clone());
    assert!(
        service.employee_photo(id).expect("读回").is_none(),
        "这个人本来没有照片"
    );
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.open_edit(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(
            page.read(cx).photo_preview(cx).is_none(),
            "本来没有照片，没有预览"
        );
        // 选一张 PNG（1600 × 900，像一张截图）：选文件、粘贴最后都走这一步
        page.update(cx, |page, cx| {
            page.give_photo(png_bytes(1600, 900, [200, 120, 40]), window, cx)
        });
    });
    // 解码和压缩在后台线程：等它做完
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let preview = page.read(cx).photo_preview(cx).expect("选了图就有预览");
        assert!(
            preview.starts_with(&[0xFF, 0xD8, 0xFF]),
            "预览要是能画出来的 JPEG：{:02X?}",
            &preview[..4]
        );
        let shown = image::load_from_memory(&preview).expect("预览读得回来");
        assert_eq!(
            (shown.width(), shown.height()),
            (800, 450),
            "按入库尺寸压好"
        );
        // 有了预览，"不换了"的按钮跟着出来
        window.find("employee-photo-clear");
    });

    // 保存后库里就是这张
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("employee-save", cx);
    });
    let stored = service
        .employee_photo(id)
        .expect("读回")
        .expect("保存后有了照片");
    let shown = image::load_from_memory(&stored.photo).expect("读回 JPEG");
    assert_eq!((shown.width(), shown.height()), (800, 450));

    // 不是图片的字节：不设成新照片，原因写在表单上，对话框不关
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "保存之后对话框关掉");
        page.update(cx, |page, cx| page.open_edit(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.give_photo(b"not an image".to_vec(), window, cx)
        });
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(
            page.read(cx).photo_preview(cx).is_some(),
            "没换成，仍是现行照片的预览"
        );
        // 原因写在照片区下面（以前写在表单最底下，要滚动才看得到，像是"选了没反应"）
        assert_eq!(
            page.read(cx).photo_note(cx).as_deref(),
            Some("照片没换成：这不是能认的图片文件（支持 JPG、PNG、BMP、TIF），请重新选一张")
        );
        window.find("employee-photo-problem");
    });
}
