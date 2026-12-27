//! S8 的验收：缴费参数页面（`hr_ui::pages::social_params`；二期第 2 步开发方案 1.5 的"缴费参数页"、工作包 S8）。
//!
//! 每个用例在自己的临时目录里建一个**空库**（`common::empty_service`）：参数这一页不需要示例数据，
//! 要用到已有版本的用例先经服务层的 `save_pay_rule` 存几版，再打开页面。页面上"现行的一版"按**今天**所在的
//! 月份取，所以月份一律写成"今天往前推几个月、往后推几个月"，不写死年份；比例、金额都是说明用的数，
//! 不是任何人的真实数据。
//!
//! 出错的说明要和领域层的话一致：测试里用领域层的函数（`parse_*`、`validate_rule`）拼出同样的值，
//! 拿它的原话来比，不在测试里抄句子。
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
use hr_domain::dates::YearMonth;
use hr_domain::model::AuditEntry;
use hr_domain::model::codes;
use hr_domain::pay_model::{PayMonth, PayRule, PayRuleId, TaxPeriod};
use hr_domain::pay_rule::{self, RuleScope, keys};
use hr_ui::pages::social_params::SocialParamsPage;
use hr_ui::pages::social_params::editor::Slot;
use hr_ui::{AppShell, Page};

use common::open_shell_with;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_social_params_";

/// 无头窗口的高（`common::open_shell` 开的是 1366 × 768）。
const WINDOW_HEIGHT: f32 = 768.;

/// 表头 36px 加两行 44px：历史版本表的表头加几版要放得下，才算有真正的高度。
const MIN_HISTORY_TABLE_HEIGHT: f32 = 36. + 2. * 44.;

/// 作废一版的确认框里最要紧的那句。
const VOID_WARNING: &str = "作废后取值回到前一版；编辑中的月份按前一版重算，已封账的月份不变。";

/// 改过值之后生效月份那句提醒的原文（页面里的 `FROM_HINT` 不对外，这里照抄一份）。
const FROM_HINT: &str = "这一版改了之后，生效月份之后的编辑中的月份都按新值重算（工资表会提示“结果不是最新的”）；已封账的月份不变。";

/// 「自（缴费月份）」那一栏的宽度：说明 104 加间隔 8 加年月栏 150（页面里是私有常量，这里照算）。
const FROM_COLUMN_WIDTH: f32 = 104. + 8. + 150.;

/// 名称那一块在 1366 × 768 下至少还有这么宽（从行左缘到值控件）。
const MIN_NAME_BLOCK_WIDTH: f32 = 300.;

type Opened = (
    AnyWindowHandle,
    Arc<HrService>,
    gpui_kit::Entity<AppShell>,
    gpui_kit::Entity<SocialParamsPage>,
);

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

/// 今天往前（负数）或往后（正数）推 `plus` 个月的年月。
fn month(plus: i32) -> YearMonth {
    let base = YearMonth::of(hr_domain::clock::today());
    YearMonth::from_index(base.index() + plus).expect("月份有效")
}

/// 某个参数某个部件的元素编号：`sp-` 加键的短名（去掉 `social.` 前缀）加后缀。
fn id(key: &str, suffix: &str) -> ElementId {
    let short = key.strip_prefix(keys::SOCIAL_PREFIX).unwrap_or(key);
    ElementId::from(format!("sp-{short}{suffix}"))
}

/// 编辑器里某个部件的元素编号。
fn eid(key: &str, part: &str) -> ElementId {
    let short = key.strip_prefix(keys::SOCIAL_PREFIX).unwrap_or(key);
    ElementId::from(format!("sp-edit-{short}-{part}"))
}

/// 这一页管的九个键，按登记清单的顺序。
fn contribution_rules() -> Vec<&'static hr_domain::pay_rule::RuleSpec> {
    pay_rule::RULES
        .iter()
        .filter(|spec| spec.scope == RuleScope::Contribution)
        .collect()
}

/// 经服务层存一版（编造的值）。
fn save(service: &HrService, key: &str, from: YearMonth, value: &str) {
    service
        .save_pay_rule(key, from, value, "测试：编造的一版")
        .expect("保存缴费参数")
}

/// 操作日志里和缴费参数（工资规则参数）有关的那几条，新的在前。
fn rule_audit(service: &HrService) -> Vec<AuditEntry> {
    service
        .audit_log(None, 200)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| entry.entity_type == codes::entity::PAY_RULE)
        .collect()
}

/// 服务层此刻给的某个参数的展示结构。
fn rule_view(service: &HrService, key: &str) -> hr_app::pay::view::PayRuleView {
    service
        .pay_rules()
        .expect("缴费参数")
        .into_iter()
        .find(|view| view.key == key)
        .unwrap_or_else(|| panic!("清单里应当有 {key}"))
}

/// 服务层此刻存的某个参数现行那一版的值文本；一版都没有是 `None`。
fn stored_value(service: &HrService, key: &str) -> Option<String> {
    rule_view(service, key).current.map(|rule| rule.value_text)
}

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn state<T>(
    page: &gpui_kit::Entity<SocialParamsPage>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&SocialParamsPage, &App) -> T,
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
fn click(window: AnyWindowHandle, target: impl Into<ElementId>, cx: &mut TestAppContext) {
    let target = target.into();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(target, cx);
    });
}

/// 在一个输入框里打字改内容：点进去、全选、打上新文字。走的是真实的键盘输入，输入框的事件照常发出
/// （程序填值不发事件，测不到盯着事件的那部分）。
fn type_into(
    window: AnyWindowHandle,
    target: impl Into<ElementId>,
    text: &str,
    cx: &mut TestAppContext,
) {
    let target = target.into();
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
            "sp-list",
            ScrollDelta::Pixels(point(px(0.), px(-pixels))),
            cx,
        );
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    frame(window, cx);
}

/// 像真人那样把列表里的某个元素滚进可视范围（每次滚一点，直到它看得见）。十个参数行有一多半
/// 在窗口下面，不滚就去点，点不到；一个用例里先往下看了再要看上面的行时，往上滚也试。
fn scroll_into_view(window: AnyWindowHandle, target: ElementId, cx: &mut TestAppContext) {
    // 先往下找（负数是内容往下走），找不到再往上找
    for pixels in [300.0f32; 20].iter().chain([-300.0f32; 20].iter()) {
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
        scroll_list(window, *pixels, cx);
    }
    panic!("滚到底也没把 {target:?} 滚进可视范围");
}

/// 出错说明要真的画出来、紧挨着画在控件下面（只查页面内部的状态发现不了"记下了却没画出来"）。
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

fn show_page(
    window: AnyWindowHandle,
    shell: &gpui_kit::Entity<AppShell>,
    cx: &mut TestAppContext,
) -> gpui_kit::Entity<SocialParamsPage> {
    let page = cx.update(|cx| shell.read(cx).pages().social_params.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::SocialParams, cx));
        window.render_frame(cx);
    });
    page
}

/// 打开一个空库的外壳并切到缴费参数页。
fn open_page(cx: &mut TestAppContext) -> Opened {
    let service = common::empty_service(PREFIX);
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = show_page(window, &shell, cx);
    (window, service, shell, page)
}

/// 先经服务层存好 `saves` 里的几版，再打开外壳切到缴费参数页（同样是空库）。
fn open_page_after(
    saves: &[(&'static str, YearMonth, &'static str)],
    cx: &mut TestAppContext,
) -> Opened {
    let service = common::empty_service(PREFIX);
    for (key, from, value) in saves {
        save(&service, key, *from, value);
    }
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = show_page(window, &shell, cx);
    (window, service, shell, page)
}

// ---------------------------------------------------------------------------
// 版面：九个键各一行，"自动计算"卡片在最上面
// ---------------------------------------------------------------------------

/// 登记清单里按缴费月份取值的九个键按原顺序各有一行（2026-12-27 起公积金下限不分档，没有"用哪一档"那一键）；
/// 结构化的键有「修改…」和一句话摘要、没有行内的值控件和「保存」；大病是两个金额格，带「自（缴费月份）」和「保存」；
/// 每行都有参考值（人话写法）和「历史…」；还没有值的行标着"还没有设置"；没启用时"自动计算"卡片是状态加「启用…」。
#[gpui_kit::test]
fn nine_contribution_keys_have_their_rows(cx: &mut TestAppContext) {
    let (window, _service, _shell, page) = open_page(cx);

    let listed: Vec<&'static str> = state(&page, cx, |page, _| page.keys());
    let expected: Vec<&'static str> = contribution_rules().iter().map(|spec| spec.key).collect();
    assert_eq!(listed, expected, "按登记清单的顺序，一个键一行");
    assert_eq!(listed.len(), 9, "九个键");
    assert!(
        !listed.contains(&keys::HPF_DISTRICT),
        "「本单位公积金下限用哪一档」不再登记，页面上没有它这一行"
    );

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("sp-list").visible());
        assert_eq!(
            window.find("sp-card").label(),
            Some("缴费参数（按缴费月份取值），共 9 项")
        );
        // "自动计算"卡片：没启用时是状态说明加「启用…」，没有"已启用"的标签
        assert!(window.find("sp-auto-card").visible());
        assert!(window.find("sp-auto-status").visible());
        assert!(window.find("sp-auto-enable").visible());
        assert!(window.try_find("sp-auto-tag").is_none());

        for spec in contribution_rules() {
            let key = spec.key;
            let what = format!("「{}」", spec.label);
            assert!(window.try_find(id(key, "-row")).is_some(), "{what}没有行");
            assert_eq!(window.find(id(key, "-name")).label(), Some(spec.label));
            assert!(
                window.try_find(id(key, "-unset")).is_some(),
                "{what}还没有值，要标着「还没有设置」"
            );
            assert_eq!(window.find(id(key, "-history")).label(), Some("历史…"));
            // 大病是行内表单（两个金额格）；其余八个结构化的键在编辑器里改
            let structured = key != keys::CRITICAL_ILLNESS;
            assert_eq!(
                window.try_find(id(key, "-edit")).is_some(),
                structured,
                "{what}的「修改…」"
            );
            assert_eq!(
                window.try_find(id(key, "-summary")).is_some(),
                structured,
                "{what}的一句话摘要"
            );
            assert_eq!(
                window.try_find(id(key, "-save")).is_some(),
                !structured,
                "{what}的「保存」"
            );
            assert_eq!(
                window.try_find(id(key, "-from")).is_some(),
                !structured,
                "{what}的生效月份"
            );
            assert!(
                window.try_find(id(key, "-value")).is_none(),
                "{what}这一页已经没有下拉类的值控件"
            );
            if key == keys::CRITICAL_ILLNESS {
                assert!(
                    window.try_find(id(key, "-value-unit")).is_some(),
                    "{what}的单位格"
                );
                assert!(
                    window.try_find(id(key, "-value-person")).is_some(),
                    "{what}的个人格"
                );
                assert_eq!(
                    window.find(id(key, "-save")).disabled(),
                    Some(true),
                    "没改过是灰的"
                );
            }
        }

        // 参考值是人话写法，逐键核对
        assert_eq!(
            window.find(id(keys::RATE_PENSION, "-reference")).label(),
            Some("参考值：单位 16% / 个人 8%")
        );
        assert_eq!(
            window
                .find(id(keys::RATE_UNEMPLOYMENT, "-reference"))
                .label(),
            Some("参考值：单位 0.7% / 个人 0.3%")
        );
        assert_eq!(
            window.find(id(keys::RATE_MEDICAL, "-reference")).label(),
            Some("参考值：单位 9.9% / 个人 2%")
        );
        assert_eq!(
            window.find(id(keys::RATE_MATERNITY, "-reference")).label(),
            Some("参考值：单位 0% / 个人 0%")
        );
        assert_eq!(
            window.find(id(keys::RATE_INJURY, "-reference")).label(),
            Some("参考值：单位 未设置 / 个人 0%")
        );
        assert_eq!(
            window.find(id(keys::RATE_HPF, "-reference")).label(),
            Some("参考值：缴存比例还没设置（单位与个人一致）")
        );
        assert_eq!(
            window.find(id(keys::BASE_BOUNDS, "-reference")).label(),
            Some("参考值：4,403.00 ～ 22,017.00")
        );
        assert_eq!(
            window.find(id(keys::HPF_BOUNDS, "-reference")).label(),
            Some("参考值：上限 32,543.00；下限 2,270.00")
        );
        assert_eq!(
            window
                .find(id(keys::CRITICAL_ILLNESS, "-reference"))
                .label(),
            Some("参考值：个人 1.00 元 / 单位 37.70 元（每月）")
        );
    });
}

/// 卡片按内容的自然高度排（滚动容器里的子元素禁止收缩），列表滚得动；滚到底后最后一行看得见。
#[gpui_kit::test]
fn the_list_scrolls_to_the_last_row(cx: &mut TestAppContext) {
    let (window, _service, _shell, _page) = open_page(cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
        let list = window.find("sp-list").bounds();
        assert!(f32::from(list.size.height) > 300., "列表的可视高");
        // 没滚之前最后一行（大病）不该看得见
        assert!(
            !window.find(id(keys::CRITICAL_ILLNESS, "-row")).visible(),
            "没滚之前最后一行不该看得见"
        );
    });
    scroll_list(window, 5000., cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        let last = window.find(id(keys::CRITICAL_ILLNESS, "-row"));
        assert!(last.visible(), "滚到底之后最后一行要看得见：{last:?}");
    });
}

// ---------------------------------------------------------------------------
// 费率编辑器：坏值就地提示、往返一致
// ---------------------------------------------------------------------------

/// 费率编辑器：单位格填了不合法的比例，保存被拒、领域层的话画在那一格下面、输入不丢、库里不变；
/// 改对了能保存；保存之后重新打开，个人格还是原来的值（往返一致）。
#[gpui_kit::test]
fn rate_editor_round_trip_and_bad_value_reported_in_place(cx: &mut TestAppContext) {
    let past = month(-6);
    let key = keys::RATE_PENSION;
    let (window, service, _shell, page) =
        open_page_after(&[(key, past, r#"{"unit":"0.16","person":"0.08"}"#)], cx);

    // 打开编辑器：两格是现行那一版的内容，生效月份也从它带出
    scroll_into_view(window, id(key, "-edit"), cx);
    click(window, id(key, "-edit"), cx);
    settle(window, cx);
    let editor_before = state(&page, cx, |page, cx| {
        let editor = page.editor().expect("编辑器开着").clone();
        let editor = editor.read(cx);
        (
            editor.cell_text(Slot::Unit, cx),
            editor.cell_text(Slot::Person, cx),
            editor.from_text(cx),
        )
    });
    assert_eq!(editor_before.0.as_deref(), Some("0.16"), "单位格是现行值");
    assert_eq!(editor_before.1.as_deref(), Some("0.08"), "个人格是现行值");
    assert_eq!(editor_before.2, past.display(), "生效月份从现行那一版带出");

    // 坏值：单位格填 2（超出 0～1），保存被拒、问题画在这一格下面、输入不丢、库里不变
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_editor_cell(Slot::Unit, "2", window, cx);
        });
    });
    let before_audit = rule_audit(&service).len();
    click(window, eid(key, "save"), cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let editor = page.read(cx).editor().expect("编辑器还开着").clone();
        let editor = editor.read(cx);
        let (slot, message) = editor.field_problem().expect("就地提示");
        assert_eq!(slot, Slot::Unit, "问题落在单位格");
        assert!(
            message.contains("单位比例") && message.contains("0 到 1"),
            "文字来自领域层：{message}"
        );
        assert_eq!(
            editor.cell_text(Slot::Unit, cx).as_deref(),
            Some("2"),
            "输入不丢"
        );
        assert_eq!(editor.cell_text(Slot::Person, cx).as_deref(), Some("0.08"));
        assert_line_under(
            window,
            eid(key, "unit-problem"),
            eid(key, "unit"),
            "比例填错",
        );
    });
    assert_eq!(rule_audit(&service).len(), before_audit, "不写日志");
    assert_eq!(
        stored_value(&service, key),
        Some(r#"{"unit":"0.16","person":"0.08"}"#.to_string()),
        "坏值不保存"
    );

    // 像真人那样把值改对：内容一改提示就消失，保存成功、对话框关掉
    type_into(window, eid(key, "unit"), "0.2", cx);
    let _unused = cx.update_window(window, |_, _window, cx| {
        let editor = page.read(cx).editor().expect("编辑器开着").clone();
        assert!(
            editor.read(cx).field_problem().is_none(),
            "内容一改提示消失"
        );
    });
    click(window, eid(key, "save"), cx);
    settle(window, cx);

    // 保存成功：库里是新的值文本，个人格没被串动
    assert_eq!(
        stored_value(&service, key),
        Some(r#"{"unit":"0.2","person":"0.08"}"#.to_string()),
        "往返一致：另一格不变"
    );
    assert_eq!(rule_audit(&service).len(), before_audit + 1);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(eid(key, "save")).is_none(), "对话框关掉");
    });

    // 重新打开：个人格还是原来的 0.08
    scroll_into_view(window, id(key, "-edit"), cx);
    click(window, id(key, "-edit"), cx);
    settle(window, cx);
    let reopened = state(&page, cx, |page, cx| {
        let editor = page.editor().expect("编辑器开着").clone();
        let editor = editor.read(cx);
        (
            editor.cell_text(Slot::Unit, cx),
            editor.cell_text(Slot::Person, cx),
        )
    });
    assert_eq!(reopened.0.as_deref(), Some("0.2"));
    assert_eq!(reopened.1.as_deref(), Some("0.08"), "别的格不变");
}

// ---------------------------------------------------------------------------
// 上下限编辑器：生效月份必填、上限低于下限被拦、改对后保存
// ---------------------------------------------------------------------------

/// 领域层对"上限低于下限"的原话（测试里现拼，不在测试里抄句子）。
/// 界面拼值文本时走领域层的 `format_social_bounds`（整数分写成两位小数的元），错误文字跟着那份文本。
fn social_bounds_error(upper: &str, lower: &str) -> String {
    let cents = |text: &str| {
        hr_domain::money::parse_cents(text)
            .expect("金额写法有效")
            .expect("不是空白")
    };
    let value = hr_domain::social::format_social_bounds(&hr_domain::social::Bounds {
        upper_cents: cents(upper),
        lower_cents: cents(lower),
    });
    pay_rule::validate_rule(keys::BASE_BOUNDS, &value)
        .expect_err("上限低于下限")
        .to_string()
}

/// 社保基数上下限编辑器：生效月份空着保存被拒（原因画在年月栏下面）；上限低于下限，领域层的话
/// 画在整个表单下面、两格的输入不丢、库里不变；改对了能保存，行上的摘要跟着换。
#[gpui_kit::test]
fn bounds_editor_reports_crossed_bounds_and_keeps_input(cx: &mut TestAppContext) {
    let key = keys::BASE_BOUNDS;
    let (window, service, _shell, page) = open_page(cx);
    let before_audit = rule_audit(&service).len();

    scroll_into_view(window, id(key, "-edit"), cx);
    click(window, id(key, "-edit"), cx);
    settle(window, cx);

    // 1. 生效月份空着：保存被拒，原因画在年月栏下面
    click(window, eid(key, "save"), cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, _window, cx| {
        let editor = page.read(cx).editor().expect("编辑器开着").clone();
        let editor = editor.read(cx);
        assert_eq!(
            editor.from_problem().as_deref(),
            Some("请填写自哪个月起"),
            "生效月份必填"
        );
        assert!(editor.problem().is_none());
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_line_under(
            window,
            eid(key, "from-problem"),
            eid(key, "from"),
            "生效月份空着",
        );
    });
    assert_eq!(stored_value(&service, key), None, "不保存");

    // 2. 上限低于下限：领域层的话画在整个表单下面，输入不丢
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_editor_cell(Slot::Upper, "100", window, cx);
            page.type_editor_cell(Slot::Lower, "200", window, cx);
            page.type_editor_from(&month(0).display(), window, cx);
        });
    });
    click(window, eid(key, "save"), cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, _window, cx| {
        let editor = page.read(cx).editor().expect("编辑器还开着").clone();
        let editor = editor.read(cx);
        let expected = social_bounds_error("100", "200");
        assert_eq!(
            editor.problem().as_deref(),
            Some(expected.as_str()),
            "文字来自领域层"
        );
        assert_eq!(
            editor.cell_text(Slot::Upper, cx).as_deref(),
            Some("100"),
            "输入不丢"
        );
        assert_eq!(
            editor.cell_text(Slot::Lower, cx).as_deref(),
            Some("200"),
            "输入不丢"
        );
    });
    assert_eq!(stored_value(&service, key), None, "坏值不保存");
    assert_eq!(rule_audit(&service).len(), before_audit);

    // 3. 改对了：保存成功、对话框关掉、行上的摘要换成人话
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_editor_cell(Slot::Lower, "50", window, cx);
        });
    });
    click(window, eid(key, "save"), cx);
    settle(window, cx);
    assert_eq!(
        stored_value(&service, key),
        Some(r#"{"upper":"100.00","lower":"50.00"}"#.to_string()),
        "保存的值文本是领域层拼的"
    );
    assert_eq!(rule_audit(&service).len(), before_audit + 1);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(eid(key, "save")).is_none(), "对话框关掉");
    });
    scroll_into_view(window, id(key, "-summary"), cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find(id(key, "-summary")).label(),
            Some(format!("50.00 ～ 100.00（自 {} 起）", month(0).display()).as_str()),
            "摘要走领域层的解码（下限 ～ 上限），带生效月份"
        );
        assert!(
            window.try_find(id(key, "-unset")).is_none(),
            "有值了不再标「还没有设置」"
        );
    });
}

// ---------------------------------------------------------------------------
// 行内表单：生效月份必填、金额必填
// ---------------------------------------------------------------------------

/// 大病固定加项的行内表单：生效月份空着保存被拒（原因画在年月栏下面）；金额空着保存被拒
/// （原因画在值控件下面）；填齐了能保存。
#[gpui_kit::test]
fn the_simple_row_needs_a_month_and_amounts(cx: &mut TestAppContext) {
    let key = keys::CRITICAL_ILLNESS;
    let (window, service, _shell, page) = open_page(cx);
    let before_audit = rule_audit(&service).len();

    // 生效月份空着
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_critical_illness(key, "30.00", "1.00", window, cx);
            page.save(key, window, cx);
        });
    });
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            page.read(cx).from_problem_of(key),
            Some("请填写自哪个月起".to_string())
        );
        assert_line_under(
            window,
            id(key, "-from-problem"),
            id(key, "-from"),
            "生效月份空着",
        );
        assert_eq!(window.find(id(key, "-from")).focused(), Some(true));
    });
    assert_eq!(stored_value(&service, key), None, "不保存");

    // 金额空着：值的问题画在值控件下面
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_from(key, &month(0).display(), window, cx);
            page.type_critical_illness(key, "", "", window, cx);
            page.save(key, window, cx);
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let problem = page.read(cx).problem_of(key).expect("就地提示");
        assert!(
            problem.contains("单位部分") && problem.contains("还没有填"),
            "{problem}"
        );
        assert!(
            page.read(cx).from_problem_of(key).is_none(),
            "改了月份，上一次的提示消失"
        );
    });
    assert_eq!(stored_value(&service, key), None, "不保存");
    assert_eq!(rule_audit(&service).len(), before_audit, "没有日志");

    // 填齐了：保存成功，值文本是领域层拼的
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_critical_illness(key, "30.00", "2.00", window, cx);
            page.save(key, window, cx);
        });
    });
    settle(window, cx);
    assert_eq!(
        stored_value(&service, key),
        Some(r#"{"unit":"30.00","person":"2.00"}"#.to_string())
    );
    assert_eq!(rule_audit(&service).len(), before_audit + 1);
    assert_eq!(
        state(&page, cx, |page, _| page.current_from(key)),
        Some(month(0)),
        "生效月份是保存的那一版"
    );
}

// ---------------------------------------------------------------------------
// 按现行政策填入：只填表单，不点保存不写库
// ---------------------------------------------------------------------------

/// 「按现行政策填入」把参考值拆进表单（大病拆成两个金额、档位选编码），生效月份带当前月份，
/// 提醒"还没核对"；不点保存库里不变；点了保存才写库，「填入」不再出现。
#[gpui_kit::test]
fn filling_with_the_reference_does_not_write_until_saved(cx: &mut TestAppContext) {
    let key = keys::CRITICAL_ILLNESS;
    let (window, service, _shell, page) = open_page(cx);
    let before_audit = rule_audit(&service).len();

    // 大病：参考值拆成两个金额
    scroll_into_view(window, id(key, "-fill"), cx);
    click(window, id(key, "-fill"), cx);
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, cx| page.typed_critical_illness(key, cx)),
        Some(("37.70".to_string(), "1.00".to_string())),
        "参考值拆进两个金额格"
    );
    assert_eq!(
        state(&page, cx, |page, cx| page.typed_from(key, cx)),
        Some(month(0).display()),
        "生效月份带出当前月份"
    );
    assert!(state(&page, cx, |page, _| page.is_filled(key)));
    assert!(state(&page, cx, |page, cx| page.is_dirty(key, cx)));
    assert_eq!(stored_value(&service, key), None, "没点保存，不写库");
    assert_eq!(rule_audit(&service).len(), before_audit, "没有日志");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find(id(key, "-fill-hint")).visible(),
            "「还没核对」的提醒画出来了"
        );
    });

    // 保存之后才写库；这一项有了值，「填入」不再出现
    click(window, id(key, "-save"), cx);
    settle(window, cx);
    assert_eq!(
        stored_value(&service, key),
        pay_rule::default_value(key).map(str::to_string)
    );
    assert_eq!(rule_audit(&service).len(), before_audit + 1);
    assert!(!state(&page, cx, |page, _| page.can_fill(key)));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(id(key, "-fill")).is_none());
        assert!(window.try_find(id(key, "-fill-hint")).is_none());
    });
}

/// 编辑器里的「按现行政策填入」：参考值拆进各格、生效月份空着时带当前月、提醒画出来；不点保存不写库。
#[gpui_kit::test]
fn the_editor_fill_button_puts_the_reference_into_the_cells(cx: &mut TestAppContext) {
    let key = keys::BASE_BOUNDS;
    let (window, service, _shell, page) = open_page(cx);
    let before_audit = rule_audit(&service).len();

    scroll_into_view(window, id(key, "-edit"), cx);
    click(window, id(key, "-edit"), cx);
    settle(window, cx);

    click(window, eid(key, "fill"), cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, _window, cx| {
        let editor = page.read(cx).editor().expect("编辑器开着").clone();
        let editor = editor.read(cx);
        assert!(editor.is_filled(), "填入之后是「还没核对」的状态");
        assert_eq!(
            editor.cell_text(Slot::Upper, cx).as_deref(),
            Some("22,017.00"),
            "参考值拆进上限格"
        );
        assert_eq!(
            editor.cell_text(Slot::Lower, cx).as_deref(),
            Some("4,403.00")
        );
        assert_eq!(editor.from_text(cx), month(0).display(), "生效月份带当前月");
        assert!(editor.from_problem().is_none());
    });
    assert_eq!(stored_value(&service, key), None, "没点保存，不写库");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(eid(key, "fill-hint")).visible(), "提醒画出来了");
    });

    // 不点保存关掉对话框：库里什么都没有
    click(window, "dialog-cancel", cx);
    settle(window, cx);
    assert_eq!(stored_value(&service, key), None);
    assert_eq!(rule_audit(&service).len(), before_audit, "没有日志");
}

// ---------------------------------------------------------------------------
// 历史版本：作废最新的一版回到上一版
// ---------------------------------------------------------------------------

/// 历史版本对话框按"新的在前"列出每一版，现行的那一版标着、不给作废；「作废…」要原因、确认框是实心红、
/// 逐条列出影响范围；作废之后取值回到上一版，页面上的摘要跟着变。
#[gpui_kit::test]
fn the_history_lists_versions_and_voiding_the_newest_goes_back(cx: &mut TestAppContext) {
    let older = month(-2);
    let newest = month(2);
    let key = keys::RATE_MEDICAL;
    let (window, service, _shell, page) = open_page_after(
        &[
            (key, older, r#"{"unit":"0.088","person":"0.02"}"#),
            (key, newest, r#"{"unit":"0.099","person":"0.02"}"#),
        ],
        cx,
    );
    let before_audit = rule_audit(&service).len();
    // 今天所在的月份用到的是较早的那一版；最新的一版还没有生效
    assert_eq!(
        state(&page, cx, |page, _| page.current_from(key)),
        Some(older),
        "现行的是自今天所在月份往前最近的那一版"
    );

    scroll_into_view(window, id(key, "-history"), cx);
    click(window, id(key, "-history"), cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(window.find("sp-history-body").visible());
        assert!(window.find("dialog-close").visible());
        assert!(
            f32::from(window.find("dialog-close").bounds().bottom()) <= WINDOW_HEIGHT,
            "对话框的关闭按钮伸出了窗口"
        );
        // 表有真正的高度、两行都画出来了
        let table = window
            .within(ElementId::from("sp-history-table"))
            .find("table");
        let height = f32::from(table.bounds().size.height);
        assert!(
            height >= MIN_HISTORY_TABLE_HEIGHT,
            "历史版本表只有 {height}px 高，版本没有地方画"
        );
        for row in 0usize..2 {
            assert!(
                !window.find_all(ElementId::from(("row", row))).is_empty(),
                "第 {row} 行没有画出来"
            );
        }
        let history = page.read(cx).history().expect("对话框开着").clone();
        let history = history.read(cx);
        assert_eq!(history.row_count(), 2);
        // 新的在前
        assert_eq!(
            history.version_at(0).map(|rule| rule.effective_from),
            Some(newest)
        );
        assert!(history.is_current(1), "现行的是较早的那一版");
        assert_eq!(
            (0..2).map(|row| history.can_void(row)).collect::<Vec<_>>(),
            [true, false],
            "现行的那一版不给作废"
        );
    });

    // 作废最新的一版（尚未生效）：先弹要原因的确认框
    click(window, ElementId::from("sp-version-void-0"), cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let form = page.read(cx).void_form().expect("确认框").clone();
        let impact = form.read(cx).impact();
        assert_eq!(impact[0], VOID_WARNING, "第一条是最要紧的话：{impact:?}");
        assert!(
            impact
                .iter()
                .any(|line| line.contains("医疗保险费率") && line.contains("自")),
            "{impact:?}"
        );
        assert!(
            impact.iter().any(|line| line.contains("记进操作日志")),
            "{impact:?}"
        );
        // 确认键整个在窗口里；原因空着就确认：就地提示，对话框不关
        assert!(
            f32::from(window.find("sp-void-confirm").bounds().bottom()) <= WINDOW_HEIGHT,
            "确认按钮伸出了窗口"
        );
        window.click("sp-void-confirm", cx);
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(
            window.try_find("reason-text-problem").is_some(),
            "原因必填的提示"
        );
        assert_eq!(page.read(cx).voided_count(key), 0);
        form.update(cx, |form, cx| {
            form.set_reason("测试：这一版登记错了", window, cx)
        });
        window.click("sp-void-confirm", cx);
    });
    settle(window, cx);

    // 作废成功：确认框关了，历史版本对话框还开着并已更新；取值回到上一版
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(page.read(cx).void_form().is_none(), "确认框关掉");
        assert!(window.has_active_dialog(cx), "历史版本对话框还开着");
        let history = page.read(cx).history().expect("对话框开着").clone();
        let history = history.read(cx);
        assert_eq!(history.row_count(), 2, "作废的那一版留在表里、标着已作废");
        assert!(!history.can_void(1), "已作废的不能再作废");
    });
    assert_eq!(state(&page, cx, |page, _| page.version_count(key)), 1);
    assert_eq!(state(&page, cx, |page, _| page.voided_count(key)), 1);
    assert_eq!(
        stored_value(&service, key),
        Some(r#"{"unit":"0.088","person":"0.02"}"#.to_string()),
        "作废之后取值回到上一版"
    );
    let audit = rule_audit(&service);
    assert_eq!(audit.len(), before_audit + 1);
    assert_eq!(audit[0].action, codes::audit::VOID);
    assert_eq!(audit[0].entity_id, key);
    assert!(
        !audit[0].summary.contains("0.099"),
        "日志不写值：{}",
        audit[0].summary
    );

    // 关掉历史版本对话框；页面上的摘要回到上一版
    click(window, ElementId::from("dialog-close"), cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(!window.has_active_dialog(cx));
        assert!(page.read(cx).history().is_none());
    });
    scroll_into_view(window, id(key, "-summary"), cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find(id(key, "-summary")).label(),
            Some(format!("单位 8.8% / 个人 2%（自 {} 起）", older.display()).as_str())
        );
    });
}

// ---------------------------------------------------------------------------
// 还有参数没设置时的提醒（2026-12-26 主会话合并时补）
// ---------------------------------------------------------------------------

/// 还有参数没设置时，"自动计算"卡片先点名还缺哪几个——九个参数都存过版本才有人算得出来，
/// 而公积金比例的参考值是空的（各单位比例不同，系统不预设），头一回启用最容易漏在这里。
#[gpui_kit::test]
fn unset_parameters_are_named_before_enabling(cx: &mut TestAppContext) {
    // 先存两版（公积金上下限、公积金比例），其余七个还没有
    let (window, _service, _shell, page) = open_page_after(
        &[
            (
                keys::HPF_BOUNDS,
                month(-1),
                r#"{"upper":"32543.00","lower":"2270.00"}"#,
            ),
            (keys::RATE_HPF, month(-1), r#"{"rate":"0.05"}"#),
        ],
        cx,
    );
    let missing =
        state(&page, cx, |page, _| page.missing_text()).expect("还有参数没设置，要有提醒");
    assert!(missing.contains("7 个"), "{missing}");
    assert!(missing.contains("九个参数都设置过"), "{missing}");
    for spec in contribution_rules() {
        let stored = matches!(spec.key, keys::HPF_BOUNDS | keys::RATE_HPF);
        assert_eq!(
            missing.contains(spec.label),
            !stored,
            "「{}」{}",
            spec.label,
            if stored {
                "已经设置，不该点名"
            } else {
                "还没设置，要点名"
            }
        );
    }
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("sp-auto-missing").is_some(),
            "卡片上有这条提醒"
        );
    });
}

/// 九个参数都存过版本：不再提醒。
#[gpui_kit::test]
fn no_reminder_once_every_parameter_is_set(cx: &mut TestAppContext) {
    let saves: Vec<(&'static str, YearMonth, &'static str)> = contribution_rules()
        .into_iter()
        .map(|spec| {
            let value = spec.default;
            let value = if value.is_empty() {
                // 公积金比例的参考值是空的，这里给一个编造的数
                r#"{"rate":"0.05"}"#
            } else {
                value
            };
            (spec.key, month(-1), value)
        })
        .collect();
    let (window, _service, _shell, page) = open_page_after(&saves, cx);
    assert_eq!(
        state(&page, cx, |page, _| page.missing_text()),
        None,
        "设置齐了不再提醒"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("sp-auto-missing").is_none());
    });
}

// ---------------------------------------------------------------------------
// 启用自动计算：确认框、取消不变、确认后启用、重复启用被拒
// ---------------------------------------------------------------------------

/// 没启用时有「启用…」；点了先出确认框，取消什么都不变；确认后启用（状态是已启用、显示启用人和时间、
/// 按钮不再出现）；重复启用被拒，服务层的话显示出来。
#[gpui_kit::test]
fn the_enable_flow_confirms_then_enables_and_rejects_a_repeat(cx: &mut TestAppContext) {
    let (window, service, _shell, page) = open_page(cx);

    // 确认框开着：取消什么都不变
    click(window, "sp-auto-enable", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "点了「启用…」先出确认框");
        assert!(window.find("ok").visible());
        assert!(window.find("cancel").visible());
    });
    click(window, "cancel", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "取消关掉确认框");
        assert!(window.find("sp-auto-enable").visible(), "取消之后按钮还在");
        assert!(window.try_find("sp-auto-tag").is_none());
    });
    assert!(
        !state(&page, cx, |page, _| page
            .auto_status()
            .is_some_and(|status| status.enabled)),
        "取消之后没有启用"
    );
    assert!(
        !service.social_auto_status().expect("启用状态").enabled,
        "库里也没有启用"
    );

    // 确认：启用成功
    click(window, "sp-auto-enable", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        // 确认框里最要紧的那句（第一条按警示画）画出来了
        assert!(window.find("confirm-warning").visible(), "不可逆的警示");
    });
    click(window, "ok", cx);
    settle(window, cx);
    assert!(
        service.social_auto_status().expect("启用状态").enabled,
        "确认之后启用"
    );
    let (enabled_at, enabled_by) = state(&page, cx, |page, _| {
        let status = page.auto_status().expect("状态取到了");
        (status.enabled_at.clone(), status.enabled_by.clone())
    });
    assert!(enabled_at.is_some(), "启用的时刻从操作日志里带出来");
    assert_eq!(
        enabled_by.as_deref(),
        Some("界面测试"),
        "启用人是服务的操作人"
    );
    let report = state(&page, cx, |page, _| page.auto_report());
    assert_eq!(
        report.map(|report| {
            (
                report.overridden_cells,
                report.recalculated_months,
                report.problem_employees,
            )
        }),
        Some((0, 0, 0)),
        "空库里没有编辑中的月份，报告都是 0"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("sp-auto-tag").visible(), "已启用的标签");
        let meta_snapshot = window.find("sp-auto-meta");
        let meta = meta_snapshot.label().expect("启用的信息画着");
        assert!(meta.contains("界面测试"), "{meta}");
        assert!(
            window.try_find("sp-auto-enable").is_none(),
            "启用后不再有「启用…」"
        );
        assert!(window.find("sp-auto-report").visible(), "启用报告");
        assert!(
            window.try_find("sp-auto-report-hint").is_none(),
            "没有人算不出来，不挂提示"
        );
    });

    // 重复启用：服务层拒绝，话显示在卡片上
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.enable_social_auto(window, cx));
    });
    settle(window, cx);
    let error = state(&page, cx, |page, _| page.auto_error().map(str::to_string));
    let error = error.expect("重复启用被拒");
    assert!(error.contains("已经启用过"), "{error}");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("sp-auto-problem").visible(),
            "服务层的话显示出来"
        );
    });
    assert_eq!(
        state(&page, cx, |page, _| page.auto_error().map(str::to_string)),
        Some(error.clone()),
        "页面记着的就是服务层那句话"
    );
}

// ---------------------------------------------------------------------------
// 无障碍叠画（AGENTS.md 第 10 节"无障碍激活才建树"）
// ---------------------------------------------------------------------------

/// 模拟读屏软件接入之后，把缴费参数页的几种状态和对话框逐个叠在页面上画：出错的说明、结构化编辑器、
/// 历史版本对话框、启用的确认框。两层界面一起画时编号重复才会暴露。
#[gpui_kit::test]
fn dialogs_stack_on_the_page_with_unique_accessibility_ids(cx: &mut TestAppContext) {
    let past = month(-6);
    let (window, _service, shell, page) = open_page_after(
        &[
            (
                keys::RATE_PENSION,
                past,
                r#"{"unit":"0.16","person":"0.08"}"#,
            ),
            (
                keys::RATE_MEDICAL,
                past,
                r#"{"unit":"0.099","person":"0.02"}"#,
            ),
        ],
        cx,
    );
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_accessibility_activation();
    draw(window, cx);

    // 行内表单的问题行：大病生效月份空着保存（这一行在窗口下面，先滚过去再断言画出来了）
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_critical_illness(keys::CRITICAL_ILLNESS, "30.00", "1.00", window, cx);
            page.save(keys::CRITICAL_ILLNESS, window, cx);
        });
    });
    draw(window, cx);
    scroll_into_view(window, id(keys::CRITICAL_ILLNESS, "-from-problem"), cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(
            window
                .find(id(keys::CRITICAL_ILLNESS, "-from-problem"))
                .visible(),
            "这一帧里画出错的说明"
        );
    });

    // 结构化编辑器开着、坏值的提示画着、取消关掉
    scroll_into_view(window, id(keys::RATE_PENSION, "-edit"), cx);
    click(window, id(keys::RATE_PENSION, "-edit"), cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_editor_cell(Slot::Unit, "5", window, cx);
            page.save_editor(window, cx);
        });
    });
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, _cx| {
        assert!(
            window
                .try_find(eid(keys::RATE_PENSION, "unit-problem"))
                .is_some(),
            "编辑器里的问题行画着"
        );
    });
    click(window, "dialog-cancel", cx);
    draw(window, cx);

    // 历史版本对话框开着、关掉
    scroll_into_view(window, id(keys::RATE_MEDICAL, "-history"), cx);
    click(window, id(keys::RATE_MEDICAL, "-history"), cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        assert!(window.has_active_dialog(cx));
        window.click("dialog-close", cx);
    });
    draw(window, cx);
    let _unused = cx.update_window(window, |_, _, cx| {
        assert!(page.read(cx).history().is_none());
    });

    // 启用的确认框开着、取消关掉（这一页没启用，正好走一遍单向切换的确认）；
    // 「启用…」在列表最上面，先滚回顶上再点
    scroll_list(window, -5000., cx);
    click(window, "sp-auto-enable", cx);
    draw(window, cx);
    click(window, "cancel", cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, _, cx| {
        assert!(
            shell
                .read(cx)
                .pages()
                .social_params
                .read(cx)
                .auto_status()
                .is_some_and(|status| !status.enabled),
            "取消之后还是没有启用"
        );
    });
}

// ---------------------------------------------------------------------------
// 版面：改过值之后的提醒不挤窄名称块
// ---------------------------------------------------------------------------

/// 改了大病的金额之后"这一版改了之后……"的提醒出现：它独占一行画在整行下面、左缘和名称对齐，年月栏那一栏是定宽的，
/// 名称那一块没有被挤窄。2026-12-26 使用者在缴费参数页改公积金档位时看到名称那一块被挤成一行一两个字的窄柱——
/// 提醒原来画在年月栏那一列里，那一栏没有定宽，整句话不折行地把它撑到七百多像素。无头测试里中文字形窄，
/// 当时挤得没有那么厉害，所以这里主要断言结构（提醒画在哪），宽度只卡一个宽松的下限。
/// （2026-12-27 公积金下限不再分档，那一行没有了；行内表单只剩大病，提醒的画法是同一段代码，改用它来触发。）
#[gpui_kit::test]
fn a_changed_value_puts_the_month_hint_on_its_own_line_without_squeezing_the_name_block(
    cx: &mut TestAppContext,
) {
    let key = keys::CRITICAL_ILLNESS;
    let (window, service, shell, page) = open_page_after(
        &[(key, month(-1), r#"{"unit":"37.70","person":"1.00"}"#)],
        cx,
    );
    // 建一个编辑中的月份（比现行那一版晚），改值之后才会提醒；让登记处通知页面重新取数
    let open_month = month(0);
    let tax_month = month(1);
    service
        .create_period(
            PayMonth(open_month),
            tax_month.first_day().expect("下个月的 1 日"),
            Some(TaxPeriod(tax_month)),
        )
        .expect("新建工资月份");
    cx.update(|cx| {
        shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx));
    });
    settle(window, cx);
    scroll_into_view(window, id(key, "-save"), cx);

    // 没改过：没有提醒
    assert_eq!(
        state(&page, cx, |page, cx| page.from_hint_of(key, cx)),
        None
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find(id(key, "-from-hint")).is_none(),
            "没改过就不画提醒"
        );
    });

    // 改了大病的单位金额：提醒出现，独占一行
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_critical_illness(key, "38", "1", window, cx)
        });
    });
    settle(window, cx);
    assert_eq!(
        state(&page, cx, |page, cx| page.from_hint_of(key, cx)),
        Some(FROM_HINT.to_string()),
        "改了值就提醒"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let hint = window.find(id(key, "-from-hint")).bounds();
        assert!(hint.size.height > px(0.), "提醒要画出来：{hint:?}");
        let name = window.find(id(key, "-name")).bounds();
        let value = window.find(id(key, "-value-unit")).bounds();
        let from = window.find(id(key, "-from")).bounds();
        let from_label = window.find(id(key, "-from-label")).bounds();
        assert!(
            hint.top() >= value.bottom() && hint.top() >= from.bottom(),
            "提醒画在第一行（值、年月栏）的下面：提醒 {hint:?}，值 {value:?}，年月栏 {from:?}"
        );
        assert!(
            f32::from(hint.left() - name.left()).abs() <= 1.,
            "提醒从行左缘画起、和名称对齐，不在年月栏那一列里：提醒 {hint:?}，名称 {name:?}，年月栏的说明 {from_label:?}"
        );
        assert!(
            value.left() - name.left() >= px(MIN_NAME_BLOCK_WIDTH),
            "名称那一块没有被挤窄：值 {value:?}，名称 {name:?}"
        );
        assert!(
            from.right() - from_label.left() <= px(FROM_COLUMN_WIDTH + 1.),
            "年月栏那一栏是定宽的：年月栏 {from:?}，说明 {from_label:?}"
        );
    });
}

// ---------------------------------------------------------------------------
// 旧库（v0.1.0）：公积金上下限按三个档位存、另有一版"本单位用哪一档"
// ---------------------------------------------------------------------------

/// v0.1.0 存公积金上下限的写法：三个档位的下限都带着。
const LEGACY_HPF_BOUNDS: &str =
    r#"{"upper":"32543.00","lower":"2270.00","lower_class2":"2120.00","lower_class3":"1970.00"}"#;

/// 另开一个到同一个数据文件的连接，读出 `key` 这一键在库里的各版（生效月份，值文本），旧的在前。
/// 页面和编辑器给的是服务层换过写法的副本，要核对"库里的记录没被改写"只能直接读库。
fn stored_versions(service: &HrService, key: &str) -> Vec<(String, String)> {
    let now = hr_domain::clock::now_text();
    let (storage, _report) =
        hr_storage::Storage::open(&hr_storage::OpenOptions::new(service.data_dir(), now))
            .expect("读库核对");
    let mut versions: Vec<(hr_domain::dates::YearMonth, String)> =
        hr_storage::repo::pay::pay_rules(storage.connection())
            .expect("读参数表")
            .into_iter()
            .filter(|rule| rule.rule_key == key && !rule.voided)
            .map(|rule| (rule.effective_from, rule.value_text))
            .collect();
    versions.sort();
    versions
        .into_iter()
        .map(|(from, value)| (from.display(), value))
        .collect()
}

/// 先经服务层存好 `saves` 里的几版，再**直接往参数表里**写 `raw` 这几版旧格式的记录
/// （`social.hpf_district` 不再登记，经服务层存不进去），然后打开外壳切到缴费参数页。
fn open_legacy_page(
    saves: &[(&'static str, YearMonth, &'static str)],
    raw: &[(&'static str, YearMonth, &'static str)],
    cx: &mut TestAppContext,
) -> Opened {
    let service = common::empty_service(PREFIX);
    for (key, from, value) in saves {
        save(&service, key, *from, value);
    }
    // 关掉服务再另开一个到同一个数据文件的连接写参数表；写完重新打开服务
    let dir = service.data_dir().to_path_buf();
    drop(service);
    let now = hr_domain::clock::now_text();
    let (storage, _report) =
        hr_storage::Storage::open(&hr_storage::OpenOptions::new(dir.clone(), now))
            .expect("打开数据文件写旧版的记录");
    for (key, from, value) in raw {
        let mut rule = PayRule {
            id: PayRuleId(0),
            rule_key: (*key).to_string(),
            effective_from: *from,
            value_text: (*value).to_string(),
            note: String::new(),
            voided: false,
        };
        hr_storage::repo::pay::insert_pay_rule(
            storage.connection(),
            &mut rule,
            "2026-01-01 09:00:00",
            "测试用户",
        )
        .expect("写旧版的参数记录");
    }
    drop(storage);
    let (service, _report) = HrService::open(dir, "界面测试").expect("重新打开数据文件");
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = show_page(window, &shell, cx);
    (window, service, shell, page)
}

/// 旧库里公积金上下限是三个档位、档位记录上月起换成了二类区：页面的摘要写的是本月用到的那一个下限（二类区）；
/// 打开编辑器只有上限、下限两格，生效月份带的是**当前月**，顶部提醒"保存是从本月另存一版"；
/// 点保存之后库里多了一版现行存法的，旧的那一版原文不动。
#[gpui_kit::test]
fn a_legacy_library_shows_one_lower_bound_and_resaves_from_this_month(cx: &mut TestAppContext) {
    let key = keys::HPF_BOUNDS;
    let (window, service, _shell, page) = open_legacy_page(
        &[],
        &[
            (key, month(-10), LEGACY_HPF_BOUNDS),
            (keys::HPF_DISTRICT, month(-10), "class1"),
            (keys::HPF_DISTRICT, month(-1), "class2"),
        ],
        cx,
    );

    // 行上的摘要：按本月的档位（二类区）定下来的那一个下限；参考值是现行存法的人话
    scroll_into_view(window, id(key, "-edit"), cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find(id(key, "-summary")).label().map(str::to_string),
            Some(format!(
                "上限 32,543.00；下限 2,120.00（自 {} 起）",
                month(-10).display()
            ))
        );
        assert_eq!(
            window.find(id(key, "-reference")).label(),
            Some("参考值：上限 32,543.00；下限 2,270.00")
        );
    });

    // 打开编辑器：两格是定下来的那一个下限，生效月份是当前月，顶部提醒画出来
    // 滚进可视区时按钮可能只露出顶上一小截（点在列表的可视范围之外点不中）：再往下滚一点再点
    scroll_list(window, 150., cx);
    click(window, id(key, "-edit"), cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, _window, cx| {
        let editor = page.read(cx).editor().expect("编辑器开着").clone();
        let editor = editor.read(cx);
        assert_eq!(
            editor.cell_text(Slot::Upper, cx).as_deref(),
            Some("32,543.00")
        );
        assert_eq!(
            editor.cell_text(Slot::Lower, cx).as_deref(),
            Some("2,120.00"),
            "下限格是按本月的档位定下来的那一个"
        );
        assert_eq!(editor.from_text(cx), month(0).display(), "从本月起另存一版");
        assert!(editor.is_legacy());
        assert!(editor.problem().is_none());
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find(eid(key, "legacy")).visible(),
            "「保存是从本月另存一版」的提醒画出来了"
        );
        assert!(
            window.try_find(eid(key, "lower2")).is_none()
                && window.try_find(eid(key, "lower3")).is_none(),
            "只有上限、下限两格，没有二类、三类区的下限格"
        );
    });

    // 不改，直接保存：库里多了一版现行存法的（本月起），旧的那一版原文不动
    click(window, eid(key, "save"), cx);
    settle(window, cx);
    let view = rule_view(&service, key);
    assert_eq!(view.versions.len(), 2, "另存是加一版，旧的那一版还在");
    assert!(!view.current_is_legacy, "现行的是新存的那一版");
    assert_eq!(
        view.current
            .as_ref()
            .map(|rule| (rule.effective_from, rule.value_text.as_str())),
        Some((month(0), r#"{"upper":"32543.00","lower":"2120.00"}"#)),
        "存的是现行存法：上限加本单位的一个下限"
    );
    let stored = stored_versions(&service, key);
    assert!(
        stored.contains(&(month(-10).display(), LEGACY_HPF_BOUNDS.to_string())),
        "库里旧的那一版没被改写：{stored:?}"
    );
    // 页面重新取数：摘要换成新存的那一版
    scroll_into_view(window, id(key, "-edit"), cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find(id(key, "-summary")).label().map(str::to_string),
            Some(format!(
                "上限 32,543.00；下限 2,120.00（自 {} 起）",
                month(0).display()
            ))
        );
    });
}

/// 旧库按三个档位存、库里却没有"用哪一档"的记录（那时本来就算不出来）：摘要说还没定下本单位的下限；
/// 打开编辑器上限带出来了、下限空着，表单下面说清怎么办，生效月份还是那一版的；填上下限保存就覆盖成现行存法。
#[gpui_kit::test]
fn a_legacy_library_with_no_district_record_asks_for_the_lower_bound(cx: &mut TestAppContext) {
    let key = keys::HPF_BOUNDS;
    let (window, service, _shell, page) =
        open_legacy_page(&[], &[(key, month(-10), LEGACY_HPF_BOUNDS)], cx);

    scroll_into_view(window, id(key, "-edit"), cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let summary = window.find(id(key, "-summary"));
        let summary = summary.label().unwrap_or_default();
        assert!(
            summary.starts_with("旧版按三个档位存的，还没定下本单位的下限"),
            "{summary}"
        );
    });

    // 滚进可视区时按钮可能只露出顶上一小截（点在列表的可视范围之外点不中）：再往下滚一点再点
    scroll_list(window, 150., cx);
    click(window, id(key, "-edit"), cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, _window, cx| {
        let editor = page.read(cx).editor().expect("编辑器开着").clone();
        let editor = editor.read(cx);
        assert_eq!(
            editor.cell_text(Slot::Upper, cx).as_deref(),
            Some("32,543.00"),
            "上限照带出来"
        );
        assert_eq!(
            editor.cell_text(Slot::Lower, cx).as_deref(),
            Some(""),
            "下限空着"
        );
        assert_eq!(
            editor.from_text(cx),
            month(-10).display(),
            "这一版本来就定不下下限，重新填一遍直接覆盖它"
        );
        assert!(!editor.is_legacy());
        let problem = editor.problem().expect("表单下面要说清怎么办");
        assert!(
            problem.contains("找不到当时「用哪一档」的记录"),
            "文字要说清原因：{problem}"
        );
    });

    // 填上下限保存：那一版被换成现行存法，不再提醒
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.type_editor_cell(Slot::Lower, "2120", window, cx)
        });
    });
    click(window, eid(key, "save"), cx);
    settle(window, cx);
    let view = rule_view(&service, key);
    assert_eq!(view.versions.len(), 1, "覆盖那一版，不是另存");
    assert!(!view.current_is_legacy);
    assert_eq!(
        view.current.as_ref().map(|rule| rule.value_text.as_str()),
        Some(r#"{"upper":"32543.00","lower":"2120.00"}"#)
    );
}
