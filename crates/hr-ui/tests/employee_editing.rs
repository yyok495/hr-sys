//! 员工档案的写操作在界面上的全过程：登记（就地提示）、修改、作废（原因 + 二次确认）、
//! 查看完整身份证号（确认 + 留痕），以及详情页签里记录的新增、修改、作废。
//!
//! 测的是界面和服务层连在一起的完整过程（对话框、就地提示、二次确认、通知都不弹真实窗口）。
//! 示例数据是编造的。

#![cfg(windows)]

mod common;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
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
#[gpui_kit::test]
fn an_employee_can_be_edited_but_not_its_department(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let id = select_named(&shell, "李四方", cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let before = cx.update(|cx| detail_of(&shell, id, cx));

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_edit(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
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
            page.fill("birth_date", &before.birth_date, window, cx)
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
    assert_eq!(
        after.row.department, before.row.department,
        "部门在修改档案时不变"
    );
    assert_eq!(after.birth_date, before.birth_date);
}

/// 作废：先列出影响范围并要求填原因；原因没填不执行；作废后档案从列表消失，操作记进日志。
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
    let gone = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .employee_detail(id)
            .expect("读取档案")
    });
    assert!(gone.is_none(), "作废的员工不再出现在档案里");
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
