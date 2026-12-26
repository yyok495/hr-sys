//! 带搜索框的下拉真的会筛选（2026-12-26 使用者在个税资料页的"人员"下拉里输入关键字，列表纹丝不动）。
//!
//! 原因见 `hr_ui::support::SearchableNames` 的说明：下拉的数据源是普通列表时，组件库的搜索是空操作。
//! 这里走使用者走过的路径：点开下拉 → 在搜索框里打字 → 列表只剩匹配的项 → 选中 → 页面认的就是这个人。
//! 后半段是给"按位置读选中项"的页面兜底：搜索后各项的位置变了，组件库在确认选择时会把位置换算回完整列表；
//! 个税资料页和状态变动页都是按位置读的，所以各测一页。
//!
//! 数据全部编造：空库里现登记三个员工（工号 SS0001～SS0003），写在进程专属的临时目录里，不碰真实数据文件。
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，"操作"和"断言"分成两次窗口操作。

#![cfg(windows)]

mod common;

use std::sync::Arc;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AnyWindowHandle, AppContext, Role, TestAppContext};
use hr_app::HrService;
use hr_domain::dates;
use hr_domain::model::codes;
use hr_domain::model::{
    Department, DepartmentId, Employee, EmployeeId, EmployeeInput, ItemStatus, Unit, UnitId,
};
use hr_ui::Page;

use common::{empty_service, open_shell_with};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_searchable_select_";

/// 现登记的三个员工：姓名、工号。工号前缀相同、末一位不同；前两个人的姓名里都有一个"搜"字。
const PEOPLE: [(&str, &str); 3] = [
    ("周搜一", "SS0001"),
    ("吴搜二", "SS0002"),
    ("郑查三", "SS0003"),
];

/// 在空库里建一套单位和部门，再登记三个人；返回他们的编号（顺序同 [`PEOPLE`]）。
fn register_people(service: &HrService) -> Vec<EmployeeId> {
    // 空库里连单位和部门都没有，先建一套
    let mut unit = Unit {
        id: UnitId(0),
        code: "SSU".to_string(),
        name: "搜索测试单位".to_string(),
        short_name: "搜索测试".to_string(),
        sort_order: 0,
        status: ItemStatus::Active,
    };
    service.save_unit(&mut unit).expect("建单位");
    let mut department = Department {
        id: DepartmentId(0),
        unit_id: unit.id,
        parent_id: None,
        code: "SSUA".to_string(),
        name: "测试一部".to_string(),
        sort_order: 0,
        status: ItemStatus::Active,
    };
    service.save_department(&mut department).expect("建部门");
    let category = service
        .dict_options(codes::dict::PERSON_CATEGORY)
        .expect("人员类别的取值")
        .into_iter()
        .next()
        .expect("字典里至少有一个启用的人员类别")
        .0;
    PEOPLE
        .iter()
        .enumerate()
        .map(|(ix, (name, employee_no))| {
            let entry = dates::parse_day("2022-03-01", "date").expect("日期有效");
            let mut employee = Employee::new(EmployeeInput {
                employee_no: (*employee_no).to_string(),
                name: (*name).to_string(),
                // 身份证号由示例数据的工具生成（不存在的地址码，出生日期和顺序号各不相同）
                id_number: hr_app::sample::sample_id_number(
                    "1993-03-03",
                    if ix % 2 == 0 { "male" } else { "female" },
                    31 + ix as u32,
                ),
                company_entry_date: Some(entry),
                first_entry_date: Some(entry),
                department_id: Some(department.id),
                category_code: Some(category.clone()),
                employment_status: codes::status::ON_DUTY.to_string(),
                address: "某市某区示例路 66 号".to_string(),
                emergency_contact_name: "王某某".to_string(),
                emergency_contact_relationship: Some("spouse".to_string()),
                emergency_contact_phone: format!("138{:08}", ix + 1),
                ..EmployeeInput::default()
            });
            service.save_employee(&mut employee).expect("登记员工");
            employee.id
        })
        .collect()
}

/// 把后台的事跑完，再画三帧（弹出菜单、筛选后的列表要重画才看得见）。
fn settle(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.executor().run_until_parked();
    for _ in 0..3 {
        let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
    }
}

/// 点开一个下拉，等弹出菜单画出来。
fn open_pick(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.click(id, cx));
    settle(window, cx);
}

/// 往此刻有焦点的搜索框里打字（点开下拉之后焦点就在搜索框上）。
fn type_into_search(text: &str, window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.input(text, cx));
    settle(window, cx);
}

/// 按一个键。
fn press(key: &'static str, window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.press(key, cx));
    settle(window, cx);
}

/// 此刻弹出菜单里看得见的各项的文字，从上到下。
fn menu_rows(window: AnyWindowHandle, cx: &mut TestAppContext) -> Vec<String> {
    let mut rows = None;
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let mut found: Vec<_> = window
            .find_all_by_role(Role::ListItem)
            .into_iter()
            .filter(|row| row.visible())
            .collect();
        found.sort_by_key(|row| row.bounds().top());
        rows = Some(
            found
                .iter()
                .filter_map(|row| row.label().map(str::to_string))
                .collect(),
        );
    });
    rows.expect("窗口开着")
}

/// 个税资料页：输入工号或姓名的关键字，人员下拉只剩匹配的人；回车选中的就是排在前面的那个人。
#[gpui_kit::test]
fn the_person_pick_on_tax_data_narrows_as_you_type(cx: &mut TestAppContext) {
    let service = empty_service(PREFIX);
    let people = register_people(&service);
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = cx.update(|cx| shell.read(cx).pages().tax_data.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::TaxData, cx));
        window.render_frame(cx);
    });
    settle(window, cx);

    // 点开：第一项"全部人员"，之后是三个人
    open_pick(window, "tax-person", cx);
    let rows = menu_rows(window, cx);
    assert_eq!(
        rows.len(),
        1 + PEOPLE.len(),
        "点开之后应列出全部人员三个人：{rows:?}"
    );
    assert_eq!(rows[0], "全部人员");

    // 按工号找：使用者当时就是这么输的
    type_into_search("SS0003", window, cx);
    let rows = menu_rows(window, cx);
    assert_eq!(rows.len(), 1, "输入 SS0003 之后只剩一个人：{rows:?}");
    assert!(
        rows[0].contains("郑查三") && rows[0].contains("SS0003"),
        "剩下的应是郑查三：{:?}",
        rows[0]
    );

    // 删光关键字：四项都回来；再按姓名找
    for _ in 0.."SS0003".len() {
        press("backspace", window, cx);
    }
    assert_eq!(
        menu_rows(window, cx).len(),
        1 + PEOPLE.len(),
        "删光关键字之后四项都应回来"
    );
    type_into_search("搜", window, cx);
    let rows = menu_rows(window, cx);
    assert_eq!(rows.len(), 2, "输入「搜」之后剩两个人：{rows:?}");
    assert!(
        rows[0].contains("周搜一") && rows[1].contains("吴搜二"),
        "{rows:?}"
    );

    // 回车选中排在最前面的匹配项；页面按位置读选中项，读到的是周搜一才对
    press("enter", window, cx);
    let (filter, label) = cx.update(|cx| {
        let page = page.read(cx);
        (page.person_filter(), page.person_pick_label(cx))
    });
    assert_eq!(filter, Some(people[0]), "选中应是周搜一");
    assert!(
        label.contains("周搜一"),
        "下拉框里显示的应是周搜一：{label}"
    );

    // 再点开：搜索词已经清掉，四项都在（下一次找别人不用先删字）
    open_pick(window, "tax-person", cx);
    assert_eq!(
        menu_rows(window, cx).len(),
        1 + PEOPLE.len(),
        "选完再点开应列出全部人员三个人"
    );
}

/// 状态变动页：搜工号、点剩下的那一行，选中的就是搜到的人（这一页按位置读，办的是谁的事不能错）。
#[gpui_kit::test]
fn the_person_pick_on_status_change_picks_the_one_you_searched_for(cx: &mut TestAppContext) {
    let service = empty_service(PREFIX);
    let people = register_people(&service);
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = cx.update(|cx| shell.read(cx).pages().status_change.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::StatusChanges, cx));
        window.render_frame(cx);
    });
    settle(window, cx);

    open_pick(window, "status-change-pick", cx);
    let rows = menu_rows(window, cx);
    assert_eq!(rows.len(), PEOPLE.len(), "点开之后应列出三个人：{rows:?}");

    type_into_search("SS0003", window, cx);
    let rows = menu_rows(window, cx);
    assert_eq!(rows.len(), 1, "输入 SS0003 之后只剩一个人：{rows:?}");
    assert!(rows[0].contains("郑查三"), "{rows:?}");

    // 筛出来的那一行在弹出菜单里是第 0 行（组件库给行的编号带着它的位置）：点它
    let first_row = gpui_kit::ElementId::from("list-item-IndexPath(section: 0, row: 0, column: 0)");
    let _unused = cx.update_window(window, |_, window, cx| window.click(first_row, cx));
    settle(window, cx);
    let selected = cx.update(|cx| page.read(cx).selected());
    assert_eq!(
        selected,
        Some(people[2]),
        "点剩下的那一行，选中的应是郑查三"
    );
    assert!(
        cx.update(|cx| page.read(cx).detail().is_some()),
        "选中之后应读出这个人的档案"
    );
}
