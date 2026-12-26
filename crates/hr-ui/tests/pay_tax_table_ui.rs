//! WP31 的验收：税率表与扣除标准的结构化编辑器（`hr_ui::pages::pay::tax_table`；二期开发方案 4.3 的 WP31、界面分册 2.4.3、6.2）。
//!
//! 每个用例在自己的临时目录里建一个带编造示例数据的服务（`common::sample_service`）。示例库里没有工资规则（一版都没有），
//! 所以要用到已有版本的用例先经服务层的 `save_pay_rule` 存一版，再打开页面；预扣率表的参考值直接取领域层的
//! `pay_rule::default_value`。月份一律写成"今天往前推几个月、往后推几个月"，不写死年份；金额都是说明用的数，不是任何人的
//! 真实工资；"计算和税额核对用的是新表"那条用例里登记的人和薪酬标准全是编造的。
//!
//! 出错的说明要和领域层的话逐字相同：测试里用领域层的函数（`parse_*`、`format_*`、`validate_rule`、`parse_ratio`）拼出
//! 同样的值，拿它的原话来比，不在测试里抄句子。界面不做任何换算，所以期望的输入框文字也用领域层的 `money::format_cents`
//! 和 `Decimal` 的写法现算。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，"触发"和"断言"分成两次窗口操作；
//! 程序往输入框里填值不发事件，编辑器的 `type_*` 里除了 `type_from` 都会顺手清掉这一格的提示（`type_from` 不清：
//! 年月栏有"在栏里打字"和"年历里选一个月"两条路，打字那条只有真打字的 `type_into` 测得到）。无头测试里中文字形
//! 比真实窗口窄得多，"一行放得下"这类结论这里给不出，要靠真实窗口截图。

#![cfg(windows)]

mod common;

use std::sync::Arc;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Context, ElementId, Entity, ScrollDelta, TestAppContext,
    VisualTestContext, point, px,
};
use hr_app::HrService;
use hr_app::pay::view::PayRuleView;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput};
use hr_domain::money;
use hr_domain::pay_model::{
    EnrollStatus, PayMethod, PayMonth, SalaryStandard, SalaryStandardId, SocialBase, SocialBaseId,
    SocialEnrollment, SocialEnrollmentId, SocialKind, StandardSource, TaxPeriod, codes::pay_item,
};
use hr_domain::pay_rule::{self, keys};
use hr_ui::pages::pay::rules::PayRulesPage;
use hr_ui::pages::pay::tax_table::{BracketTexts, EditorKind, Slot, StructuredEditor};
use hr_ui::{AppShell, Page};

use common::open_shell_with;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_tax_table_";

/// 无头窗口的高（`common::open_shell` 开的是 1366 × 768）。
const WINDOW_HEIGHT: f32 = 768.;

/// 生效月份会动到已经建了的月份时的提醒（界面分册 2.4.1；参数行和编辑器共用这一句）。
const FROM_HINT: &str = "这一版改了之后，生效月份之后的编辑中的月份都按新值重算（工资表会提示“结果不是最新的”）；已封账的月份不变。";

/// 编造的身份证号（校验位是对的，人不存在的）：登记测试用的员工时用，同一期 `pay_payroll.rs`。
const FAKE_ID_NUMBER: &str = "000000199001010018";

type Opened = (
    AnyWindowHandle,
    Arc<HrService>,
    gpui_kit::Entity<AppShell>,
    gpui_kit::Entity<PayRulesPage>,
);

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

/// 今天往前（负数）或往后（正数）推 `plus` 个月的年月。
fn month(plus: i32) -> YearMonth {
    let base = YearMonth::of(hr_domain::clock::today());
    YearMonth::from_index(base.index() + plus).expect("月份有效")
}

/// `YYYY-MM-DD` 文本换成日期。
fn day(text: &str) -> hr_domain::civil::Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

/// 某个参数某个部件的元素编号（界面分册 2.4.1：`rule-` 加键，点换成连字符，加后缀）。
fn id(key: &str, suffix: &str) -> ElementId {
    ElementId::from(format!("rule-{}{suffix}", key.replace('.', "-")))
}

/// 某个编辑器里不随行变的部件的编号。
fn fixed(kind: EditorKind, suffix: &str) -> ElementId {
    ElementId::from(format!("{}{suffix}", prefix(kind)))
}

/// 编辑器里某一行的编号。
fn row(kind: EditorKind, row: usize) -> ElementId {
    ElementId::from(format!("{}-row-{row}", prefix(kind)))
}

/// 编辑器里某一行某一格的编号。
fn slot(kind: EditorKind, row: usize, column: &str) -> ElementId {
    ElementId::from(format!("{}-{column}-{row}", prefix(kind)))
}

fn prefix(kind: EditorKind) -> &'static str {
    match kind {
        EditorKind::WithholdingTable => "taxtable",
        EditorKind::DeductionStandards => "dedstd",
        EditorKind::Holidays => "holidays",
    }
}

fn key_of(kind: EditorKind) -> &'static str {
    match kind {
        EditorKind::WithholdingTable => keys::WITHHOLDING_TABLE,
        EditorKind::DeductionStandards => keys::DEDUCTION_STANDARDS,
        EditorKind::Holidays => keys::HOLIDAYS,
    }
}

/// 以元给出的金额换成整数"分"（`250,000.00` → 25000000），由领域层的函数换。
fn yuan(text: &str) -> i64 {
    money::parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

/// 经服务层存一版（编造的值）。
fn save(service: &HrService, key: &str, from: YearMonth, value: &str) {
    service
        .save_pay_rule(key, from, value, "测试：编造的一版")
        .expect("保存工资规则");
}

/// 操作日志里和工资规则有关的那几条，新的在前。
fn rule_audit(service: &HrService) -> Vec<AuditEntry> {
    service
        .audit_log(None, 200)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| entry.entity_type == codes::entity::PAY_RULE)
        .collect()
}

/// 服务层此刻给的某个参数的展示结构。
fn rule_view(service: &HrService, key: &str) -> PayRuleView {
    service
        .pay_rules()
        .expect("工资规则")
        .into_iter()
        .find(|view| view.key == key)
        .unwrap_or_else(|| panic!("清单里应当有 {key}"))
}

/// 服务层此刻存的某个参数现行那一版的值文本；一版都没有是 `None`。
fn stored_value(service: &HrService, key: &str) -> Option<String> {
    rule_view(service, key).current.map(|rule| rule.value_text)
}

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn page_state<T>(
    page: &Entity<PayRulesPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&PayRulesPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

/// 读编辑器的状态。
fn editor_state<T>(
    editor: &Entity<StructuredEditor>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&StructuredEditor, &App) -> T,
) -> T {
    cx.update(|cx| get(editor.read(cx), cx))
}

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 把后台的事跑完，再画两帧。
fn settle(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.executor().run_until_parked();
    for _ in 0..2 {
        frame(window, cx);
    }
}

/// 激活无障碍之后画几帧；有重复编号时引擎里会 panic。
fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
}

/// 点页面（或开着的对话框）上的一个按钮。
fn click(window: AnyWindowHandle, target: ElementId, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(target, cx);
    });
    settle(window, cx);
}

/// 在一个输入框里打字改内容：点进去、全选、打上新文字。走的是真实的键盘输入，输入框的事件照常发出
/// （程序填值不发事件，测不到盯着事件的那部分）。
fn type_into(window: AnyWindowHandle, target: ElementId, text: &str, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(target, cx);
        window.press("ctrl-a", cx);
        window.input(text, cx);
    });
    settle(window, cx);
}

/// 把参数列表往下滚 `pixels` 像素，等滚动停稳再画一帧（滚动是动画，停稳之前位置还在变）。
/// 滚轮的量是"内容移动的方向"：往下看要给负数（组件库自己的滚动测试也是这样）。
fn scroll_list(window: AnyWindowHandle, pixels: f32, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.scroll(
            "rule-list",
            ScrollDelta::Pixels(point(px(0.), px(-pixels))),
            cx,
        );
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    frame(window, cx);
}

/// 像真人那样把列表里的某个元素滚进可视范围（每次滚一点，直到它看得见）。
fn scroll_into_view(window: AnyWindowHandle, target: ElementId, cx: &mut TestAppContext) {
    for _ in 0..30 {
        let visible = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window
                    .try_find(target.clone())
                    .is_some_and(|element| element.visible())
            })
            .expect("窗口还开着");
        if visible {
            return;
        }
        scroll_list(window, 300., cx);
    }
    panic!("滚到底也没把 {target:?} 滚进可视范围");
}

/// 让数据变更登记处通知各页面（测试里直接改了库之后用它）。
fn touch_hub(shell: &Entity<AppShell>, cx: &mut TestAppContext) {
    cx.update(|cx| {
        shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx))
    });
}

/// 出错说明要真的画出来、紧挨着画在控件下面（只查页面内部的状态发现不了"记下了却没画出来"）。
fn assert_line_under(window: &gpui_kit::Window, line: ElementId, control: ElementId, what: &str) {
    let line = window.find(line).bounds();
    let input = window.find(control).bounds();
    assert!(
        line.top() >= input.bottom() && line.top() - input.bottom() <= px(12.),
        "{what}：说明应紧挨着画在控件下面：控件 {input:?}，说明 {line:?}"
    );
}

/// 值控件的出错说明：紧挨着在控件下面，并且和控件左缘对齐。
fn assert_problem_under(
    window: &gpui_kit::Window,
    problem: ElementId,
    control: ElementId,
    what: &str,
) {
    assert_line_under(window, problem.clone(), control.clone(), what);
    let line = window.find(problem).bounds();
    let input = window.find(control).bounds();
    assert!(
        line.left() >= input.left() && line.left() - input.left() <= px(4.),
        "{what}：出错说明应和控件左缘对齐：控件 {input:?}，说明 {line:?}"
    );
}

/// 这一刻某个编辑器的对话框还画着吗（内容区的元素在不在）。
fn dialog_open(window: AnyWindowHandle, kind: EditorKind, cx: &mut TestAppContext) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(ElementId::from(kind.form_id())).is_some()
    })
    .expect("窗口还开着")
}

fn show_rules(
    window: AnyWindowHandle,
    shell: &Entity<AppShell>,
    cx: &mut TestAppContext,
) -> Entity<PayRulesPage> {
    let page = cx.update(|cx| shell.read(cx).pages().pay_rules.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::PayRules, cx));
        window.render_frame(cx);
    });
    page
}

/// 打开外壳切到工资规则页。规则页的用例都从"一项都没有"开始：示例库自带一套参考值（WP39），
/// 历史版本的对话框会把作废的版本也列出来，作废清场会留下示例的作废版，所以打开的是**空库**。
fn open_rules(cx: &mut TestAppContext) -> Opened {
    let service = common::empty_service(PREFIX);
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = show_rules(window, &shell, cx);
    (window, service, shell, page)
}

/// 先经服务层存好 `saves` 里的几版，再打开外壳切到工资规则页（同样是空库）。
fn open_rules_after(
    saves: &[(&'static str, YearMonth, &'static str)],
    cx: &mut TestAppContext,
) -> Opened {
    let service = common::empty_service(PREFIX);
    for (key, from, value) in saves {
        save(&service, key, *from, value);
    }
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = show_rules(window, &shell, cx);
    (window, service, shell, page)
}

// ---------------------------------------------------------------------------
// 编辑器的驱动
// ---------------------------------------------------------------------------

/// 页面此刻记着的编辑器（打开过才有）。
fn editor_of(page: &Entity<PayRulesPage>, cx: &mut TestAppContext) -> Entity<StructuredEditor> {
    page_state(page, cx, |page, _| page.editor().cloned()).expect("编辑器开着")
}

/// 点参数行上的「编辑…」：打开某个结构化参数的编辑器（现行那一版的内容）。
fn open_editor(
    window: AnyWindowHandle,
    page: &Entity<PayRulesPage>,
    kind: EditorKind,
    cx: &mut TestAppContext,
) -> Entity<StructuredEditor> {
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.open_structured(key_of(kind), window, cx)
        });
        window.render_frame(cx);
    });
    settle(window, cx);
    assert!(dialog_open(window, kind, cx), "编辑器的对话框开着");
    editor_of(page, cx)
}

/// 点参数行上的「按现行政策填入」：打开编辑器，各行已经是参考值。
fn open_prefilled(
    window: AnyWindowHandle,
    page: &Entity<PayRulesPage>,
    kind: EditorKind,
    cx: &mut TestAppContext,
) -> Entity<StructuredEditor> {
    assert!(
        page_state(page, cx, |page, _| page.can_fill(key_of(kind))),
        "这一项还没有值、又有参考值，才有「填入」"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.fill_reference(key_of(kind), window, cx));
        window.render_frame(cx);
    });
    settle(window, cx);
    assert!(dialog_open(window, kind, cx), "编辑器的对话框开着");
    editor_of(page, cx)
}

/// 在编辑器上调一个方法（填值、填入、加行、减行）。
fn edit(
    window: AnyWindowHandle,
    editor: &Entity<StructuredEditor>,
    cx: &mut TestAppContext,
    change: impl FnOnce(&mut StructuredEditor, &mut gpui_kit::Window, &mut Context<StructuredEditor>),
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| change(editor, window, cx));
    });
    settle(window, cx);
}

/// 点对话框里的"保存"。
fn click_save(window: AnyWindowHandle, kind: EditorKind, cx: &mut TestAppContext) {
    click(window, fixed(kind, "-save"), cx);
}

/// 预扣率表某一级的上限文字（没有上限的那一级是 `None`）。
fn up_to_text(bracket: &pay_rule::WithholdingBracket) -> Option<String> {
    bracket.up_to_cents.map(money::format_cents)
}

/// 把计算要用的参数按参考值填上，从 2020-01 起生效（发薪日两项没有参考值，计算用不到）。
fn fill_rules(service: &HrService) {
    let from = YearMonth::parse("2020-01").expect("生效月份");
    for spec in pay_rule::RULES {
        if let Some(default) = pay_rule::default_value(spec.key) {
            save(service, spec.key, from, default);
        }
    }
}

/// 登记一个在岗的新员工（进入本公司的时间是 `entry`），返回编号。姓名、工号、身份证号都是编造的；
/// 部门取示例库的第一个，人员类别取字典里启用的第一个（服务层保存前校验这两项必须有）。
fn register_employee(
    service: &HrService,
    employee_no: &str,
    name: &str,
    entry: &str,
) -> EmployeeId {
    let department = service
        .departments()
        .expect("部门的清单")
        .into_iter()
        .next()
        .expect("示例库里至少有一个部门")
        .id;
    let category = service
        .dict_options(codes::dict::PERSON_CATEGORY)
        .expect("人员类别的取值")
        .into_iter()
        .next()
        .expect("字典里至少有一个启用的人员类别")
        .0;
    let input = EmployeeInput {
        employee_no: employee_no.to_string(),
        name: name.to_string(),
        id_number: FAKE_ID_NUMBER.to_string(),
        company_entry_date: Some(day(entry)),
        first_entry_date: Some(day(entry)),
        department_id: Some(department),
        category_code: Some(category),
        employment_status: codes::status::ON_DUTY.to_string(),
        ..EmployeeInput::default()
    };
    let mut employee = Employee::new(input);
    service.save_employee(&mut employee).expect("登记员工");
    employee.id
}

/// 给一个人登记六个险种的参保和基数（S10：示例库启用了社保自动计算，新登记的人不登记参保
/// 就算不出工资）。全部本单位缴、基数按下限 4,403.00、自 2026-01 起一直有效（金额编造）。
fn enroll_all_kinds(service: &HrService, employee: EmployeeId) {
    let from = YearMonth::parse("2026-01").expect("生效月份");
    for kind in SocialKind::ALL {
        let mut enrollment = SocialEnrollment {
            id: SocialEnrollmentId(0),
            employee_id: employee,
            kind,
            status: EnrollStatus::Own,
            start_month: from,
            end_month: None,
            note: String::from("测试：编造的参保"),
            voided: false,
        };
        service.save_enrollment(&mut enrollment).expect("登记参保");
        let mut base = SocialBase {
            id: SocialBaseId(0),
            employee_id: employee,
            kind,
            base_cents: 440_300,
            start_month: from,
            end_month: None,
            note: String::new(),
            voided: false,
        };
        service.save_social_base(&mut base).expect("登记基数");
    }
}

/// 给一个人登记一段年薪制的薪酬标准（金额是编造的数），从 2020-01 起一直有效。
fn annual_standard(service: &HrService, employee: EmployeeId, annual: &str) {
    let cents = money::parse_cents(annual)
        .expect("金额写法有效")
        .expect("不是空金额");
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: employee,
        method: PayMethod::Annual,
        effective_from: YearMonth::parse("2020-01").expect("生效月份"),
        effective_to: None,
        amount_cents: cents,
        source: StandardSource::Manual,
        note: String::from("测试：编造的标准"),
        voided: false,
    };
    service
        .save_salary_standard(&mut standard)
        .expect("保存薪酬标准");
}

// ---------------------------------------------------------------------------
// 按现行政策填入（总纲 WP31 的验收之一）
// ---------------------------------------------------------------------------

/// 「按现行政策填入」之后每一行的值等于参考值：预扣率表七级（最后一级的上限是只读的"无上限"）、扣除标准七项
/// （"大病医疗"不在字典里也原样留着）。填入的只是表单：库里一版都没有、没有日志；生效月份带成当前月；提醒画着。
/// 法定节假日没有参考值，没有「填入」，打开是空的。
#[gpui_kit::test]
fn filling_with_the_policy_puts_the_reference_in_every_row(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_rules(cx);
    let logged = rule_audit(&service).len();

    // ---- 预扣率表：参数行上的「填入」打开编辑器，各行就是参考值 ----
    let editor = open_prefilled(window, &page, EditorKind::WithholdingTable, cx);
    let reference = pay_rule::default_value(keys::WITHHOLDING_TABLE).expect("预扣率表有参考值");
    let table = pay_rule::parse_withholding_table(reference).expect("参考值是合法的预扣率表");
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.row_count()),
        table.brackets.len(),
        "参考值有几级、编辑器就有几行"
    );
    for (ix, bracket) in table.brackets.iter().enumerate() {
        assert_eq!(
            editor_state(&editor, cx, |editor, cx| editor.bracket(ix, cx)),
            Some(BracketTexts {
                up_to: up_to_text(bracket),
                rate: bracket.rate.to_string(),
                quick: money::format_cents(bracket.quick_deduction_cents),
            }),
            "第 {} 级的三个输入框里是参考值",
            ix + 1
        );
    }
    let this_month = month(0);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 画出来的输入框里就是这些值；最后一级的上限是只读的"无上限"
        assert_eq!(
            window
                .find(slot(EditorKind::WithholdingTable, 0, "up-to"))
                .value(),
            Some(
                money::format_cents(table.brackets[0].up_to_cents.expect("第一级有上限")).as_str()
            )
        );
        assert_eq!(
            window
                .find(slot(EditorKind::WithholdingTable, 0, "rate"))
                .value(),
            Some(table.brackets[0].rate.to_string().as_str())
        );
        assert_eq!(
            window
                .find(slot(
                    EditorKind::WithholdingTable,
                    table.brackets.len() - 1,
                    "up-to"
                ))
                .value(),
            Some("无上限")
        );
        // 对话框的标题下是编辑器自己，顶部有「按现行政策填入」「添加一级」，每一行末尾有「移除」
        assert!(window.find("taxtable-form").visible());
        assert!(window.find("taxtable-fill").visible());
        assert!(window.find("taxtable-add").visible());
        for ix in 0..table.brackets.len() {
            assert!(
                window.find(row(EditorKind::WithholdingTable, ix)).visible(),
                "第 {} 行画出来了",
                ix + 1
            );
            assert!(
                window
                    .find(ElementId::from(format!("taxtable-remove-{ix}")))
                    .visible(),
                "第 {} 行有「移除」",
                ix + 1
            );
        }
        // 生效月份的名称写明是税款所属期；填入之后提醒"还没有保存"
        assert!(window.find("taxtable-from").visible());
        assert!(window.find("taxtable-fill-hint").visible());
    });
    assert_eq!(
        editor_state(&editor, cx, |editor, cx| editor.from_text(cx)),
        this_month.display(),
        "填入时生效月份带成当前月"
    );
    assert!(editor_state(&editor, cx, |editor, _| editor.is_filled()));
    assert_eq!(
        editor_state(&editor, cx, |editor, cx| editor.note(cx)),
        "",
        "还没有值，说明是空的"
    );
    // 填入不写库
    assert_eq!(stored_value(&service, keys::WITHHOLDING_TABLE), None);
    assert_eq!(rule_audit(&service).len(), logged, "填入不记日志");

    // 点「取消」：对话框关掉，什么都不写
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("dialog-cancel", cx);
    });
    settle(window, cx);
    assert!(!dialog_open(window, EditorKind::WithholdingTable, cx));
    assert_eq!(stored_value(&service, keys::WITHHOLDING_TABLE), None);

    // ---- 扣除标准：同样 ----
    let editor = open_prefilled(window, &page, EditorKind::DeductionStandards, cx);
    let reference = pay_rule::default_value(keys::DEDUCTION_STANDARDS).expect("扣除标准有参考值");
    let standards = pay_rule::parse_deduction_standards(reference).expect("参考值是合法的扣除标准");
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.row_count()),
        standards.len()
    );
    let dictionary = service
        .dictionary_items(codes::dict::DEDUCTION_KIND)
        .expect("字典「扣除项目」")
        .into_iter()
        .filter(|item| item.enabled)
        .map(|item| (item.code, item.name))
        .collect::<Vec<_>>();
    for (ix, standard) in standards.iter().enumerate() {
        let texts =
            editor_state(&editor, cx, |editor, cx| editor.standard(ix, cx)).expect("有这一行");
        assert_eq!(
            texts.kind.as_deref(),
            Some(standard.kind.as_str()),
            "第 {} 行的项目",
            ix + 1
        );
        assert_eq!(
            texts.amount,
            standard
                .monthly_cents
                .map_or_else(String::new, money::format_cents),
            "第 {} 行的参考标准",
            ix + 1
        );
        assert_eq!(texts.note, standard.note, "第 {} 行的说明", ix + 1);
        // 下拉里是字典里启用的取值；这一行用的项目不在字典里时（参考值里的"大病医疗"）也列出来，不会被悄悄换掉
        for (code, name) in &dictionary {
            assert!(
                texts.kind_options.iter().any(|(value, _)| value == code),
                "第 {} 行的下拉里有字典里的「{name}」",
                ix + 1
            );
        }
        if !dictionary.iter().any(|(code, _)| code == &standard.kind) {
            assert!(
                texts
                    .kind_options
                    .iter()
                    .any(|(value, _)| value == &standard.kind),
                "第 {} 行用的「{}」不在字典里，下拉里也要有它",
                ix + 1,
                standard.kind
            );
        }
    }
    assert_eq!(stored_value(&service, keys::DEDUCTION_STANDARDS), None);
    assert_eq!(rule_audit(&service).len(), logged, "填入不记日志");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("dedstd-fill").visible());
        assert!(window.find("dedstd-add").visible());
        assert!(window.find("dedstd-fill-hint").visible());
        window.click("dialog-cancel", cx);
    });
    settle(window, cx);
    assert!(!dialog_open(window, EditorKind::DeductionStandards, cx));

    // ---- 法定节假日：没有参考值，参数行上没有「填入」，编辑器里也没有；打开是空的 ----
    assert!(!page_state(&page, cx, |page, _| page.can_fill(keys::HOLIDAYS)));
    let editor = open_editor(window, &page, EditorKind::Holidays, cx);
    assert_eq!(
        editor_state(&editor, cx, |editor, cx| editor.holidays_text(cx)),
        ""
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("holidays-text").visible());
        assert!(
            window.try_find("holidays-fill").is_none(),
            "没有参考值就没有「填入」"
        );
        assert!(
            window.try_find("holidays-add").is_none(),
            "法定节假日没有行"
        );
        assert!(window.try_find("holidays-remove-0").is_none());
        assert!(window.find("holidays-from").visible());
    });
    assert_eq!(
        editor_state(&editor, cx, |editor, cx| editor.from_text(cx)),
        "",
        "没有现行的一版，生效月份空着待填"
    );
}

/// 参数行上的「编辑…」打开的是现行那一版的内容（生效月份、说明也从它带出）；按 Esc 关掉之后还能再打开。
#[gpui_kit::test]
fn the_edit_button_opens_the_current_version_and_escape_lets_it_reopen(cx: &mut TestAppContext) {
    let past = month(-6);
    // 存一版，说明写上：编辑器要把现行这一版的生效月份、说明一起带出来
    let service = common::sample_service(PREFIX);
    service
        .save_pay_rule(
            keys::WITHHOLDING_TABLE,
            past,
            pay_rule::WITHHOLDING_TABLE_JSON,
            "测试：依据某份编造的文件",
        )
        .expect("保存工资规则");
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = show_rules(window, &shell, cx);

    // 真的点页面上的按钮（参数行在列表下面，先滚进去）
    scroll_into_view(window, id(keys::WITHHOLDING_TABLE, "-edit"), cx);
    click(window, id(keys::WITHHOLDING_TABLE, "-edit"), cx);
    let editor = editor_of(&page, cx);
    assert_eq!(editor_state(&editor, cx, |editor, _| editor.row_count()), 7);
    assert_eq!(
        editor_state(&editor, cx, |editor, cx| editor.from_text(cx)),
        past.display()
    );
    assert_eq!(
        editor_state(&editor, cx, |editor, cx| editor.note(cx)),
        "测试：依据某份编造的文件"
    );
    assert!(!editor_state(&editor, cx, |editor, _| editor.is_filled()));

    // Esc 关掉
    let _unused = cx.update_window(window, |_, window, cx| {
        window.press("escape", cx);
    });
    settle(window, cx);
    assert!(!dialog_open(window, EditorKind::WithholdingTable, cx));
    assert_eq!(
        stored_value(&service, keys::WITHHOLDING_TABLE),
        Some(pay_rule::WITHHOLDING_TABLE_JSON.to_string()),
        "关掉不改库"
    );

    // 再打开
    click(window, id(keys::WITHHOLDING_TABLE, "-edit"), cx);
    let editor = editor_of(&page, cx);
    assert_eq!(editor_state(&editor, cx, |editor, _| editor.row_count()), 7);
}

// ---------------------------------------------------------------------------
// 减掉最后一级不能保存（总纲 WP31 的验收之二）
// ---------------------------------------------------------------------------

/// 移除最后一级（没有上限的那一级）之后保存：领域层拦住——最后一级（原来的第六级）有上限；那句话画在第六级的上限
/// 下面、输入框描红，没有写库、没有日志。把这一级的上限清空（表示没有上限）之后就能保存，存下来的是六级。
#[gpui_kit::test]
fn removing_the_last_bracket_cannot_be_saved(cx: &mut TestAppContext) {
    let past = month(-6);
    let (window, service, _shell, page) = open_rules_after(
        &[(
            keys::WITHHOLDING_TABLE,
            past,
            pay_rule::WITHHOLDING_TABLE_JSON,
        )],
        cx,
    );
    let logged = rule_audit(&service).len();
    let editor = open_editor(window, &page, EditorKind::WithholdingTable, cx);
    assert_eq!(editor_state(&editor, cx, |editor, _| editor.row_count()), 7);

    // 领域层对"减掉最后一级"的说法：用它的函数拼出同样的值文本，拿它的原话
    let mut removed = pay_rule::parse_withholding_table(pay_rule::WITHHOLDING_TABLE_JSON)
        .expect("参考值是合法的预扣率表");
    removed.brackets.pop();
    let expected = pay_rule::validate_rule(
        keys::WITHHOLDING_TABLE,
        &pay_rule::format_withholding_table(&removed),
    )
    .expect_err("最后一级有上限，领域层不认")
    .message;

    click(window, ElementId::from("taxtable-remove-6"), cx);
    assert_eq!(editor_state(&editor, cx, |editor, _| editor.row_count()), 6);
    let last = editor_state(&editor, cx, |editor, cx| editor.bracket(5, cx)).expect("有第六级");
    assert_eq!(
        last.up_to.as_deref(),
        Some("960,000.00"),
        "原来倒数第二级现在是最后一级，上限是能改的输入框"
    );
    assert_eq!(last.rate, "0.35");

    click_save(window, EditorKind::WithholdingTable, cx);
    assert!(
        dialog_open(window, EditorKind::WithholdingTable, cx),
        "保存被拦住，对话框留着"
    );
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        Some((5, Slot::UpTo, expected.clone())),
        "领域层的那句话记在第六级的上限下面"
    );
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.problem()),
        None
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let problem = ElementId::from("taxtable-up-to-5-problem");
        assert!(window.find(problem.clone()).visible(), "出错说明画出来了");
        assert_problem_under(
            window,
            problem,
            slot(EditorKind::WithholdingTable, 5, "up-to"),
            "第六级的上限",
        );
    });
    // 没写库
    assert_eq!(
        stored_value(&service, keys::WITHHOLDING_TABLE),
        Some(pay_rule::WITHHOLDING_TABLE_JSON.to_string())
    );
    assert_eq!(
        rule_view(&service, keys::WITHHOLDING_TABLE).versions.len(),
        1
    );
    assert_eq!(rule_audit(&service).len(), logged, "没保存就不记日志");

    // 把第六级的上限清空（这一级就没有上限了），那一格的提示消失，保存通过
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_bracket(5, Slot::UpTo, "", window, cx)
    });
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        None
    );
    click_save(window, EditorKind::WithholdingTable, cx);
    assert!(
        !dialog_open(window, EditorKind::WithholdingTable, cx),
        "保存成功，对话框关掉"
    );
    assert!(page_state(&page, cx, |page, _| page.editor().is_none()));

    let mut expected_table = removed;
    expected_table.brackets[5].up_to_cents = None;
    let stored = stored_value(&service, keys::WITHHOLDING_TABLE).expect("存下来了");
    assert_eq!(
        pay_rule::parse_withholding_table(&stored).expect("存的是合法的预扣率表"),
        expected_table,
        "存下来的是六级，最后一级没有上限"
    );
    assert_eq!(rule_audit(&service).len(), logged + 1, "保存记一条日志");
    // 页面上这一行的概括跟着变
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .find(id(keys::WITHHOLDING_TABLE, "-summary"))
                .label()
                .is_some_and(|label| label.starts_with("共 6 级（自 ")),
            "页面上显示共 6 级"
        );
    });
}

/// 减到一级都没有也不能保存：领域层的话画在整个表单下面。
#[gpui_kit::test]
fn removing_every_bracket_cannot_be_saved_either(cx: &mut TestAppContext) {
    let past = month(-6);
    let (window, service, _shell, page) = open_rules_after(
        &[(
            keys::WITHHOLDING_TABLE,
            past,
            pay_rule::WITHHOLDING_TABLE_JSON,
        )],
        cx,
    );
    let editor = open_editor(window, &page, EditorKind::WithholdingTable, cx);
    for _ in 0..7 {
        click(window, ElementId::from("taxtable-remove-0"), cx);
    }
    assert_eq!(editor_state(&editor, cx, |editor, _| editor.row_count()), 0);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("taxtable-empty").visible(),
            "一级都没有时有一句说明"
        );
    });

    click_save(window, EditorKind::WithholdingTable, cx);
    // 领域层对"一级都没有"的说法
    let expected = pay_rule::validate_rule(keys::WITHHOLDING_TABLE, "[]")
        .expect_err("一级都没有，领域层不认")
        .message;
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.problem()),
        Some(expected),
        "对不到某一格的问题记在整个表单上"
    );
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        None
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("taxtable-problem").visible());
    });
    assert_eq!(
        stored_value(&service, keys::WITHHOLDING_TABLE),
        Some(pay_rule::WITHHOLDING_TABLE_JSON.to_string()),
        "没写库"
    );
}

// ---------------------------------------------------------------------------
// 保存后计算和税额核对用的是新表（总纲 WP31 的验收之三）
// ---------------------------------------------------------------------------

/// 在编辑器里把预扣率表换成"只有一级、预扣率 0"之后保存：重新计算，每个人的个税都是 0，税额核对里的系统数
/// 也是 0；换表之前同一个人的个税大于 0。整条路走的是界面（打开编辑器、减行、填值、点保存）。
#[gpui_kit::test]
fn saving_a_new_table_is_used_by_the_tax_check(cx: &mut TestAppContext) {
    // 规则按参考值（含参考的预扣率表）从 2020-01 起；登记一个在岗的人和一段年薪制标准；建下一个月的工资表
    let service = common::sample_service(PREFIX);
    fill_rules(&service);
    let employee = register_employee(&service, "TAX01", "测试甲", "2015-07-01");
    annual_standard(&service, employee, "180000.00");
    // 示例库启用了社保自动计算（S10）：新登记的人要带着参保和基数才算得出工资
    enroll_all_kinds(&service, employee);
    let period_month = service.next_period_defaults().expect("预填值").month;
    service
        .create_period(
            period_month,
            period_month.0.first_day().expect("这个月的 1 日"),
            None,
        )
        .expect("新建工资月份");
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = show_rules(window, &shell, cx);

    // 换表之前：按参考的预扣率表算，这个人的个税大于 0
    service.calculate_payroll(period_month).expect("计算");
    let tax_of = |service: &HrService| -> Option<i64> {
        service
            .payroll(period_month)
            .expect("工资表")
            .lines
            .iter()
            .find(|line| line.employee_id == employee)
            .expect("这个人在工资表里")
            .amounts
            .get(pay_item::INCOME_TAX)
            .copied()
            .flatten()
    };
    let before = tax_of(&service).expect("算出来有个税这一格");
    assert!(
        before > 0,
        "参考的预扣率表下这个人的个税大于 0（实际 {before} 分）"
    );

    // 在编辑器里换成只有一级、预扣率 0：减掉前六级，剩下一级的预扣率填 0、速算扣除数填 0.00
    let editor = open_editor(window, &page, EditorKind::WithholdingTable, cx);
    assert_eq!(editor_state(&editor, cx, |editor, _| editor.row_count()), 7);
    for _ in 0..6 {
        click(window, ElementId::from("taxtable-remove-0"), cx);
    }
    assert_eq!(editor_state(&editor, cx, |editor, _| editor.row_count()), 1);
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_bracket(0, Slot::Rate, "0", window, cx);
        editor.type_bracket(0, Slot::Quick, "0.00", window, cx);
    });
    click_save(window, EditorKind::WithholdingTable, cx);
    assert!(
        !dialog_open(window, EditorKind::WithholdingTable, cx),
        "保存成功，对话框关掉：{:?}",
        editor_state(&editor, cx, |editor, _| {
            (
                editor.problem(),
                editor.field_problem(),
                editor.from_problem(),
            )
        })
    );
    let stored = stored_value(&service, keys::WITHHOLDING_TABLE).expect("存下来了");
    let table = pay_rule::parse_withholding_table(&stored).expect("存的是合法的预扣率表");
    assert_eq!(table.brackets.len(), 1, "存下来的只有一级");
    assert_eq!(table.brackets[0].up_to_cents, None);
    assert_eq!(table.brackets[0].rate.to_string(), "0");
    assert_eq!(table.brackets[0].quick_deduction_cents, 0);

    // 重新计算：这个人的个税是 0；税额核对里的系统数、生效的数也都是 0
    service
        .calculate_payroll(period_month)
        .expect("换表之后再计算");
    assert_eq!(tax_of(&service), Some(0), "换表之后个税是 0");
    let check = service.tax_check(period_month).expect("税额核对");
    assert!(!check.rows.is_empty(), "核对表里有计发的人");
    // 算不出来的人没有个税那一格（是空的），算得出来的人都是 0：换表之后不再有大于 0 的
    for row in &check.rows {
        assert_eq!(
            row.system_cents.unwrap_or(0),
            0,
            "{}（{}）的系统数",
            row.name,
            row.employee_no
        );
        assert_eq!(
            row.stored_cents.unwrap_or(0),
            0,
            "{}（{}）生效的数",
            row.name,
            row.employee_no
        );
    }
    let mine = check
        .rows
        .iter()
        .find(|row| row.employee_id == employee)
        .expect("登记的这个人在核对表里");
    assert_eq!(
        (mine.system_cents, mine.stored_cents),
        (Some(0), Some(0)),
        "税额核对给这个人的系统数、生效的数都是 0：用的是新表"
    );
}

// ---------------------------------------------------------------------------
// 逐格的校验：文字来自领域层，画在出错的那一格下面
// ---------------------------------------------------------------------------

/// 预扣率填了 1.5、速算扣除数填了不是金额的字、上限没有大于前一级：各是领域层的那句话，画在各自那一格下面，
/// 没写库；在出错的格里打字改对，那一格的提示就消失，另一格的还在。
#[gpui_kit::test]
fn each_bracket_problem_is_the_domain_s_wording_under_its_own_cell(cx: &mut TestAppContext) {
    let past = month(-6);
    let (window, service, _shell, page) = open_rules_after(
        &[(
            keys::WITHHOLDING_TABLE,
            past,
            pay_rule::WITHHOLDING_TABLE_JSON,
        )],
        cx,
    );
    let logged = rule_audit(&service).len();
    let editor = open_editor(window, &page, EditorKind::WithholdingTable, cx);

    // 第 2 级的预扣率填 1.5、第 3 级的速算扣除数填"abc"、第 2 级的上限填成和第 1 级一样
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_bracket(1, Slot::Rate, "1.5", window, cx);
        editor.type_bracket(2, Slot::Quick, "abc", window, cx);
        editor.type_bracket(1, Slot::UpTo, "36,000.00", window, cx);
    });
    click_save(window, EditorKind::WithholdingTable, cx);
    // 领域层的话：先遇到的是第 2 级的上限（没有大于前一级）
    let mut out_of_order = pay_rule::parse_withholding_table(pay_rule::WITHHOLDING_TABLE_JSON)
        .expect("参考值是合法的预扣率表");
    out_of_order.brackets[1].up_to_cents = out_of_order.brackets[0].up_to_cents;
    let order_message = pay_rule::validate_rule(
        keys::WITHHOLDING_TABLE,
        &pay_rule::format_withholding_table(&out_of_order),
    )
    .expect_err("上限没有大于前一级")
    .message;
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        Some((1, Slot::UpTo, order_message.clone())),
        "第 2 级上限的话来自领域层"
    );
    assert!(
        order_message.contains("第 2 级"),
        "领域层的话里带着级次：{order_message}"
    );

    // 改对第 2 级的上限：这一格的提示消失；下一次保存轮到第 2 级的预扣率
    type_into(
        window,
        slot(EditorKind::WithholdingTable, 1, "up-to"),
        "144,000.00",
        cx,
    );
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        None
    );
    click_save(window, EditorKind::WithholdingTable, cx);
    let rate_message = pay_rule::parse_ratio("1.5")
        .expect_err("预扣率不能大于 1")
        .message;
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        Some((1, Slot::Rate, format!("第 2 级的预扣率：{rate_message}"))),
        "预扣率认不出来是领域层 parse_ratio 的话，前面带上是第几级的哪一格"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_problem_under(
            window,
            ElementId::from("taxtable-rate-1-problem"),
            slot(EditorKind::WithholdingTable, 1, "rate"),
            "第 2 级的预扣率",
        );
        assert!(
            window
                .try_find(ElementId::from("taxtable-up-to-1-problem"))
                .is_none(),
            "改对了的那一格不再画提示"
        );
    });

    // 改对预扣率；下一次保存轮到第 3 级的速算扣除数
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_bracket(1, Slot::Rate, "0.10", window, cx)
    });
    click_save(window, EditorKind::WithholdingTable, cx);
    let amount_message = money::parse_cents("abc").expect_err("不是金额").to_string();
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        Some((
            2,
            Slot::Quick,
            format!("第 3 级的速算扣除数：{amount_message}")
        )),
        "金额认不出来是领域层 money 的话"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_problem_under(
            window,
            ElementId::from("taxtable-quick-2-problem"),
            slot(EditorKind::WithholdingTable, 2, "quick"),
            "第 3 级的速算扣除数",
        );
    });

    // 都改对了就能保存
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_bracket(2, Slot::Quick, "16,920.00", window, cx)
    });
    click_save(window, EditorKind::WithholdingTable, cx);
    assert!(!dialog_open(window, EditorKind::WithholdingTable, cx));
    assert_eq!(rule_audit(&service).len(), logged + 1);
    let stored = stored_value(&service, keys::WITHHOLDING_TABLE).expect("存下来了");
    let table = pay_rule::parse_withholding_table(&stored).expect("存的是合法的预扣率表");
    // 预扣率 0.10 和 0.1 是同一个数（存的写法由领域层的 format_* 定）
    assert_eq!(
        table.brackets[1].rate,
        pay_rule::parse_ratio("0.1").expect("合法的预扣率")
    );
}

/// 「添加一级」：新的一级加在最后、没有上限；原来最后的一级变成有上限的一级，上限空着待填——不填保存时由领域层
/// 拦住（第 7 级没有上限）。补填上限、预扣率、速算扣除数之后保存，存下来八级。
#[gpui_kit::test]
fn adding_a_level_turns_the_old_top_level_into_a_bounded_one(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_rules(cx);
    let editor = open_prefilled(window, &page, EditorKind::WithholdingTable, cx);
    click(window, ElementId::from("taxtable-add"), cx);
    assert_eq!(editor_state(&editor, cx, |editor, _| editor.row_count()), 8);
    let old_top = editor_state(&editor, cx, |editor, cx| editor.bracket(6, cx)).expect("有第 7 级");
    assert_eq!(
        old_top.up_to.as_deref(),
        Some(""),
        "原来最后的一级现在要填上限"
    );
    assert_eq!(old_top.rate, "0.45");
    let new_top = editor_state(&editor, cx, |editor, cx| editor.bracket(7, cx)).expect("有第 8 级");
    assert_eq!(new_top.up_to, None, "新的一级没有上限");
    assert_eq!(
        (new_top.rate.as_str(), new_top.quick.as_str()),
        ("", ""),
        "预扣率、速算扣除数留空待填"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window
                .find(slot(EditorKind::WithholdingTable, 7, "up-to"))
                .value(),
            Some("无上限")
        );
    });

    // 不填就保存：领域层说第 7 级没有上限
    click_save(window, EditorKind::WithholdingTable, cx);
    let mut added = pay_rule::parse_withholding_table(
        pay_rule::default_value(keys::WITHHOLDING_TABLE).expect("预扣率表有参考值"),
    )
    .expect("参考值是合法的预扣率表");
    added
        .brackets
        .push(hr_domain::pay_rule::WithholdingBracket {
            up_to_cents: None,
            rate: pay_rule::parse_ratio("0").expect("合法的预扣率"),
            quick_deduction_cents: 0,
        });
    let blank_message = pay_rule::validate_rule(
        keys::WITHHOLDING_TABLE,
        &pay_rule::format_withholding_table(&added),
    )
    .expect_err("第 7 级没有上限")
    .message;
    // 编辑器里第 8 级的预扣率空着；领域层先说的是第 7 级的上限
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        Some((6, Slot::UpTo, blank_message)),
        "对不到某一格的空值也按领域层的先后顺序定位到第 7 级的上限"
    );
    assert_eq!(
        stored_value(&service, keys::WITHHOLDING_TABLE),
        None,
        "没写库"
    );

    // 补填三格
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_bracket(6, Slot::UpTo, "1,000,000.00", window, cx);
        editor.type_bracket(7, Slot::Rate, "0.50", window, cx);
        editor.type_bracket(7, Slot::Quick, "250,000.00", window, cx);
    });
    click_save(window, EditorKind::WithholdingTable, cx);
    assert!(
        !dialog_open(window, EditorKind::WithholdingTable, cx),
        "补填之后能保存：{:?}",
        editor_state(&editor, cx, |editor, _| editor.field_problem())
    );
    let stored = stored_value(&service, keys::WITHHOLDING_TABLE).expect("存下来了");
    let table = pay_rule::parse_withholding_table(&stored).expect("存的是合法的预扣率表");
    assert_eq!(table.brackets.len(), 8);
    assert_eq!(table.brackets[6].up_to_cents, Some(yuan("1000000.00")));
    assert_eq!(
        table.brackets[6].rate,
        pay_rule::parse_ratio("0.45").unwrap()
    );
    assert_eq!(table.brackets[7].up_to_cents, None);
    assert_eq!(
        table.brackets[7].rate,
        pay_rule::parse_ratio("0.50").unwrap()
    );
    assert_eq!(table.brackets[7].quick_deduction_cents, yuan("250000.00"));
}

// ---------------------------------------------------------------------------
// 扣除标准
// ---------------------------------------------------------------------------

/// 扣除标准逐行编辑：负数的参考标准、重复的项目各是领域层的话，画在各自那一格下面；加一行预选还没用到的项目；
/// 减一行；保存后存下来的各行和编辑器里的一样（"大病医疗"那一项没有每月标准，照旧是空的）。
#[gpui_kit::test]
fn deduction_standards_are_edited_row_by_row_and_checked_in_place(cx: &mut TestAppContext) {
    let past = month(-6);
    let (window, service, _shell, page) = open_rules_after(
        &[(
            keys::DEDUCTION_STANDARDS,
            past,
            pay_rule::DEDUCTION_STANDARDS_JSON,
        )],
        cx,
    );
    let editor = open_editor(window, &page, EditorKind::DeductionStandards, cx);
    let reference = pay_rule::parse_deduction_standards(pay_rule::DEDUCTION_STANDARDS_JSON)
        .expect("参考值合法");

    // 第 1 行的参考标准填成负数
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_standard(0, Slot::Monthly, "-5", window, cx)
    });
    click_save(window, EditorKind::DeductionStandards, cx);
    let mut negative = reference.clone();
    negative[0].monthly_cents = Some(-500);
    let negative_message = pay_rule::validate_rule(
        keys::DEDUCTION_STANDARDS,
        &pay_rule::format_deduction_standards(&negative),
    )
    .expect_err("参考标准不能是负数")
    .message;
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        Some((0, Slot::Monthly, negative_message))
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_problem_under(
            window,
            ElementId::from("dedstd-amount-0-problem"),
            slot(EditorKind::DeductionStandards, 0, "amount"),
            "第 1 行的参考标准",
        );
    });

    // 改回来，加一行：预选一个还没用到的项目（字典里的"其他扣除"），填上参考标准和说明
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_standard(0, Slot::Monthly, "2,000.00", window, cx)
    });
    click(window, ElementId::from("dedstd-add"), cx);
    assert_eq!(editor_state(&editor, cx, |editor, _| editor.row_count()), 8);
    let added = editor_state(&editor, cx, |editor, cx| editor.standard(7, cx)).expect("有第 8 行");
    let used: Vec<&str> = reference
        .iter()
        .map(|standard| standard.kind.as_str())
        .collect();
    let unused = service
        .dictionary_items(codes::dict::DEDUCTION_KIND)
        .expect("字典「扣除项目」")
        .into_iter()
        .find(|item| item.enabled && !used.contains(&item.code.as_str()))
        .expect("字典里还有一个没用到的项目");
    assert_eq!(added.kind.as_deref(), Some(unused.code.as_str()));
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_standard(7, Slot::Monthly, "123.00", window, cx);
        editor.type_standard(7, Slot::Note, "测试：编造的一项", window, cx);
    });

    // 把第 8 行的项目选成和第 1 行一样：领域层说出现了两次
    edit(window, &editor, cx, |editor, window, cx| {
        editor.select_kind(7, &reference[0].kind, window, cx)
    });
    click_save(window, EditorKind::DeductionStandards, cx);
    let mut duplicated = reference.clone();
    duplicated.push(hr_domain::pay_rule::DeductionStandard {
        kind: reference[0].kind.clone(),
        monthly_cents: Some(12_300),
        note: String::new(),
    });
    let duplicate_message = pay_rule::validate_rule(
        keys::DEDUCTION_STANDARDS,
        &pay_rule::format_deduction_standards(&duplicated),
    )
    .expect_err("项目不能重复")
    .message;
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        Some((7, Slot::Kind, duplicate_message))
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_line_under(
            window,
            ElementId::from("dedstd-kind-7-problem"),
            slot(EditorKind::DeductionStandards, 7, "kind"),
            "第 8 行的项目",
        );
    });

    // 选回"其他扣除"，减掉第 2 行，保存
    edit(window, &editor, cx, |editor, window, cx| {
        editor.select_kind(7, &unused.code, window, cx);
        editor.remove_row(1, cx);
    });
    assert_eq!(editor_state(&editor, cx, |editor, _| editor.row_count()), 7);
    click_save(window, EditorKind::DeductionStandards, cx);
    assert!(
        !dialog_open(window, EditorKind::DeductionStandards, cx),
        "改对之后能保存：{:?}",
        editor_state(&editor, cx, |editor, _| editor.field_problem())
    );
    let mut expected: Vec<hr_domain::pay_rule::DeductionStandard> = reference
        .iter()
        .filter(|standard| standard.kind != reference[1].kind)
        .cloned()
        .collect();
    expected[0].monthly_cents = Some(200_000);
    expected.push(hr_domain::pay_rule::DeductionStandard {
        kind: unused.code.clone(),
        monthly_cents: Some(12_300),
        note: "测试：编造的一项".to_string(),
    });
    let stored = stored_value(&service, keys::DEDUCTION_STANDARDS).expect("存下来了");
    assert_eq!(
        pay_rule::parse_deduction_standards(&stored).expect("存的是合法的扣除标准"),
        expected
    );
}

// ---------------------------------------------------------------------------
// 法定节假日
// ---------------------------------------------------------------------------

/// 法定节假日每行一个日期：有认不出的行时下面实时提示"认出几个日期；第几行不是日期"，保存被拦住、那句话画在输入框
/// 下面；没有填生效月份时先提示生效月份。改对之后保存，存下来的按日期先后排列、重复的只留一个。
#[gpui_kit::test]
fn holidays_are_typed_one_per_line_and_bad_lines_are_pointed_out(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_rules(cx);
    let logged = rule_audit(&service).len();
    let editor = open_editor(window, &page, EditorKind::Holidays, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find(ElementId::from("holidays-count")).visible(),
            "还没有填日期时有一句说明"
        );
    });

    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_holidays("2027-01-01\n2027-02-06\n元宵节\n2027/1/1", window, cx)
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let hint = window.find(ElementId::from("holidays-hint"));
        assert!(hint.visible(), "有认不出的行时实时提示画着");
        assert_line_under(
            window,
            ElementId::from("holidays-hint"),
            ElementId::from("holidays-text"),
            "法定节假日的输入框",
        );
    });

    // 生效月份还没填：先提示生效月份
    click_save(window, EditorKind::Holidays, cx);
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.from_problem()).as_deref(),
        Some("请填写自哪个月起")
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_line_under(
            window,
            ElementId::from("holidays-from-problem"),
            ElementId::from("holidays-from"),
            "生效月份",
        );
    });

    // 填了生效月份再保存：认不出的那一行被拦住（领域层 parse_day 的话）。生效月份用上个月：
    // 页面读的"现行的一版"是按今天的月份算的，写到下个月的话这一版还不算现行，核对不到。
    // 在年月栏里真打字（不是程序填值）：打完上一次的提示消失
    let from = month(-1).display();
    type_into(window, ElementId::from("holidays-from"), &from, cx);
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.from_problem()),
        None,
        "在年月栏里打字，上一次的提示消失"
    );
    click_save(window, EditorKind::Holidays, cx);
    let bad = hr_domain::dates::parse_day("元宵节", "holiday")
        .expect_err("不是日期")
        .message;
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        Some((0, Slot::Holidays, format!("第 3 行不是日期：{bad}"))),
        "认不出的那一行带着行号，原因来自领域层"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_line_under(
            window,
            ElementId::from("holidays-text-problem"),
            ElementId::from("holidays-text"),
            "法定节假日的输入框",
        );
    });
    assert_eq!(stored_value(&service, keys::HOLIDAYS), None, "没写库");
    assert_eq!(rule_audit(&service).len(), logged);

    // 去掉认不出的那一行（重复的日期留着）：能保存，存下来的去过重、按先后排列
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_holidays("2027-02-06\n2027-01-01\n2027/1/1", window, cx)
    });
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.field_problem()),
        None
    );
    click_save(window, EditorKind::Holidays, cx);
    assert!(!dialog_open(window, EditorKind::Holidays, cx));
    let stored = stored_value(&service, keys::HOLIDAYS).expect("存下来了");
    assert_eq!(
        stored,
        pay_rule::format_holidays(&[day("2027-02-06"), day("2027-01-01"), day("2027-01-01"),]),
        "存下来的由领域层的 format_holidays 写出：两个日期、先后排列"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find(id(keys::HOLIDAYS, "-summary")).label(),
            Some(format!("2 个日期（自 {from} 起）").as_str())
        );
    });
}

// ---------------------------------------------------------------------------
// 生效月份
// ---------------------------------------------------------------------------

/// 生效月份必填、要是年月：没填、认不出都画在年月栏下面，光标放过去，没写库。在年月栏里打字改了月份（真打字，
/// 不是程序填值），上一次的提示消失、不再画着；填对了才往下校验值，保存成功。
#[gpui_kit::test]
fn a_missing_or_unreadable_effective_month_is_reported_under_the_month_field(
    cx: &mut TestAppContext,
) {
    let (window, service, _shell, page) = open_rules(cx);
    let editor = open_prefilled(window, &page, EditorKind::WithholdingTable, cx);
    assert!(!editor_state(&editor, cx, |editor, cx| editor.from_text(cx)).is_empty());

    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_from("", window, cx)
    });
    click_save(window, EditorKind::WithholdingTable, cx);
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.from_problem()).as_deref(),
        Some("请填写自哪个月起")
    );
    assert!(
        dialog_open(window, EditorKind::WithholdingTable, cx),
        "没填生效月份不能保存"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_line_under(
            window,
            ElementId::from("taxtable-from-problem"),
            ElementId::from("taxtable-from"),
            "生效月份",
        );
    });

    // 在年月栏里打字：上一次的提示消失，那一行不再画着
    type_into(window, ElementId::from("taxtable-from"), "2027-13", cx);
    assert_eq!(
        editor_state(&editor, cx, |editor, cx| editor.from_text(cx)),
        "2027-13",
        "打进去的字在栏里"
    );
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.from_problem()),
        None,
        "在年月栏里打字，上一次的提示消失"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find(ElementId::from("taxtable-from-problem"))
                .is_none(),
            "提示不再画着"
        );
    });
    click_save(window, EditorKind::WithholdingTable, cx);
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.from_problem()).as_deref(),
        Some("自哪个月起要写成 2027-01 这样的年月（现在填的是「2027-13」）")
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_line_under(
            window,
            ElementId::from("taxtable-from-problem"),
            ElementId::from("taxtable-from"),
            "生效月份",
        );
    });
    assert_eq!(
        stored_value(&service, keys::WITHHOLDING_TABLE),
        None,
        "没写库"
    );

    // 改对了（还是在年月栏里打字）：提示消失，值是填入的参考值，保存成功
    let from = month(-2).display();
    type_into(window, ElementId::from("taxtable-from"), &from, cx);
    assert_eq!(
        editor_state(&editor, cx, |editor, _| editor.from_problem()),
        None,
        "提示里写着旧内容的那一条也消失"
    );
    click_save(window, EditorKind::WithholdingTable, cx);
    assert!(
        !dialog_open(window, EditorKind::WithholdingTable, cx),
        "保存成功，对话框关掉"
    );
    let stored = stored_value(&service, keys::WITHHOLDING_TABLE).expect("存下来了");
    assert_eq!(
        pay_rule::parse_withholding_table(&stored).expect("存的是合法的预扣率表"),
        pay_rule::parse_withholding_table(pay_rule::WITHHOLDING_TABLE_JSON)
            .expect("参考值是合法的预扣率表"),
        "存下来的是填入的参考值"
    );
}

/// 年月栏有两条改月份的路：在栏里打字、在年历里选一个月。两条路都要清掉它下面上一次的提示；只是打开年历、又点回
/// 输入框把它关掉，月份没变，提示留着。三个编辑器的年月栏都一样。（评审 2026-12-25：原来只盯着"年历里选"那条路，
/// 打字不清；这里一律真打字，编辑器的 `type_from` 是程序填值、不清提示。）
#[gpui_kit::test]
fn both_ways_of_changing_the_effective_month_clear_its_message(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_rules(cx);
    let this_year = hr_domain::clock::today().year();
    for kind in [
        EditorKind::WithholdingTable,
        EditorKind::DeductionStandards,
        EditorKind::Holidays,
    ] {
        let editor = open_editor(window, &page, kind, cx);
        assert!(
            editor_state(&editor, cx, |editor, cx| editor.from_text(cx)).is_empty(),
            "{kind:?}：示例库里一版都没有，生效月份空着"
        );
        let from_problem =
            |cx: &mut TestAppContext| editor_state(&editor, cx, |editor, _| editor.from_problem());
        click_save(window, kind, cx);
        assert_eq!(
            from_problem(cx).as_deref(),
            Some("请填写自哪个月起"),
            "{kind:?}：空着保存被拦住"
        );
        assert!(dialog_open(window, kind, cx));

        // 年历里选一个月：程序填值、输入框不发事件，靠年月栏自己的通知——提示消失
        click(window, fixed(kind, "-from-pick"), cx);
        click(window, fixed(kind, "-from-month-3"), cx);
        assert_eq!(
            editor_state(&editor, cx, |editor, cx| editor.from_text(cx)),
            format!("{this_year}-03"),
            "{kind:?}：年历里选中的月份写进了栏里"
        );
        assert_eq!(from_problem(cx), None, "{kind:?}：年历里选了月份，提示消失");

        // 认不出的写法（真打字），保存被拦住
        type_into(window, fixed(kind, "-from"), "2027-13", cx);
        click_save(window, kind, cx);
        let unreadable = "自哪个月起要写成 2027-01 这样的年月（现在填的是「2027-13」）";
        assert_eq!(
            from_problem(cx).as_deref(),
            Some(unreadable),
            "{kind:?}：认不出的年月被拦住"
        );

        // 只是打开年历、又点回输入框把它关掉：月份没变，提示留着
        click(window, fixed(kind, "-from-pick"), cx);
        assert_eq!(
            from_problem(cx).as_deref(),
            Some(unreadable),
            "{kind:?}：只打开年历不算月份变了"
        );
        click(window, fixed(kind, "-from"), cx);
        let _unused = cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find(fixed(kind, "-from-month-3")).is_none(),
                "{kind:?}：点回输入框，年历关掉了"
            );
        });
        assert_eq!(
            from_problem(cx).as_deref(),
            Some(unreadable),
            "{kind:?}：关掉年历不算月份变了"
        );
        let _unused = cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_line_under(
                window,
                fixed(kind, "-from-problem"),
                fixed(kind, "-from"),
                "生效月份",
            );
        });

        // 在栏里打字：提示消失，那一行不再画着
        type_into(window, fixed(kind, "-from"), "2037-03", cx);
        assert_eq!(
            editor_state(&editor, cx, |editor, cx| editor.from_text(cx)),
            "2037-03",
            "{kind:?}：打进去的字在栏里"
        );
        assert_eq!(from_problem(cx), None, "{kind:?}：在年月栏里打字，提示消失");
        let _unused = cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find(fixed(kind, "-from-problem")).is_none(),
                "{kind:?}：提示不再画着"
            );
        });

        // 一次都没保存成功：库里还是一版都没有。取消，换下一个编辑器
        assert_eq!(
            stored_value(&service, key_of(kind)),
            None,
            "{kind:?}：没写库"
        );
        click(window, ElementId::from("dialog-cancel"), cx);
        assert!(!dialog_open(window, kind, cx));
    }
    assert!(rule_audit(&service).is_empty(), "没有日志");
}

/// 参数行上的年月栏是同一个缺口（评审顺带核实的：`rules.rs` 的 `listen_row` 原来也只盯着"年历里选"那条路）。
/// 发薪日没有参考值、生效月份必填，拿它试：空着保存被拦住；在栏里真打字之后上一次的提示消失、不再画着，改对了能保存。
#[gpui_kit::test]
fn typing_in_a_parameter_row_s_month_field_clears_its_message(cx: &mut TestAppContext) {
    let (window, _service, _shell, page) = open_rules(cx);
    let save_button = id(keys::PAY_DAY, "-save");
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_value(keys::PAY_DAY, "15", window, cx)
        });
    });
    // 发薪日在第 11 行，窗口里看不见：像真人那样先滚过去再点「保存」
    scroll_into_view(window, save_button.clone(), cx);
    click(window, save_button.clone(), cx);
    assert_eq!(
        page_state(&page, cx, |page, _| page.from_problem_of(keys::PAY_DAY)).as_deref(),
        Some("请填写自哪个月起")
    );
    assert_eq!(
        page_state(&page, cx, |page, _| page.current_value(keys::PAY_DAY)),
        None,
        "不保存"
    );

    // 在年月栏里打字（真打字）：上一次的提示消失，那一行不再画着
    type_into(window, id(keys::PAY_DAY, "-from"), "2027-13", cx);
    assert_eq!(
        page_state(&page, cx, |page, cx| page.typed_from(keys::PAY_DAY, cx)).as_deref(),
        Some("2027-13"),
        "打进去的字在栏里"
    );
    assert_eq!(
        page_state(&page, cx, |page, _| page.from_problem_of(keys::PAY_DAY)),
        None,
        "在年月栏里打字，上一次的提示消失"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find(id(keys::PAY_DAY, "-from-problem"))
                .is_none(),
            "提示不再画着"
        );
    });

    // 改对了（还是在年月栏里打字）：保存成功
    type_into(window, id(keys::PAY_DAY, "-from"), &month(-1).display(), cx);
    scroll_into_view(window, save_button.clone(), cx);
    click(window, save_button, cx);
    assert_eq!(
        page_state(&page, cx, |page, _| page.current_value(keys::PAY_DAY)),
        Some("15".to_string())
    );
    assert_eq!(
        page_state(&page, cx, |page, _| page.from_problem_of(keys::PAY_DAY)),
        None
    );
}

/// 编辑器里的生效月份会动到编辑中的月份时（值或月份改过、月份不晚于编辑中的月份里最晚的那一个）给一句橙色提醒；
/// 没改过值、或者月份在编辑中的月份之后时不提醒。
#[gpui_kit::test]
fn the_editor_flags_an_effective_month_that_reaches_an_open_month(cx: &mut TestAppContext) {
    let past = month(-6);
    let (window, service, shell, page) = open_rules_after(
        &[(
            keys::WITHHOLDING_TABLE,
            past,
            pay_rule::WITHHOLDING_TABLE_JSON,
        )],
        cx,
    );
    // 建一个编辑中的月份：税款所属期是下个月
    let tax_month = month(1);
    service
        .create_period(
            PayMonth(month(0)),
            tax_month.first_day().expect("下个月的 1 日"),
            Some(TaxPeriod(tax_month)),
        )
        .expect("新建工资月份");
    touch_hub(&shell, cx);
    settle(window, cx);

    let editor = open_editor(window, &page, EditorKind::WithholdingTable, cx);
    assert_eq!(
        editor_state(&editor, cx, |editor, cx| editor.from_hint(cx)),
        None,
        "没改过值不提醒"
    );
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_bracket(0, Slot::Rate, "0.05", window, cx)
    });
    assert_eq!(
        editor_state(&editor, cx, |editor, cx| editor.from_hint(cx)),
        Some(FROM_HINT.to_string()),
        "改了值、生效月份不晚于编辑中的月份：提醒"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let hint = window.find(ElementId::from("taxtable-from-hint"));
        assert!(hint.visible(), "提醒画在年月栏下面");
        assert_line_under(
            window,
            ElementId::from("taxtable-from-hint"),
            ElementId::from("taxtable-from"),
            "生效月份",
        );
    });
    // 生效月份改到编辑中的月份之后：不提醒（值和月份都改了才算改过，这里值仍然改过）
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_from(&month(3).display(), window, cx)
    });
    assert_eq!(
        editor_state(&editor, cx, |editor, cx| editor.from_hint(cx)),
        None,
        "生效月份在编辑中的月份之后：不提醒"
    );
}

// ---------------------------------------------------------------------------
// 版面
// ---------------------------------------------------------------------------

/// 填入之后的七级不用滚动就都在可视范围里，底部的"保存"按钮不超出窗口（真实窗口里字比这里宽，行高是一样的；
/// "一行放得下"要靠截图）。
#[gpui_kit::test]
fn seven_levels_and_the_save_button_fit_at_1366_by_768(cx: &mut TestAppContext) {
    let (window, _service, _shell, page) = open_rules(cx);
    open_prefilled(window, &page, EditorKind::WithholdingTable, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for column in ["up-to", "rate", "quick"] {
            let last = window.find(slot(EditorKind::WithholdingTable, 6, column));
            assert!(
                last.visible(),
                "第 7 级的 {column} 不用滚动就看得见：{last:?}"
            );
        }
        let from = window.find("taxtable-from");
        assert!(from.visible(), "生效月份不用滚动就看得见：{from:?}");
        let save = window.find("taxtable-save").bounds();
        assert!(
            save.bottom() <= px(WINDOW_HEIGHT),
            "保存按钮的底边不超出窗口：{save:?}"
        );
        // 说明在顶部、各行在它下面、按先后排
        let first = window
            .find(slot(EditorKind::WithholdingTable, 0, "rate"))
            .bounds();
        let last = window
            .find(slot(EditorKind::WithholdingTable, 6, "rate"))
            .bounds();
        let fill = window.find("taxtable-fill").bounds();
        assert!(fill.bottom() <= first.top(), "按钮在各行的上面");
        assert!(first.bottom() <= last.top(), "第 1 级在第 7 级的上面");
    });
}

/// 模拟读屏软件接入之后，把三个编辑器的几种状态逐个叠在页面上画：出错的说明画着的那一帧、填入之后的提醒、
/// 年历弹层开着、加了一行、法定节假日带着认不出的行。两层界面一起画时编号重复才会暴露。
#[gpui_kit::test]
fn editors_stack_on_the_page_with_unique_accessibility_ids(cx: &mut TestAppContext) {
    let past = month(-6);
    let (window, _service, _shell, page) = open_rules_after(
        &[
            (
                keys::WITHHOLDING_TABLE,
                past,
                pay_rule::WITHHOLDING_TABLE_JSON,
            ),
            (keys::HOLIDAYS, past, r#"["2027-01-01","2027-02-06"]"#),
        ],
        cx,
    );
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    draw(window, cx);

    // 预扣率表：填入参考值（提醒画着的那一帧）→ 改坏一格、保存（出错的说明画着的那一帧）→ 年历弹层开着 → 取消
    let editor = open_editor(window, &page, EditorKind::WithholdingTable, cx);
    edit(window, &editor, cx, |editor, window, cx| {
        editor.fill(window, cx)
    });
    draw(window, cx);
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_bracket(1, Slot::Rate, "1.5", window, cx)
    });
    click_save(window, EditorKind::WithholdingTable, cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .find(ElementId::from("taxtable-rate-1-problem"))
                .visible(),
            "这一帧里画出错的说明"
        );
    });
    click(window, ElementId::from("taxtable-from-pick"), cx);
    draw(window, cx);
    click(window, ElementId::from("taxtable-row-0"), cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("dialog-cancel", cx);
    });
    draw(window, cx);
    assert!(!dialog_open(window, EditorKind::WithholdingTable, cx));

    // 扣除标准：填入之后加一行，减一行
    let editor = open_prefilled(window, &page, EditorKind::DeductionStandards, cx);
    draw(window, cx);
    click(window, ElementId::from("dedstd-add"), cx);
    draw(window, cx);
    click(window, ElementId::from("dedstd-remove-1"), cx);
    draw(window, cx);
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_standard(0, Slot::Monthly, "-1", window, cx)
    });
    click_save(window, EditorKind::DeductionStandards, cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .find(ElementId::from("dedstd-amount-0-problem"))
                .visible(),
            "这一帧里画出错的说明"
        );
        window.click("dialog-cancel", cx);
    });
    draw(window, cx);

    // 法定节假日：带着认不出的行（实时提示）的那一帧，再加保存被拦住的那一帧
    let editor = open_editor(window, &page, EditorKind::Holidays, cx);
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_holidays("2027-01-01\n不是日期", window, cx)
    });
    draw(window, cx);
    edit(window, &editor, cx, |editor, window, cx| {
        editor.type_from(&month(-3).display(), window, cx)
    });
    click_save(window, EditorKind::Holidays, cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .find(ElementId::from("holidays-text-problem"))
                .visible(),
            "这一帧里画出错的说明"
        );
        window.click("dialog-cancel", cx);
    });
    draw(window, cx);
}
