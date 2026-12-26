//! WP30 的验收：工资规则页面（`hr_ui::pages::pay::rules`；二期开发方案 4.3 的 WP30、界面分册 2.4、6.2）。
//!
//! 每个用例在自己的临时目录里建一个**空库**（`common::empty_service`）：示例库自带一套参数（WP39），
//! 所以要用到已有版本的用例先经服务层的 `save_pay_rule` 存几版，再打开页面。页面上"现行的一版"按**今天**所在的月份取，
//! 所以月份一律写成"今天往前推几个月、往后推几个月"，不写死年份。比例、金额都是说明用的数，不是任何人的真实工资。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，"触发"和"断言"分成两次窗口操作；
//! 程序往输入框里填值不发事件，页面的 `type_*` 会顺手清掉上一次的提示。无头测试里中文字形比真实窗口窄得多，
//! "一行放得下"这类结论这里给不出，要靠真实窗口截图。

#![cfg(windows)]

mod common;

use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, ElementId, ScrollDelta, TestAppContext, VisualTestContext,
    point, px,
};
use hr_app::HrService;
use hr_app::pay::view::PayRuleView;
use hr_domain::dates::YearMonth;
use hr_domain::model::AuditEntry;
use hr_domain::model::codes;
use hr_domain::pay_model::{PayMonth, TaxPeriod};
use hr_domain::pay_rule::{self, RuleKind, RuleScope, keys};
use hr_ui::pages::pay::rules::PayRulesPage;
use hr_ui::{AppShell, Page};

use common::open_shell_with;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_rules_";

/// 表头 36px 加三行 44px：历史版本表的表头加几版要放得下，才算有真正的高度。
const MIN_HISTORY_TABLE_HEIGHT: f32 = 36. + 3. * 44.;

/// 无头窗口的高（`common::open_shell` 开的是 1366 × 768）。
const WINDOW_HEIGHT: f32 = 768.;

/// 作废一版的确认框里最要紧的那句（界面分册 2.4.2）。
const VOID_WARNING: &str = "作废后取值回到前一版；编辑中的月份按前一版重算，已封账的月份不变。";

/// 生效月份会动到已经建了的月份时的提醒（界面分册 2.4.1）。
const FROM_HINT: &str = "这一版改了之后，生效月份之后的编辑中的月份都按新值重算（工资表会提示“结果不是最新的”）；已封账的月份不变。";

type Opened = (
    AnyWindowHandle,
    Arc<HrService>,
    gpui_kit::Entity<AppShell>,
    gpui_kit::Entity<PayRulesPage>,
);

/// 今天往前（负数）或往后（正数）推 `plus` 个月的年月。
fn month(plus: i32) -> YearMonth {
    let base = YearMonth::of(hr_domain::clock::today());
    YearMonth::from_index(base.index() + plus).expect("月份有效")
}

/// 某个参数某个部件的元素编号（界面分册 2.4.1：`rule-` 加键，点换成连字符，加后缀）。
fn id(key: &str, suffix: &str) -> ElementId {
    ElementId::from(format!("rule-{}{suffix}", key.replace('.', "-")))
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

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn state<T>(
    page: &gpui_kit::Entity<PayRulesPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&PayRulesPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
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
}

/// 在一个输入框里打字改内容：点进去、全选、打上新文字。走的是真实的键盘输入，输入框的事件照常发出
/// （程序填值不发事件，测不到盯着事件的那部分）。
fn type_into(
    window: &mut gpui_kit::Window,
    target: impl Into<ElementId>,
    text: &str,
    cx: &mut App,
) {
    window.click(target, cx);
    window.press("ctrl-a", cx);
    window.input(text, cx);
}

/// 让数据变更登记处通知各页面（测试里直接改了库之后用它）。
fn touch_hub(shell: &gpui_kit::Entity<AppShell>, cx: &mut TestAppContext) {
    cx.update(|cx| {
        shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx))
    });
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

/// 像真人那样把列表里的某个元素滚进可视范围（每次滚一点，直到它看得见）。参数行有一多半在窗口下面，
/// 不滚就去点，点不到。
fn scroll_into_view(window: AnyWindowHandle, target: ElementId, cx: &mut TestAppContext) {
    for _ in 0..20 {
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

/// 出错说明要真的画出来、紧挨着画在控件下面（只查页面内部的状态发现不了"记下了却没画出来"）。
/// 年月栏的说明和提醒排在整个控件区的下面、和左边的值控件对齐（年月栏只有 150px 宽，一句话放不下），
/// 所以对年月栏只要求"紧挨着在下面"。
fn assert_line_under(
    window: &gpui_kit::Window,
    line: impl Into<ElementId>,
    control: impl Into<ElementId>,
    what: &str,
) {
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
    problem: impl Into<ElementId>,
    control: impl Into<ElementId>,
    what: &str,
) {
    let problem = problem.into();
    let control = control.into();
    assert_line_under(window, problem.clone(), control.clone(), what);
    let line = window.find(problem).bounds();
    let input = window.find(control).bounds();
    assert!(
        line.left() >= input.left() && line.left() - input.left() <= px(4.),
        "{what}：出错说明应和控件左缘对齐：控件 {input:?}，说明 {line:?}"
    );
}

fn show_rules(
    window: AnyWindowHandle,
    shell: &gpui_kit::Entity<AppShell>,
    cx: &mut TestAppContext,
) -> gpui_kit::Entity<PayRulesPage> {
    let page = cx.update(|cx| shell.read(cx).pages().pay_rules.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::PayRules, cx));
        window.render_frame(cx);
    });
    page
}

/// 规则页的用例都从"一项都没有"开始：示例库自带一套参考值（WP39），打开的是**空库**——
/// 历史版本的对话框会把作废的版本也列出来，作废清场会留下示例的作废版，所以不用示例库。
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

/// 这一类参数按哪一种月份取值的名称。
fn scope_label(scope: RuleScope) -> &'static str {
    match scope {
        RuleScope::PayMonth => "工资月份",
        RuleScope::TaxPeriod => "税款所属期",
        // 社保的十个键归"缴费参数"页，工资规则页不显示它们（页面把 Contribution 的行滤掉了）
        RuleScope::Contribution => "缴费月份",
    }
}

/// 工资规则页显示的键：登记清单里除社保十个键之外的全部（它们按缴费月份取值，归"缴费参数"页管，
/// 二期第 2 步开发方案 1.5；那一页建好之前页面上没有它们的行）。
fn page_rules() -> impl Iterator<Item = &'static hr_domain::pay_rule::RuleSpec> {
    pay_rule::RULES
        .iter()
        .filter(|spec| spec.scope != RuleScope::Contribution)
}

// ---------------------------------------------------------------------------
// 版面：每个键一行
// ---------------------------------------------------------------------------

/// 登记清单里的 16 个键按原顺序各有一行；卡片标题写明按哪种月份取值、各有几项；每一行有名称、按哪种月份取值、
/// 参考值、「历史版本…」，能直接填的有输入框或下拉、生效月份（"自（工资月份 / 税款所属期）"）、说明和「保存」，
/// 结构化的三项只有一句话概括和「编辑…」；现行值在控件里。
#[gpui_kit::test]
fn every_rule_has_its_own_row_with_its_current_value_and_reference(cx: &mut TestAppContext) {
    let past = month(-6);
    let (window, _service, _shell, page) = open_rules_after(
        &[
            (keys::FIXED_RATIO, past, "0.35"),
            (keys::UNION_BASE, past, "gross"),
            (keys::BASIC_DEDUCTION, past, "4800.00"),
            (
                keys::WITHHOLDING_TABLE,
                past,
                pay_rule::WITHHOLDING_TABLE_JSON,
            ),
        ],
        cx,
    );

    let listed: Vec<&'static str> = state(&page, cx, |page, _| page.keys());
    let expected: Vec<&'static str> = page_rules().map(|spec| spec.key).collect();
    assert_eq!(listed, expected, "按登记清单的顺序，一个键一行");
    assert_eq!(listed.len(), 16);
    for spec in page_rules() {
        assert_eq!(
            state(&page, cx, |page, _| page.scope_of(spec.key)),
            Some(scope_label(spec.scope)),
            "「{}」按哪种月份取值",
            spec.label
        );
    }

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("rule-list").visible());
        assert_eq!(
            window.find("rule-group-pay").label(),
            Some("工资规则（按工资月份取值），共 13 项")
        );
        assert_eq!(
            window.find("rule-group-tax").label(),
            Some("个税参数（按税款所属期取值），共 3 项")
        );
        for spec in page_rules() {
            let what = format!("「{}」", spec.label);
            let scope = scope_label(spec.scope);
            assert!(
                window.try_find(id(spec.key, "-row")).is_some(),
                "{what}没有行"
            );
            assert_eq!(window.find(id(spec.key, "-name")).label(), Some(spec.label));
            assert_eq!(
                window.find(id(spec.key, "-scope")).label(),
                Some(format!("按{scope}取值").as_str()),
                "{what}要标明按哪种月份取值"
            );
            assert_ne!(
                window.find(id(spec.key, "-history")).disabled(),
                Some(true),
                "{what}的「历史版本…」要能点"
            );
            if let RuleKind::Structured = spec.kind {
                assert!(
                    window.try_find(id(spec.key, "-value")).is_none(),
                    "{what}是结构化的，这一行没有输入框"
                );
                assert!(window.try_find(id(spec.key, "-from")).is_none());
                assert!(window.try_find(id(spec.key, "-save")).is_none());
                assert!(
                    window.try_find(id(spec.key, "-edit")).is_some(),
                    "{what}要有「编辑…」"
                );
                assert!(
                    window.try_find(id(spec.key, "-summary")).is_some(),
                    "{what}要有一句话概括"
                );
                continue;
            }
            assert!(
                window.try_find(id(spec.key, "-value")).is_some(),
                "{what}要有值的控件"
            );
            assert!(
                window.try_find(id(spec.key, "-from")).is_some(),
                "{what}要有生效月份"
            );
            assert_eq!(
                window.find(id(spec.key, "-from-label")).label(),
                Some(format!("自（{scope}）").as_str()),
                "{what}的「自」后面要写明是哪一种月份"
            );
            assert!(window.try_find(id(spec.key, "-note")).is_some());
            assert!(window.try_find(id(spec.key, "-save")).is_some());
            assert!(window.try_find(id(spec.key, "-edit")).is_none());
            // 输入框下面那句写死的说明：比例、金额、发薪日两项才有（写法要交代的），下拉类的不用
            let explained = matches!(spec.kind, RuleKind::Ratio | RuleKind::Amount)
                || matches!(spec.key, keys::PAY_DAY | keys::PAY_MONTH_LAG);
            assert_eq!(
                window.try_find(id(spec.key, "-hint")).is_some(),
                explained,
                "{what}的写法说明"
            );
            // 没改过的行「保存」是灰的
            assert_eq!(
                window.find(id(spec.key, "-save")).disabled(),
                Some(true),
                "「{}」没改过，「保存」是灰的",
                spec.label
            );
        }

        // 现行值在控件里，生效月份是现行那一版的；参考值写在名称下面（下拉类的写成人话，括号里带存库的编码）
        assert_eq!(
            window.find(id(keys::FIXED_RATIO, "-value")).value(),
            Some("0.35")
        );
        assert_eq!(
            window.find(id(keys::FIXED_RATIO, "-from")).value(),
            Some(past.display().as_str())
        );
        assert_eq!(
            window.find(id(keys::FIXED_RATIO, "-reference")).label(),
            Some("参考值：0.40")
        );
        assert_eq!(
            window.find(id(keys::UNION_BASE, "-reference")).label(),
            Some("参考值：税后工资 T（after_tax）")
        );
        assert_eq!(
            window
                .find(id(keys::UNION_ROUND_BASE, "-reference"))
                .label(),
            Some("参考值：到十元、四舍五入（ten_yuan:half_up）")
        );
        // 结构化的三项：一句话概括里数行数（预扣率表的参考值是七级）
        assert_eq!(
            window.find(id(keys::WITHHOLDING_TABLE, "-summary")).label(),
            Some(format!("共 7 级（自 {} 起）", past.display()).as_str())
        );
        assert_eq!(
            window
                .find(id(keys::DEDUCTION_STANDARDS, "-reference"))
                .label(),
            Some("参考值：共 7 项")
        );
        assert_eq!(
            window.find(id(keys::HOLIDAYS, "-summary")).label(),
            Some("还没有设置（按没有节假日处理）")
        );
        // 发薪日两项和法定节假日没有参考值，就不写参考值
        for key in [keys::PAY_DAY, keys::PAY_MONTH_LAG, keys::HOLIDAYS] {
            assert!(
                window.try_find(id(key, "-reference")).is_none(),
                "{key} 没有参考值"
            );
        }
        // 还没有值的行标着"还没有设置"，有值的行不标
        assert!(window.try_find(id(keys::HOLIDAYS, "-unset")).is_some());
        assert!(window.try_find(id(keys::FIXED_RATIO, "-unset")).is_none());
    });
}

/// 卡片按内容的自然高度排（滚动容器里的子元素禁止收缩），列表总高超出可视区、滚得动；滚到底后最后一张卡片里的行看得见、点得到。
#[gpui_kit::test]
fn cards_keep_their_natural_height_so_the_list_scrolls(cx: &mut TestAppContext) {
    let (window, _service, _shell, _page) = open_rules(cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
        let list = window.find("rule-list").bounds();
        let list_height = f32::from(list.size.height);
        let pay = f32::from(window.find("rule-group-pay").bounds().size.height);
        let tax = f32::from(window.find("rule-group-tax").bounds().size.height);
        assert!(list_height > 300., "列表的可视高 {list_height}px");
        // 13 行参数：每行至少放得下名称、控件和按钮
        assert!(
            pay >= 13. * 80.,
            "工资规则的卡片只有 {pay}px 高，行被压缩了"
        );
        assert!(tax >= 3. * 60., "个税参数的卡片只有 {tax}px 高，行被压缩了");
        assert!(
            pay + tax > list_height + 200.,
            "两张卡片总高 {}px 应明显超出列表可视高 {list_height}px，这样才滚得动",
            pay + tax
        );
        // 第一行在列表的可视范围里
        let first = window.find(id(keys::FIXED_RATIO, "-row")).bounds();
        assert!(first.top() >= list.top() && first.bottom() <= list.bottom());
        // 最后一行此刻在可视范围之外
        assert!(
            !window.find(id(keys::DEDUCTION_STANDARDS, "-row")).visible(),
            "没滚之前最后一行不该看得见"
        );
    });

    // 滚到底
    scroll_list(window, 5000., cx);
    let _unused = cx.update_window(window, |_, window, _| {
        let list = window.find("rule-list").bounds();
        let last = window.find(id(keys::DEDUCTION_STANDARDS, "-row"));
        assert!(last.visible(), "滚到底之后最后一行要看得见：{last:?}");
        let last = last.bounds();
        assert!(
            last.bottom() <= list.bottom() + px(1.),
            "滚到底之后最后一行要整个在列表里：列表 {list:?}，行 {last:?}"
        );
        assert!(
            window
                .find(id(keys::DEDUCTION_STANDARDS, "-history"))
                .visible()
        );
    });
}

// ---------------------------------------------------------------------------
// 保存
// ---------------------------------------------------------------------------

/// 保存一个值之后列表更新（现行值、生效月份是新的那一版，"保存"又灰了），操作日志里多一条"设置「…」：自 几月起"，
/// 不写值（界面分册 2.4.1、总纲 WP30 的验收）。
#[gpui_kit::test]
fn saving_a_value_updates_the_list_and_is_logged(cx: &mut TestAppContext) {
    let past = month(-6);
    let from = month(-1);
    let (window, service, _shell, page) =
        open_rules_after(&[(keys::FIXED_RATIO, past, "0.35")], cx);
    let before = rule_audit(&service).len();

    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_value(keys::FIXED_RATIO, "0.40", window, cx);
            page.type_from(keys::FIXED_RATIO, &from.display(), window, cx);
            page.type_note(keys::FIXED_RATIO, "测试：按新的办法调整", window, cx);
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            page.read(cx).is_dirty(keys::FIXED_RATIO, cx),
            "改过之后才算改了"
        );
        assert_ne!(
            window.find(id(keys::FIXED_RATIO, "-save")).disabled(),
            Some(true),
            "改过之后「保存」要能点"
        );
        window.click(id(keys::FIXED_RATIO, "-save"), cx);
    });
    settle(window, cx);

    // 列表更新
    assert_eq!(
        state(&page, cx, |page, _| page.current_value(keys::FIXED_RATIO)),
        Some("0.40".to_string())
    );
    assert_eq!(
        state(&page, cx, |page, _| page.current_from(keys::FIXED_RATIO)),
        Some(from)
    );
    assert_eq!(
        state(&page, cx, |page, cx| page
            .typed_value(keys::FIXED_RATIO, cx)),
        Some("0.40".to_string())
    );
    assert_eq!(
        state(&page, cx, |page, cx| page.typed_note(keys::FIXED_RATIO, cx)),
        Some("测试：按新的办法调整".to_string())
    );
    assert!(!state(&page, cx, |page, cx| page.is_dirty(keys::FIXED_RATIO, cx)));

    // 库里：两版，现行的是上个月那一版
    let view = rule_view(&service, keys::FIXED_RATIO);
    assert_eq!(view.versions.len(), 2);
    let current = view.current.expect("有现行的一版");
    assert_eq!(current.value_text, "0.40");
    assert_eq!(current.effective_from, from);
    assert_eq!(current.note, "测试：按新的办法调整");

    // 日志：多一条，不写值
    let audit = rule_audit(&service);
    assert_eq!(audit.len(), before + 1);
    let entry = &audit[0];
    assert_eq!(entry.action, codes::audit::PARAMETER);
    assert_eq!(entry.entity_type, codes::entity::PAY_RULE);
    assert_eq!(entry.entity_id, keys::FIXED_RATIO);
    assert_eq!(
        entry.summary,
        format!("设置「固定工资比例」：自 {} 起", from.display())
    );
    assert!(
        !entry.summary.contains("0.40"),
        "日志不写值：{}",
        entry.summary
    );
}

/// 同一个生效月份再保存是覆盖（还是一版）；填一个更晚的月份是另存一版，旧的原样留着，页面上现行的仍是旧值
/// （生效月份在未来的那一版要到"历史版本"里看）。
#[gpui_kit::test]
fn saving_in_the_same_month_overwrites_and_a_later_month_adds_a_version(cx: &mut TestAppContext) {
    let past = month(-6);
    let later = month(2);
    let (window, service, _shell, page) =
        open_rules_after(&[(keys::FIXED_RATIO, past, "0.35")], cx);
    let before = rule_audit(&service).len();

    // 同月再存：覆盖
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_value(keys::FIXED_RATIO, "0.36", window, cx)
        });
    });
    click(window, id(keys::FIXED_RATIO, "-save"), cx);
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.version_count(keys::FIXED_RATIO)),
        1,
        "同月再存是覆盖"
    );
    assert_eq!(
        state(&page, cx, |page, _| page.current_value(keys::FIXED_RATIO)),
        Some("0.36".to_string())
    );

    // 更晚的月份：另存一版
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_value(keys::FIXED_RATIO, "0.45", window, cx);
            page.type_from(keys::FIXED_RATIO, &later.display(), window, cx);
        });
    });
    click(window, id(keys::FIXED_RATIO, "-save"), cx);
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.version_count(keys::FIXED_RATIO)),
        2,
        "更晚的月份另存一版"
    );
    let view = rule_view(&service, keys::FIXED_RATIO);
    let by_month = |month: YearMonth| {
        view.versions
            .iter()
            .find(|rule| rule.effective_from == month)
            .cloned()
            .unwrap_or_else(|| panic!("自 {month:?} 起应当有一版"))
    };
    assert_eq!(by_month(past).value_text, "0.36", "旧的原样留着");
    assert_eq!(by_month(later).value_text, "0.45");
    // 今天所在的月份用到的仍是旧的那一版；保存之后输入框回到现行的那一版
    assert_eq!(
        state(&page, cx, |page, _| page.current_value(keys::FIXED_RATIO)),
        Some("0.36".to_string())
    );
    assert_eq!(
        state(&page, cx, |page, cx| page
            .typed_value(keys::FIXED_RATIO, cx)),
        Some("0.36".to_string())
    );
    assert_eq!(
        state(&page, cx, |page, cx| page.typed_from(keys::FIXED_RATIO, cx)),
        Some(past.display())
    );
    assert!(!state(&page, cx, |page, cx| page.is_dirty(keys::FIXED_RATIO, cx)));
    assert_eq!(rule_audit(&service).len(), before + 2);

    let _unused = cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find(id(keys::FIXED_RATIO, "-save")).disabled(),
            Some(true),
            "保存之后「保存」又是灰的"
        );
    });
}

/// 保存一行不会把别的行里填了一半的内容冲掉。
#[gpui_kit::test]
fn saving_one_row_keeps_what_is_typed_in_another_row(cx: &mut TestAppContext) {
    let past = month(-6);
    let (window, _service, _shell, page) =
        open_rules_after(&[(keys::FIXED_RATIO, past, "0.35")], cx);

    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            // 绩效比例这一行先填着、不保存
            page.type_value(keys::PERFORMANCE_RATIO, "0.55", window, cx);
            page.type_from(keys::PERFORMANCE_RATIO, &month(-1).display(), window, cx);
            // 固定工资比例这一行改了就保存
            page.type_value(keys::FIXED_RATIO, "0.40", window, cx);
        });
    });
    click(window, id(keys::FIXED_RATIO, "-save"), cx);
    settle(window, cx);

    assert_eq!(
        state(&page, cx, |page, _| page.current_value(keys::FIXED_RATIO)),
        Some("0.40".to_string()),
        "固定工资比例保存了"
    );
    assert_eq!(
        state(&page, cx, |page, cx| page
            .typed_value(keys::PERFORMANCE_RATIO, cx)),
        Some("0.55".to_string()),
        "另一行里填的内容还在"
    );
    assert_eq!(
        state(&page, cx, |page, cx| page
            .typed_from(keys::PERFORMANCE_RATIO, cx)),
        Some(month(-1).display())
    );
    assert_eq!(
        state(&page, cx, |page, _| page
            .current_value(keys::PERFORMANCE_RATIO)),
        None,
        "没点保存的那一行没有写库"
    );
}

// ---------------------------------------------------------------------------
// 校验、就地提示
// ---------------------------------------------------------------------------

/// 非法值：不保存，原因写在这一行值的输入框下面（文字来自领域层）、输入框拿到光标；内容一改提示就消失，改对了能保存
/// （界面分册 2.4.1、总纲 WP30 的验收）。下拉类的参数没有选值时服务层同样拦，原因写在下拉下面。
#[gpui_kit::test]
fn an_invalid_value_is_reported_in_place(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_rules(cx);
    let before = rule_audit(&service).len();

    // 填一个超出范围的比例
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_value(keys::FIXED_RATIO, "1.5", window, cx);
            page.type_from(keys::FIXED_RATIO, &month(-1).display(), window, cx);
        });
    });
    click(window, id(keys::FIXED_RATIO, "-save"), cx);
    settle(window, cx);

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 不保存：库里还是没有值，日志里没有这一条
        assert_eq!(
            page.read(cx).current_value(keys::FIXED_RATIO),
            None,
            "非法值不保存"
        );
        assert_eq!(rule_audit(&service).len(), before);
        // 原因写在这一行的输入框下面，文字就是领域层的那一句
        let expected = pay_rule::validate_rule(keys::FIXED_RATIO, "1.5")
            .expect_err("超出范围的比例")
            .to_string();
        assert!(
            expected.contains("0 到 1") && expected.contains("1.5"),
            "{expected}"
        );
        assert_eq!(
            page.read(cx).problem_of(keys::FIXED_RATIO),
            Some(expected),
            "非法值的文字来自领域层"
        );
        assert_problem_under(
            window,
            id(keys::FIXED_RATIO, "-problem"),
            id(keys::FIXED_RATIO, "-value"),
            "比例填错",
        );
        // 光标停在出错的输入框上
        assert_eq!(
            window.find(id(keys::FIXED_RATIO, "-value")).focused(),
            Some(true)
        );
    });

    // 像真人那样把值改对：内容一改，提示就消失
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        type_into(window, id(keys::FIXED_RATIO, "-value"), "0.4", cx);
    });
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert_eq!(
            page.read(cx).problem_of(keys::FIXED_RATIO),
            None,
            "内容一改，上一次的出错说明就消失"
        );
        assert!(
            window.try_find(id(keys::FIXED_RATIO, "-problem")).is_none(),
            "出错说明也不再画"
        );
    });
    click(window, id(keys::FIXED_RATIO, "-save"), cx);
    settle(window, cx);
    assert_eq!(
        rule_view(&service, keys::FIXED_RATIO)
            .current
            .map(|rule| rule.value_text),
        Some("0.4".to_string()),
        "改对了就能保存"
    );

    // 下拉类的参数没有选值："保存"点不动（没改过）；直接调保存，服务层照样拦，原因写在下拉下面
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_from(keys::UNION_BASE, &month(-1).display(), window, cx);
            page.type_value(keys::UNION_BASE, "", window, cx);
            page.save(keys::UNION_BASE, window, cx);
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let problem = page
            .read(cx)
            .problem_of(keys::UNION_BASE)
            .expect("就地提示");
        assert!(
            problem.contains("工会经费基数取哪一项") && problem.contains("只能是"),
            "{problem}"
        );
        assert_problem_under(
            window,
            id(keys::UNION_BASE, "-problem"),
            id(keys::UNION_BASE, "-value"),
            "下拉没有选",
        );
    });
    assert_eq!(
        rule_view(&service, keys::UNION_BASE).current,
        None,
        "没选值不写库"
    );
}

/// 生效月份必填：空着就保存，原因写在年月栏下面，光标停在年月栏里；认不出的写法同样被拦；填对了能保存。
#[gpui_kit::test]
fn a_missing_effective_month_is_reported_under_the_month_field(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_rules(cx);
    let save_button = id(keys::PAY_DAY, "-save");

    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_value(keys::PAY_DAY, "15", window, cx)
        });
    });
    // 发薪日在第 11 行，窗口里看不见：像真人那样先滚过去再点「保存」
    scroll_into_view(window, save_button.clone(), cx);
    click(window, save_button.clone(), cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            page.read(cx).from_problem_of(keys::PAY_DAY),
            Some("请填写自哪个月起".to_string())
        );
        assert!(page.read(cx).problem_of(keys::PAY_DAY).is_none());
        assert_line_under(
            window,
            id(keys::PAY_DAY, "-from-problem"),
            id(keys::PAY_DAY, "-from"),
            "生效月份空着",
        );
        assert_eq!(
            window.find(id(keys::PAY_DAY, "-from")).focused(),
            Some(true)
        );
        assert_eq!(rule_view(&service, keys::PAY_DAY).current, None, "不保存");
    });

    // 认不出的写法
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_from(keys::PAY_DAY, "2027-13", window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        assert_eq!(
            page.read(cx).from_problem_of(keys::PAY_DAY),
            None,
            "改了生效月份，上一次的提示消失"
        );
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.save(keys::PAY_DAY, window, cx));
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        let problem = page
            .read(cx)
            .from_problem_of(keys::PAY_DAY)
            .expect("就地提示");
        assert!(
            problem.contains("2027-01 这样的年月") && problem.contains("2027-13"),
            "{problem}"
        );
    });
    assert_eq!(rule_view(&service, keys::PAY_DAY).current, None, "不保存");

    // 填对了
    let from = month(-1);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_from(keys::PAY_DAY, &from.display(), window, cx)
        });
    });
    scroll_into_view(window, save_button.clone(), cx);
    click(window, save_button, cx);
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.current_value(keys::PAY_DAY)),
        Some("15".to_string())
    );
    assert_eq!(
        state(&page, cx, |page, _| page.from_problem_of(keys::PAY_DAY)),
        None
    );
}

// ---------------------------------------------------------------------------
// 按现行……填入
// ---------------------------------------------------------------------------

/// 「按现行工资表填入」只把参考值和当前月份填进表单，不点保存不写库；填完提醒"还没有保存"、"保存"才亮；
/// 保存之后这一项有了值，按钮不再出现。下拉类的参数填的是参考值的编码（界面分册 2.4.1、总纲 WP30 的验收）。
#[gpui_kit::test]
fn filling_with_the_reference_does_not_write_until_saved(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_rules(cx);
    let before = rule_audit(&service).len();

    // 点第一行的「按现行工资表填入」
    click(window, id(keys::FIXED_RATIO, "-fill"), cx);
    settle(window, cx);

    // 填进表单的是参考值和当前月份；库里什么都没写
    assert_eq!(
        state(&page, cx, |page, cx| page
            .typed_value(keys::FIXED_RATIO, cx)),
        pay_rule::default_value(keys::FIXED_RATIO).map(str::to_string)
    );
    assert_eq!(
        state(&page, cx, |page, cx| page.typed_from(keys::FIXED_RATIO, cx)),
        Some(month(0).display()),
        "生效月份带出当前月份"
    );
    assert!(state(&page, cx, |page, cx| page.is_dirty(keys::FIXED_RATIO, cx)));
    assert!(state(&page, cx, |page, _| page.is_filled(keys::FIXED_RATIO)));
    assert_eq!(
        state(&page, cx, |page, _| page.current_value(keys::FIXED_RATIO)),
        None,
        "没点保存，不写库"
    );
    assert!(
        service
            .pay_rules()
            .expect("工资规则")
            .iter()
            .all(|view| { view.versions.is_empty() && view.voided.is_empty() })
    );
    assert_eq!(rule_audit(&service).len(), before, "没有日志");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 提醒"还没有保存"画在值的控件下面；"保存"亮了
        assert!(window.find(id(keys::FIXED_RATIO, "-fill-hint")).visible());
        assert_problem_under(
            window,
            id(keys::FIXED_RATIO, "-fill-hint"),
            id(keys::FIXED_RATIO, "-value"),
            "填入之后的提醒",
        );
        assert_ne!(
            window.find(id(keys::FIXED_RATIO, "-save")).disabled(),
            Some(true)
        );
    });

    // 保存之后才写库；这一项有了值，「填入」不再出现
    click(window, id(keys::FIXED_RATIO, "-save"), cx);
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.current_value(keys::FIXED_RATIO)),
        pay_rule::default_value(keys::FIXED_RATIO).map(str::to_string)
    );
    assert_eq!(rule_audit(&service).len(), before + 1);
    assert!(!state(&page, cx, |page, _| page.can_fill(keys::FIXED_RATIO)));
    assert!(!state(&page, cx, |page, _| page.is_filled(keys::FIXED_RATIO)));
    let _unused = cx.update_window(window, |_, window, _| {
        assert!(window.try_find(id(keys::FIXED_RATIO, "-fill")).is_none());
        assert!(
            window
                .try_find(id(keys::FIXED_RATIO, "-fill-hint"))
                .is_none()
        );
    });

    // 下拉类的参数：填的是参考值的编码，下拉停在对应的名称上
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.fill_reference(keys::UNION_BASE, window, cx)
        });
    });
    assert_eq!(
        state(&page, cx, |page, cx| page.typed_value(keys::UNION_BASE, cx)),
        Some("after_tax".to_string())
    );
    assert_eq!(
        state(&page, cx, |page, cx| page.typed_from(keys::UNION_BASE, cx)),
        Some(month(0).display())
    );
    assert_eq!(
        state(&page, cx, |page, _| page.current_value(keys::UNION_BASE)),
        None
    );
}

/// 个税参数的「填入」叫"按现行政策填入"，工资规则的叫"按现行工资表填入"。
#[gpui_kit::test]
fn the_fill_button_is_named_by_which_group_the_rule_is_in(cx: &mut TestAppContext) {
    let (window, _service, _shell, _page) = open_rules(cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find(id(keys::UNION_RATIO, "-fill")).label(),
            Some("按现行工资表填入")
        );
        assert_eq!(
            window.find(id(keys::BASIC_DEDUCTION, "-fill")).label(),
            Some("按现行政策填入")
        );
        assert_eq!(
            window.find(id(keys::WITHHOLDING_TABLE, "-fill")).label(),
            Some("按现行政策填入")
        );
    });
}

/// 没有参考值的三项（几号发工资、发的是哪个月的工资、法定节假日）没有「填入」按钮，直接在框里填。
#[gpui_kit::test]
fn rules_without_a_reference_have_no_fill_button(cx: &mut TestAppContext) {
    let (window, _service, _shell, page) = open_rules(cx);
    let without = [keys::PAY_DAY, keys::PAY_MONTH_LAG, keys::HOLIDAYS];
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for key in without {
            assert!(
                window.try_find(id(key, "-fill")).is_none(),
                "{key} 没有参考值，不该有「填入」"
            );
        }
        // 其余有参考值的都有（结构化的预扣率表、专项附加扣除参考标准也有）
        for spec in page_rules() {
            if !without.contains(&spec.key) {
                assert!(
                    window.try_find(id(spec.key, "-fill")).is_some(),
                    "{} 应该有「填入」",
                    spec.label
                );
            }
        }
    });
    for key in without {
        assert_eq!(state(&page, cx, |page, _| page.reference_value(key)), None);
        assert!(!state(&page, cx, |page, _| page.can_fill(key)));
    }
}

// ---------------------------------------------------------------------------
// 归期、生效月份的提醒
// ---------------------------------------------------------------------------

/// 每个参数标明按工资月份还是按税款所属期取值：工资规则 13 项、个税参数 3 项，和登记清单一致；生效月份的"自"后面
/// 写明是哪一种月份（次月发放的单位，1 月发的 12 月工资要用旧的工资比例、新的个税参数，不写明就会填错月份）。
#[gpui_kit::test]
fn a_scope_label_says_which_month_the_rule_follows(cx: &mut TestAppContext) {
    let (window, _service, _shell, page) = open_rules(cx);
    let by_scope = state(&page, cx, |page, _| {
        page.keys()
            .into_iter()
            .map(|key| page.scope_of(key).expect("取得到归期"))
            .fold([0usize; 2], |mut counts, scope| {
                counts[usize::from(scope == "税款所属期")] += 1;
                counts
            })
    });
    assert_eq!(by_scope, [13, 3], "[按工资月份的项数, 按税款所属期的项数]");

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for spec in page_rules() {
            let scope = scope_label(spec.scope);
            assert_eq!(
                window.find(id(spec.key, "-scope")).label(),
                Some(format!("按{scope}取值").as_str()),
                "「{}」",
                spec.label
            );
            assert_eq!(page.read(cx).scope_of(spec.key), Some(scope));
            if !matches!(spec.kind, RuleKind::Structured) {
                assert_eq!(
                    window.find(id(spec.key, "-from-label")).label(),
                    Some(format!("自（{scope}）").as_str()),
                    "「{}」的生效月份",
                    spec.label
                );
            }
        }
    });
}

/// 生效月份会动到已经建了的月份时给一句提醒（工资规则比工资月份、个税参数比税款所属期）：这一行填了值（见下一个用例：
/// 没改过的行不提醒）时，不晚于编辑中的月份才提醒（正好等于也提醒，那个月本身要重算），在它们之后的不提醒；
/// 没有编辑中的月份时也不提醒。
#[gpui_kit::test]
fn an_effective_month_that_reaches_an_open_month_is_flagged(cx: &mut TestAppContext) {
    let (window, service, shell, page) = open_rules(cx);

    // 空库里一个工资月份都没有：怎么填都不提醒
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_value(keys::FIXED_RATIO, "0.40", window, cx);
            page.type_from(keys::FIXED_RATIO, &month(0).display(), window, cx);
        });
    });
    assert_eq!(
        state(&page, cx, |page, cx| page
            .from_hint_of(keys::FIXED_RATIO, cx)),
        None,
        "没有建过工资月份，不用提醒"
    );

    // 建一个编辑中的月份：工资月份是本月，税款所属期是下个月（次月发放）
    let open_month = month(0);
    let tax_month = month(1);
    service
        .create_period(
            PayMonth(open_month),
            tax_month.first_day().expect("下个月的 1 日"),
            Some(TaxPeriod(tax_month)),
        )
        .expect("新建工资月份");
    touch_hub(&shell, cx);
    settle(window, cx);

    // 工资规则：生效月份不晚于本月就提醒，下个月起不提醒
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_from(keys::FIXED_RATIO, &month(0).display(), window, cx)
        });
    });
    assert_eq!(
        state(&page, cx, |page, cx| page
            .from_hint_of(keys::FIXED_RATIO, cx)),
        Some(FROM_HINT.to_string()),
        "生效月份等于编辑中的月份：提醒"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let hint = window.find(id(keys::FIXED_RATIO, "-from-hint"));
        assert!(hint.visible(), "提醒要画出来：{hint:?}");
        assert_line_under(
            window,
            id(keys::FIXED_RATIO, "-from-hint"),
            id(keys::FIXED_RATIO, "-from"),
            "生效月份的提醒",
        );
        page.update(cx, |page, cx| {
            page.type_from(keys::FIXED_RATIO, &month(1).display(), window, cx)
        });
    });
    assert_eq!(
        state(&page, cx, |page, cx| page
            .from_hint_of(keys::FIXED_RATIO, cx)),
        None,
        "生效月份在编辑中的月份之后：不用提醒"
    );
    let _unused = cx.update_window(window, |_, window, _| {
        assert!(
            window
                .try_find(id(keys::FIXED_RATIO, "-from-hint"))
                .is_none()
        );
    });

    // 个税参数比的是税款所属期：下个月（那个月份的税款所属期）提醒，再往后不提醒（这一项还没有值，填了值才算改过）
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_value(keys::BASIC_DEDUCTION, "4800.00", window, cx);
            page.type_from(keys::BASIC_DEDUCTION, &tax_month.display(), window, cx)
        });
    });
    assert_eq!(
        state(&page, cx, |page, cx| page
            .from_hint_of(keys::BASIC_DEDUCTION, cx)),
        Some(FROM_HINT.to_string()),
        "个税参数按税款所属期比"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_from(keys::BASIC_DEDUCTION, &month(2).display(), window, cx)
        });
    });
    assert_eq!(
        state(&page, cx, |page, cx| page
            .from_hint_of(keys::BASIC_DEDUCTION, cx)),
        None
    );
}

/// 提醒只跟着"这一行改没改"走：库里有了规则、也建了月份之后，没改过的行不挂提醒——不然现行版的生效月份早于
/// 编辑中的月份时，多半每一行都常驻一句橙色的话，真正要紧的那一次反而看不出。改了值才出现，改回原样又消失；
/// 只改说明不提醒（取值没变，月份不用重算）；另存一版到编辑中的月份之后也不提醒。
#[gpui_kit::test]
fn the_effective_month_hint_only_shows_while_the_value_is_changed(cx: &mut TestAppContext) {
    let past = month(-6);
    let (window, service, shell, page) = open_rules_after(&[(keys::FIXED_RATIO, past, "0.40")], cx);
    // 建一个编辑中的月份，比现行那一版的生效月份晚
    let open_month = month(0);
    let tax_month = month(1);
    service
        .create_period(
            PayMonth(open_month),
            tax_month.first_day().expect("下个月的 1 日"),
            Some(TaxPeriod(tax_month)),
        )
        .expect("新建工资月份");
    touch_hub(&shell, cx);
    settle(window, cx);

    // 没改过：现行这一版的生效月份早于编辑中的月份，也不提醒
    assert_eq!(
        state(&page, cx, |page, _| page.current_from(keys::FIXED_RATIO)),
        Some(past)
    );
    assert!(!state(&page, cx, |page, cx| page.is_dirty(keys::FIXED_RATIO, cx)));
    assert_eq!(
        state(&page, cx, |page, cx| page
            .from_hint_of(keys::FIXED_RATIO, cx)),
        None,
        "没改过的行不提醒"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find(id(keys::FIXED_RATIO, "-from-hint"))
                .is_none(),
            "没改过就不画提醒"
        );
    });

    // 改了值：提醒出现，画在年月栏下面
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_value(keys::FIXED_RATIO, "0.45", window, cx)
        });
    });
    assert_eq!(
        state(&page, cx, |page, cx| page
            .from_hint_of(keys::FIXED_RATIO, cx)),
        Some(FROM_HINT.to_string()),
        "改了值就提醒"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let hint = window.find(id(keys::FIXED_RATIO, "-from-hint"));
        assert!(hint.visible(), "提醒要画出来：{hint:?}");
        assert_line_under(
            window,
            id(keys::FIXED_RATIO, "-from-hint"),
            id(keys::FIXED_RATIO, "-from"),
            "改了值之后的提醒",
        );
    });

    // 改回原样：提醒消失
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_value(keys::FIXED_RATIO, "0.40", window, cx)
        });
    });
    assert_eq!(
        state(&page, cx, |page, cx| page
            .from_hint_of(keys::FIXED_RATIO, cx)),
        None,
        "改回原样就不提醒"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find(id(keys::FIXED_RATIO, "-from-hint"))
                .is_none(),
            "改回原样提醒就不再画"
        );
    });

    // 只改说明："保存"亮了，但取值没变，不提醒
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_note(keys::FIXED_RATIO, "测试：依据某份编造的文件", window, cx)
        });
    });
    assert!(
        state(&page, cx, |page, cx| page.is_dirty(keys::FIXED_RATIO, cx)),
        "只改说明也算改过"
    );
    assert_eq!(
        state(&page, cx, |page, cx| page
            .from_hint_of(keys::FIXED_RATIO, cx)),
        None,
        "只改说明不提醒"
    );

    // 另存一版、生效月份在编辑中的月份之后：值改了，但动不到那些月份，不提醒
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_note(keys::FIXED_RATIO, "", window, cx);
            page.type_value(keys::FIXED_RATIO, "0.50", window, cx);
            page.type_from(keys::FIXED_RATIO, &month(1).display(), window, cx);
        });
    });
    assert_eq!(
        state(&page, cx, |page, cx| page
            .from_hint_of(keys::FIXED_RATIO, cx)),
        None,
        "生效月份在编辑中的月份之后：不提醒"
    );
}

/// 结构化的三项（法定节假日、预扣率表、专项附加扣除参考标准）的行上没有「自」栏——生效月份在它们各自的编辑器里填——
/// 所以即使库里有编辑中的月份、它们又有现行的一版（生效月份不晚于那些月份），行下面也不挂生效月份的提醒；
/// 页面状态里也不给这三行建「自」栏、说明栏和值的控件。
#[gpui_kit::test]
fn structured_rows_never_show_the_effective_month_hint(cx: &mut TestAppContext) {
    let past = month(-6);
    // 参考值就是领域层的那份清单，拿它当已经保存好的一版；法定节假日没有参考值，直接给一份编造的清单
    let (window, service, shell, page) = open_rules_after(
        &[
            (keys::FIXED_RATIO, past, "0.40"),
            (
                keys::WITHHOLDING_TABLE,
                past,
                pay_rule::default_value(keys::WITHHOLDING_TABLE).expect("预扣率表有参考值"),
            ),
            (
                keys::DEDUCTION_STANDARDS,
                past,
                pay_rule::default_value(keys::DEDUCTION_STANDARDS).expect("扣除标准有参考值"),
            ),
            (keys::HOLIDAYS, past, r#"["2027-01-01","2027-02-06"]"#),
        ],
        cx,
    );
    // 建一个编辑中的月份：工资月份是本月、税款所属期是下个月，都晚于上面几版的生效月份
    let open_month = month(0);
    let tax_month = month(1);
    service
        .create_period(
            PayMonth(open_month),
            tax_month.first_day().expect("下个月的 1 日"),
            Some(TaxPeriod(tax_month)),
        )
        .expect("新建工资月份");
    touch_hub(&shell, cx);
    settle(window, cx);

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for key in [
            keys::HOLIDAYS,
            keys::WITHHOLDING_TABLE,
            keys::DEDUCTION_STANDARDS,
        ] {
            assert_eq!(
                page.read(cx).current_from(key),
                Some(past),
                "{key} 有一版现行值，生效月份早于编辑中的月份"
            );
            assert!(
                window.try_find(id(key, "-edit")).is_some(),
                "{key} 是结构化的一项"
            );
            assert!(
                window.try_find(id(key, "-from")).is_none(),
                "{key} 这一行不画「自」栏"
            );
            assert_eq!(
                page.read(cx).from_hint_of(key, cx),
                None,
                "{key} 这一行没有「自」栏，不该算出生效月份的提醒"
            );
            assert!(
                window.try_find(id(key, "-from-hint")).is_none(),
                "{key} 这一行不画生效月份的提醒"
            );
            // 页面状态里也没有给这一行建值、「自」、说明这三样控件
            assert_eq!(page.read(cx).typed_value(key, cx), None, "{key} 的值");
            assert_eq!(page.read(cx).typed_from(key, cx), None, "{key} 的生效月份");
            assert_eq!(page.read(cx).typed_note(key, cx), None, "{key} 的说明");
        }
        // 对照：同一天保存的比例参数能直接填，没改过时同样不提醒，改了值才提醒
        assert!(window.try_find(id(keys::FIXED_RATIO, "-from")).is_some());
        assert_eq!(page.read(cx).from_hint_of(keys::FIXED_RATIO, cx), None);
        page.update(cx, |page, cx| {
            page.type_value(keys::FIXED_RATIO, "0.45", window, cx)
        });
        assert_eq!(
            page.read(cx).from_hint_of(keys::FIXED_RATIO, cx),
            Some(FROM_HINT.to_string())
        );
    });
}

/// 「封账对比时"变化大"的阈值」（`pay.close_change_ratio`，修订版加的）在工资规则那 13 项里，参考值 0.10，带「填入」，
/// 填入的也只是表单。
#[gpui_kit::test]
fn the_close_change_ratio_is_one_of_the_pay_rules(cx: &mut TestAppContext) {
    let (window, _service, _shell, page) = open_rules(cx);
    let pay: Vec<&'static str> = state(&page, cx, |page, _| {
        page.keys()
            .into_iter()
            .filter(|key| page.scope_of(key) == Some("工资月份"))
            .collect()
    });
    assert_eq!(pay.len(), 13, "工资规则 13 项里有它");
    assert!(pay.contains(&keys::CLOSE_CHANGE_RATIO));
    assert_eq!(
        state(&page, cx, |page, _| page
            .reference_value(keys::CLOSE_CHANGE_RATIO)),
        Some("0.10".to_string())
    );
    assert!(state(&page, cx, |page, _| page.can_fill(keys::CLOSE_CHANGE_RATIO)));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find(id(keys::CLOSE_CHANGE_RATIO, "-fill"))
                .is_some(),
            "带「填入」"
        );
        assert_eq!(
            window
                .find(id(keys::CLOSE_CHANGE_RATIO, "-reference"))
                .label(),
            Some("参考值：0.10")
        );
        assert_eq!(
            window
                .find(id(keys::CLOSE_CHANGE_RATIO, "-from-label"))
                .label(),
            Some("自（工资月份）")
        );
    });

    // 填入的是参考值，没有写库
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.fill_reference(keys::CLOSE_CHANGE_RATIO, window, cx)
        });
    });
    assert_eq!(
        state(&page, cx, |page, cx| page
            .typed_value(keys::CLOSE_CHANGE_RATIO, cx)),
        Some("0.10".to_string())
    );
    assert_eq!(
        state(&page, cx, |page, _| page
            .current_value(keys::CLOSE_CHANGE_RATIO)),
        None
    );
}

// ---------------------------------------------------------------------------
// 历史版本、作废一版
// ---------------------------------------------------------------------------

/// 历史版本对话框按"新的在前"列出每一版（含已作废的），现行的那一版标着、不给作废；别的版本可以「作废…」：要原因，
/// 确认框是实心红、逐条列出影响范围；作废之后对话框和页面都更新，有日志，页面上的现行值不变。
#[gpui_kit::test]
fn the_history_dialog_lists_every_version_and_voids_one_with_a_reason(cx: &mut TestAppContext) {
    let oldest = month(-6);
    let middle = month(-3);
    let newest = month(3);
    let (window, service, _shell, page) = open_rules_after(
        &[
            (keys::FIXED_RATIO, oldest, "0.30"),
            (keys::FIXED_RATIO, middle, "0.35"),
            (keys::FIXED_RATIO, month(0), "0.40"),
            (keys::FIXED_RATIO, newest, "0.50"),
        ],
        cx,
    );
    let before = rule_audit(&service).len();

    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.open_history(keys::FIXED_RATIO, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(window.find("rule-history-body").visible());
        assert!(window.find("dialog-close").visible());
        // 关闭按钮整个在窗口里
        assert!(
            f32::from(window.find("dialog-close").bounds().bottom()) <= WINDOW_HEIGHT,
            "对话框的关闭按钮伸出了窗口"
        );
        // 表有真正的高度（不是只剩表头）、四行都画出来了；页面底部还有工资项目的清单表，只在历史版本表的容器里数
        let table = window
            .within(ElementId::from("rule-history-table"))
            .find("table");
        let height = f32::from(table.bounds().size.height);
        assert!(
            height >= MIN_HISTORY_TABLE_HEIGHT,
            "历史版本表只有 {height}px 高，版本没有地方画"
        );
        for row in 0usize..4 {
            assert!(
                !window.find_all(ElementId::from(("row", row))).is_empty(),
                "第 {row} 行没有画出来"
            );
        }

        let history = page.read(cx).history().expect("对话框开着").clone();
        let history = history.read(cx);
        assert_eq!(history.key(), keys::FIXED_RATIO);
        assert_eq!(history.row_count(), 4);
        // 新的在前：[0] 未来的那一版，[1] 现行，[2] [3] 旧的
        assert_eq!(
            history.version_at(0).map(|rule| rule.effective_from),
            Some(newest)
        );
        assert_eq!(
            history.version_at(3).map(|rule| rule.effective_from),
            Some(oldest)
        );
        assert!(history.is_current(1));
        assert_eq!(
            (0..4).map(|row| history.can_void(row)).collect::<Vec<_>>(),
            [true, false, true, true],
            "现行的那一版不给作废"
        );
        // 操作列：能作废的行才有「作废…」
        assert!(
            window
                .try_find(ElementId::from("rule-version-void-0"))
                .is_some()
        );
        assert!(
            window
                .try_find(ElementId::from("rule-version-void-1"))
                .is_none()
        );
        assert!(
            window
                .try_find(ElementId::from("rule-version-void-2"))
                .is_some()
        );
        assert!(
            window
                .try_find(ElementId::from("rule-version-void-3"))
                .is_some()
        );
    });

    // 作废未来的那一版：先弹要原因的确认框
    click(window, ElementId::from("rule-version-void-0"), cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        let form = page.read(cx).void_form().expect("确认框").clone();
        let impact = form.read(cx).impact();
        assert_eq!(impact[0], VOID_WARNING, "第一条是最要紧的话：{impact:?}");
        assert!(
            impact.iter().any(
                |line| line == &format!("「固定工资比例」自 {} 起的那一版。", newest.display())
            ),
            "{impact:?}"
        );
        assert!(
            impact.iter().any(|line| line.contains("记进操作日志")),
            "{impact:?}"
        );
        assert!(
            !impact.iter().any(|line| line.contains("最早")),
            "它前面还有版本，不提'最早的一版'：{impact:?}"
        );
        // 确认键是实心红的那一个，整个在窗口里
        let confirm = window.find("rule-void-confirm");
        assert_ne!(confirm.disabled(), Some(true));
        assert!(
            f32::from(confirm.bounds().bottom()) <= WINDOW_HEIGHT,
            "确认按钮伸出了窗口：{:?}",
            confirm.bounds()
        );
        // 历史版本对话框还开着（两层叠着）
        assert!(page.read(cx).history().is_some());

        // 原因空着就确认：就地提示，对话框不关，什么都没作废
        window.click("rule-void-confirm", cx);
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert_problem_under(window, "reason-text-problem", "reason-text", "作废的原因");
        assert_eq!(page.read(cx).voided_count(keys::FIXED_RATIO), 0);
        assert_eq!(rule_audit(&service).len(), before);
        form.update(cx, |form, cx| {
            form.set_reason("测试：这一版登记错了", window, cx)
        });
        window.click("rule-void-confirm", cx);
    });
    settle(window, cx);

    // 作废成功：确认框关了，历史版本对话框还开着并已更新；页面的现行值不变
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(page.read(cx).void_form().is_none(), "确认框关掉");
        assert!(window.has_active_dialog(cx), "历史版本对话框还开着");
        assert!(window.find("rule-history-body").visible());
        let history = page.read(cx).history().expect("对话框开着").clone();
        let history = history.read(cx);
        assert_eq!(history.row_count(), 4, "作废的那一版留在表里、标着已作废");
        assert_eq!(
            history.version_at(3).map(|rule| rule.effective_from),
            Some(newest),
            "已作废的排在后面"
        );
        // 作废之后重新排序：[0] 成了现行的那一版（不给作废），已作废的排在最后（也不能再作废）
        assert!(!history.can_void(3), "已作废的不能再作废");
        assert!(!history.can_void(0), "新的排头是现行的那一版，不给作废");
        assert!(
            window
                .try_find(ElementId::from("rule-version-void-3"))
                .is_none()
        );
        assert!(
            window
                .try_find(ElementId::from("rule-version-void-0"))
                .is_none()
        );
        assert!(
            window
                .try_find(ElementId::from("rule-version-void-1"))
                .is_some()
        );
        assert!(
            window
                .try_find(ElementId::from("rule-version-void-2"))
                .is_some()
        );
        assert_eq!(page.read(cx).voided_count(keys::FIXED_RATIO), 1);
        assert_eq!(page.read(cx).version_count(keys::FIXED_RATIO), 3);
        assert_eq!(
            page.read(cx).current_value(keys::FIXED_RATIO),
            Some("0.40".to_string()),
            "作废的不是现行的那一版，页面上的现行值不变"
        );
    });
    let view = rule_view(&service, keys::FIXED_RATIO);
    assert_eq!(view.versions.len(), 3);
    assert_eq!(view.voided.len(), 1);
    assert_eq!(view.voided[0].effective_from, newest);
    let audit = rule_audit(&service);
    assert_eq!(audit.len(), before + 1);
    assert_eq!(audit[0].action, codes::audit::VOID);
    assert_eq!(audit[0].entity_id, keys::FIXED_RATIO);
    assert_eq!(
        audit[0].summary,
        format!(
            "作废「固定工资比例」自 {} 起的那一版；原因：测试：这一版登记错了",
            newest.display()
        )
    );

    // 作废最早的一版：影响范围里多一句"作废后到下一版之前没有值"；这次点取消
    click(window, ElementId::from("rule-version-void-2"), cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).void_form().expect("确认框").clone();
        let impact = form.read(cx).impact();
        assert_eq!(impact[0], VOID_WARNING);
        assert!(
            impact.iter().any(|line| line
                == &format!(
                    "它是最早的一版：作废后，自 {} 起到 {} 之前这一项没有值。",
                    oldest.display(),
                    middle.display()
                )),
            "{impact:?}"
        );
        window.click("dialog-cancel", cx);
    });
    settle(window, cx);
    // 取消之后：确认按钮不再画着，历史版本对话框还开着，什么都没作废。（「取消」是 `support::form_dialog`
    // 自己的按钮，它只关对话框、不通知页面——同一期的做法也是这样——所以这里看画出来的，不看页面里的记录。）
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("rule-void-confirm").is_none(),
            "取消之后确认框关掉"
        );
        assert!(
            window.find("rule-history-body").visible(),
            "历史版本对话框还开着"
        );
    });
    assert_eq!(
        state(&page, cx, |page, _| page.voided_count(keys::FIXED_RATIO)),
        1,
        "取消什么都不做"
    );
    assert_eq!(rule_audit(&service).len(), before + 1, "取消不写日志");

    // 取消之后再点「作废…」：是一张新的确认框（原因是空的、没有出错提示）
    click(window, ElementId::from("rule-version-void-2"), cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("rule-void-confirm").visible());
        let form = page.read(cx).void_form().expect("新的确认框").clone();
        assert_eq!(form.read(cx).reason(cx), "", "新的确认框原因是空的");
        assert_eq!(form.read(cx).problem(), None);
        window.click("dialog-cancel", cx);
    });
    settle(window, cx);

    // 关掉历史版本对话框；之后还能再打开
    click(window, ElementId::from("dialog-close"), cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx));
        assert!(page.read(cx).history().is_none());
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.open_history(keys::FIXED_RATIO, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "能再打开");
        assert_eq!(
            page.read(cx)
                .history()
                .expect("对话框开着")
                .read(cx)
                .row_count(),
            4
        );
    });

    // 按 Esc 关掉：页面知道对话框已经没了
    let _unused = cx.update_window(window, |_, window, cx| {
        window.press("escape", cx);
    });
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(
            page.read(cx).history().is_none(),
            "Esc 关掉之后要记下'没有打开着的对话框'"
        );
        let _ = window.has_active_dialog(cx);
    });
}

// ---------------------------------------------------------------------------
// 无障碍叠画（AGENTS.md 第 10 节"无障碍激活才建树"；界面分册 6.1）
// ---------------------------------------------------------------------------

/// 模拟读屏软件接入之后，把工资规则页的几种状态和对话框逐个叠在页面上画：出错的说明和生效月份的提醒、年历弹层、
/// 填入之后的提醒、历史版本对话框（上面再叠作废的确认框）。两层界面一起画时编号重复才会暴露。
#[gpui_kit::test]
fn dialogs_stack_on_the_page_with_unique_accessibility_ids(cx: &mut TestAppContext) {
    let past = month(-6);
    let (window, service, shell, page) = open_rules_after(
        &[
            (keys::FIXED_RATIO, past, "0.30"),
            (keys::FIXED_RATIO, month(-2), "0.35"),
            (keys::FIXED_RATIO, month(3), "0.40"),
            (keys::BASIC_DEDUCTION, past, "4800.00"),
        ],
        cx,
    );
    // 建一个编辑中的月份：生效月份的提醒只在改过了值、又会动到编辑中的月份时才画，没有月份就叠不进下面那一帧
    let open_month = month(0);
    let tax_month = month(1);
    service
        .create_period(
            PayMonth(open_month),
            tax_month.first_day().expect("下个月的 1 日"),
            Some(TaxPeriod(tax_month)),
        )
        .expect("新建工资月份");
    touch_hub(&shell, cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    draw(window, cx);

    // 出错的说明画着的那一帧
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_value(keys::UNION_RATIO, "2", window, cx);
            page.type_from(keys::UNION_RATIO, &month(-1).display(), window, cx);
            page.save(keys::UNION_RATIO, window, cx);
        });
    });
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, _| {
        assert!(
            window.find(id(keys::UNION_RATIO, "-problem")).visible(),
            "这一帧里画出错的说明"
        );
        assert!(
            window.find(id(keys::UNION_RATIO, "-from-hint")).visible(),
            "这一帧里画生效月份的提醒"
        );
    });

    // 年历弹层开着、关掉
    click(window, id(keys::UNION_RATIO, "-from-pick"), cx);
    draw(window, cx);
    click(window, id(keys::UNION_RATIO, "-name"), cx);
    draw(window, cx);

    // 填入之后的提醒
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.fill_reference(keys::ADVANCE_RATIO, window, cx)
        });
    });
    draw(window, cx);

    // 历史版本对话框，上面叠"作废这一版"的确认框（原因空着就确认、带出错说明的那一帧），取消、关闭
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.open_history(keys::FIXED_RATIO, window, cx)
        });
    });
    draw(window, cx);
    click(window, ElementId::from("rule-version-void-0"), cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("rule-void-confirm", cx);
    });
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("dialog-cancel", cx);
    });
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(page.read(cx).history().is_some());
        window.click("dialog-close", cx);
    });
    draw(window, cx);
    let _unused = cx.update_window(window, |_, _, cx| {
        assert!(page.read(cx).history().is_none());
    });
}
