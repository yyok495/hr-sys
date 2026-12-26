//! 缴费参数页（二期第 2 步"社保"组，工作包 S8）：十个社保参数键各一行——现行值、参考值、历史各版本；
//! 按"自某月起"保存一版，作废一版；页面最上面是"自动计算"卡片（启用前的二次确认、启用后的状态）。
//!
//! 归期是"缴费月份"的十个键（[`pay_rule::keys::SOCIAL_PREFIX`] 前缀，[`RuleScope::Contribution`]）
//! 归这一页管；工资规则页把它们滤掉了（`pay/rules.rs`）。其中八个结构化的键点「修改…」打开
//! [`SocialEditor`]（`editor.rs`，领域层的 `parse_*` / `format_*` 往返）；大病固定加项是行内的两个金额格、
//! 公积金档位是行内的一个下拉——后两个是普通表单，能排在一行，不弹对话框。
//!
//! 本文件只有状态、取数和调服务层，版面在 [`view`]。界面不校验值的合法性、也不做任何换算：
//! 输入框里填的就是存库的文字，原样交给服务层；非法值的文字来自领域层（`pay_rule::validate_rule`），
//! 这里只把它写到出错的那一格下面（AGENTS.md 第 10 节：带编号的问题行）。
//!
//! 注意：`nav` 与 `connect_shell` 是外壳建好时分发跳转通道的唯一入口（`Pages::connect_shell` 只在启动时
//! 调用一次），接力改写本文件时保留这两个成员。

pub mod editor;
pub mod view;

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::table::TableState;
use gpui_kit::{App, AppContext, Context, Entity, WeakEntity, Window, px};

use hr_app::HrService;
use hr_app::pay::view::{PayRuleView, SocialAutoReport, SocialAutoStatus};
use hr_domain::dates::YearMonth;
use hr_domain::money;
use hr_domain::pay_model::{PayMonth, PayRule, PayRuleId, PeriodStatus, SocialKind};
use hr_domain::pay_rule::{self, HPF_DISTRICT_CHOICES, RuleKind, RuleScope, RuleSpec};
use hr_domain::social::{self, CriticalIllness};

use crate::support::{self, Bridge, Choice, DataHub, MonthFieldState, Navigator};

use self::editor::{EditorKind, EditorSource, Slot, SocialEditor};

// ---------- 常量 ----------

/// 页头的说明（二期第 2 步开发方案 S8：参考值的来路要说清，没核实的项不说成定论）。
pub(super) const PAGE_DESCRIPTION: &str = "各险种的费率、基数上下限、大病和公积金档位，都带生效月份。\
     参考值是昆明的公开数据，其中有些项没有核实过（见各项说明），正式使用前请据实核对。";
/// 填入参考值之后、还没保存时的提醒（行内表单和编辑器共用这一句）。
pub(super) const FILLED_HINT: &str = "已按参考值填入，还没有保存；请核对后点「保存」。参考值来自昆明的公开数据，未核实的项见各项说明。";
/// 生效月份会动到已经建了的月份时的提醒（缴费月份默认等于工资月份；行内表单和编辑器共用这一句）。
pub(super) const FROM_HINT: &str = "这一版改了之后，生效月份之后的编辑中的月份都按新值重算（工资表会提示“结果不是最新的”）；已封账的月份不变。";
/// 作废一版的确认框里最要紧的那句（按警示画）。
const VOID_WARNING: &str = "作废后取值回到前一版；编辑中的月份按前一版重算，已封账的月份不变。";
/// 下拉类的参数还没有选时，下拉停在那一项上的文字。
const NOT_CHOSEN: &str = "请选择";
/// 年月输入框的占位文字。
const MONTH_PLACEHOLDER: &str = "YYYY-MM";
/// 说明输入框的占位文字。
const NOTE_PLACEHOLDER: &str = "说明（可不填），例如依据哪份文件";
/// 大病两个金额格空着时的说明（界面自己查的"没填"；填了但不合法的文字来自领域层）。
const BLANK_AMOUNT: &str = "还没有填：请写成金额，例如 1.00";
/// 启用自动计算的确认框标题。
const ENABLE_TITLE: &str = "启用社保公积金自动计算";
/// 没启用时的状态说明。
const AUTO_NOT_ENABLED: &str = "自动计算还没有启用：工资表的六项代扣仍是手工录入。";
/// 已启用后的行为说明（不给任何停用的入口——只做单向，二期第 2 步开发方案 1.4.1）。
const AUTO_BEHAVIOR: &str = "工资表里养老、失业、医疗、大病、公积金这五格按基数和比例自动算；个别要改数的，在工资表页对那一格用「改为手工数」。";
/// 启用报告后面那句提示（算不出来的人去哪里看）。
const AUTO_REPORT_HINT: &str =
    "算不出来的人请到「工资表」页的「算不出来」清单里查看、把参保和基数补齐。";
/// 结构化的值解码不了时，历史版本表里"值"一列的文字。
const EDITOR_ONLY: &str = "（在编辑器里看）";
/// 档位还没有选时下拉里第一项的编码（空串表示还没有选）。
const UNCHOSEN: &str = "";

/// 启用自动计算的确认框里逐条列出的事（第一条最要紧，按警示画；三件事照开发方案 1.4.1）。
/// 还有参数没设置时多一条（`missing` 是 [`SocialParamsPage::missing_text`] 的话）：十个参数都存过版本
/// 才有人算得出来，而公积金比例的参考值是空的（各单位比例不同，系统不预设），头一回启用很容易漏。
fn enable_impact(missing: Option<&str>) -> Vec<String> {
    let mut lines = vec![
        "启用之后不能停用：这是全程序唯一一处单向的切换，没有退回手工录入的入口。".to_string(),
        "① 养老、失业、医疗、大病、公积金五个项目会变成计算列，工资表里不能再直接往这几格录数。"
            .to_string(),
        "② 已经手工填过的数会原样转成「改过的数」（显示不变），以后要改用「改为手工数」。"
            .to_string(),
        "③ 没录参保、基数或参数的人会算不出来，请先到「参保信息」「缴费基数」页录好。".to_string(),
    ];
    if let Some(missing) = missing {
        lines.push(format!("④ {missing}"));
    }
    lines
}

thread_local! {
    /// 元素编号的登记处（见 [`element_id`]）："键加后缀" → 造好一次就留在进程里的那份文字。
    static ELEMENT_IDS: RefCell<HashMap<String, &'static str>> = RefCell::new(HashMap::new());
}

/// 某个参数某个部件的元素编号：`sp-` 加键的短名（去掉 `social.` 前缀）加后缀，例如 `social.rate_pension`
/// 的历史按钮是 `sp-rate_pension-history`。编辑器里的编号是 `sp-edit-短名-…`（`editor.rs`），
/// 和行上的编号不重号——对话框开着的时候页面还在它底下画着。
///
/// `support::month_control`、`support::text_input` 这些现成的控件只收 `'static` 的编号，所以每个编号只造一次、
/// 留在进程里：一共十个键、每个十来个部件，不随页面实例增加。
pub(super) fn element_id(key: &'static str, suffix: &str) -> &'static str {
    let short = key
        .strip_prefix(pay_rule::keys::SOCIAL_PREFIX)
        .unwrap_or(key);
    let wanted = format!("sp-{short}{suffix}");
    ELEMENT_IDS.with(|ids| match ids.borrow_mut().entry(wanted.clone()) {
        Entry::Occupied(found) => *found.get(),
        Entry::Vacant(missing) => *missing.insert(Box::leak(wanted.into_boxed_str())),
    })
}

/// 0 到 1 的小数文本换成百分数的写法（显示用）：小数点右移两位，去掉多余的尾零。
/// `0.16` → `16`，`0.007` → `0.7`，`0.099` → `9.9`，`1` → `100`。认不出的原样返回
/// （输入是领域层认过的比例文本，正常到不了这一步）。
pub(super) fn percent_text(rate: &str) -> String {
    let rate = rate.trim();
    let (integer, fraction) = match rate.split_once('.') {
        Some((integer, fraction)) => (integer, fraction),
        None => (rate, ""),
    };
    if integer.is_empty()
        || !integer.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return rate.to_string();
    }
    // 右移两位：小数点后前两位并进整数部分（不够两位补零），剩下的还是小数部分
    let mut fraction_chars = fraction.chars();
    let mut next_digit = || fraction_chars.next().unwrap_or('0');
    let joined = format!("{integer}{}{}", next_digit(), next_digit());
    let whole = joined.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let rest = fraction_chars.collect::<String>();
    let rest = rest.trim_end_matches('0');
    if rest.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{rest}")
    }
}

/// 一个险种费率的键对应哪个险种；不是费率键时是 `None`。
fn rate_kind_of(key: &str) -> Option<SocialKind> {
    match key {
        pay_rule::keys::RATE_PENSION => Some(SocialKind::Pension),
        pay_rule::keys::RATE_MEDICAL => Some(SocialKind::Medical),
        pay_rule::keys::RATE_UNEMPLOYMENT => Some(SocialKind::Unemployment),
        pay_rule::keys::RATE_MATERNITY => Some(SocialKind::Maternity),
        pay_rule::keys::RATE_INJURY => Some(SocialKind::Injury),
        pay_rule::keys::RATE_HPF => Some(SocialKind::Hpf),
        _ => None,
    }
}

/// 一个值在界面上显示的样子（人看得懂的写法；界面不拆 JSON，走领域层的解析函数）。
///
/// 费率显示成"单位 16% / 个人 8%"（公积金是"缴存比例 5%（单位与个人一致）"，留空的栏写"未设置"）；
/// 上下限、大病是金额的千分位写法；档位是"名称（编码）"。解析不了的写"（在编辑器里看）"。
pub(super) fn value_text(spec: &RuleSpec, text: &str) -> String {
    let text = text.trim();
    match spec.kind {
        RuleKind::Choice(options) => options
            .iter()
            .find(|(code, _)| *code == text)
            .map_or_else(|| text.to_string(), |(_, name)| format!("{name}（{text}）")),
        RuleKind::Structured => structured_text(spec.key, text),
        _ => text.to_string(),
    }
}

/// 比例的人话写法：设了的是百分数，没设置的是"未设置"（界面层不直接依赖 rust_decimal，
/// 类型对 `Display` 泛型走，不写它的路径）。
fn rate_side(name: &str, value: Option<impl std::fmt::Display>) -> String {
    match value {
        Some(decimal) => format!("{name} {}%", percent_text(&decimal.to_string())),
        None => format!("{name} 未设置"),
    }
}

/// 结构化键的一句话：都走领域层的解析函数，界面不拆 JSON。
fn structured_text(key: &'static str, text: &str) -> String {
    if let Some(kind) = rate_kind_of(key) {
        return match social::parse_social_rates(key, text, kind) {
            Ok(rates) if kind == SocialKind::Hpf => match rates.person {
                Some(decimal) => format!(
                    "缴存比例 {}%（单位与个人一致）",
                    percent_text(&decimal.to_string())
                ),
                None => "缴存比例还没设置（单位与个人一致）".to_string(),
            },
            Ok(rates) => format!(
                "{} / {}",
                rate_side("单位", rates.unit),
                rate_side("个人", rates.person)
            ),
            Err(_) => EDITOR_ONLY.to_string(),
        };
    }
    match key {
        pay_rule::keys::BASE_BOUNDS => social::parse_social_bounds(key, text).map_or_else(
            |_| EDITOR_ONLY.to_string(),
            |bounds| {
                format!(
                    "{} ～ {}",
                    money::format_cents(bounds.lower_cents),
                    money::format_cents(bounds.upper_cents)
                )
            },
        ),
        pay_rule::keys::HPF_BOUNDS => social::parse_social_hpf_bounds(key, text).map_or_else(
            |_| EDITOR_ONLY.to_string(),
            |bounds| {
                format!(
                    "上限 {}；下限 一类 {} / 二类 {} / 三类 {}",
                    money::format_cents(bounds.upper_cents),
                    money::format_cents(bounds.lower_class1),
                    money::format_cents(bounds.lower_class2),
                    money::format_cents(bounds.lower_class3)
                )
            },
        ),
        pay_rule::keys::CRITICAL_ILLNESS => social::parse_critical_illness(key, text).map_or_else(
            |_| EDITOR_ONLY.to_string(),
            |illness| {
                format!(
                    "个人 {} 元 / 单位 {} 元（每月）",
                    money::format_cents(illness.person_cents),
                    money::format_cents(illness.unit_cents)
                )
            },
        ),
        _ => EDITOR_ONLY.to_string(),
    }
}

/// 档位下拉的选项：第一项是"请选择"（编码是空串，表示还没有选），后面是登记清单里的各项。
fn district_options() -> Vec<(String, String)> {
    let mut options = vec![(UNCHOSEN.to_string(), NOT_CHOSEN.to_string())];
    options.extend(
        HPF_DISTRICT_CHOICES
            .iter()
            .map(|(code, name)| ((*code).to_string(), (*name).to_string())),
    );
    options
}

/// 参数在页面上的一行。结构化的键没有行内控件（值在编辑器里看）；大病是两个金额格，
/// 档位是一个下拉——这两个是"能排成一行的"普通表单。
pub(super) struct ParamRow {
    /// 登记清单里的那一项（键、名称、种类、归期）。
    pub(super) spec: &'static RuleSpec,
    /// 服务层给的这一键的全部版本和参考值。
    pub(super) view: PayRuleView,
    /// 大病的单位部分（元/月）。
    unit: Option<Entity<InputState>>,
    /// 大病的个人部分（元/月）。
    person: Option<Entity<InputState>>,
    /// 档位的下拉。
    choice: Option<Choice>,
    /// 自（生效月份）。结构化的键没有这一栏——它们的生效月份在编辑器里填。
    from: Option<Entity<MonthFieldState>>,
    /// 说明（可不填）。结构化的键没有这一栏。
    note: Option<Entity<InputState>>,
    /// 值的问题：服务层拒绝时的话（文字来自领域层）。
    problem: Option<String>,
    /// 生效月份的问题：没填，或者认不出来。
    from_problem: Option<String>,
    /// 刚点过「按现行政策填入」、还没有保存：提醒一句。
    filled: bool,
}

impl ParamRow {
    fn new(
        spec: &'static RuleSpec,
        view: PayRuleView,
        window: &mut Window,
        cx: &mut Context<SocialParamsPage>,
    ) -> Self {
        let current = view.current.as_ref();
        let illness = if spec.key == pay_rule::keys::CRITICAL_ILLNESS {
            current.and_then(|rule| social::parse_critical_illness(spec.key, &rule.value_text).ok())
        } else {
            None
        };
        let is_illness = spec.key == pay_rule::keys::CRITICAL_ILLNESS;
        let choice = if spec.key == pay_rule::keys::HPF_DISTRICT {
            Some(Choice::new(
                &district_options(),
                current.map(|rule| rule.value_text.trim()),
                window,
                cx,
            ))
        } else {
            None
        };
        let (unit, person) = if is_illness {
            let unit_text = illness
                .map(|value| money::format_cents(value.unit_cents))
                .unwrap_or_default();
            let person_text = illness
                .map(|value| money::format_cents(value.person_cents))
                .unwrap_or_default();
            (
                Some(cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(unit_text)
                        .placeholder("如 37.70")
                })),
                Some(cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(person_text)
                        .placeholder("如 1.00")
                })),
            )
        } else {
            (None, None)
        };
        // 结构化的键在编辑器里改，生效月份也在那里填：这一行没有「自」栏和说明栏
        let (from, note) = if is_illness || choice.is_some() {
            let from_text = current.map_or_else(String::new, |rule| rule.effective_from.display());
            let from_input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(from_text)
                    .placeholder(MONTH_PLACEHOLDER)
            });
            let note_text = current.map_or_else(String::new, |rule| rule.note.clone());
            (
                Some(cx.new(|_| MonthFieldState::wrap(from_input))),
                Some(cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(note_text)
                        .placeholder(NOTE_PLACEHOLDER)
                })),
            )
        } else {
            (None, None)
        };
        Self {
            spec,
            view,
            unit,
            person,
            choice,
            from,
            note,
            problem: None,
            from_problem: None,
            filled: false,
        }
    }

    /// 这一行有没有行内的值控件（结构化的键没有：它们的值在编辑器里看）。
    fn has_value_control(&self) -> bool {
        self.unit.is_some() || self.person.is_some() || self.choice.is_some()
    }

    /// 是不是行内表单的键（大病、档位）。这两个键的「保存」「填入」都在行上。
    fn is_simple(&self) -> bool {
        self.has_value_control()
    }

    /// 大病此刻拼成的值文本：两格都经领域层的 `money::parse_cents` 认，再用 `format_critical_illness`
    /// 拼回去。哪一格没填、认不出都是问题（文字给使用者看）。
    fn typed_critical_illness(&self, cx: &App) -> Result<String, String> {
        let read = |state: &Option<Entity<InputState>>, name: &str| -> Result<i64, String> {
            let text = state
                .as_ref()
                .map(|state| state.read(cx).value().trim().to_string())
                .unwrap_or_default();
            match money::parse_cents(&text) {
                Ok(Some(cents)) => Ok(cents),
                Ok(None) => Err(format!("{name}：{BLANK_AMOUNT}")),
                Err(error) => Err(format!("{name}：{error}")),
            }
        };
        let unit_cents = read(&self.unit, "单位部分")?;
        let person_cents = read(&self.person, "个人部分")?;
        Ok(social::format_critical_illness(&CriticalIllness {
            unit_cents,
            person_cents,
        }))
    }

    /// 档位此刻选中的编码；停在"请选择"上是空串。
    fn typed_district(&self, cx: &App) -> String {
        self.choice
            .as_ref()
            .and_then(|choice| choice.code(cx))
            .unwrap_or_default()
    }

    /// 此刻拼成的值文本：大病是两个金额格拼的，档位是选中的编码；结构化的键没有行内值。
    fn typed_value(&self, cx: &App) -> Result<String, String> {
        if self.choice.is_some() {
            let code = self.typed_district(cx);
            if code.is_empty() {
                return Err("请选择本单位的公积金下限用哪一档".to_string());
            }
            return Ok(code);
        }
        if self.unit.is_some() || self.person.is_some() {
            return self.typed_critical_illness(cx);
        }
        Err(String::new())
    }

    /// 值是不是还空着：大病两格都没有数、档位停在"请选择"上。
    fn value_is_blank(&self, cx: &App) -> bool {
        if self.choice.is_some() {
            return self.typed_district(cx).is_empty();
        }
        let blank = |state: &Option<Entity<InputState>>| {
            state
                .as_ref()
                .map(|state| state.read(cx).value().trim().is_empty())
                .unwrap_or(true)
        };
        blank(&self.unit) && blank(&self.person)
    }

    /// 生效月份输入框里的文字，去掉首尾空白；没有这一栏的是空串。
    fn typed_from_text(&self, cx: &App) -> String {
        self.from.as_ref().map_or_else(String::new, |from| {
            from.read(cx).input().read(cx).value().trim().to_string()
        })
    }

    /// 生效月份输入框里的年月；空着、认不出来、没有这一栏都是 `None`。
    fn typed_from(&self, cx: &App) -> Option<YearMonth> {
        YearMonth::parse(&self.typed_from_text(cx))
    }

    /// 说明输入框里的文字，去掉首尾空白；没有这一栏的是空串。
    fn typed_note(&self, cx: &App) -> String {
        self.note
            .as_ref()
            .map_or_else(String::new, |note| note.read(cx).value().trim().to_string())
    }

    /// 填的值或生效月份和现行的那一版不一样（说明改没改不算）：这样保存下去取值会变，生效月份之后的
    /// 编辑中的月份要按新值重算。还没有任何值的时候，填了值才算。
    fn value_changed(&self, cx: &App) -> bool {
        if !self.is_simple() {
            return false;
        }
        let typed = self.typed_value(cx);
        match &self.view.current {
            Some(current) => {
                let value_same = match &typed {
                    Ok(value) => value.trim() == current.value_text.trim(),
                    // 两格都还空着、还没选的时候不算改过
                    Err(_) => self.value_is_blank(cx),
                };
                !value_same || self.typed_from(cx) != Some(current.effective_from)
            }
            None => match &typed {
                Ok(value) => !value.trim().is_empty(),
                Err(_) => !self.value_is_blank(cx),
            },
        }
    }

    /// 填的内容和现行的那一版不一样（值、生效月份、说明任一样）。
    fn dirty(&self, cx: &App) -> bool {
        if !self.is_simple() {
            return false;
        }
        if self.value_changed(cx) {
            return true;
        }
        match &self.view.current {
            Some(current) => self.typed_note(cx) != current.note.trim(),
            None => false,
        }
    }

    /// 这一键还没有任何值、而且有参考值：才有「按现行政策填入」。
    fn can_fill(&self) -> bool {
        self.view.current.is_none() && self.view.reference.is_some()
    }
}

/// "自动计算"卡片的状态。
#[derive(Default)]
struct AutoSection {
    /// 服务层给的启用状态（取不到时是 `None`，卡片上写"取不到"）。
    status: Option<SocialAutoStatus>,
    /// 状态取不到的原因。
    status_error: Option<String>,
    /// 刚启用成功时的报告（本会话内显示；重新取数不清，启用是一次性的）。
    report: Option<SocialAutoReport>,
    /// 刚启用失败时的原因（服务层的话：重复启用、预置项目被改过等）。
    error: Option<String>,
}

/// 缴费参数页。
pub struct SocialParamsPage {
    /// 服务层句柄：取数、调服务都经它。
    service: Arc<HrService>,
    /// 数据变更登记处。
    hub: Entity<DataHub>,
    /// 跳转出口：页面里要跳去别的页面时经它把请求交给外壳。
    nav: Navigator,
    /// 各参数的行，按登记清单的顺序（十个键都是按缴费月份取值的）。
    rows: Vec<ParamRow>,
    /// "自动计算"卡片。
    auto: AutoSection,
    /// 取数失败的原因；失败时一张卡片都不画。
    load_error: Option<String>,
    /// 编辑中的工资月份里最晚的工资月份：生效月份不晚于它的改动会动到这些月份，要提醒
    /// （缴费月份默认等于工资月份，二期方案 5.8）。
    last_pay_month: Option<PayMonth>,
    /// 下一次重新取数时必须按新数据重建的那一行（刚保存过的：它的输入框要回到现行的那一版）。
    rebuild_key: Option<String>,
    /// 此刻打开着的"历史版本"对话框。
    open_history: Option<Entity<ParamHistory>>,
    /// 此刻打开着的"作废这一版"确认框（叠在历史版本对话框上面）。
    open_void: Option<Entity<support::ReasonForm>>,
    /// 最近一次打开的结构化编辑器。对话框按 Esc、点外面、点取消关掉时这里不会自动清掉
    /// （同一期各表单一样），只有保存成功才清；再打开会换上新的。
    open_editor: Option<Entity<SocialEditor>>,
}

// ---------------------------------------------------------------------------
// 建立、取数
// ---------------------------------------------------------------------------

impl SocialParamsPage {
    /// 建页面。参数和别的页面一致（服务、数据登记处、窗口、本页面的上下文）。
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 规则参数只有本页能改；订阅登记处是为了库整个换了（恢复备份）之后，各页面一起重新取数
        cx.observe_in(hub, window, |this, _, window, cx| this.reload(window, cx))
            .detach();
        let mut page = Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
            rows: Vec::new(),
            auto: AutoSection::default(),
            load_error: None,
            last_pay_month: None,
            rebuild_key: None,
            open_history: None,
            open_void: None,
            open_editor: None,
        };
        page.reload(window, cx);
        page
    }

    /// 外壳建好之后登记跳转通道。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    /// 重新取数。第一次打开页面、本页改了数据、登记处通知之后都走这里。
    ///
    /// 现行的那一版没变的行保留原来的输入框：在别的行里填了一半的内容，不会因为保存了这一行、
    /// 或者登记处通知了而丢失。现行版本变了的（刚保存过）按新数据重建。
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let views = match self.service.pay_rules() {
            Ok(views) => views,
            Err(error) => {
                self.load_error = Some(error.to_string());
                self.rows.clear();
                self.rebuild_key = None;
                cx.notify();
                return;
            }
        };
        // 启用状态取不到不算整页失败：卡片上写"取不到"，参数行照画
        match self.service.social_auto_status() {
            Ok(status) => {
                self.auto.status = Some(status);
                self.auto.status_error = None;
            }
            Err(error) => {
                self.auto.status = None;
                self.auto.status_error = Some(error.to_string());
            }
        }
        self.load_last_months();
        self.load_error = None;
        let rebuild = self.rebuild_key.take();
        let mut previous = std::mem::take(&mut self.rows);
        let mut rows: Vec<ParamRow> = Vec::with_capacity(views.len());
        for view in views {
            // pay_rules() 按登记清单出全部键；这一页只要归期是缴费月份的那十个
            let Some(spec) = pay_rule::spec(&view.key) else {
                continue;
            };
            if spec.scope != RuleScope::Contribution {
                continue;
            }
            // 现行的那一版没变的行保留原来的输入框；刚保存过的那一行例外，按新数据重建
            let kept = (rebuild.as_deref() != Some(spec.key))
                .then(|| {
                    previous.iter().position(|row| {
                        row.spec.key == spec.key && row.view.current == view.current
                    })
                })
                .flatten();
            let row = match kept {
                Some(ix) => {
                    let mut row = previous.remove(ix);
                    row.view = view;
                    row.problem = None;
                    row.from_problem = None;
                    row
                }
                None => {
                    let row = ParamRow::new(spec, view, window, cx);
                    self.listen_row(&row, window, cx);
                    row
                }
            };
            rows.push(row);
        }
        self.rows = rows;
        cx.notify();
    }

    /// 编辑中的工资月份里最晚的工资月份（缴费月份默认等于工资月份）：只有编辑中的月份才会因为改参数重算。
    fn load_last_months(&mut self) {
        let open: Vec<_> = self
            .service
            .pay_periods()
            .unwrap_or_default()
            .into_iter()
            .filter(|period| period.status == PeriodStatus::Open)
            .collect();
        self.last_pay_month = open.iter().map(|period| period.month).max();
    }

    /// 订阅一行的各个输入框和下拉：内容一改就清掉这一行上一次的提示，并让页面重画（"保存"按钮跟着换样式）。
    fn listen_row(&mut self, row: &ParamRow, window: &mut Window, cx: &mut Context<Self>) {
        let key = row.spec.key;
        let inputs: Vec<Entity<InputState>> = row
            .unit
            .iter()
            .chain(row.person.iter())
            .chain(row.note.iter())
            .cloned()
            .collect();
        for input in inputs {
            cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, _, cx| {
                // 只认内容改动：光标移进、移出不清提示（见 support::content_changed）
                if support::content_changed(event) {
                    this.row_edited(key, cx);
                }
            })
            .detach();
        }
        // 年月栏有两条路：在栏里打字是输入框的事件；年历里选中一个月是程序填值，不发输入框的事件，
        // 只通知年月栏自己（`MonthFieldState`）。两条路都盯
        if let Some(from) = &row.from {
            let month_input = from.read(cx).input().clone();
            cx.subscribe_in(
                &month_input,
                window,
                move |this, _, event: &InputEvent, _, cx| {
                    if support::content_changed(event) {
                        this.row_edited(key, cx);
                    }
                },
            )
            .detach();
            cx.observe_in(from, window, move |this, _, _, cx| this.row_edited(key, cx))
                .detach();
        }
        if let Some(choice) = &row.choice {
            let select: Entity<SelectState<Vec<String>>> = choice.entity().clone();
            cx.subscribe_in(
                &select,
                window,
                move |this, _, _: &SelectEvent<Vec<String>>, _, cx| {
                    this.row_edited(key, cx);
                },
            )
            .detach();
        }
    }

    /// 某一行的内容改了：清掉这一行上一次的提示，重画。
    fn row_edited(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.spec.key == key)
            && (row.problem.is_some() || row.from_problem.is_some() || row.filled)
        {
            row.problem = None;
            row.from_problem = None;
            row.filled = false;
        }
        cx.notify();
    }

    fn row_of(&self, key: &str) -> Option<usize> {
        self.rows.iter().position(|row| row.spec.key == key)
    }

    /// 改了参数之后：碰登记处（别的页面据它知道规则变了），自己马上重新取数。
    pub(super) fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.reload(window, cx);
    }

    /// 生效月份的提醒：这一行填的值或生效月份**改过**、而且生效月份不晚于编辑中的月份里最晚的那一个时
    /// 给一句提醒。没改过的行不提醒；结构化的键没有「自」栏，提醒归编辑器。
    fn effective_month_hint(&self, row: &ParamRow, cx: &App) -> Option<String> {
        if !row.value_changed(cx) {
            return None;
        }
        let from = row.typed_from(cx)?;
        self.last_pay_month
            .is_some_and(|last| from <= last.0)
            .then(|| FROM_HINT.to_string())
    }

    // -----------------------------------------------------------------------
    // 保存、填入（行内表单的键：大病、档位）
    // -----------------------------------------------------------------------

    /// 保存某个参数现在填的内容（点"保存"、界面测试用）：按"自某月起"存一版。
    ///
    /// 生效月份必填，由界面认年月；值由这一行用领域层的函数拼好（大病）或取选中的编码（档位），
    /// 合不合法由领域层说。被拒时不保存，文字写在这一行的值控件下面、光标放到出错的格上。
    pub fn save(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.row_of(key) else {
            return;
        };
        if !self.rows[ix].is_simple() {
            return;
        }
        let label = self.rows[ix].spec.label;
        let from_text = self.rows[ix].typed_from_text(cx);
        let month_input = self.rows[ix]
            .from
            .as_ref()
            .map(|from| from.read(cx).input().clone());

        // 1. 生效月份必填、要是年月
        let Some(from) = YearMonth::parse(&from_text) else {
            self.rows[ix].from_problem = Some(if from_text.is_empty() {
                "请填写自哪个月起".to_string()
            } else {
                format!("自哪个月起要写成 2027-01 这样的年月（现在填的是「{from_text}」）")
            });
            if let Some(input) = month_input {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            cx.notify();
            return;
        };

        // 2. 值（大病在这里用领域层的函数拼；拼不出的"没填"画在这一行的值控件下面）
        let value = match self.rows[ix].typed_value(cx) {
            Ok(value) => value,
            Err(problem) => {
                self.rows[ix].problem = Some(problem);
                let first = self.rows[ix]
                    .unit
                    .clone()
                    .or_else(|| self.rows[ix].person.clone());
                if let Some(input) = first {
                    input.update(cx, |input, cx| input.focus(window, cx));
                }
                cx.notify();
                return;
            }
        };
        let note = self.rows[ix].typed_note(cx);

        // 3. 交给服务层（值在领域层校验）
        match self.service.save_pay_rule(key, from, &value, &note) {
            Ok(()) => {
                // 这一行的输入框回到现行的那一版（生效月份在未来的，保存的那一版到"历史版本"里看）
                self.rebuild_key = Some(key.to_string());
                self.after_change(window, cx);
                support::success(
                    format!("已保存「{label}」，自 {} 起", from.display()),
                    window,
                    cx,
                );
            }
            Err(error) => {
                self.rows[ix].problem = Some(error.to_string());
                self.rows[ix].filled = false;
                let first = self.rows[ix]
                    .unit
                    .clone()
                    .or_else(|| self.rows[ix].person.clone());
                if let Some(input) = first {
                    input.update(cx, |input, cx| input.focus(window, cx));
                }
                cx.notify();
            }
        }
    }

    /// 「按现行政策填入」（行内表单的键）：只把参考值和当前月份填进这一行的表单，**不保存、不写库**——
    /// 填完"保存"才是主按钮，由使用者核对后自己点（二期开发方案 1.5 第 1 条）。
    /// 只对还没有任何值、有参考值的参数有效。结构化的键走 [`SocialParamsPage::open_structured`]（编辑器里有自己的「填入」）。
    pub fn fill_reference(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.row_of(key) else {
            return;
        };
        if !self.rows[ix].can_fill() {
            return;
        }
        if !self.rows[ix].is_simple() {
            self.open_structured(key, false, window, cx);
            return;
        }
        let Some(reference) = self.rows[ix].view.reference.clone() else {
            return;
        };
        let month = YearMonth::of(hr_domain::clock::today()).display();
        // 大病：参考值经领域层的解析函数拆成两个金额
        if self.rows[ix].unit.is_some() {
            let illness = match social::parse_critical_illness(self.rows[ix].spec.key, &reference) {
                Ok(illness) => illness,
                Err(error) => {
                    self.rows[ix].problem = Some(format!("参考值读不出来：{}", error.message));
                    cx.notify();
                    return;
                }
            };
            let unit = self.rows[ix].unit.clone();
            let person = self.rows[ix].person.clone();
            if let Some(input) = unit {
                input.update(cx, |input, cx| {
                    input.set_value(money::format_cents(illness.unit_cents), window, cx)
                });
            }
            if let Some(input) = person {
                input.update(cx, |input, cx| {
                    input.set_value(money::format_cents(illness.person_cents), window, cx)
                });
            }
        }
        // 档位：参考值是编码，直接选中
        if let Some(choice) = self.rows[ix].choice.as_ref() {
            choice.select(&reference, window, cx);
        }
        let month_input = self.rows[ix]
            .from
            .as_ref()
            .map(|from| from.read(cx).input().clone());
        if let Some(input) = month_input {
            input.update(cx, |input, cx| input.set_value(month, window, cx));
        }
        self.rows[ix].problem = None;
        self.rows[ix].from_problem = None;
        self.rows[ix].filled = true;
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // 结构化的键：编辑器
    // -----------------------------------------------------------------------

    /// 参数行上的「修改…」：打开结构化键的编辑器（`editor.rs`）。`prefill` 为真时一打开就填参考值。
    pub fn open_structured(
        &mut self,
        key: &str,
        prefill: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_structured_editor(key, prefill, window, cx);
    }

    /// 结构化键编辑器的入口：打开 [`SocialEditor`]。两种情况都要使用者核对、在编辑器里点保存才写库。
    pub(super) fn open_structured_editor(
        &mut self,
        key: &str,
        prefill: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.rows.iter().find(|row| row.spec.key == key) else {
            return;
        };
        let Some(kind) = EditorKind::of(key) else {
            return;
        };
        let spec = row.spec;
        // 编辑中的月份里最晚的那一个：编辑器据此提醒"这一版会动到已经建了的月份"
        let last_open_month = self.last_pay_month.map(|month| month.0);
        let source = EditorSource {
            view: &row.view,
            prefill,
            last_open_month,
        };
        let editor = cx.new(|cx| SocialEditor::new(kind, spec, source, window, cx));
        let page = cx.weak_entity();
        let confirm = editor.read(cx).save_id();
        let width = px(editor.read(cx).dialog_width());
        // 对话框的标题要活得和对话框一样久（闭包里用），造一份留在进程里的
        let title: &'static str = Box::leak(format!("修改「{}」", spec.label).into_boxed_str());
        support::form_dialog(
            title,
            width,
            &editor,
            (confirm, "保存", false),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.save_editor(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_editor = Some(editor);
        cx.notify();
    }

    /// 编辑器里点了"保存"：生效月份必填、要是年月（界面查）；值由编辑器用领域层的 `format_*` 拼好、
    /// 先过领域层的校验，有问题就画回编辑器里对应的那一格下面；都没问题才交给服务层按"自某月起"存一版。
    /// 成功后关掉对话框、这一行重新取数。同一个键同一个生效月份已经有一版的，服务层做的是覆盖。
    pub fn save_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.open_editor.clone() else {
            return;
        };
        let key = editor.read(cx).key();
        let Some(row) = self.rows.iter().find(|row| row.spec.key == key) else {
            return;
        };
        let label = row.spec.label;

        // 1. 生效月份必填、要是年月
        let from_text = editor.read(cx).from_text(cx);
        let Some(from) = YearMonth::parse(&from_text) else {
            let problem = if from_text.is_empty() {
                "请填写自哪个月起".to_string()
            } else {
                format!("自哪个月起要写成 2027-01 这样的年月（现在填的是「{from_text}」）")
            };
            editor.update(cx, |editor, cx| {
                editor.set_from_problem(problem, window, cx)
            });
            return;
        };

        // 2. 值（在编辑器里用领域层的函数拼、校验）
        let note = editor.read(cx).note(cx);
        let value = match editor.read(cx).value_text(cx) {
            Ok(value) => value,
            Err(problem) => {
                editor.update(cx, |editor, cx| editor.show_problem(problem, window, cx));
                return;
            }
        };

        // 3. 交给服务层
        match self.service.save_pay_rule(key, from, &value, &note) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_editor = None;
                self.rebuild_key = Some(key.to_string());
                self.after_change(window, cx);
                support::success(
                    format!("已保存「{label}」，自 {} 起", from.display()),
                    window,
                    cx,
                );
            }
            Err(error) => editor.update(cx, |editor, cx| {
                editor.set_form_problem(error.to_string(), cx)
            }),
        }
    }

    // -----------------------------------------------------------------------
    // 自动计算
    // -----------------------------------------------------------------------

    /// 还没有设置的缴费参数（一版都没存过的）：有这种参数时给一句提醒，没有是 `None`。
    /// 没启用时显示在"自动计算"卡片上、带进启用的确认框——十个参数都存过版本，自动计算才有人算得出来
    /// （`hr_domain::social::assemble` 缺一个键就当成没设置齐）。
    pub fn missing_text(&self) -> Option<String> {
        let labels: Vec<&str> = self
            .rows
            .iter()
            .filter(|row| row.view.current.is_none())
            .map(|row| row.spec.label)
            .collect();
        if labels.is_empty() {
            return None;
        }
        Some(format!(
            "还有 {} 个缴费参数没有设置：{}。十个参数都设置过，自动计算才有人算得出来；建议先设置齐再启用。",
            labels.len(),
            labels.join("、")
        ))
    }

    /// 「启用…」：先弹二次确认（不可逆、单向，确认键是实心红），确认了才调服务层。
    pub fn ask_enable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.weak_entity();
        support::confirm(
            ENABLE_TITLE,
            enable_impact(self.missing_text().as_deref()),
            "确认启用",
            true,
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.enable_social_auto(window, cx));
                }
            },
            window,
            cx,
        );
    }

    /// 确认框里点了"确认启用"：调服务层；成功把报告显示出来、重新取数（状态变成已启用），
    /// 失败把服务层的话（重复启用、预置项目被改过等）显示在卡片上。
    pub fn enable_social_auto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.service.enable_social_auto() {
            Ok(report) => {
                self.auto.report = Some(report);
                self.auto.error = None;
                self.after_change(window, cx);
                support::success("已启用社保公积金自动计算", window, cx);
            }
            Err(error) => {
                self.auto.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    // -----------------------------------------------------------------------
    // 历史版本、作废一版
    // -----------------------------------------------------------------------

    /// 「历史…」：打开这个参数的历史版本对话框。已经开着的话不再开第二个（两层对话框的编号会撞）。
    pub fn open_history(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_history.is_some() {
            return;
        }
        let Some(row) = self.rows.iter().find(|row| row.spec.key == key) else {
            return;
        };
        let page = cx.weak_entity();
        let history =
            cx.new(|cx| ParamHistory::new(page.clone(), row.spec, row.view.clone(), window, cx));
        view::open_history_dialog(&history, &page, window, cx);
        self.open_history = Some(history);
        cx.notify();
    }

    /// 关掉"历史版本"对话框（底部的"关闭"）。
    pub fn close_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        self.forget_history(cx);
    }

    /// 对话框已经关掉了（按 Esc、点了外面）：只把"此刻打开着的对话框"记下来。
    fn forget_history(&mut self, cx: &mut Context<Self>) {
        if self.open_history.take().is_some() {
            cx.notify();
        }
    }

    /// 历史版本对话框里某一行的「作废…」：弹出要填原因的红色确认框，逐条列出影响范围。现行的那一版不给作废。
    pub fn ask_void(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.open_history.clone() else {
            return;
        };
        if !history.read(cx).can_void(ix) {
            return;
        }
        let impact = history.read(cx).void_impact(ix);
        let Some(id) = history.read(cx).version_at(ix).map(|version| version.id) else {
            return;
        };
        let form = cx.new(|cx| {
            support::ReasonForm::new(impact, "例如：这一版登记错了、生效月份填错了", window, cx)
        });
        let page = cx.weak_entity();
        support::form_dialog(
            "作废这一版参数",
            px(560.),
            &form,
            ("sp-void-confirm", "确认作废", true),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.confirm_void(id, window, cx));
                }
            },
            window,
            cx,
        );
        self.open_void = Some(form);
        cx.notify();
    }

    /// 确认框里点了"确认作废"：原因必填；作废之后关掉确认框（历史版本对话框还开着），页面和对话框都重新取数。
    fn confirm_void(&mut self, id: PayRuleId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_void.clone() else {
            return;
        };
        let Some(history) = self.open_history.clone() else {
            return;
        };
        // 作废之前先记下是哪一版（通知里要写；作废之后它就不在没作废的清单里了）
        let Some(from) = history
            .read(cx)
            .version_at_id(id)
            .map(|version| version.effective_from)
        else {
            return;
        };
        let label = history.read(cx).label();
        let reason = form.read(cx).reason(cx);
        if reason.is_empty() {
            form.update(cx, |form, cx| {
                form.set_problem("请填写作废的原因，原因会记进操作日志".to_string(), cx)
            });
            return;
        }
        match self.service.void_pay_rule(id, &reason) {
            Ok(()) => {
                // 关掉的是最上面那一层（确认框）；历史版本对话框还开着
                window.close_dialog(cx);
                self.open_void = None;
                self.after_change(window, cx);
                self.refresh_history(cx);
                support::success(
                    format!("已作废「{label}」自 {} 起的那一版", from.display()),
                    window,
                    cx,
                );
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
        cx.notify();
    }

    /// 作废了一版之后，把开着的对话框里的版本换成最新的。
    fn refresh_history(&mut self, cx: &mut Context<Self>) {
        let Some(history) = self.open_history.clone() else {
            return;
        };
        let Some(row) = self
            .rows
            .iter()
            .find(|row| row.spec.key == history.read(cx).key())
        else {
            return;
        };
        let view = row.view.clone();
        history.update(cx, |history, cx| history.set_view(view, cx));
    }

    // -----------------------------------------------------------------------
    // 只读的取数方法（界面测试用）
    // -----------------------------------------------------------------------

    /// 此刻取到的各个键，按登记清单的顺序。
    pub fn keys(&self) -> Vec<&'static str> {
        self.rows.iter().map(|row| row.spec.key).collect()
    }

    /// 取数失败的原因。
    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    /// "自动计算"此刻的启用状态。
    pub fn auto_status(&self) -> Option<&SocialAutoStatus> {
        self.auto.status.as_ref()
    }

    /// 刚启用成功时的报告。
    pub fn auto_report(&self) -> Option<SocialAutoReport> {
        self.auto.report.clone()
    }

    /// 刚启用失败时的原因（服务层的话）。
    pub fn auto_error(&self) -> Option<&str> {
        self.auto.error.as_deref()
    }

    /// 这个参数现行那一版的值（存库的文字）；还没有值是 `None`。
    pub fn current_value(&self, key: &str) -> Option<String> {
        self.row_of(key).and_then(|ix| {
            self.rows[ix]
                .view
                .current
                .as_ref()
                .map(|rule| rule.value_text.trim().to_string())
        })
    }

    /// 这个参数现行那一版的生效月份；还没有值是 `None`。
    pub fn current_from(&self, key: &str) -> Option<YearMonth> {
        self.row_of(key).and_then(|ix| {
            self.rows[ix]
                .view
                .current
                .as_ref()
                .map(|rule| rule.effective_from)
        })
    }

    /// 这个参数的参考值（存库的文字）；没有参考值是 `None`。
    pub fn reference_value(&self, key: &str) -> Option<String> {
        self.row_of(key)
            .and_then(|ix| self.rows[ix].view.reference.clone())
    }

    /// 大病此刻填的两个金额（单位、个人）。没有这一行、或者不是大病时是 `None`。
    pub fn typed_critical_illness(&self, key: &str, cx: &App) -> Option<(String, String)> {
        let row = self.row_of(key).map(|ix| &self.rows[ix])?;
        row.unit.as_ref()?;
        let text = |state: &Option<Entity<InputState>>| {
            state
                .as_ref()
                .map(|state| state.read(cx).value().trim().to_string())
                .unwrap_or_default()
        };
        Some((text(&row.unit), text(&row.person)))
    }

    /// 档位此刻选中的编码；还没有这一行、或者不是档位时是 `None`，停在"请选择"上是空串。
    pub fn typed_district(&self, key: &str, cx: &App) -> Option<String> {
        let row = self.row_of(key).map(|ix| &self.rows[ix])?;
        row.choice.as_ref().map(|_| row.typed_district(cx))
    }

    /// 此刻填在生效月份里的文字。没有这一行、或者这一行没有「自」栏（结构化的键）时是 `None`。
    pub fn typed_from(&self, key: &str, cx: &App) -> Option<String> {
        let row = self.row_of(key).map(|ix| &self.rows[ix])?;
        row.from.as_ref().map(|_| row.typed_from_text(cx))
    }

    /// 此刻填在说明里的文字。没有这一行、或者这一行没有说明栏（结构化的键）时是 `None`。
    pub fn typed_note(&self, key: &str, cx: &App) -> Option<String> {
        let row = self.row_of(key).map(|ix| &self.rows[ix])?;
        row.note.as_ref().map(|_| row.typed_note(cx))
    }

    /// 这个参数现在改没改（"保存"按钮亮不亮）。结构化的键在编辑器里改，这里永远是 `false`。
    pub fn is_dirty(&self, key: &str, cx: &App) -> bool {
        self.row_of(key).is_some_and(|ix| self.rows[ix].dirty(cx))
    }

    /// 这个参数现在有没有「按现行政策填入」按钮（结构化的键在编辑器里填，行上没有）。
    pub fn can_fill(&self, key: &str) -> bool {
        self.row_of(key).is_some_and(|ix| {
            let row = &self.rows[ix];
            row.is_simple() && row.can_fill()
        })
    }

    /// 这个参数刚填入过参考值、还没有保存。
    pub fn is_filled(&self, key: &str) -> bool {
        self.row_of(key).is_some_and(|ix| self.rows[ix].filled)
    }

    /// 这一行值的问题（服务层拒绝时的话）。
    pub fn problem_of(&self, key: &str) -> Option<String> {
        self.row_of(key)
            .and_then(|ix| self.rows[ix].problem.clone())
    }

    /// 这一行生效月份的问题（没填、认不出来）。
    pub fn from_problem_of(&self, key: &str) -> Option<String> {
        self.row_of(key)
            .and_then(|ix| self.rows[ix].from_problem.clone())
    }

    /// 这一行生效月份的提醒：值或生效月份改过了、而且会动到已经建了的月份时才有。
    pub fn from_hint_of(&self, key: &str, cx: &App) -> Option<String> {
        self.row_of(key)
            .and_then(|ix| self.effective_month_hint(&self.rows[ix], cx))
    }

    /// 这个参数没作废的版本数。
    pub fn version_count(&self, key: &str) -> usize {
        self.row_of(key)
            .map_or(0, |ix| self.rows[ix].view.versions.len())
    }

    /// 这个参数已作废的版本数。
    pub fn voided_count(&self, key: &str) -> usize {
        self.row_of(key)
            .map_or(0, |ix| self.rows[ix].view.voided.len())
    }

    /// 打开着的"历史版本"对话框。
    pub fn history(&self) -> Option<&Entity<ParamHistory>> {
        self.open_history.as_ref()
    }

    /// 打开着的"作废这一版"确认框。
    pub fn void_form(&self) -> Option<&Entity<support::ReasonForm>> {
        self.open_void.as_ref()
    }

    /// 最近一次打开的结构化编辑器。保存成功之后是 `None`；对话框按 Esc、点取消关掉时它还在，
    /// 界面测试断言"对话框关掉了"要看对话框里的元素还在不在。
    pub fn editor(&self) -> Option<&Entity<SocialEditor>> {
        self.open_editor.as_ref()
    }

    // -----------------------------------------------------------------------
    // 往控件里填（界面测试用）
    // -----------------------------------------------------------------------

    /// 把大病两个金额填成给定的文字（程序填值不发输入框的事件，所以顺手清提示）。
    /// 不是大病这一行时什么都不做。
    pub fn type_critical_illness(
        &mut self,
        key: &str,
        unit: &str,
        person: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (unit_state, person_state) = match self.row_of(key).map(|ix| &self.rows[ix]) {
            Some(row) => (row.unit.clone(), row.person.clone()),
            None => return,
        };
        if let Some(input) = unit_state {
            input.update(cx, |input, cx| input.set_value(unit, window, cx));
        }
        if let Some(input) = person_state {
            input.update(cx, |input, cx| input.set_value(person, window, cx));
        }
        self.row_edited(key, cx);
    }

    /// 把档位选成 `code`。不是档位这一行时什么都不做。
    pub fn type_district(
        &mut self,
        key: &str,
        code: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choice = self
            .row_of(key)
            .and_then(|ix| self.rows[ix].choice.as_ref());
        if let Some(choice) = choice {
            choice.select(code, window, cx);
        }
        self.row_edited(key, cx);
    }

    /// 把某个参数的生效月份填成 `month`（`YYYY-MM`）。结构化的键没有这一栏，什么都不做。
    pub fn type_from(
        &mut self,
        key: &str,
        month: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.row_of(key).and_then(|ix| {
            self.rows[ix]
                .from
                .as_ref()
                .map(|from| from.read(cx).input().clone())
        });
        if let Some(input) = input {
            input.update(cx, |input, cx| input.set_value(month, window, cx));
        }
        self.row_edited(key, cx);
    }

    /// 把某个参数的说明填成 `note`。结构化的键没有这一栏，什么都不做。
    pub fn type_note(
        &mut self,
        key: &str,
        note: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.row_of(key).and_then(|ix| self.rows[ix].note.clone());
        if let Some(input) = input {
            input.update(cx, |input, cx| input.set_value(note, window, cx));
        }
        self.row_edited(key, cx);
    }

    /// 编辑器里某一格填成 `text`（界面测试用；编辑器没开着时什么都不做）。
    pub fn type_editor_cell(
        &mut self,
        slot: Slot,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = self.open_editor.clone();
        if let Some(editor) = editor {
            editor.update(cx, |editor, cx| editor.type_cell(slot, text, window, cx));
        }
    }

    /// 编辑器的生效月份填成 `month`（界面测试用）。
    pub fn type_editor_from(&mut self, month: &str, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.open_editor.clone();
        if let Some(editor) = editor {
            editor.update(cx, |editor, cx| editor.type_from(month, window, cx));
        }
    }
}

// ---------------------------------------------------------------------------
// 历史版本对话框
// ---------------------------------------------------------------------------

/// "历史版本"对话框的内容：一个参数的全部版本，一张只读的表；非现行、未作废的版本可以作废。
pub struct ParamHistory {
    /// 哪一个参数。
    spec: &'static RuleSpec,
    /// 这个参数此刻的全部版本和参考值；作废一版之后由页面重新取数换上。
    view: PayRuleView,
    table: Entity<TableState<view::HistoryTable>>,
}

impl ParamHistory {
    fn new(
        page: WeakEntity<SocialParamsPage>,
        spec: &'static RuleSpec,
        view: PayRuleView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = cx.new(|cx| {
            TableState::new(view::HistoryTable::new(page, spec), window, cx)
                .row_selectable(true)
                .cell_selectable(false)
                .col_selectable(false)
                .sortable(false)
        });
        let history = Self { spec, view, table };
        history.push_rows(cx);
        history
    }

    /// 把此刻的版本交给表。
    fn push_rows(&self, cx: &mut Context<Self>) {
        let rows = self.all_versions();
        let current = self.view.current.as_ref().map(|rule| rule.id);
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set(rows, current);
            table.refresh(cx);
        });
    }

    /// 表里的各行：没作废的新在前，已作废的跟在后面（也新的在前）。
    fn all_versions(&self) -> Vec<PayRule> {
        let mut rows = self.view.versions.clone();
        rows.extend(self.view.voided.iter().cloned());
        rows
    }

    /// 换上重新取到的版本（作废了一版之后）。
    fn set_view(&mut self, view: PayRuleView, cx: &mut Context<Self>) {
        self.view = view;
        self.push_rows(cx);
        cx.notify();
    }

    /// 哪一个参数的键。
    pub fn key(&self) -> &'static str {
        self.spec.key
    }

    /// 哪一个参数的名称。
    pub fn label(&self) -> &'static str {
        self.spec.label
    }

    /// 表里有几行。
    pub fn row_count(&self) -> usize {
        self.view.versions.len() + self.view.voided.len()
    }

    /// 表里第 `ix` 行是哪一版。
    pub fn version_at(&self, ix: usize) -> Option<PayRule> {
        self.all_versions().get(ix).cloned()
    }

    /// 编号是 `id` 的那一版（不在表里时是 `None`）。
    pub fn version_at_id(&self, id: PayRuleId) -> Option<PayRule> {
        self.all_versions().into_iter().find(|rule| rule.id == id)
    }

    /// 表里第 `ix` 行是不是现行的那一版（按编号对）。
    pub fn is_current(&self, ix: usize) -> bool {
        self.version_at(ix).is_some_and(|rule| {
            self.view
                .current
                .as_ref()
                .is_some_and(|current| current.id == rule.id)
        })
    }

    /// 表里第 `ix` 行能不能作废：现行的那一版不给作废（要换值就改它的值，或另存一版），已作废的也不用再作废。
    pub fn can_void(&self, ix: usize) -> bool {
        self.version_at(ix)
            .is_some_and(|rule| !rule.voided && !self.is_current(ix))
    }

    /// 作废第 `ix` 行那一版的影响范围（确认框里逐条列出；第一条是最要紧的话，按警示画）。
    pub fn void_impact(&self, ix: usize) -> Vec<String> {
        let Some(version) = self.version_at(ix) else {
            return Vec::new();
        };
        let from = version.effective_from.display();
        let mut impact = vec![
            VOID_WARNING.to_string(),
            format!("「{}」自 {from} 起的那一版。", self.spec.label),
        ];
        // 它前面还有没有版本：没有的话，作废后到下一版生效之前这一项就是空的
        let earlier =
            self.view.versions.iter().any(|other| {
                other.id != version.id && other.effective_from < version.effective_from
            });
        if !earlier {
            let later = self
                .view
                .versions
                .iter()
                .filter(|other| other.effective_from > version.effective_from)
                .map(|other| other.effective_from)
                .min();
            impact.push(match later {
                Some(next) => format!(
                    "它是最早的一版：作废后，自 {from} 起到 {} 之前这一项没有值。",
                    next.display()
                ),
                None => format!("它是这一项仅剩的一版：作废后自 {from} 起这一项没有值。"),
            });
        }
        impact.push("这次作废（含原因）会记进操作日志。".to_string());
        impact
    }
}

// percent_text 的边界在编译期验不掉，配几个单元测试。
#[cfg(test)]
mod tests {
    use super::percent_text;

    /// 小数点右移两位、去掉多余的尾零。
    #[test]
    fn percent_text_shifts_the_decimal_point() {
        assert_eq!(percent_text("0.16"), "16");
        assert_eq!(percent_text("0.08"), "8");
        assert_eq!(percent_text("0.007"), "0.7");
        assert_eq!(percent_text("0.003"), "0.3");
        assert_eq!(percent_text("0.099"), "9.9");
        assert_eq!(percent_text("0.5"), "50");
        assert_eq!(percent_text("1"), "100");
        assert_eq!(percent_text("0"), "0");
        assert_eq!(percent_text("0.1600"), "16");
    }

    /// 认不出的写法原样返回（正常到不了这一步：输入是领域层认过的文本）。
    #[test]
    fn percent_text_passes_unrecognized_text_through() {
        assert_eq!(percent_text("abc"), "abc");
        assert_eq!(percent_text(""), "");
        assert_eq!(percent_text("1.2.3"), "1.2.3");
    }
}
