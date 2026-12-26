//! WP35 的验收：在岗状态的"工资口径"（数据字典页；二期开发计划 WP35、界面分册 WP35）。
//!
//! 数据字典页编辑「在岗状态」的取值时多一栏"工资口径"（年薪制 / 固定月金额 / 不进工资表），
//! 下拉停在"（未填）"上表示没指定，新建工资月份取名单时按取值编码的默认口径算。
//! 把内退的口径改成"不进工资表"之后，新建月份的名单里没有内退的示例员工；改回"（未填）"
//! 重新取名单又有他们。别的字典（人员类别）的表单里没有这一栏。
//!
//! 每个用例在自己的临时目录里建一个带编造示例数据的服务（`common::open_shell`）。示例库里
//! 办了内退的两位员工按姓名找（陶二十六、姜二十七，全部编造），不写死行号和人数。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，
//! "触发"和"断言"拆成两次窗口操作；保存时从下拉的状态上现读（程序里改选中项不发事件）。

#![cfg(windows)]

mod common;

use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, Entity, TestAppContext};
use hr_app::{DictItem, EmployeeFilter, HrService};
use hr_domain::model::{ItemAttrs, codes};
use hr_domain::pay_model::{PayMonth, PayPolicy};
use hr_ui::pages::dictionary::{DictionaryPage, ItemForm};
use hr_ui::{AppShell, Page};

use common::open_shell;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_status_attr_";

/// 示例库里办了内退的两位员工（编造数据），名单的断言按姓名找他们。
const EARLY_RETIRED: [&str; 2] = ["陶二十六", "姜二十七"];

/// 工资口径一栏的元素编号，与页面上的定义一致。
const PAY_POLICY_FIELD: &str = "dict-pay-policy";

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

/// 先画一帧，再在窗口里做一段检查。
fn look<T>(
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    check: impl FnOnce(&mut gpui_kit::Window, &mut App) -> T,
) -> T {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        check(window, cx)
    })
    .expect("窗口还开着")
}

/// 把后台的事跑完，再画几帧。
fn settle(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.executor().run_until_parked();
    look(window, cx, |window, cx| {
        for _ in 0..2 {
            window.render_frame(cx);
        }
    });
}

/// 打开外壳、切到数据字典页，把窗口、服务、页面都交出来。
fn open_dictionary(
    cx: &mut TestAppContext,
) -> (
    AnyWindowHandle,
    Entity<AppShell>,
    Arc<HrService>,
    Entity<DictionaryPage>,
) {
    let (window, shell) = open_shell(PREFIX, cx);
    let service = cx.update(|cx| shell.read(cx).service().clone());
    let page = cx.update(|cx| shell.read(cx).pages().dictionary.clone());
    look(window, cx, |_, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::Dictionary, cx));
    });
    settle(window, cx);
    (window, shell, service, page)
}

/// 切换左侧选中的字典。
fn select_type(
    window: AnyWindowHandle,
    page: &Entity<DictionaryPage>,
    code: &str,
    cx: &mut TestAppContext,
) {
    look(window, cx, |_, cx| {
        page.update(cx, |page, cx| page.select(code, cx));
    });
}

/// 取值表里名称为 `name` 的那一行的下标；找不到就失败。
fn row_of(page: &Entity<DictionaryPage>, name: &str, cx: &mut TestAppContext) -> usize {
    cx.update(|cx| {
        page.read(cx)
            .visible_items(cx)
            .iter()
            .position(|item| item.name == name)
            .unwrap_or_else(|| panic!("取值表里没有「{name}」这一行"))
    })
}

/// 单击取值表的某一行（行的编号规则来自组件库）。
fn click_row(window: AnyWindowHandle, row_ix: usize, cx: &mut TestAppContext) {
    look(window, cx, |window, cx| {
        window.click(ElementId::from(("row", row_ix)), cx);
    });
}

/// 此刻打开的新增/修改取值表单。
fn form_of(page: &Entity<DictionaryPage>, cx: &mut TestAppContext) -> Entity<ItemForm> {
    cx.update(|cx| page.read(cx).item_form().cloned())
        .expect("表单开着")
}

/// 在工资口径一栏里选中 `code`；`None` 选回"（未填）"。
fn pick_pay_policy(
    window: AnyWindowHandle,
    form: &Entity<ItemForm>,
    code: Option<&str>,
    cx: &mut TestAppContext,
) {
    look(window, cx, |window, cx| {
        form.update(cx, |form, cx| form.pick_pay_policy(code, window, cx));
    });
}

/// 点对话框里的"保存"，等这一事务结束。
fn save(window: AnyWindowHandle, cx: &mut TestAppContext) {
    look(window, cx, |window, cx| {
        window.click("dict-item-save", cx);
    });
    settle(window, cx);
}

/// 服务层此刻存的「在岗状态」全部取值。
fn status_items(service: &HrService) -> Vec<DictItem> {
    service
        .dictionary_items(codes::dict::EMPLOYMENT_STATUS)
        .expect("读「在岗状态」的取值")
}

/// 服务层此刻存的某个取值上的工资口径；取值不存在就失败。
fn policy_of(service: &HrService, item_name: &str) -> Option<PayPolicy> {
    status_items(service)
        .into_iter()
        .find(|item| item.name == item_name)
        .unwrap_or_else(|| panic!("「在岗状态」里没有「{item_name}」"))
        .attrs
        .pay
}

/// 按预填值新建下一个工资月份（没设发薪日时计划发放日期用当月 1 日），返回月份。
fn create_next_period(service: &HrService) -> PayMonth {
    let defaults = service.next_period_defaults().expect("下一个月的预填值");
    let month = defaults.month;
    let pay_date = defaults
        .pay_date
        .or_else(|| month.first_day())
        .expect("计划发放日期");
    service
        .create_period(month, pay_date, defaults.tax_period)
        .expect("新建工资月份");
    month
}

/// 某个月份名单上的人（按姓名）；名单在新建月份和"重新取名单"时生成。
fn roster_names(service: &HrService, month: PayMonth) -> Vec<String> {
    service
        .payroll(month)
        .expect("读工资月份的名单")
        .lines
        .into_iter()
        .map(|line| line.name)
        .collect()
}

/// 示例库里当前状态是内退的员工姓名（按行上的状态名称筛，行数不写死）。
fn early_retired_employees(service: &HrService) -> Vec<String> {
    service
        .employees(&EmployeeFilter {
            status: Some("内退".to_string()),
            ..Default::default()
        })
        .expect("按状态查员工")
        .into_iter()
        .map(|row| row.name)
        .collect()
}

// ---------------------------------------------------------------------------
// 用例
// ---------------------------------------------------------------------------

/// 把内退的工资口径改成"不进工资表"后，新建月份的名单里没有内退的人；
/// 改回"（未填）"（按编码的默认口径）重新取名单又有他们。修改对话框带出库里存的口径。
#[gpui_kit::test]
fn excluded_early_retirement_keeps_those_people_off_a_new_period(cx: &mut TestAppContext) {
    let (window, _shell, service, page) = open_dictionary(cx);

    // 示例库的编造数据里有这两位内退的人（名字变了时来这里同步）
    let retired = early_retired_employees(&service);
    for name in EARLY_RETIRED {
        assert!(
            retired.iter().any(|found| found == name),
            "示例库里应有内退的{name}：{retired:?}"
        );
    }

    // 改口径之前先建一个月：内退按编码的默认口径（固定月金额）进名单
    let month_before = create_next_period(&service);
    let names = roster_names(&service, month_before);
    for name in EARLY_RETIRED {
        assert!(
            names.iter().any(|found| found == name),
            "改口径之前，{name} 应在 {} 的名单里：{names:?}",
            month_before.display()
        );
    }

    // 打开内退的修改对话框：有工资口径一栏，没挂过属性时停在"（未填）"上
    select_type(window, &page, codes::dict::EMPLOYMENT_STATUS, cx);
    let ix = row_of(&page, "内退", cx);
    click_row(window, ix, cx);
    look(window, cx, |window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_edit(window, cx));
    });
    let form = form_of(&page, cx);
    look(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "点修改应弹出对话框");
        assert!(
            window.try_find(PAY_POLICY_FIELD).is_some(),
            "「在岗状态」的表单里应有工资口径一栏"
        );
        assert_eq!(
            form.read(cx).pay_policy_name(cx),
            "（未填）",
            "没挂过工资口径的取值应停在「（未填）」上"
        );
    });

    // 选"不进工资表"保存，库里就挂上了这个口径
    pick_pay_policy(window, &form, Some(PayPolicy::Excluded.as_str()), cx);
    save(window, cx);
    look(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx), "保存成功后对话框应关掉");
    });
    assert_eq!(
        policy_of(&service, "内退"),
        Some(PayPolicy::Excluded),
        "选中的口径应存进取值属性"
    );

    // 再建一个月：内退的人不进名单，default_policy 不再生效
    let month = create_next_period(&service);
    let names = roster_names(&service, month);
    for name in EARLY_RETIRED {
        assert!(
            !names.iter().any(|found| found == name),
            "内退改成不进工资表后，{name} 不应在 {} 的名单里：{names:?}",
            month.display()
        );
    }

    // 重新打开修改对话框：带出刚存的口径；选回"（未填）"保存，口径清空、按编码兜底
    let ix = row_of(&page, "内退", cx);
    click_row(window, ix, cx);
    look(window, cx, |window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_edit(window, cx));
    });
    let form = form_of(&page, cx);
    look(window, cx, |_, cx| {
        assert_eq!(
            form.read(cx).pay_policy_name(cx),
            "不进工资表",
            "修改时应带出库里存的口径"
        );
    });
    pick_pay_policy(window, &form, None, cx);
    save(window, cx);
    assert_eq!(policy_of(&service, "内退"), None, "改回未填后口径应清空");

    // 重新取名单：内退的人按默认口径回到名单里
    service.refresh_members(month).expect("重新取名单");
    let names = roster_names(&service, month);
    for name in EARLY_RETIRED {
        assert!(
            names.iter().any(|found| found == name),
            "改回默认口径后，{name} 应回到 {} 的名单里：{names:?}",
            month.display()
        );
    }
}

/// 新增「在岗状态」取值不选工资口径也能保存（属性从空开始）；之后编辑它选上口径能存进去；
/// 别的字典（人员类别）的表单里没有这一栏。
#[gpui_kit::test]
fn new_status_saves_without_a_policy_and_other_dictionaries_have_no_dropdown(
    cx: &mut TestAppContext,
) {
    let (window, _shell, service, page) = open_dictionary(cx);

    // 「在岗状态」新增取值：只填名称，不动工资口径，保存成功
    select_type(window, &page, codes::dict::EMPLOYMENT_STATUS, cx);
    look(window, cx, |window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_add(window, cx));
    });
    let form = form_of(&page, cx);
    look(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "点新增应弹出对话框");
        assert!(
            window.try_find(PAY_POLICY_FIELD).is_some(),
            "「在岗状态」的新增表单里也有工资口径一栏"
        );
        assert_eq!(
            form.read(cx).pay_policy_name(cx),
            "（未填）",
            "新增取值的口径应从空开始，停在「（未填）」上"
        );
        window.click("dict-item-name", cx);
        window.input("返聘", cx);
    });
    save(window, cx);
    look(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx), "不选口径也应保存成功");
    });
    // 属性从空开始：工资口径、名册口径都没挂
    let added = status_items(&service)
        .into_iter()
        .find(|item| item.name == "返聘")
        .expect("新取值应存进库里");
    assert_eq!(added.attrs, ItemAttrs::default(), "不选口径时属性应是空的");

    // 编辑它选上"固定月金额"保存：只有工资口径变了，别的属性照旧
    let ix = row_of(&page, "返聘", cx);
    click_row(window, ix, cx);
    look(window, cx, |window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_edit(window, cx));
    });
    let form = form_of(&page, cx);
    pick_pay_policy(window, &form, Some(PayPolicy::Monthly.as_str()), cx);
    save(window, cx);
    let edited = status_items(&service)
        .into_iter()
        .find(|item| item.name == "返聘")
        .expect("取值应还在库里");
    assert_eq!(edited.attrs.pay, Some(PayPolicy::Monthly));
    assert_eq!(edited.attrs.counts_as_active, None);
    assert_eq!(edited.attrs.roster, None);

    // 「人员类别」这类别的字典：表单里没有工资口径一栏
    select_type(window, &page, codes::dict::PERSON_CATEGORY, cx);
    look(window, cx, |window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_add(window, cx));
    });
    look(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "应弹出新增对话框");
        assert!(
            window.try_find(PAY_POLICY_FIELD).is_none(),
            "别的字典的表单里不应有工资口径一栏"
        );
        window.click("dialog-cancel", cx);
    });
    look(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx), "取消后对话框应关掉");
    });
}
