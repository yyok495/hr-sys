//! WP32 的验收：工资项目维护（`hr_ui::pages::pay::items`；二期开发方案 4.3 的 WP32、界面分册 2.4.4、6.2）。
//!
//! 每个用例在自己的临时目录里建一个带编造示例数据的服务（`common::sample_service`）。示例库里预置了 25 个工资项目
//! （全是程序依赖的），没有自定义的、没有工资月份；"改名后工资表的列名跟着变"那条用例先经服务层建下一个月份。
//! 新增的项目（交通补贴、高温津贴……）全部是编造的；期望的拒绝文字按服务层的句式现拼，名字取自服务层此刻的数据。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，"触发"和"断言"分成两次窗口操作；
//! 程序往输入框里填值不发事件，表单的 `type_*` / `pick_*` / `set_*` 里都顺手清掉这一栏的提示（"真打字会清提示"
//! 另外用 `type_into` 测）。出错说明要断言"真的画在字段下面"（带编号的元素在、紧挨着控件），不能只查表单内部的状态。
//! "工资项目"卡片在滚动列表的最下面，点它上面的按钮之前先把卡片整个滚进窗口（`show_items_card`）。
//! 无头测试里中文字形比真实窗口窄得多，"一行放得下""列里的字没被截断"这类结论这里给不出，要靠真实窗口截图。

#![cfg(windows)]

mod common;

use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Context, ElementId, Entity, ScrollDelta, TestAppContext,
    VisualTestContext, point, px,
};
use hr_app::HrService;
use hr_domain::model::codes;
use hr_domain::model::codes::pay_item::CUSTOM_PREFIX;
use hr_domain::model::{AuditEntry, ItemStatus};
use hr_domain::pay_model::{
    PayFormula, PayItem, PayItemKind, PayMonth, PaySource, RoundMethod, Rounding, TaxAttribute,
    codes::pay_item as preset,
};
use hr_domain::pay_rule::keys;
use hr_ui::pages::pay::items::ItemForm;
use hr_ui::pages::pay::payroll::PayrollPage;
use hr_ui::pages::pay::rules::PayRulesPage;
use hr_ui::{AppShell, Page};

use common::{open_shell, open_shell_with};

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_items_";

/// 无头窗口的高（`common::open_shell` 开的是 1366 × 768）。
const WINDOW_HEIGHT: f32 = 768.;

/// 表头 36px 加两行 44px：表格至少要有这么高才算给数据行留了地方。
const MIN_TABLE_HEIGHT: f32 = 36. + 2. * 44.;

type Opened = (
    AnyWindowHandle,
    Arc<HrService>,
    Entity<AppShell>,
    Entity<PayRulesPage>,
);

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

fn id(text: &str) -> ElementId {
    ElementId::from(text.to_string())
}

/// 清单表里第 `row` 行的编号（组件库给行的编号）。
fn row(row: usize) -> ElementId {
    ElementId::from(("row", row))
}

/// 某一栏下面的说明：出错说明（`-problem`）、提醒（`-hint`）、写死的说明（`-note`）。
fn under(field: &str, suffix: &str) -> ElementId {
    id(&format!("{field}{suffix}"))
}

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn page_state<T>(
    page: &Entity<PayRulesPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&PayRulesPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

/// 读表单的状态。
fn form_state<T>(
    form: &Entity<ItemForm>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&ItemForm, &App) -> T,
) -> T {
    cx.update(|cx| get(form.read(cx), cx))
}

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

/// 激活无障碍之后画几帧；有重复编号时引擎里会 panic。
fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    look(window, cx, |window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
}

/// 点页面（或开着的对话框）上的一个元素。
fn click(window: AnyWindowHandle, target: ElementId, cx: &mut TestAppContext) {
    look(window, cx, |window, cx| window.click(target, cx));
    settle(window, cx);
}

/// 点某个容器里面的一个元素（同屏有别的同编号元素时限定范围找）。
fn click_in(window: AnyWindowHandle, scope: &str, target: ElementId, cx: &mut TestAppContext) {
    look(window, cx, |window, cx| {
        window.within(id(scope)).click(target, cx)
    });
    settle(window, cx);
}

/// 在一个输入框里打字改内容：点进去、全选、打上新文字。走的是真实的键盘输入，输入框的事件照常发出
/// （程序填值不发事件，测不到盯着事件的那部分）。
fn type_into(window: AnyWindowHandle, target: ElementId, text: &str, cx: &mut TestAppContext) {
    look(window, cx, |window, cx| {
        window.click(target, cx);
        window.press("ctrl-a", cx);
        window.input(text, cx);
    });
    settle(window, cx);
}

/// 用键盘把一个输入框清空（点进去、全选、退格）。
fn clear_input(window: AnyWindowHandle, target: ElementId, cx: &mut TestAppContext) {
    look(window, cx, |window, cx| {
        window.click(target, cx);
        window.press("ctrl-a", cx);
        window.press("backspace", cx);
    });
    settle(window, cx);
}

/// 把参数列表往下滚 `pixels` 像素，等滚动停稳再画一帧（滚动是动画，停稳之前位置还在变）。
/// 滚轮的量是"内容移动的方向"：往下看要给负数（组件库自己的滚动测试也是这样）。
fn scroll_list(window: AnyWindowHandle, pixels: f32, cx: &mut TestAppContext) {
    look(window, cx, |window, cx| {
        window.scroll(
            "rule-list",
            ScrollDelta::Pixels(point(px(0.), px(-pixels))),
            cx,
        )
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    look(window, cx, |window, cx| window.render_frame(cx));
}

/// 把列表底下的"工资项目"卡片整个滚进窗口：卡片是定高的，它的下缘进了窗口，上面的按钮就都够得着了。
fn show_items_card(window: AnyWindowHandle, cx: &mut TestAppContext) {
    for _ in 0..40 {
        let shown = look(window, cx, |window, _| {
            window
                .try_find(id("item-card"))
                .is_some_and(|card| f32::from(card.bounds().bottom()) <= WINDOW_HEIGHT)
        });
        if shown {
            look(window, cx, |window, _| {
                for target in ["item-add", "item-toggle", "item-edit"] {
                    assert!(
                        window.find(target).visible(),
                        "「{target}」没有滚进可视范围"
                    );
                }
            });
            return;
        }
        scroll_list(window, 300., cx);
    }
    panic!("滚到底也没把“工资项目”卡片整个滚进窗口");
}

/// 这一刻项目表单的对话框还画着吗。
fn dialog_open(window: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
    look(window, cx, |window, _| {
        window.try_find(id("item-form")).is_some()
    })
}

/// 页面此刻记着的表单。
fn form_of(page: &Entity<PayRulesPage>, cx: &mut TestAppContext) -> Entity<ItemForm> {
    page_state(page, cx, |page, _| page.item_form().cloned()).expect("表单开着")
}

/// 按编码选中清单里的一项。
fn select(
    window: AnyWindowHandle,
    page: &Entity<PayRulesPage>,
    cx: &mut TestAppContext,
    code: &str,
) {
    cx.update(|cx| page.update(cx, |page, cx| page.select_item(code, cx)));
    settle(window, cx);
}

/// 在表单上调一个方法（填值、选下拉、勾选）。
fn edit(
    window: AnyWindowHandle,
    form: &Entity<ItemForm>,
    cx: &mut TestAppContext,
    change: impl FnOnce(&mut ItemForm, &mut gpui_kit::Window, &mut Context<ItemForm>),
) {
    look(window, cx, |window, cx| {
        form.update(cx, |form, cx| change(form, window, cx))
    });
    settle(window, cx);
}

/// 点对话框里的"保存"。
fn save(window: AnyWindowHandle, cx: &mut TestAppContext) {
    click(window, id("item-save"), cx);
}

/// 点对话框里的"取消"。
fn cancel(window: AnyWindowHandle, cx: &mut TestAppContext) {
    click(window, id("dialog-cancel"), cx);
}

/// 点「新增项目…」，打开空白的表单。
fn open_add(
    window: AnyWindowHandle,
    page: &Entity<PayRulesPage>,
    cx: &mut TestAppContext,
) -> Entity<ItemForm> {
    show_items_card(window, cx);
    click(window, id("item-add"), cx);
    assert!(dialog_open(window, cx), "点「新增项目…」打开表单");
    form_of(page, cx)
}

/// 选中编码是 `code` 的那一项，点「修改…」打开它的表单。
fn open_edit(
    window: AnyWindowHandle,
    page: &Entity<PayRulesPage>,
    cx: &mut TestAppContext,
    code: &str,
) -> Entity<ItemForm> {
    show_items_card(window, cx);
    select(window, page, cx, code);
    click(window, id("item-edit"), cx);
    assert!(dialog_open(window, cx), "点「修改…」打开表单");
    form_of(page, cx)
}

/// 服务层此刻给的全部工资项目，按显示顺序。
fn items(service: &HrService) -> Vec<PayItem> {
    service.pay_items().expect("工资项目")
}

/// 服务层此刻存的某个编码的项目；没有就 panic。
fn item(service: &HrService, code: &str) -> PayItem {
    items(service)
        .into_iter()
        .find(|item| item.code == code)
        .unwrap_or_else(|| panic!("库里有「{code}」这一项"))
}

/// 操作日志里和工资项目有关的那几条，新的在前。
fn item_audit(service: &HrService) -> Vec<AuditEntry> {
    service
        .audit_log(None, 300)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| entry.entity_type == codes::entity::PAY_ITEM)
        .collect()
}

/// 说明要真的画出来、紧挨着画在控件下面（只查表单内部的状态发现不了"记下了却没画出来"）。
fn line_under(window: &gpui_kit::Window, line: ElementId, control: ElementId, what: &str) {
    let line = window.find(line).bounds();
    let control = window.find(control).bounds();
    assert!(
        line.top() >= control.bottom() && line.top() - control.bottom() <= px(12.),
        "{what}：应紧挨着画在控件下面：控件 {control:?}，说明 {line:?}"
    );
}

/// 某一栏的出错说明：紧挨着在控件下面，并且和控件左缘对齐。
fn problem_under(window: AnyWindowHandle, field: &str, what: &str, cx: &mut TestAppContext) {
    look(window, cx, |window, _| {
        let problem = under(field, "-problem");
        line_under(window, problem.clone(), id(field), what);
        let line = window.find(problem).bounds();
        let control = window.find(id(field)).bounds();
        assert!(
            line.left() >= control.left() && line.left() - control.left() <= px(4.),
            "{what}：出错说明应和控件左缘对齐：控件 {control:?}，说明 {line:?}"
        );
    });
}

/// 切到某一页，等它取完数。
fn go(window: AnyWindowHandle, shell: &Entity<AppShell>, cx: &mut TestAppContext, page: Page) {
    look(window, cx, |window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(page, cx));
        window.render_frame(cx);
    });
    settle(window, cx);
}

/// 用给定的服务打开外壳，切到工资规则页。
fn open_rules_with(
    service: Arc<HrService>,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<AppShell>, Entity<PayRulesPage>) {
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let rules = cx.update(|cx| shell.read(cx).pages().pay_rules.clone());
    go(window, &shell, cx, Page::PayRules);
    (window, shell, rules)
}

/// 用编造的示例数据打开外壳，切到工资规则页。服务的句柄从外壳上拿（和外壳用的是同一个服务）。
fn open_rules(cx: &mut TestAppContext) -> Opened {
    let (window, shell) = open_shell(PREFIX, cx);
    let service = cx.update(|cx| Arc::clone(shell.read(cx).service()));
    let rules = cx.update(|cx| shell.read(cx).pages().pay_rules.clone());
    go(window, &shell, cx, Page::PayRules);
    (window, service, shell, rules)
}

/// 先经服务层建下一个月份（工资表才有列），再打开外壳切到工资规则页。返回新建的月份。
fn open_rules_with_a_month(cx: &mut TestAppContext) -> (Opened, PayMonth) {
    let service = common::sample_service(PREFIX);
    let month = service
        .next_period_defaults()
        .expect("下一个月份的默认值")
        .month;
    let pay_day = hr_domain::dates::parse_day(&format!("{}-15", month.display()), "date")
        .expect("测试日期有效");
    service
        .create_period(month, pay_day, None)
        .expect("新建月份");
    cx.update(hr_ui::init);
    let (window, shell, rules) = open_rules_with(Arc::clone(&service), cx);
    ((window, service, shell, rules), month)
}

/// 工资表页面此刻的各列：项目编码和列名，按先后（页面还没取完数时等它一下）。
fn payroll_columns(
    window: AnyWindowHandle,
    payroll: &Entity<PayrollPage>,
    cx: &mut TestAppContext,
) -> Vec<(String, String)> {
    let mut keys: Vec<String> = cx.update(|cx| payroll.read(cx).column_keys());
    for _ in 0..10 {
        if !keys.is_empty() {
            break;
        }
        settle(window, cx);
        keys = cx.update(|cx| payroll.read(cx).column_keys());
    }
    assert!(!keys.is_empty(), "工资表页面没有取到列");
    let mut columns = Vec::new();
    for (col, key) in keys.into_iter().enumerate() {
        let title = cx
            .update(|cx| payroll.read(cx).grid().read(cx).column(col, cx))
            .unwrap_or_else(|| panic!("表格里有第 {col} 列"))
            .title;
        columns.push((key, title));
    }
    columns
}

// ---------------------------------------------------------------------------
// 表格有高度（总纲 WP32 的验收之一）
// ---------------------------------------------------------------------------

/// 卡片在滚动列表里：标题和汇总、右上「新增项目…」、清单表有真正的高度（不是只剩表头）、第 0 行画出来了；
/// 没选中时「停用」「修改…」是灰的；点一行就选中它，按钮亮起来。
#[gpui_kit::test]
fn the_table_gets_real_height(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_rules(cx);
    let listed = items(&service);
    assert!(listed.len() >= 3, "示例库里预置了工资项目");
    assert_eq!(
        page_state(&page, cx, |page, _| page.items().to_vec()),
        listed,
        "页面上的清单就是服务层给的清单"
    );
    assert!(
        page_state(&page, cx, |page, _| page.selected_item()).is_none(),
        "刚打开时没有选中"
    );
    show_items_card(window, cx);

    look(window, cx, |window, _| {
        let summary = window.find(id("item-summary"));
        assert!(summary.visible());
        assert_eq!(
            summary.label(),
            Some(format!("共 {} 项", listed.len()).as_str()),
            "标题里写明共几项"
        );
        assert!(window.find(id("item-add")).visible());
        // 限定在卡片的表格容器里找：历史版本对话框里还有一张表，根节点的编号和它相同
        let table = window.within(id("item-table")).find("table");
        let height = f32::from(table.bounds().size.height);
        assert!(
            height >= MIN_TABLE_HEIGHT,
            "画出来的表格只有 {height}px 高，数据行没有地方画"
        );
        assert!(
            !window.within(id("item-table")).find_all(row(0)).is_empty(),
            "第 0 行没有画出来"
        );
        for button in ["item-toggle", "item-edit"] {
            let snapshot = window.find(button);
            assert!(snapshot.visible(), "「{button}」没有画出来");
            assert!(
                f32::from(snapshot.bounds().bottom()) <= WINDOW_HEIGHT,
                "「{button}」伸出了窗口：{:?}",
                snapshot.bounds()
            );
            assert_eq!(
                snapshot.disabled(),
                Some(true),
                "没选中时「{button}」是灰的"
            );
        }
    });

    // 点第 0 行（工号）：选中的就是它，两个按钮亮起来
    click_in(window, "item-table", row(0), cx);
    assert_eq!(
        page_state(&page, cx, |page, _| page
            .selected_item()
            .map(|item| item.code)),
        Some(preset::EMPLOYEE_NO.to_string())
    );
    look(window, cx, |window, _| {
        for button in ["item-toggle", "item-edit"] {
            assert_ne!(
                window.find(button).disabled(),
                Some(true),
                "选中之后「{button}」可以点"
            );
        }
        assert_eq!(
            window.find("item-toggle").label(),
            Some("停用"),
            "启用中的项目，按钮写“停用”"
        );
    });
}

// ---------------------------------------------------------------------------
// 新增：不设编码一栏，编码由服务层起（总纲 WP32 的验收之一）
// ---------------------------------------------------------------------------

/// 新增项目的表单里没有编码一栏；不填就保存时"没填"的说明画在对应栏的下面（下拉没选是界面自己查的，名称空着是
/// 服务层说的）；填好之后保存，编码由服务层起（`custom_` 加流水号），排在最后、被选中；有日志。自定义的项目能停用、
/// 也能再启用，不用填原因。
#[gpui_kit::test]
fn adding_an_item_asks_for_no_code_and_the_service_assigns_one(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_rules(cx);
    let before = items(&service);
    assert!(
        before
            .iter()
            .all(|item| !item.code.starts_with(CUSTOM_PREFIX)),
        "示例库里没有自定义的项目"
    );
    let last_sort = before.iter().map(|item| item.sort_order).max().unwrap_or(0);
    let logged = item_audit(&service).len();

    // ---- 表单里没有编码一栏；新增的各项是默认值 ----
    let form = open_add(window, &page, cx);
    look(window, cx, |window, cx| {
        assert!(window.has_active_dialog(cx), "表单在对话框里");
        assert!(window.find(id("item-form")).visible());
        assert!(
            window.try_find(id("item-code")).is_none(),
            "新增项目的表单不设编码一栏（界面分册 2.4.4）"
        );
        let confirm = window.find(id("item-save"));
        assert!(confirm.visible());
        assert!(
            f32::from(confirm.bounds().bottom()) <= WINDOW_HEIGHT,
            "保存按钮伸出了窗口：{:?}",
            confirm.bounds()
        );
    });
    assert!(
        !form_state(&form, cx, |form, _| form.is_locked()),
        "新增的项目不是预置的，类别、数值来源都可以选"
    );
    assert_eq!(
        form_state(&form, cx, |form, cx| form.typed_text("item-name", cx)),
        "",
        "名称空着"
    );
    assert_eq!(
        form_state(&form, cx, |form, cx| form.typed_text("item-sort", cx)),
        (last_sort + 1).to_string(),
        "顺序默认带出“排在最后”"
    );
    assert_eq!(
        form_state(&form, cx, |form, _| form.checks()),
        (false, false, false),
        "三个勾选框都不勾"
    );
    assert!(
        form_state(&form, cx, |form, cx| form.untaxed_hint(cx)).is_none(),
        "类别还没选，没有提醒"
    );

    // ---- 什么都不填就保存：下拉没选是界面自己查出来的，画在那一栏的下面；对话框不关 ----
    save(window, cx);
    assert!(dialog_open(window, cx), "有问题时对话框不关");
    problem_under(window, "item-kind", "类别没选", cx);
    problem_under(window, "item-source", "数值来源没选", cx);
    assert_eq!(
        form_state(&form, cx, |form, _| form
            .problem_of("item-kind")
            .map(str::to_string))
        .as_deref(),
        Some("请选择类别")
    );
    assert_eq!(
        form_state(&form, cx, |form, _| form
            .problem_of("item-source")
            .map(str::to_string))
        .as_deref(),
        Some("请选择数值来源")
    );
    assert_eq!(items(&service).len(), before.len(), "什么都不写");

    // 选了发放项、手工录入：发放项没勾“计入应发工资”、计税属性又是“与计税无关”，提醒画在计税属性下面
    edit(window, &form, cx, |form, window, cx| {
        form.pick_kind(PayItemKind::Earning.as_str(), window, cx);
        form.pick_source(PaySource::Manual.as_str(), window, cx);
    });
    look(window, cx, |window, _| {
        assert!(
            window.try_find(under("item-kind", "-problem")).is_none(),
            "选了类别，这一栏的提示消失"
        );
        assert!(window.find(under("item-tax-attribute", "-hint")).visible());
        line_under(
            window,
            under("item-tax-attribute", "-hint"),
            id("item-tax-attribute"),
            "照发不计税的提醒",
        );
    });

    // ---- 名称空着是服务层说的：画在名称下面，对话框还不关 ----
    save(window, cx);
    assert!(dialog_open(window, cx), "名称没填，对话框不关");
    problem_under(window, "item-name", "名称没填", cx);
    assert_eq!(
        form_state(&form, cx, |form, _| form
            .problem_of("item-name")
            .map(str::to_string))
        .as_deref(),
        Some("请填写工资项目的名称，它是工资表上这一列的列名"),
        "文字是服务层的原话"
    );
    assert_eq!(items(&service).len(), before.len(), "名称没填什么都不写");

    // ---- 真打字填名称：内容一改，这一栏的提示就消失；点勾选框勾上“计入应发工资”，提醒消失 ----
    type_into(window, id("item-name"), "交通补贴", cx);
    look(window, cx, |window, _| {
        assert!(
            window.try_find(under("item-name", "-problem")).is_none(),
            "内容一改，名称下面的提示消失"
        );
        assert_eq!(window.find(id("item-name")).value(), Some("交通补贴"));
        assert!(
            window
                .try_find(under("item-tax-attribute", "-hint"))
                .is_some(),
            "还没勾“计入应发工资”，提醒还在"
        );
    });
    click(window, id("item-in-gross"), cx);
    assert_eq!(
        form_state(&form, cx, |form, _| form.checks()),
        (true, false, false)
    );
    look(window, cx, |window, _| {
        assert_eq!(window.find(id("item-in-gross")).checked(), Some(true));
        assert!(
            window
                .try_find(under("item-tax-attribute", "-hint"))
                .is_none(),
            "勾了“计入应发工资”，提醒消失"
        );
    });

    // ---- 保存：编码由服务层起 ----
    save(window, cx);
    assert!(!dialog_open(window, cx), "保存成功后对话框关掉");
    assert!(
        page_state(&page, cx, |page, _| page.item_form().is_none()),
        "页面不再记着这个表单"
    );
    let after = items(&service);
    assert_eq!(after.len(), before.len() + 1, "库里多了一项");
    let added = after.last().cloned().expect("新增的排在最后");
    assert_eq!(added.name, "交通补贴");
    assert!(
        added.code.starts_with(CUSTOM_PREFIX),
        "编码由服务层起（{}…），实际是 {}",
        CUSTOM_PREFIX,
        added.code
    );
    assert_eq!(added.kind, PayItemKind::Earning);
    assert_eq!(added.source, PaySource::Manual);
    assert_eq!(added.formula, None);
    assert_eq!(
        (added.in_gross, added.in_social_total, added.in_union_base),
        (true, false, false)
    );
    assert_eq!(added.tax_attribute, TaxAttribute::None);
    assert_eq!(added.rounding, Rounding::Cent);
    assert_eq!(added.sort_order, last_sort + 1);
    assert!(!added.builtin, "使用者加的项目不是程序依赖的");
    assert_eq!(added.status, ItemStatus::Active);
    // 清单里多了它、排在最后，选中的是它
    assert_eq!(
        page_state(&page, cx, |page, _| page
            .items()
            .last()
            .map(|item| item.code.clone())),
        Some(added.code.clone()),
        "保存之后清单重新取数"
    );
    assert_eq!(
        page_state(&page, cx, |page, _| page
            .selected_item()
            .map(|item| item.id)),
        Some(added.id),
        "保存之后选中的是刚保存的那一项"
    );
    let log = item_audit(&service);
    assert_eq!(log.len(), logged + 1, "一条日志");
    assert_eq!(log[0].summary, "新增工资项目「交通补贴」");
    assert_eq!(log[0].action, codes::audit::DICT_MAINTAIN);
    assert_eq!(log[0].entity_id, added.code, "日志里记的是编码");

    // ---- 自定义项目可以停用，不用填原因；停用之后按钮变成“启用”，再点就回来 ----
    click(window, id("item-toggle"), cx);
    assert_eq!(
        item(&service, &added.code).status,
        ItemStatus::Inactive,
        "点“停用”就停用，不弹确认框"
    );
    assert!(
        page_state(&page, cx, |page, _| page.item_refusal().map(str::to_string)).is_none(),
        "停用成功，没有被拒的说明"
    );
    assert_eq!(
        page_state(&page, cx, |page, _| page
            .selected_item()
            .map(|item| item.id)),
        Some(added.id),
        "停用之后还选着它"
    );
    look(window, cx, |window, _| {
        assert_eq!(
            window.find("item-toggle").label(),
            Some("启用"),
            "停用的项目，按钮写“启用”"
        );
        assert!(window.try_find(id("item-refusal")).is_none());
    });
    click(window, id("item-toggle"), cx);
    assert_eq!(
        item(&service, &added.code).status,
        ItemStatus::Active,
        "再点就启用"
    );
    let log = item_audit(&service);
    let summaries: Vec<&str> = log.iter().map(|entry| entry.summary.as_str()).collect();
    assert_eq!(
        summaries[..3],
        [
            "修改工资项目「交通补贴」（重新启用）",
            "修改工资项目「交通补贴」（停用）",
            "新增工资项目「交通补贴」",
        ],
        "新的在前"
    );
}

// ---------------------------------------------------------------------------
// 停用被拒（总纲 WP32 的验收之一）
// ---------------------------------------------------------------------------

/// 停用带公式的预置项目（固定工资）被拒：卡片里按钮的下面画着服务层的原话，库里不变、没有日志；不带公式的预置项目
/// （驻村补贴）同样不能停。换选一行或点掉说明，它就消失。
#[gpui_kit::test]
fn disabling_an_item_with_a_formula_is_refused(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_rules(cx);
    let before = items(&service);
    let logged = item_audit(&service).len();
    show_items_card(window, cx);

    // ---- 带公式的预置项目：固定工资 ----
    assert_eq!(
        item(&service, preset::FIXED_WAGE).formula,
        Some(PayFormula::FixedFromAnnual),
        "固定工资带着公式"
    );
    select(window, &page, cx, preset::FIXED_WAGE);
    click(window, id("item-toggle"), cx);
    let refused = format!(
        "「{}」是程序要用到的项目，不能停用",
        item(&service, preset::FIXED_WAGE).name
    );
    assert_eq!(
        page_state(&page, cx, |page, _| page.item_refusal().map(str::to_string)).as_deref(),
        Some(refused.as_str()),
        "拒绝的话是服务层的原话"
    );
    look(window, cx, |window, _| {
        let alert = window.find(id("item-refusal"));
        assert!(alert.visible(), "卡片里画着被拒的说明");
        let button = window.find(id("item-toggle")).bounds();
        assert!(
            alert.bounds().top() >= button.bottom(),
            "被拒的说明画在操作按钮的下面：按钮 {button:?}，说明 {:?}",
            alert.bounds()
        );
    });
    assert_eq!(
        item(&service, preset::FIXED_WAGE).status,
        ItemStatus::Active,
        "库里不变"
    );
    assert_eq!(
        page_state(&page, cx, |page, _| page.items().to_vec()),
        before,
        "页面上的清单不变"
    );
    assert_eq!(item_audit(&service).len(), logged, "被拒不记日志");

    // ---- 不带公式的预置项目同样不能停（它是程序要用到的） ----
    assert_eq!(
        item(&service, preset::VILLAGE_ALLOWANCE).formula,
        None,
        "驻村补贴不带公式"
    );
    select(window, &page, cx, preset::VILLAGE_ALLOWANCE);
    assert!(
        page_state(&page, cx, |page, _| page.item_refusal().map(str::to_string)).is_none(),
        "换选一行，上一次被拒的说明消失"
    );
    look(window, cx, |window, _| {
        assert!(window.try_find(id("item-refusal")).is_none());
    });
    click(window, id("item-toggle"), cx);
    assert_eq!(
        page_state(&page, cx, |page, _| page.item_refusal().map(str::to_string)).as_deref(),
        Some(
            format!(
                "「{}」是程序要用到的项目，不能停用",
                item(&service, preset::VILLAGE_ALLOWANCE).name
            )
            .as_str()
        )
    );
    assert_eq!(
        item(&service, preset::VILLAGE_ALLOWANCE).status,
        ItemStatus::Active,
        "库里不变"
    );
    assert_eq!(item_audit(&service).len(), logged, "被拒不记日志");

    // ---- 点掉说明条 ----
    click_in(window, "item-refusal", id("close"), cx);
    assert!(
        page_state(&page, cx, |page, _| page.item_refusal().map(str::to_string)).is_none(),
        "点掉之后说明消失"
    );
    look(window, cx, |window, _| {
        assert!(window.try_find(id("item-refusal")).is_none());
    });
}

// ---------------------------------------------------------------------------
// 两个项目抢同一个公式被拒（总纲 WP32 的验收之一）
// ---------------------------------------------------------------------------

/// 自定义项目选“按公式算”才有公式可选：没选公式就保存，服务层说它必须有一个；选了预置的「应发工资」占着的公式槽，
/// 服务层说清是谁在用——两句话都画在公式那一栏的下面，对话框不关、什么都不写。改成“手工录入”之后公式一栏回到只读，
/// 保存成功。
#[gpui_kit::test]
fn two_items_cannot_share_a_formula(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_rules(cx);
    let before = items(&service);
    let logged = item_audit(&service).len();
    let holder = before
        .iter()
        .find(|item| item.formula == Some(PayFormula::Gross))
        .expect("预置的项目里有一个带着“应发工资”的公式");

    let form = open_add(window, &page, cx);
    assert!(
        !form_state(&form, cx, |form, cx| form.picks_formula(cx)),
        "数值来源还没选“按公式算”，公式一栏不是下拉"
    );
    look(window, cx, |window, _| {
        assert!(window.find(id("item-formula")).visible());
        assert!(window.find(under("item-formula", "-note")).visible());
        assert_eq!(
            window.find(id("item-formula")).value(),
            Some("—"),
            "没有公式时写着“—”"
        );
    });
    edit(window, &form, cx, |form, window, cx| {
        form.type_name("另一个应发", window, cx);
        form.pick_kind(PayItemKind::Earning.as_str(), window, cx);
        form.pick_source(PaySource::Formula.as_str(), window, cx);
    });
    assert!(
        form_state(&form, cx, |form, cx| form.picks_formula(cx)),
        "选了“按公式算”，公式一栏是下拉"
    );

    // ---- 选了“按公式算”却没选公式 ----
    save(window, cx);
    assert!(dialog_open(window, cx), "被拒时对话框不关");
    problem_under(window, "item-formula", "公式没选", cx);
    assert_eq!(
        form_state(&form, cx, |form, _| form
            .problem_of("item-formula")
            .map(str::to_string))
        .as_deref(),
        Some(
            "数值来源是「按公式算」的项目必须有一个公式；不是按公式算的项目，请把数值来源改成别的"
        ),
        "文字是服务层的原话"
    );

    // ---- 选“应发工资”的公式槽：预置的「应发工资」正占着 ----
    edit(window, &form, cx, |form, window, cx| {
        form.pick_formula(PayFormula::Gross.as_str(), window, cx);
    });
    look(window, cx, |window, _| {
        assert!(
            window.try_find(under("item-formula", "-problem")).is_none(),
            "选了公式，上一句提示消失"
        );
    });
    save(window, cx);
    assert!(dialog_open(window, cx), "被拒时对话框不关");
    problem_under(window, "item-formula", "公式被占", cx);
    assert_eq!(
        form_state(&form, cx, |form, _| form
            .problem_of("item-formula")
            .map(str::to_string))
        .as_deref(),
        Some(
            format!(
                "这个公式已经由「{}」在用，同一个公式只能有一个启用的项目",
                holder.name
            )
            .as_str()
        ),
        "说清是谁在用"
    );
    assert_eq!(items(&service), before, "什么都不写");
    assert_eq!(item_audit(&service).len(), logged, "被拒不记日志");

    // ---- 改成“手工录入”：公式一栏回到只读的“—”，保存成功 ----
    edit(window, &form, cx, |form, window, cx| {
        form.pick_source(PaySource::Manual.as_str(), window, cx);
    });
    assert!(!form_state(&form, cx, |form, cx| form.picks_formula(cx)));
    look(window, cx, |window, _| {
        assert!(
            window.try_find(under("item-formula", "-problem")).is_none(),
            "内容一改，提示消失"
        );
        assert_eq!(window.find(id("item-formula")).value(), Some("—"));
    });
    save(window, cx);
    assert!(!dialog_open(window, cx), "保存成功后对话框关掉");
    let after = items(&service);
    assert_eq!(after.len(), before.len() + 1);
    let added = after.last().cloned().expect("新增的排在最后");
    assert_eq!(added.name, "另一个应发");
    assert_eq!(added.source, PaySource::Manual);
    assert_eq!(added.formula, None, "手工录入的项目没有公式");
}

// ---------------------------------------------------------------------------
// “这一项照发不计税”的提醒（总纲 WP32 的验收之一；3.4 的说明）
// ---------------------------------------------------------------------------

/// 发放项不计入应发工资、计税属性又是“与计税无关”时，表单里给一句提醒“这一项照发不计税”，画在计税属性下面；
/// 勾上“计入应发工资”或把计税属性改成“计入应税收入”它就消失；提醒不拦保存——带着它保存成功，库里就是
/// “不计入应发、与计税无关”。类别不是发放项时没有这一句；预置的公式发放项去掉“计入应发”同样提醒。
#[gpui_kit::test]
fn an_earning_outside_gross_and_untaxed_gets_a_hint_and_can_still_be_saved(
    cx: &mut TestAppContext,
) {
    let (window, service, _shell, page) = open_rules(cx);
    let hint = |form: &Entity<ItemForm>, cx: &mut TestAppContext| -> Option<String> {
        form_state(form, cx, |form, cx| {
            form.untaxed_hint(cx).map(str::to_string)
        })
    };

    // ---- 新增一个发放项、手工录入：没勾“计入应发工资”，提醒就在 ----
    let form = open_add(window, &page, cx);
    edit(window, &form, cx, |form, window, cx| {
        form.type_name("高温津贴", window, cx);
        form.pick_kind(PayItemKind::Earning.as_str(), window, cx);
        form.pick_source(PaySource::Manual.as_str(), window, cx);
    });
    assert!(
        hint(&form, cx).is_some_and(|text| text.contains("这一项照发不计税")),
        "发放项、不计入应发、与计税无关：提醒“这一项照发不计税”"
    );
    look(window, cx, |window, _| {
        let line = window.find(under("item-tax-attribute", "-hint"));
        assert!(line.visible(), "提醒画出来了");
        line_under(
            window,
            under("item-tax-attribute", "-hint"),
            id("item-tax-attribute"),
            "提醒画在计税属性下面",
        );
    });
    // 勾上“计入应发工资”：提醒消失
    edit(window, &form, cx, |form, _, cx| form.set_in_gross(true, cx));
    assert!(hint(&form, cx).is_none());
    look(window, cx, |window, _| {
        assert!(
            window
                .try_find(under("item-tax-attribute", "-hint"))
                .is_none(),
            "勾了“计入应发工资”，提醒消失"
        );
    });
    save(window, cx);
    assert!(!dialog_open(window, cx), "保存成功后对话框关掉");
    let code = items(&service).last().expect("新增的排在最后").code.clone();
    assert!(item(&service, &code).in_gross);

    // ---- 修改：去掉“计入应发工资”，提醒回来；带着提醒照样能保存 ----
    let form = open_edit(window, &page, cx, &code);
    edit(window, &form, cx, |form, _, cx| {
        form.set_in_gross(false, cx)
    });
    assert!(hint(&form, cx).is_some(), "去掉“计入应发工资”，提醒回来");
    look(window, cx, |window, _| {
        assert!(window.find(under("item-tax-attribute", "-hint")).visible());
    });
    save(window, cx);
    assert!(
        !dialog_open(window, cx),
        "提醒不拦保存：带着它保存，对话框关掉"
    );
    let saved = item(&service, &code);
    assert!(!saved.in_gross, "库里就是不计入应发");
    assert_eq!(
        saved.tax_attribute,
        TaxAttribute::None,
        "计税属性仍是与计税无关"
    );

    // ---- 把计税属性改成“计入应税收入”：提醒消失 ----
    let form = open_edit(window, &page, cx, &code);
    edit(window, &form, cx, |form, window, cx| {
        form.pick_tax_attribute(TaxAttribute::Taxable.as_str(), window, cx)
    });
    assert!(hint(&form, cx).is_none(), "计税了，就不算照发不计税");
    look(window, cx, |window, _| {
        assert!(
            window
                .try_find(under("item-tax-attribute", "-hint"))
                .is_none()
        );
    });
    cancel(window, cx);
    assert!(!dialog_open(window, cx), "取消关掉对话框");

    // ---- 类别改成扣款项：不是发放项，没有这一句 ----
    let form = open_edit(window, &page, cx, &code);
    edit(window, &form, cx, |form, window, cx| {
        form.pick_kind(PayItemKind::Deduction.as_str(), window, cx)
    });
    assert!(hint(&form, cx).is_none(), "扣款项不提醒这一句");
    cancel(window, cx);

    // ---- 预置的公式发放项（固定工资）去掉“计入应发工资”同样提醒；勾回来就消失 ----
    let form = open_edit(window, &page, cx, preset::FIXED_WAGE);
    assert!(
        form_state(&form, cx, |form, _| form.is_locked()),
        "预置的项目，类别、数值来源、公式只读"
    );
    edit(window, &form, cx, |form, _, cx| {
        form.set_in_gross(false, cx)
    });
    assert!(
        hint(&form, cx).is_some(),
        "预置的发放项去掉“计入应发工资”同样提醒"
    );
    edit(window, &form, cx, |form, _, cx| form.set_in_gross(true, cx));
    assert!(hint(&form, cx).is_none());
    cancel(window, cx);
    assert!(
        item(&service, preset::FIXED_WAGE).in_gross,
        "取消之后库里不变"
    );
}

// ---------------------------------------------------------------------------
// 改名后工资表的列名跟着变（总纲 WP32 的验收之一）
// ---------------------------------------------------------------------------

/// 修改预置项目：类别、数值来源、公式三栏只读（光标进得去、打字改不动，下面写着原因），其余能改；改名之后服务层里
/// 名称变了、编码和那三样没变，有日志；切到工资表页，那一列的列名跟着变。改顺序之后清单和工资表的列都跟着挪；
/// 顺序不是整数被界面拦下、画在顺序那一栏的下面。
#[gpui_kit::test]
fn renaming_an_item_renames_the_column(cx: &mut TestAppContext) {
    let ((window, service, shell, page), month) = open_rules_with_a_month(cx);
    let logged = item_audit(&service).len();
    let count = items(&service).len();
    let original = item(&service, preset::VILLAGE_ALLOWANCE);

    // ---- 修改预置项目 ----
    let form = open_edit(window, &page, cx, preset::VILLAGE_ALLOWANCE);
    assert!(form_state(&form, cx, |form, _| form.is_locked()));
    assert_eq!(
        form_state(&form, cx, |form, cx| form.typed_text("item-name", cx)),
        original.name,
        "带出现在的名称"
    );
    look(window, cx, |window, _| {
        for (field, value) in [
            ("item-kind", PayItemKind::Earning.label()),
            ("item-source", PaySource::Manual.label()),
        ] {
            let control = window.find(id(field));
            assert!(control.visible());
            assert_eq!(control.value(), Some(value), "{field}一栏是只读的说明");
            let note = window.find(under(field, "-note"));
            assert!(note.visible(), "{field}下面写着不能改的原因");
            line_under(window, under(field, "-note"), id(field), "只读的说明");
        }
        assert!(
            window.find(under("item-formula", "-note")).visible(),
            "公式一栏下面写着哪些能改"
        );
        assert!(
            window.try_find(id("item-code")).is_none(),
            "修改的表单里也没有编码一栏"
        );
    });
    // 只读：点进去打字改不动
    type_into(window, id("item-kind"), "扣款项", cx);
    look(window, cx, |window, _| {
        assert_eq!(
            window.find(id("item-kind")).value(),
            Some(PayItemKind::Earning.label()),
            "预置项目的类别打字改不动"
        );
    });
    // 改导出列（小写的列字母存成大写）、取整方式、说明；名称用真打字改
    edit(window, &form, cx, |form, window, cx| {
        form.type_export_column("x", window, cx);
        form.pick_rounding(Rounding::TenYuan(RoundMethod::Floor).as_str(), window, cx);
        form.type_note("测试：编造的说明", window, cx);
    });
    type_into(window, id("item-name"), "驻村工作补贴", cx);
    save(window, cx);
    assert!(
        !dialog_open(window, cx),
        "保存成功后对话框关掉：{:?}",
        form_state(&form, cx, |form, _| form.form_problem().map(str::to_string))
    );

    let renamed = item(&service, preset::VILLAGE_ALLOWANCE);
    assert_eq!(renamed.name, "驻村工作补贴", "名称改了");
    assert_eq!(renamed.id, original.id);
    assert_eq!(renamed.code, original.code, "编码不变");
    assert!(renamed.builtin);
    assert_eq!(
        (renamed.kind, renamed.source, renamed.formula),
        (original.kind, original.source, original.formula),
        "预置项目的类别、数值来源、公式没变"
    );
    assert_eq!(renamed.export_column, "X", "导出列存成大写");
    assert_eq!(renamed.rounding, Rounding::TenYuan(RoundMethod::Floor));
    assert_eq!(renamed.note, "测试：编造的说明");
    assert_eq!(items(&service).len(), count, "没有多出一项");
    let log = item_audit(&service);
    assert_eq!(log.len(), logged + 1);
    assert_eq!(log[0].summary, "修改工资项目「驻村工作补贴」");
    assert_eq!(log[0].entity_id, original.code);

    // ---- 工资表的列名跟着变 ----
    let payroll = cx.update(|cx| shell.read(cx).pages().payroll.clone());
    go(window, &shell, cx, Page::Payroll);
    let columns = payroll_columns(window, &payroll, cx);
    let position = columns
        .iter()
        .position(|(code, _)| code == preset::VILLAGE_ALLOWANCE)
        .expect("工资表里有驻村补贴这一列");
    assert_eq!(
        columns[position].1, "驻村工作补贴",
        "工资表页面的列名跟着变"
    );
    // 服务层给工资表页面的项目清单里也是新名称（按编码找：页面的列比清单多一列自己的"本月计发"）
    let shown = cx.update(|cx| {
        payroll.read(cx).view().and_then(|view| {
            view.items
                .iter()
                .find(|item| item.code == preset::VILLAGE_ALLOWANCE)
                .map(|item| item.name.clone())
        })
    });
    assert_eq!(
        shown,
        Some("驻村工作补贴".to_string()),
        "服务层给工资表页面的也是新名称"
    );
    look(window, cx, |window, _| {
        // 表头上画出来的名字（这一列在横向滚动区里，滚出可视范围时登记不到，那就只看列的定义）
        if let Some(header) = window.try_find(ElementId::from(("col-header", position))) {
            assert_eq!(header.label(), Some("驻村工作补贴"));
        }
    });

    // ---- 改顺序：考勤扣款挪到最后，清单和工资表的列都跟着挪 ----
    go(window, &shell, cx, Page::PayRules);
    let last_sort = items(&service)
        .iter()
        .map(|item| item.sort_order)
        .max()
        .unwrap_or(0);
    let form = open_edit(window, &page, cx, preset::ATTENDANCE_DEDUCTION);
    edit(window, &form, cx, |form, window, cx| {
        form.type_sort(&(last_sort + 1).to_string(), window, cx)
    });
    save(window, cx);
    assert!(!dialog_open(window, cx));
    assert_eq!(
        items(&service).last().map(|item| item.code.as_str()),
        Some(preset::ATTENDANCE_DEDUCTION),
        "清单里考勤扣款挪到最后"
    );
    go(window, &shell, cx, Page::Payroll);
    let columns = payroll_columns(window, &payroll, cx);
    assert_eq!(
        columns.last().map(|(code, _)| code.as_str()),
        Some(preset::ATTENDANCE_DEDUCTION),
        "工资表的列跟着挪"
    );
    // 考勤扣款原来排在驻村补贴前面：它挪走之后驻村补贴往前挪了一列，列名还是改过的
    let moved = columns
        .iter()
        .position(|(code, _)| code == preset::VILLAGE_ALLOWANCE)
        .expect("工资表里还有驻村补贴这一列");
    assert_eq!(moved + 1, position, "驻村补贴往前挪了一列");
    assert_eq!(
        columns[moved].1,
        "驻村工作补贴",
        "{} 的列名还是改过的",
        month.display()
    );

    // ---- 顺序不是整数被界面拦下，画在顺序那一栏的下面 ----
    go(window, &shell, cx, Page::PayRules);
    let form = open_edit(window, &page, cx, preset::ATTENDANCE_DEDUCTION);
    type_into(window, id("item-sort"), "三", cx);
    save(window, cx);
    assert!(dialog_open(window, cx), "顺序不是整数，对话框不关");
    problem_under(window, "item-sort", "顺序不是整数", cx);
    assert_eq!(
        form_state(&form, cx, |form, _| form
            .problem_of("item-sort")
            .map(str::to_string))
        .as_deref(),
        Some("顺序要填 0 或正整数（现在填的是「三」）")
    );
    assert_eq!(
        item(&service, preset::ATTENDANCE_DEDUCTION).sort_order,
        last_sort + 1,
        "被拒时什么都不写"
    );
    cancel(window, cx);
}

// ---------------------------------------------------------------------------
// 无障碍叠画（界面分册 6.1：对话框的叠画测试归做它的包）
// ---------------------------------------------------------------------------

/// 模拟读屏软件接入之后，页面上带着工资项目的表，再叠上项目的表单：修改预置项目（三栏只读的样子）、带着"照发不计税"
/// 提醒的那一帧、带着出错说明的那一帧、新增的空表单、"按公式算"时多出来的公式下拉；最后再和历史版本对话框（它里面
/// 也有一张表）同屏。有重复编号时引擎里会 panic。
#[gpui_kit::test]
fn dialogs_stack_on_the_page_with_unique_accessibility_ids(cx: &mut TestAppContext) {
    let (window, _service, _shell, page) = open_rules(cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    draw(window, cx);
    show_items_card(window, cx);
    draw(window, cx);

    // 修改预置项目：三栏只读
    let form = open_edit(window, &page, cx, preset::FIXED_WAGE);
    draw(window, cx);
    // 带着"照发不计税"的提醒
    edit(window, &form, cx, |form, _, cx| {
        form.set_in_gross(false, cx)
    });
    draw(window, cx);
    look(window, cx, |window, _| {
        assert!(
            window.find(under("item-tax-attribute", "-hint")).visible(),
            "这一帧里画着提醒"
        );
    });
    // 带着出错说明（名称清空后保存）
    clear_input(window, id("item-name"), cx);
    save(window, cx);
    draw(window, cx);
    look(window, cx, |window, _| {
        assert!(
            window.find(under("item-name", "-problem")).visible(),
            "这一帧里画着出错的说明"
        );
    });
    cancel(window, cx);
    assert!(!dialog_open(window, cx));
    draw(window, cx);

    // 新增：空表单、两处"没选"的说明
    let form = open_add(window, &page, cx);
    draw(window, cx);
    save(window, cx);
    draw(window, cx);
    look(window, cx, |window, _| {
        for field in ["item-kind", "item-source"] {
            assert!(
                window.find(under(field, "-problem")).visible(),
                "{field}下面画着“没选”的说明"
            );
        }
    });
    // 选"按公式算"：多出公式的下拉
    edit(window, &form, cx, |form, window, cx| {
        form.pick_source(PaySource::Formula.as_str(), window, cx)
    });
    draw(window, cx);
    cancel(window, cx);
    draw(window, cx);

    // 页面的清单表和历史版本对话框里的表同屏（两张表的根节点都是组件库写死的 "table"）
    look(window, cx, |window, cx| {
        page.update(cx, |page, cx| {
            page.open_history(keys::FIXED_RATIO, window, cx)
        })
    });
    settle(window, cx);
    draw(window, cx);
    look(window, cx, |window, cx| {
        assert!(window.has_active_dialog(cx));
        assert!(window.find(id("rule-history-table")).visible());
        assert!(
            window.try_find(id("item-card")).is_some(),
            "页面上的工资项目卡片还画着"
        );
    });
    click(window, id("dialog-close"), cx);
    draw(window, cx);
}
