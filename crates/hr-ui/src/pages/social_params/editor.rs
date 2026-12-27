//! 缴费参数的结构化编辑器（工作包 S8）：六个费率键（养老、医疗、失业、生育、工伤、公积金）、
//! 社保缴费基数上下限、公积金缴存基数上下限的对话框内容。
//!
//! 照预扣率表编辑器的做法（`pay/tax_table.rs`）：顶部是说明加「按现行政策填入」，中间逐格编辑，
//! 最下面填生效月份（缴费月份）和这一版的说明。这一页的结构化键每个都是一行几格（费率是单位、个人两格；
//! 两种上下限都是上限、下限两格——公积金的下限 2026-12-27 起只存本单位的一个数，不再分档），
//! 没有可增删的行，所以没有「添加」「移除」。
//!
//! 旧库（v0.1.0）按三个档位存的公积金上下限：服务层给编辑器的现行一版已经是按档位定下来的那一个下限，
//! 这里只管显示和另存。那一版在库里还是旧版的时，生效月份带成**当前月**、顶上提醒一句——点保存是从本月起
//! 另存一版，库里旧的那一版原样留着（它管着更早的月份，改写它会让那些月份的公积金跟着变）。
//!
//! 这里只做采集和显示，规矩有三条：
//!
//! - **不拼、不拆 JSON。**打开时用领域层的 `social::parse_*` 把值文本拆成各格，保存时用 `format_*` 拼回去；
//!   输入框里的比例、金额也只经领域层的 `pay_rule::parse_ratio`、`money::parse_cents` 认，界面不做任何换算。
//! - **合不合法由领域层说。**拼好的值文本交给 `pay_rule::validate_rule`，它说的画在整个表单下面（这一页的键
//!   一处错就整个值作废，落不到某一格）；只有"没填"这一种是界面自己查的，画在那一格下面。
//! - **填入的只是参考值。**「按现行政策填入」把领域层的参考值（服务层经 `PayRuleView.reference` 带来）填进各格，
//!   不点保存不写库；填完提醒"还没核对"，由使用者核对后自己点保存。
//!
//! 界面层不直接依赖 rust_decimal：比例只在领域层的 `parse_ratio` 认过之后装回 `KindRates`（类型靠推断走，
//! 不写它的路径），显示上需要的百分数写法由页面的 [`super::percent_text`] 用文本换算。

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;

use gpui_kit::component::form::{Form, field};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, TestSupportExt, Window, div, px,
};

use hr_app::pay::view::PayRuleView;
use hr_domain::DomainError;
use hr_domain::dates::YearMonth;
use hr_domain::money;
use hr_domain::pay_model::{PayRule, SocialKind};
use hr_domain::pay_rule::{self, RuleSpec};
use hr_domain::social::{self, Bounds, KindRates};

use crate::metrics::{CONTROL_HEIGHT, standard_button};
use crate::support::{self, MonthFieldState, month_control};
use crate::widgets;

use super::{FILLED_HINT, FROM_HINT};

// ---------- 常量 ----------

/// 年月输入框的占位文字。
const MONTH_PLACEHOLDER: &str = "YYYY-MM";
/// 这一版的说明的占位文字。
const NOTE_PLACEHOLDER: &str = "说明（可不填），例如依据哪份文件";
/// 比例输入框的占位文字：只提示写法，不做换算。
const RATE_PLACEHOLDER: &str = "如 0.16";
/// 金额输入框的占位文字。
const AMOUNT_PLACEHOLDER: &str = "如 22017.00";
/// 必填的金额格空着时的说明（界面自己查的"没填"；填了但不合法的文字来自领域层）。
const BLANK_AMOUNT: &str = "还没有填：请写成金额，例如 22017.00";
/// 编辑器里"参考值"那句说明（昆明的数据有没核实的项，使用者要知道）。
const REFERENCE_NOTE: &str =
    "参考值来自昆明的公开数据，未核实的项见各项说明；正式使用前请据实核对。";
/// 现行的一版在库里是旧版按三个档位存的：顶部提醒这一句。
const LEGACY_HINT: &str = "现行的一版是旧版程序按三个档位存的（一类区 / 二类区 / 三类区）。这里显示的是本月用到的那一档的下限；点「保存」会从本月起另存一版只带这一个下限的，原来那一版原样留着。";
/// 旧版的三档又定不下用哪一档（库里没有档位的记录）：画在整个表单下面的话。
const LEGACY_UNSETTLED: &str = "现行的一版是旧版程序按三个档位存的，找不到当时「用哪一档」的记录，定不下本单位的下限；请填上上限和本单位的下限后保存。";

/// 比例输入框的宽度。
const RATE_WIDTH: f32 = 190.;
/// 金额输入框的宽度。
const AMOUNT_WIDTH: f32 = 200.;
/// 险种名称那一格的宽度（费率编辑器里最左一格）。
const KIND_WIDTH: f32 = 130.;
/// 公积金"缴存比例"那一格的宽度（标题长）。
const HPF_RATE_WIDTH: f32 = 260.;

// ---------- 元素编号 ----------

thread_local! {
    /// 元素编号的登记处（见 [`fixed`]）："编号" → 造好一次就留在进程里的那份文字。
    static ELEMENT_IDS: RefCell<HashMap<String, &'static str>> = RefCell::new(HashMap::new());
}

/// 把一段文字变成留在进程里的 `&'static str`，同一段文字只造一次
/// （`support::text_input`、`support::month_control` 只收 `'static` 的编号）。
fn fixed(text: String) -> &'static str {
    ELEMENT_IDS.with(|ids| match ids.borrow_mut().entry(text.clone()) {
        Entry::Occupied(found) => *found.get(),
        Entry::Vacant(missing) => *missing.insert(Box::leak(text.into_boxed_str())),
    })
}

/// 键的短名（去掉 `social.` 前缀）：`social.rate_pension` → `rate_pension`。
fn short_of(key: &str) -> &str {
    key.strip_prefix(pay_rule::keys::SOCIAL_PREFIX)
        .unwrap_or(key)
}

// ---------- 种类、格子 ----------

/// 这一页的结构化键各是哪一种编辑器。六个费率键共用 [`EditorKind::Rate`]，险种不同、格子一样。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKind {
    /// 一个险种的费率（单位比例、个人比例；公积金只有"缴存比例"一格）。
    Rate(SocialKind),
    /// 社保缴费基数上下限（四个社保险种共用一套）。
    InsuranceBounds,
    /// 公积金缴存基数上下限（上限加本单位的一个下限；格子和社保上下限一样）。
    HpfBounds,
}

impl EditorKind {
    /// 键对应哪一种编辑器；不是这一页的结构化键时是 `None`。
    pub fn of(key: &str) -> Option<Self> {
        match key {
            pay_rule::keys::RATE_PENSION => Some(Self::Rate(SocialKind::Pension)),
            pay_rule::keys::RATE_MEDICAL => Some(Self::Rate(SocialKind::Medical)),
            pay_rule::keys::RATE_UNEMPLOYMENT => Some(Self::Rate(SocialKind::Unemployment)),
            pay_rule::keys::RATE_MATERNITY => Some(Self::Rate(SocialKind::Maternity)),
            pay_rule::keys::RATE_INJURY => Some(Self::Rate(SocialKind::Injury)),
            pay_rule::keys::RATE_HPF => Some(Self::Rate(SocialKind::Hpf)),
            pay_rule::keys::BASE_BOUNDS => Some(Self::InsuranceBounds),
            pay_rule::keys::HPF_BOUNDS => Some(Self::HpfBounds),
            _ => None,
        }
    }

    /// 是不是公积金（它的值文本只有"缴存比例"一栏，单位与个人一致）。
    fn is_hpf(self) -> bool {
        matches!(self, Self::Rate(SocialKind::Hpf))
    }

    /// 对话框的宽度（像素）：每一种都是一行两格，同一个宽度。
    fn dialog_width(self) -> f32 {
        720.
    }
}

/// 编辑器里的一格（出错时把说明画到哪一格下面；界面测试也用它指明往哪一格填）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// 单位比例。
    Unit,
    /// 个人比例；公积金编辑器里是"缴存比例"（单位与个人一致的那一格）。
    Person,
    /// 上限。
    Upper,
    /// 下限。
    Lower,
}

impl Slot {
    /// 编号里这一格的名字。
    fn column(self) -> &'static str {
        match self {
            Slot::Unit => "unit",
            Slot::Person => "person",
            Slot::Upper => "upper",
            Slot::Lower => "lower",
        }
    }
}

/// 保存前查出来的一处问题。
pub enum Located {
    /// 落在某一格：画到那一格下面，输入框描红、光标放过去。
    Field { slot: Slot, message: String },
    /// 对不到具体某一格（上下限颠倒、服务层拒绝的这一类）：画在整个表单下面。
    Whole { message: String },
}

/// 打开编辑器时要页面给的东西。
pub(super) struct EditorSource<'a> {
    /// 服务层给的这一键的全部版本和参考值：现行的一版从这里带出。
    pub(super) view: &'a PayRuleView,
    /// 一打开就把参考值填进各格（「按现行政策填入」）。
    pub(super) prefill: bool,
    /// 编辑中的工资月份里最晚的那一个（缴费月份默认等于工资月份）；生效月份不晚于它的改动会动到那些月份，要提醒。
    pub(super) last_open_month: Option<YearMonth>,
}

/// 各格的输入框。哪种编辑器用哪几格见 [`CellTexts::build`]。
struct Cells {
    unit: Option<Entity<InputState>>,
    /// 个人比例；公积金编辑器里是"缴存比例"。
    person: Option<Entity<InputState>>,
    upper: Option<Entity<InputState>>,
    lower: Option<Entity<InputState>>,
}

impl Cells {
    fn at(&self, slot: Slot) -> Option<&Entity<InputState>> {
        match slot {
            Slot::Unit => self.unit.as_ref(),
            Slot::Person => self.person.as_ref(),
            Slot::Upper => self.upper.as_ref(),
            Slot::Lower => self.lower.as_ref(),
        }
    }

    /// 找一个输入框是哪一格（打字清提示用）。
    fn slot_of(&self, state: &Entity<InputState>) -> Option<Slot> {
        [
            (Slot::Unit, self.unit.as_ref()),
            (Slot::Person, self.person.as_ref()),
            (Slot::Upper, self.upper.as_ref()),
            (Slot::Lower, self.lower.as_ref()),
        ]
        .into_iter()
        .find(|(_, cell)| cell.is_some_and(|cell| cell == state))
        .map(|(slot, _)| slot)
    }

    fn all(&self) -> Vec<&Entity<InputState>> {
        [
            self.unit.as_ref(),
            self.person.as_ref(),
            self.upper.as_ref(),
            self.lower.as_ref(),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// 建格子时各格的初始文字（这一种编辑器没有的格是空串，不会建出来）。
#[derive(Default)]
struct CellTexts {
    unit: String,
    person: String,
    upper: String,
    lower: String,
}

impl CellTexts {
    /// 按种类建出各格的输入框并订阅它们。公积金只有"缴存比例"一格（解析时单位、个人两栏装的是同一个值）；
    /// 两种上下限都是上限、下限两格。
    fn build(
        &self,
        kind: EditorKind,
        window: &mut Window,
        cx: &mut Context<SocialEditor>,
    ) -> Cells {
        let mut cell = |text: &str, placeholder: &'static str| {
            SocialEditor::make_cell(text, placeholder, window, cx)
        };
        match kind {
            EditorKind::Rate(SocialKind::Hpf) => Cells {
                unit: None,
                person: Some(cell(&self.person, RATE_PLACEHOLDER)),
                upper: None,
                lower: None,
            },
            EditorKind::Rate(_) => Cells {
                unit: Some(cell(&self.unit, RATE_PLACEHOLDER)),
                person: Some(cell(&self.person, RATE_PLACEHOLDER)),
                upper: None,
                lower: None,
            },
            EditorKind::InsuranceBounds | EditorKind::HpfBounds => Cells {
                unit: None,
                person: None,
                upper: Some(cell(&self.upper, AMOUNT_PLACEHOLDER)),
                lower: Some(cell(&self.lower, AMOUNT_PLACEHOLDER)),
            },
        }
    }
}

/// 缴费参数的结构化编辑器（对话框内容）。
pub struct SocialEditor {
    /// 哪一种编辑器（险种、上下限）。
    kind: EditorKind,
    /// 登记清单里的那一项（键、名称）。
    spec: &'static RuleSpec,
    /// 参考值（"按现行政策填入"用）。
    reference: Option<String>,
    /// 打开时的现行一版：生效月份、说明从它带出，也用来判断"改没改"。
    current: Option<PayRule>,
    /// 各格的输入框。
    cells: Cells,
    /// 自（生效月份，缴费月份）。
    from: Entity<MonthFieldState>,
    /// 这一版的说明（可不填）。
    note: Entity<InputState>,
    /// 编辑中的工资月份里最晚的那一个：生效月份不晚于它的改动会动到那些月份，要提醒。
    last_open_month: Option<YearMonth>,
    /// 刚点过「按现行政策填入」、还没有保存：提醒一句。
    filled: bool,
    /// 现行的一版在库里是旧版按三个档位存的、已经按档位定下来的那一个下限：顶部提醒一句，
    /// 生效月份带的是当前月（保存时另存一版，不改写旧的那一版）。
    legacy: bool,
    /// 某一格的问题（"没填"这一种界面自己查的）。
    field_problem: Option<(Slot, String)>,
    /// 不属于某一格的问题：上下限颠倒、服务层拒绝时的话。
    form_problem: Option<String>,
    /// 生效月份的问题：没填，或者认不出来。
    from_problem: Option<String>,
    /// 上一次记下的生效月份栏里的文字（打开、填入、改动时记）。年月栏打开、关掉年历也会通知，
    /// 拿它分辨月份是不是真的变了——没变就不清提示（清提示只认内容改动）。
    seen_from: String,
}

// ---------- 小件 ----------

fn input_text(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().trim().to_string()
}

/// 设了值的格子显示它自己的写法（`0.16`），没设置的是空串。类型对 `Display` 泛型走，
/// 界面层不直接依赖 rust_decimal，不写它的路径。
fn display_text<T: std::fmt::Display>(value: Option<T>) -> String {
    value.map(|decimal| decimal.to_string()).unwrap_or_default()
}

/// 各格的列标题和宽度，按编辑器的种类。
fn headings(kind: EditorKind) -> Vec<(&'static str, f32)> {
    match kind {
        EditorKind::Rate(SocialKind::Hpf) => {
            vec![("缴存比例（单位与个人一致）", HPF_RATE_WIDTH)]
        }
        EditorKind::Rate(_) => vec![("单位比例", RATE_WIDTH), ("个人比例", RATE_WIDTH)],
        // 两种上下限都是上限、下限两格：公积金的下限是本单位的一个数，不分档
        EditorKind::InsuranceBounds | EditorKind::HpfBounds => {
            vec![("上限（元）", AMOUNT_WIDTH), ("下限（元）", AMOUNT_WIDTH)]
        }
    }
}

// ---------------------------------------------------------------------------
// 建立
// ---------------------------------------------------------------------------

impl SocialEditor {
    /// 打开编辑器。`source.prefill` 为真时一打开就把参考值填进各格（「按现行政策填入」）、生效月份带成当前月；
    /// 否则各格是现行那一版的内容，生效月份、说明也从它带出。两种情况都要使用者核对、点保存才写库。
    pub(super) fn new(
        kind: EditorKind,
        spec: &'static RuleSpec,
        source: EditorSource<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let EditorSource {
            view,
            prefill,
            last_open_month,
        } = source;
        let current = view.current.clone();
        let reference = view.reference.clone();
        // 现行的一版是旧版按三个档位存的、服务层已经按档位定下来的：生效月份带成当前月，保存时另存一版——
        // 改写旧的那一版会让它管着的更早月份的公积金跟着变。定不下来的那种（没有档位的记录）照旧带原月份，
        // 重新填一遍直接覆盖它
        let legacy = view.current_is_legacy
            && current.as_ref().is_some_and(|rule| {
                matches!(
                    social::parse_social_hpf_bounds(spec.key, rule.value_text.trim()),
                    Ok(social::HpfBoundsValue::Single(_))
                )
            });
        let today = YearMonth::of(hr_domain::clock::today()).display();
        let from_text = match (&current, prefill) {
            (Some(_), _) if legacy => today,
            (Some(rule), _) => rule.effective_from.display(),
            // 填入参考值时生效月份带成当前月
            (None, true) => today,
            (None, false) => String::new(),
        };
        let note_text = current
            .as_ref()
            .map_or_else(String::new, |rule| rule.note.clone());
        let value_text = current
            .as_ref()
            .map_or_else(String::new, |rule| rule.value_text.clone());
        let from_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(from_text.clone())
                .placeholder(MONTH_PLACEHOLDER)
        });
        let from = cx.new(|_| MonthFieldState::wrap(from_input));
        let note = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(note_text)
                .placeholder(NOTE_PLACEHOLDER)
        });
        let mut editor = Self {
            kind,
            spec,
            reference,
            current,
            cells: Cells {
                unit: None,
                person: None,
                upper: None,
                lower: None,
            },
            from,
            note,
            last_open_month,
            filled: false,
            legacy,
            field_problem: None,
            form_problem: None,
            from_problem: None,
            seen_from: from_text,
        };
        // 在年月栏里打字是输入框的事件；年历里选中一个月是程序填值，不发输入框的事件，
        // 所以两条路都盯（一期员工表单、预扣率表编辑器都是这样）
        let month_input = editor.from.read(cx).input().clone();
        cx.subscribe_in(
            &month_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if support::content_changed(event) {
                    this.month_edited(cx);
                }
            },
        )
        .detach();
        cx.observe_in(&editor.from, window, |this, _, _, cx| this.month_edited(cx))
            .detach();
        editor.listen_note(window, cx);
        // 先把格子建出来（还没有任何值的键也能直接填；解码不了时格子是空的，能重新填）；
        // 有现行值时再用领域层的解码函数拆出各格，解码不了时把领域层的话画在表单下面
        if let Err(error) = editor.load_cells(
            (!value_text.is_empty()).then_some(value_text.as_str()),
            window,
            cx,
        ) {
            editor.form_problem = Some(if error.message == LEGACY_UNSETTLED {
                LEGACY_UNSETTLED.to_string()
            } else {
                format!("现行的一版读不出来，下面是空的：{}", error.message)
            });
        }
        if prefill {
            editor.fill(window, cx);
        }
        editor
    }

    /// 建一格输入框并订阅它：内容一改就清掉那一格上一次的提示和整个表单的提示
    /// （只认内容改动：光标移进、移出不清提示，见 `support::content_changed`）。
    fn make_cell(
        text: &str,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<SocialEditor>,
    ) -> Entity<InputState> {
        let state = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(text.to_string())
                .placeholder(placeholder)
        });
        cx.subscribe_in(&state, window, |this, cell, event: &InputEvent, _, cx| {
            if support::content_changed(event) {
                if let Some(slot) = this.cells.slot_of(cell) {
                    this.clear_field(slot);
                }
                this.form_problem = None;
                this.filled = false;
                cx.notify();
            }
        })
        .detach();
        state
    }

    fn listen_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let note = self.note.clone();
        cx.subscribe_in(&note, window, move |this, _, event: &InputEvent, _, cx| {
            if support::content_changed(event) {
                this.form_problem = None;
                this.filled = false;
                cx.notify();
            }
        })
        .detach();
    }

    /// 按值文本重建各格（领域层的 `parse_*` 解码）。`value` 是 `None` 时建出**全空的格子**——还没有任何值的键
    /// （第一次录入）打开编辑器也是一格不缺，直接就能填。解码不了时格子照样建出来（全空，能重新填），
    /// 领域层的话作为错误带回去，由调用方画出来。
    ///
    /// 公积金上下限遇到旧版按三个档位存、又定不下用哪一档的：上限照带出来，下限空着让人填，错误是
    /// [`LEGACY_UNSETTLED`] 那一句（正常到不了这里——服务层给编辑器的要么是现行存法，要么已经按档位定过了）。
    fn load_cells(
        &mut self,
        value: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), DomainError> {
        let key = self.spec.key;
        // 各格的文字：有值文本时经领域层的解析函数拆出来，没有时全是空串。
        // 比例的格子写的就是存库的小数文本（`0.16`），不是百分数：显示上的人话在页面的摘要里
        let mut texts = CellTexts::default();
        let problem = value.and_then(|value| {
            match self.kind {
                EditorKind::Rate(kind_of) => {
                    social::parse_social_rates(key, value, kind_of).map(|rates| {
                        texts.unit = display_text(rates.unit);
                        texts.person = display_text(rates.person);
                    })
                }
                EditorKind::InsuranceBounds => {
                    social::parse_social_bounds(key, value).map(|bounds| {
                        texts.upper = money::format_cents(bounds.upper_cents);
                        texts.lower = money::format_cents(bounds.lower_cents);
                    })
                }
                EditorKind::HpfBounds => match social::parse_social_hpf_bounds(key, value) {
                    Ok(social::HpfBoundsValue::Single(bounds)) => {
                        texts.upper = money::format_cents(bounds.upper_cents);
                        texts.lower = money::format_cents(bounds.lower_cents);
                        Ok(())
                    }
                    Ok(social::HpfBoundsValue::Tiered(tiers)) => {
                        texts.upper = money::format_cents(tiers.upper_cents);
                        Err(DomainError::new(key, LEGACY_UNSETTLED.to_string()))
                    }
                    Err(error) => Err(error),
                },
            }
            .err()
        });
        self.cells = texts.build(self.kind, window, cx);
        match problem {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    // -----------------------------------------------------------------------
    // 动作
    // -----------------------------------------------------------------------

    /// 「按现行政策填入」：用参考值换掉表里的各格，生效月份空着时带成当前月。**不保存、不写库**——
    /// 填完由使用者核对、点保存（二期开发方案 1.5 第 1 条）。
    pub fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reference) = self.reference.clone() else {
            return;
        };
        match self.load_cells(Some(reference.as_str()), window, cx) {
            Ok(()) => {
                self.field_problem = None;
                self.form_problem = None;
                self.from_problem = None;
                // 生效月份空着才带成当前月：使用者已经填了月份的不动
                if self.from_text(cx).is_empty() {
                    let month = YearMonth::of(hr_domain::clock::today()).display();
                    self.from
                        .read(cx)
                        .input()
                        .clone()
                        .update(cx, |input, cx| input.set_value(month, window, cx));
                    // 程序填的值记下来：之后只是打开年历不算月份变了
                    self.seen_from = self.from_text(cx);
                }
                self.filled = true;
            }
            Err(error) => {
                self.form_problem = Some(format!("参考值读不出来：{}", error.message));
            }
        }
        cx.notify();
    }

    /// 生效月份变了（在框里打字，或者在年历里选了一个月）：清掉它下面上一次的提示。
    /// 年月栏打开、翻年、关掉年历时也会通知，但那不算月份变了，提示留着。
    fn month_edited(&mut self, cx: &mut Context<Self>) {
        let text = self.from_text(cx);
        if text != self.seen_from {
            self.seen_from = text;
            self.from_problem = None;
            self.form_problem = None;
        }
        // 年历开着还是关着由年月栏定，它通知了这边就要跟着重画
        cx.notify();
    }

    fn clear_field(&mut self, slot: Slot) {
        if self
            .field_problem
            .as_ref()
            .is_some_and(|(at_slot, _)| *at_slot == slot)
        {
            self.field_problem = None;
        }
    }

    /// 保存前把查出来的问题画回去：落在某一格就画到那一格下面、光标放过去，否则画在整个表单下面。
    pub(super) fn show_problem(
        &mut self,
        problem: Located,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = match problem {
            Located::Field { slot, message } => {
                self.field_problem = Some((slot, message));
                Some(slot)
            }
            Located::Whole { message } => {
                self.form_problem = Some(message);
                None
            }
        };
        if let Some(slot) = at
            && let Some(state) = self.cells.at(slot).cloned()
        {
            state.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    /// 生效月份的问题（没填、认不出来）：画在年月栏下面，光标放过去。
    pub(super) fn set_from_problem(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.from_problem = Some(text);
        self.from
            .read(cx)
            .input()
            .clone()
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// 服务层拒绝时的话：画在整个表单下面。
    pub(super) fn set_form_problem(&mut self, text: String, cx: &mut Context<Self>) {
        self.form_problem = Some(text);
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // 读
    // -----------------------------------------------------------------------

    /// 哪一个参数的键。
    pub fn key(&self) -> &'static str {
        self.spec.key
    }

    /// 哪一种编辑器。
    pub fn kind(&self) -> EditorKind {
        self.kind
    }

    /// 对话框的宽度。
    pub(super) fn dialog_width(&self) -> f32 {
        self.kind.dialog_width()
    }

    /// "保存"按钮的元素编号（对话框底部的确认键；确认键都是 `…-save`）。
    pub(super) fn save_id(&self) -> &'static str {
        fixed(format!("sp-edit-{}-save", short_of(self.spec.key)))
    }

    /// 编辑器内容根节点的元素编号。
    pub(super) fn form_id(&self) -> &'static str {
        fixed(format!("sp-edit-{}-form", short_of(self.spec.key)))
    }

    /// 某一格的元素编号。
    fn cell_id(&self, slot: Slot) -> &'static str {
        fixed(format!(
            "sp-edit-{}-{}",
            short_of(self.spec.key),
            slot.column()
        ))
    }

    /// 某一格此刻的文字；没有这一格时是 `None`。
    pub fn cell_text(&self, slot: Slot, cx: &App) -> Option<String> {
        self.cells.at(slot).map(|state| input_text(state, cx))
    }

    /// 生效月份输入框里的文字，去掉首尾空白。
    pub fn from_text(&self, cx: &App) -> String {
        self.from
            .read(cx)
            .input()
            .read(cx)
            .value()
            .trim()
            .to_string()
    }

    /// 这一版的说明，去掉首尾空白。
    pub fn note(&self, cx: &App) -> String {
        input_text(&self.note, cx)
    }

    /// 刚填入过参考值、还没有保存。
    pub fn is_filled(&self) -> bool {
        self.filled
    }

    /// 现行的一版在库里是旧版按三个档位存的（已经按档位定下来的那一个下限）：生效月份带的是当前月，
    /// 保存时另存一版。
    pub fn is_legacy(&self) -> bool {
        self.legacy
    }

    /// 不属于某一格的问题（上下限颠倒、服务层拒绝时的话）。
    pub fn problem(&self) -> Option<String> {
        self.form_problem.clone()
    }

    /// 生效月份的问题。
    pub fn from_problem(&self) -> Option<String> {
        self.from_problem.clone()
    }

    /// 某一格的问题：哪一格、说明。
    pub fn field_problem(&self) -> Option<(Slot, String)> {
        self.field_problem.clone()
    }

    /// 此刻各格拼成的值文本（领域层的 `format_*`）。每一格先经领域层的函数认成数；合不合规矩也由领域层说
    /// （整份值交给 [`pay_rule::validate_rule`]，它说的画在整个表单下面）。文字全是领域层的，界面不另写一句。
    pub(super) fn value_text(&self, cx: &App) -> Result<String, Located> {
        let key = self.spec.key;
        let value = match self.kind {
            EditorKind::Rate(kind_of) => {
                // 比例格：空着是"还没设置"（None）；写了的按领域层的 parse_ratio 认。
                // 类型靠推断走（界面层不直接依赖 rust_decimal），不写它的路径。
                let read_ratio = |slot: Slot, name: &'static str| -> Result<Option<_>, Located> {
                    let Some(state) = self.cells.at(slot) else {
                        return Ok(None);
                    };
                    let text = input_text(state, cx);
                    if text.is_empty() {
                        return Ok(None);
                    }
                    pay_rule::parse_ratio(&text)
                        .map(Some)
                        .map_err(|error| Located::Field {
                            slot,
                            message: format!("{name}：{}", error.message),
                        })
                };
                let (unit, person) = if self.kind.is_hpf() {
                    // 公积金的值文本只有一栏"缴存比例"，解析时单位、个人两栏装同一个值
                    let rate = read_ratio(Slot::Person, "缴存比例")?;
                    (rate, rate)
                } else {
                    (
                        read_ratio(Slot::Unit, "单位比例")?,
                        read_ratio(Slot::Person, "个人比例")?,
                    )
                };
                social::format_social_rates(&KindRates { unit, person }, kind_of)
            }
            EditorKind::InsuranceBounds | EditorKind::HpfBounds => {
                // 两种上下限是同一种存法（上限 + 一个下限），值文本也用同一个函数拼
                let bounds = Bounds {
                    upper_cents: self.required_cents(cx, Slot::Upper, "上限")?,
                    lower_cents: self.required_cents(cx, Slot::Lower, "下限")?,
                };
                social::format_social_bounds(&bounds)
            }
        };
        // 各格都认过了；整份值再看一遍——"上限不能低于下限"这类只有整份值才看得出来的，也由领域层说
        match pay_rule::validate_rule(key, &value) {
            Ok(()) => Ok(value),
            Err(error) => Err(Located::Whole {
                message: error.message,
            }),
        }
    }

    /// 金额格：必须有值；空着是界面自己查的"没填"，认不出的文字来自领域层。
    fn required_cents(&self, cx: &App, slot: Slot, name: &str) -> Result<i64, Located> {
        let Some(state) = self.cells.at(slot) else {
            return Err(Located::Field {
                slot,
                message: BLANK_AMOUNT.to_string(),
            });
        };
        let text = input_text(state, cx);
        match money::parse_cents(&text) {
            Ok(Some(cents)) => Ok(cents),
            Ok(None) => Err(Located::Field {
                slot,
                message: format!("{name}：{BLANK_AMOUNT}"),
            }),
            Err(error) => Err(Located::Field {
                slot,
                message: format!("{name}：{error}"),
            }),
        }
    }

    /// 填的值或生效月份和现行的那一版不一样（说明改没改不算）；还没有任何值的时候，填了内容才算。
    fn value_changed(&self, cx: &App) -> bool {
        let typed = self.value_text(cx);
        match &self.current {
            None => match &typed {
                Ok(value) => !value_blank(self.kind, value),
                // 拼不出来时看格子里有没有字：有字就是改过（保存时领域层会拦）
                Err(_) => self.cells.all().iter().any(|state| {
                    let _ = cx;
                    !input_text(state, cx).is_empty()
                }),
            },
            Some(current) => {
                if YearMonth::parse(&self.from_text(cx)) != Some(current.effective_from) {
                    return true;
                }
                match &typed {
                    Ok(value) => !same_value(self.kind, self.spec.key, value, &current.value_text),
                    Err(_) => true,
                }
            }
        }
    }

    /// 生效月份的提醒：值或生效月份**改过**、而且生效月份不晚于编辑中的月份里最晚的那一个时才有。
    pub fn from_hint(&self, cx: &App) -> Option<String> {
        if !self.value_changed(cx) {
            return None;
        }
        let from = YearMonth::parse(&self.from_text(cx))?;
        self.last_open_month
            .filter(|last| from <= *last)
            .map(|_| FROM_HINT.to_string())
    }

    // -----------------------------------------------------------------------
    // 往控件里填（界面测试用）
    // -----------------------------------------------------------------------

    /// 把某一格填成 `text`（程序填值不发输入框的事件，所以顺手清掉这一格的提示）。
    pub fn type_cell(
        &mut self,
        slot: Slot,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.cells.at(slot).cloned() else {
            return;
        };
        state.update(cx, |input, cx| input.set_value(text, window, cx));
        self.clear_field(slot);
        self.form_problem = None;
        self.filled = false;
        cx.notify();
    }

    /// 把生效月份填成 `month`（`YYYY-MM`）。只是程序填值，不发输入框的事件，**也不清提示**——
    /// "在年月栏里打字会清掉提示"得靠测试里真打字的路径来验，这里顺手清掉的话那条路测不到。
    pub fn type_from(&mut self, month: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.from
            .read(cx)
            .input()
            .clone()
            .update(cx, |input, cx| input.set_value(month, window, cx));
        self.seen_from = self.from_text(cx);
        cx.notify();
    }

    /// 把这一版的说明填成 `text`。
    pub fn type_note(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.note
            .clone()
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.form_problem = None;
        self.filled = false;
        cx.notify();
    }

    fn has_problem(&self, slot: Slot) -> bool {
        self.field_problem
            .as_ref()
            .is_some_and(|(at_slot, _)| *at_slot == slot)
    }

    /// 某一格下面的出错说明（有才画）。
    fn field_line(&self, slot: Slot, cx: &App) -> Option<AnyElement> {
        let (_, text) = self
            .field_problem
            .as_ref()
            .filter(|(at_slot, _)| *at_slot == slot)?;
        Some(
            widgets::problem_line(support::problem_id(self.cell_id(slot)), text, cx)
                .into_any_element(),
        )
    }

    // -----------------------------------------------------------------------
    // 版面
    // -----------------------------------------------------------------------

    /// 顶部：说明在左（登记清单里这一项的说明，加参考值的来路），右边是「按现行政策填入」（有参考值才有）；
    /// 填入之后提醒一句。
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let fill_id = fixed(format!("sp-edit-{}-fill", short_of(self.spec.key)));
        let fill = self.reference.is_some().then(|| {
            standard_button(fill_id)
                .label("按现行政策填入")
                .on_click(cx.listener(|this, _, window, cx| this.fill(window, cx)))
        });
        let hint_id = fixed(format!("sp-edit-{}-fill-hint", short_of(self.spec.key)));
        let hint = self
            .filled
            .then(|| widgets::hint_line(hint_id, FILLED_HINT, cx).into_any_element());
        // 现行的一版是旧版按三个档位存的：提醒一句"保存是从本月另存一版"
        let legacy_id = fixed(format!("sp-edit-{}-legacy", short_of(self.spec.key)));
        let legacy = self
            .legacy
            .then(|| widgets::hint_line(legacy_id, LEGACY_HINT, cx).into_any_element());
        div()
            .v_flex()
            .gap_2()
            .child(
                div()
                    .h_flex()
                    .items_start()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(self.spec.description),
                            )
                            .child(div().text_xs().text_color(muted).child(REFERENCE_NOTE)),
                    )
                    .children(fill),
            )
            .children(hint)
            .children(legacy)
            .into_any_element()
    }

    /// 各格：列标题一行，下面一行格子（这一页的结构化键都是一行）。
    fn render_cells(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let kind_name = match self.kind {
            EditorKind::Rate(kind_of) => Some(kind_of.label()),
            _ => None,
        };
        let mut columns = div().h_flex().gap_2();
        if kind_name.is_some() {
            columns = columns.child(
                div()
                    .w(px(KIND_WIDTH))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child("险种"),
            );
        }
        for (title, width) in headings(self.kind) {
            columns = columns.child(
                div()
                    .w(px(width))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child(title),
            );
        }
        // 一行格子：险种名称（费率编辑器才有）加各格的输入框
        let mut row = div().h_flex().items_start().gap_2();
        if let Some(name) = kind_name {
            row = row.child(
                div()
                    .w(px(KIND_WIDTH))
                    .flex_shrink_0()
                    .h(CONTROL_HEIGHT)
                    .flex()
                    .items_center()
                    .text_sm()
                    .child(name),
            );
        }
        for (slot, width) in self.ordered_slots() {
            let Some(state) = self.cells.at(slot).cloned() else {
                continue;
            };
            let control =
                support::text_input(&state, self.cell_id(slot), self.has_problem(slot), cx);
            row = row.child(
                div()
                    .w(px(width))
                    .flex_shrink_0()
                    .v_flex()
                    .gap_1()
                    .child(control)
                    .children(self.field_line(slot, cx)),
            );
        }
        div()
            .v_flex()
            .gap_2()
            .child(columns)
            .child(row)
            .into_any_element()
    }

    /// 各格按版面上的先后，带各自的宽度（和 [`headings`] 一一对应）。
    fn ordered_slots(&self) -> Vec<(Slot, f32)> {
        match self.kind {
            EditorKind::Rate(SocialKind::Hpf) => vec![(Slot::Person, HPF_RATE_WIDTH)],
            EditorKind::Rate(_) => vec![(Slot::Unit, RATE_WIDTH), (Slot::Person, RATE_WIDTH)],
            EditorKind::InsuranceBounds | EditorKind::HpfBounds => {
                vec![(Slot::Upper, AMOUNT_WIDTH), (Slot::Lower, AMOUNT_WIDTH)]
            }
        }
    }

    /// 最下面：生效月份（必填）和这一版的说明（可不填）。年月栏下面是它的出错说明，
    /// 没有出错而生效月份会动到已经建了的月份时是一句提醒。
    fn render_month_and_note(&self, cx: &mut Context<Self>) -> AnyElement {
        let from_id = fixed(format!("sp-edit-{}-from", short_of(self.spec.key)));
        let note_id = fixed(format!("sp-edit-{}-version-note", short_of(self.spec.key)));
        let has_from_problem = self.from_problem.is_some();
        let month = field()
            .label("自（缴费月份）")
            .required(true)
            .child(month_control(from_id, &self.from, has_from_problem, cx));
        // 说明画在字段的绘制闭包里（画的时候才有主题色）：带编号的元素每次绘制现画，`AnyElement` 不能克隆
        let under: Option<bool> = match (self.from_problem.clone(), self.from_hint(cx)) {
            (Some(_), _) => Some(true),
            (None, Some(_)) => Some(false),
            (None, None) => None,
        };
        let month = match under {
            Some(true) => {
                let text = self.from_problem.clone().unwrap_or_default();
                month.description_fn(move |_, cx| {
                    widgets::problem_line(support::problem_id(from_id), &text, cx)
                })
            }
            Some(false) => {
                let text = self.from_hint(cx).unwrap_or_default();
                month.description_fn(move |_, cx| {
                    widgets::hint_line(support::hint_id(from_id), &text, cx)
                })
            }
            None => month,
        };
        Form::new()
            .columns(2)
            .child(month)
            .child(support::text_field(
                note_id,
                "说明（可不填）",
                &self.note,
                false,
                None,
                cx,
            ))
            .into_any_element()
    }
}

impl Render for SocialEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 不属于某一格的问题画在最下面（带编号的元素先画好，不放进组件库的闭包）
        let problem_id = fixed(format!("sp-edit-{}-problem", short_of(self.spec.key)));
        let problem = self
            .form_problem
            .as_ref()
            .map(|text| widgets::problem_line(problem_id, text, cx).into_any_element());
        div()
            .id(self.form_id())
            .test_support()
            .v_flex()
            .gap_3()
            .p_4()
            .child(self.render_header(cx))
            .child(self.render_cells(cx))
            .child(self.render_month_and_note(cx))
            .children(problem)
    }
}

// ---------- 值文本的小件 ----------

/// 拼出来的值是不是"什么都没有"：费率键全部留空时 `format_social_rates` 拼出的是全空的 JSON，
/// 领域层认它（"还没设置"是合法的中间状态），这里也算没填；上下限两键两格都必填，拼不出空值。
fn value_blank(kind: EditorKind, value: &str) -> bool {
    match kind {
        EditorKind::Rate(rate_kind) => {
            match social::parse_social_rates(pay_rule::keys::RATE_PENSION, value, rate_kind) {
                Ok(rates) => rates.unit.is_none() && rates.person.is_none(),
                Err(_) => false,
            }
        }
        EditorKind::InsuranceBounds | EditorKind::HpfBounds => false,
    }
}

/// 两个值文本是不是同一个值：都用领域层的解码函数解出来比（行的结构体自己会比相等——
/// 存的写法可以不一样，比如 `0.10` 和 `0.1`、`22017.0` 和 `22017.00`）；有一个解不出来就比文字。
fn same_value(kind: EditorKind, key: &'static str, left: &str, right: &str) -> bool {
    match kind {
        EditorKind::Rate(rate_kind) => match (
            social::parse_social_rates(key, left, rate_kind),
            social::parse_social_rates(key, right, rate_kind),
        ) {
            (Ok(left), Ok(right)) => left == right,
            _ => left.trim() == right.trim(),
        },
        EditorKind::InsuranceBounds => match (
            social::parse_social_bounds(key, left),
            social::parse_social_bounds(key, right),
        ) {
            (Ok(left), Ok(right)) => left == right,
            _ => left.trim() == right.trim(),
        },
        // 两边都是现行的存法（上限 + 一个下限）才比值；有一边是旧版的三档（库里原样的那一版）就比文字
        EditorKind::HpfBounds => match (
            social::parse_social_hpf_bounds(key, left),
            social::parse_social_hpf_bounds(key, right),
        ) {
            (
                Ok(social::HpfBoundsValue::Single(left)),
                Ok(social::HpfBoundsValue::Single(right)),
            ) => left == right,
            _ => left.trim() == right.trim(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 值文本的比较走领域层解了再拼：写法不同、值相同的两份算同一个值。
    #[test]
    fn same_value_compares_parsed_forms() {
        assert!(same_value(
            EditorKind::InsuranceBounds,
            pay_rule::keys::BASE_BOUNDS,
            r#"{"upper":"22017.0","lower":"4403.00"}"#,
            r#"{"upper":"22017.00","lower":"4403.00"}"#,
        ));
        assert!(!same_value(
            EditorKind::InsuranceBounds,
            pay_rule::keys::BASE_BOUNDS,
            r#"{"upper":"22017.00","lower":"4403.00"}"#,
            r#"{"upper":"22018.00","lower":"4403.00"}"#,
        ));
        assert!(same_value(
            EditorKind::Rate(SocialKind::Pension),
            pay_rule::keys::RATE_PENSION,
            r#"{"unit":"0.1600","person":"0.08"}"#,
            r#"{"unit":"0.16","person":"0.08"}"#,
        ));
        // 公积金上下限：现行的存法（上限 + 一个下限）解出来比；一边是旧版的三档就比文字
        let key = pay_rule::keys::HPF_BOUNDS;
        assert!(same_value(
            EditorKind::HpfBounds,
            key,
            r#"{"upper":"32543.0","lower":"2270.00"}"#,
            r#"{"upper":"32543.00","lower":"2270.00"}"#,
        ));
        assert!(!same_value(
            EditorKind::HpfBounds,
            key,
            r#"{"upper":"32543.00","lower":"2270.00"}"#,
            r#"{"upper":"32543.00","lower":"2120.00"}"#,
        ));
        let legacy = r#"{"upper":"32543.00","lower":"2270.00","lower_class2":"2120.00","lower_class3":"1970.00"}"#;
        assert!(
            !same_value(
                EditorKind::HpfBounds,
                key,
                legacy,
                r#"{"upper":"32543.00","lower":"2270.00"}"#,
            ),
            "旧版的三档和定下来的那一个下限不算同一个值：重新保存才算"
        );
    }

    /// 费率键全部留空算"没填"；上下限两键必填，不算"没填"。
    #[test]
    fn value_blank_only_for_empty_rates() {
        assert!(value_blank(
            EditorKind::Rate(SocialKind::Injury),
            r#"{"unit":"","person":""}"#
        ));
        assert!(!value_blank(
            EditorKind::Rate(SocialKind::Pension),
            r#"{"unit":"0.16","person":"0.08"}"#
        ));
        assert!(!value_blank(
            EditorKind::InsuranceBounds,
            r#"{"upper":"22017.00","lower":"4403.00"}"#
        ));
    }

    /// 每一个结构化键都对得上种类；大病不在这里（它是行内表单）。
    #[test]
    fn editor_kind_matches_keys() {
        assert_eq!(
            EditorKind::of(pay_rule::keys::RATE_HPF),
            Some(EditorKind::Rate(SocialKind::Hpf))
        );
        assert_eq!(
            EditorKind::of(pay_rule::keys::BASE_BOUNDS),
            Some(EditorKind::InsuranceBounds)
        );
        assert_eq!(
            EditorKind::of(pay_rule::keys::HPF_BOUNDS),
            Some(EditorKind::HpfBounds)
        );
        assert_eq!(EditorKind::of(pay_rule::keys::CRITICAL_ILLNESS), None);
    }
}
