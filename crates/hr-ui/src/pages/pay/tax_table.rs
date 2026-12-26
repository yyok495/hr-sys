//! 税率表与扣除标准的结构化编辑器（WP31；界面分册 2.4.3）：预扣率表、专项附加扣除参考标准、法定节假日三个参数的
//! 对话框内容。
//!
//! 工资规则页面上这三项只有一句话概括和「编辑…」，点开的就是这里（对话框由页面经 `support::form_dialog` 打开）。
//! 照一期退休年龄表编辑器的做法（`pages/parameters/structured.rs`）：顶部是说明加「按现行政策填入」「添加」，下面逐行
//! 编辑、每行末尾「移除」，最下面填生效月份（税款所属期 / 工资月份）和这一版的说明。
//!
//! 这里只做采集和显示，规矩有三条：
//!
//! - **不拼、不拆 JSON。**打开时用领域层的 `pay_rule::parse_*` 把值文本拆成各行，保存时用 `format_*` 拼回去（金额在值
//!   文本里是十进制文本，拼错就是规范红线 6 的事）；输入框里的预扣率、金额也只经领域层的 `parse_ratio`、
//!   `money::parse_cents` 认，界面不做任何换算。
//! - **合不合法由领域层说。**逐行把"到这一行为止"的内容拼成值文本交给 `pay_rule::validate_rule`，它说的就落在这一行
//!   这一格（前面各行都已逐行过了）：那句话是它的原话，界面只把它画到那一格下面、输入框描红、光标放过去；只有整张表
//!   才看得出来的（一级都没有）画在整个表单下面。界面不自己判先后、不另写一句规矩，界面自己写的只有"没填"这一种
//!   （必填的格空着、生效月份空着），和一期参数行的写法一样。
//! - **填入的只是参考值。**「按现行政策填入」把领域层的参考值（服务层经 `PayRuleView.reference` 带来）填进各行和生效
//!   月份，不点保存不写库。
//!
//! 行号一律从 0 数起，拼进元素编号（`taxtable-up-to-0` 是第 1 级的上限）；给使用者看的文字里从 1 数（"第 1 级"）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;

use gpui_kit::component::form::{Form, field};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, Hsla, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, TestSupportExt, Window, div, px,
};

use hr_app::pay::view::PayRuleView;
use hr_domain::DomainError;
use hr_domain::dates::YearMonth;
use hr_domain::money;
use hr_domain::pay_model::PayRule;
use hr_domain::pay_rule::{
    self, DeductionStandard, RuleSpec, WithholdingBracket, WithholdingTable,
};

use crate::metrics::{CONTROL_HEIGHT, standard_button, standard_input};
use crate::support::{self, Choice, MonthFieldState, month_control};
use crate::widgets;

use super::rules::{FILLED_HINT, FROM_HINT};

// ---------- 常量 ----------

/// 没有上限的那一级，上限那一格里写的字（只读）。
const NO_UPPER_LIMIT: &str = "无上限";
/// 年月输入框的占位文字。
const MONTH_PLACEHOLDER: &str = "YYYY-MM";
/// 这一版的说明的占位文字。
const NOTE_PLACEHOLDER: &str = "说明（可不填），例如依据哪份文件";
/// 上限输入框的占位文字。
const UP_TO_PLACEHOLDER: &str = "如 36000.00";
/// 预扣率输入框的占位文字：只提示写法，不做换算。
const RATE_PLACEHOLDER: &str = "如 0.03";
/// 参考标准输入框的占位文字。
const AMOUNT_PLACEHOLDER: &str = "没有每月标准的留空";
/// 必填的金额格空着时的说明（界面自己查的"没填"；填了但不合法的文字来自领域层）。
const BLANK_AMOUNT: &str = "还没有填：请写成金额，没有就写 0.00";
/// 预扣率空着时的说明（同上）。
const BLANK_RATE: &str = "还没有填：填 0 到 1 之间的小数，0.03 表示 3%";
/// 字典里没有登记的扣除项目在下拉里显示时缀在名称后面的说明（参考值里的"大病医疗"就是这种）。
const UNLISTED_KIND: &str = "（字典里没有登记）";
/// 参考值里有、预置的字典却没登记的扣除项目：下拉里用中文名称显示，不露出编码（编码是给程序看的，
/// 领域层 `pay_rule` 的 `DEDUCTION_STANDARDS_JSON` 特意不把它登记进字典）。
const UNLISTED_NAMES: &[(&str, &str)] = &[("serious_illness", "大病医疗")];
/// 一级都没有时的说明。
const NO_BRACKETS: &str = "一级都没有。点右上角的「添加一级」，或者「按现行政策填入」。";
/// 一项都没有时的说明。
const NO_STANDARDS: &str = "一项都没有。点右上角的「添加一项」，或者「按现行政策填入」。";

/// 预扣率表各行里"级次"那一格的宽度。
const LEVEL_WIDTH: f32 = 64.;
/// 上限输入框的宽度。
const UP_TO_WIDTH: f32 = 190.;
/// 预扣率输入框的宽度（出错的说明在这一格里折行，所以比看上去需要的宽）。
const RATE_WIDTH: f32 = 180.;
/// 速算扣除数输入框的宽度。
const QUICK_WIDTH: f32 = 190.;
/// 扣除项目下拉的宽度。
const KIND_WIDTH: f32 = 230.;
/// 参考标准输入框的宽度。
const AMOUNT_WIDTH: f32 = 190.;
/// 每行末尾「移除」那一格的宽度。
const REMOVE_WIDTH: f32 = 72.;
/// 法定节假日的多行输入框的高度。
const HOLIDAYS_AREA_HEIGHT: f32 = 180.;

// ---------- 元素编号 ----------

thread_local! {
    /// 元素编号的登记处（见 [`fixed`]）："编号" → 造好一次就留在进程里的那份文字。
    static ELEMENT_IDS: RefCell<HashMap<String, &'static str>> = RefCell::new(HashMap::new());
}

/// 把一段文字变成留在进程里的 `&'static str`，同一段文字只造一次。
///
/// `support::text_input`、`support::month_control` 这些现成的控件只收 `'static` 的编号，而编辑器里每一格的编号带着行号。
/// 每种编辑器最多几十行、每行几个格，编号的文字加起来是有限的，不随打开的次数增加（同一期 `rules::element_id` 的做法）。
fn fixed(text: String) -> &'static str {
    ELEMENT_IDS.with(|ids| match ids.borrow_mut().entry(text.clone()) {
        Entry::Occupied(found) => *found.get(),
        Entry::Vacant(missing) => *missing.insert(Box::leak(text.into_boxed_str())),
    })
}

/// 编辑器里不随行变的那个部件的编号：前缀加后缀（`taxtable-save`、`dedstd-from`）。
fn id_of(kind: EditorKind, suffix: &str) -> &'static str {
    fixed(format!("{}{suffix}", kind.prefix()))
}

/// 某一行的元素编号：前缀加 `row` 加行号（`taxtable-row-0`）。
fn row_id(kind: EditorKind, row: usize) -> &'static str {
    fixed(format!("{}-row-{row}", kind.prefix()))
}

/// 某一行某一格的编号：前缀加栏名加行号（`taxtable-up-to-0`）。法定节假日只有一个输入框，编号不带行号
/// （`holidays-text`）。
fn slot_id(kind: EditorKind, row: usize, slot: Slot) -> &'static str {
    match slot {
        Slot::Holidays => id_of(kind, "-text"),
        _ => fixed(format!("{}-{}-{row}", kind.prefix(), slot.column())),
    }
}

// ---------- 种类、格子 ----------

/// 三个结构化参数各是哪一种编辑器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKind {
    /// 预扣率表（工资薪金）：按级编辑上限、预扣率、速算扣除数。
    WithholdingTable,
    /// 专项附加扣除参考标准：按项目编辑每月的参考标准和说明。
    DeductionStandards,
    /// 法定节假日：一个多行输入框，每行一个日期。
    Holidays,
}

impl EditorKind {
    /// 键对应哪一种编辑器；不是结构化的三项时是 `None`。
    pub fn of(key: &str) -> Option<Self> {
        match key {
            pay_rule::keys::WITHHOLDING_TABLE => Some(Self::WithholdingTable),
            pay_rule::keys::DEDUCTION_STANDARDS => Some(Self::DeductionStandards),
            pay_rule::keys::HOLIDAYS => Some(Self::Holidays),
            _ => None,
        }
    }

    /// 元素编号的前缀（界面分册 0.2：对话框里的字段用对话框自己的前缀）。
    fn prefix(self) -> &'static str {
        match self {
            Self::WithholdingTable => "taxtable",
            Self::DeductionStandards => "dedstd",
            Self::Holidays => "holidays",
        }
    }

    /// 对话框内容（编辑器本身）的元素编号。
    pub fn form_id(self) -> &'static str {
        match self {
            Self::WithholdingTable => "taxtable-form",
            Self::DeductionStandards => "dedstd-form",
            Self::Holidays => "holidays-form",
        }
    }

    /// 对话框的宽度（像素；界面分册 2.4.3）。
    pub fn dialog_width(self) -> f32 {
        match self {
            Self::WithholdingTable | Self::DeductionStandards => 860.,
            Self::Holidays => 720.,
        }
    }

    /// 对话框里"保存"按钮的编号（界面分册 2.4.3：确认键都是 `…-save`）。
    pub fn save_id(self) -> &'static str {
        match self {
            Self::WithholdingTable => "taxtable-save",
            Self::DeductionStandards => "dedstd-save",
            Self::Holidays => "holidays-save",
        }
    }

    /// "自"这一栏的名称：写明是哪一种月份（界面分册 2.4.3）。
    fn month_label(self) -> &'static str {
        match self {
            Self::WithholdingTable | Self::DeductionStandards => "自（税款所属期）",
            Self::Holidays => "自（工资月份）",
        }
    }

    /// 顶部的那段说明。
    fn note(self) -> &'static str {
        match self {
            Self::WithholdingTable => {
                "每一级：累计预扣预缴应纳税所得额不超过上限的，按这一级的预扣率预扣、再减速算扣除数；最后一级没有上限。\
                 预扣率填 0 到 1 之间的小数，0.03 表示 3%。「添加一级」加在最后，成为没有上限的那一级，原来最后的一级要补填上限。"
            }
            Self::DeductionStandards => {
                "参考标准只用来在录入时提醒，不是上限（大病医疗据实扣除、租金分城市）。没有每月标准的（如大病医疗）把参考标准留空。"
            }
            Self::Holidays => {
                "每行一个日期，如 2027-01-01；也可以从 Excel 里复制一列日期粘进来。保存后按日期先后排列，重复的只留一个。\
                 没有法定节假日就留空（按没有节假日处理）。"
            }
        }
    }

    /// 「添加」按钮的文字；没有行的编辑器是空串。
    fn add_label(self) -> &'static str {
        match self {
            Self::WithholdingTable => "添加一级",
            Self::DeductionStandards => "添加一项",
            Self::Holidays => "",
        }
    }
}

/// 一行里的一格（出错时把说明画到哪一格下面；界面测试也用它指明往哪一格填）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// 上限。
    UpTo,
    /// 预扣率。
    Rate,
    /// 速算扣除数。
    Quick,
    /// 扣除项目。
    Kind,
    /// 参考标准（元 / 月）。
    Monthly,
    /// 扣除标准一行里的说明。
    Note,
    /// 法定节假日的多行输入框。
    Holidays,
}

impl Slot {
    /// 编号里这一格的名字。
    fn column(self) -> &'static str {
        match self {
            Self::UpTo => "up-to",
            Self::Rate => "rate",
            Self::Quick => "quick",
            Self::Kind => "kind",
            Self::Monthly => "amount",
            Self::Note => "note",
            Self::Holidays => "text",
        }
    }

    /// 给使用者看的名称，放在出错说明的最前面。
    fn title(self) -> &'static str {
        match self {
            Self::UpTo => "上限",
            Self::Rate => "预扣率",
            Self::Quick => "速算扣除数",
            Self::Kind => "扣除项目",
            Self::Monthly => "参考标准",
            Self::Note => "说明",
            Self::Holidays => "法定节假日",
        }
    }
}

/// 保存前查出来的一处问题。
pub(super) enum Located {
    /// 落在某一行某一格：画到那一格下面，输入框描红、光标放过去。
    Field {
        row: usize,
        slot: Slot,
        message: String,
    },
    /// 对不到具体某一格（一级都没有、服务层拒绝的这一类）：画在整个表单下面。
    Whole { message: String },
}

impl Located {
    /// 某一行某一格认不出来时的问题：说明前面带上"第几级（行）的哪一格"。`unit` 是"级"或"行"。
    fn unrecognized(row: usize, unit: &str, slot: Slot, message: String) -> Self {
        Self::Field {
            row,
            slot,
            message: format!("第 {} {unit}的{}：{message}", row + 1, slot.title()),
        }
    }
}

/// 扣除项目下拉的选项：字典里启用的取值，加上这一行现在用的、字典里没有登记的（参考值里的"大病医疗"）；
/// 已停用的由 [`support::with_current`] 补上并标明。
fn kind_options(kinds: &[(String, String, bool)], current: Option<&str>) -> Vec<(String, String)> {
    let mut options = support::with_current(kinds.to_vec(), current);
    if let Some(current) = current
        && !kinds.iter().any(|(code, _, _)| code == current)
    {
        // 叫得出中文名称的用名称，叫不出的只好露编码（使用者自己改过参数文字的情况）
        let shown = UNLISTED_NAMES
            .iter()
            .find(|(code, _)| *code == current)
            .map(|(_, name)| *name)
            .unwrap_or(current);
        options.push((current.to_string(), format!("{shown}{UNLISTED_KIND}")));
    }
    options
}

#[cfg(test)]
mod kind_options_tests {
    use super::{UNLISTED_KIND, kind_options};

    /// 字典里登记过的照字典显示；参考值里的"大病医疗"字典里没有，下拉里写中文名称、不露编码。
    #[test]
    fn unlisted_kind_is_shown_by_its_chinese_name() {
        let kinds = vec![
            ("child_education".to_string(), "子女教育".to_string(), true),
            ("elderly_support".to_string(), "赡养老人".to_string(), false),
        ];
        let options = kind_options(&kinds, Some("serious_illness"));
        let (_, label) = options
            .iter()
            .find(|(code, _)| code == "serious_illness")
            .expect("当前这一行的项目要在下拉里");
        assert_eq!(label.as_str(), format!("大病医疗{UNLISTED_KIND}").as_str());

        // 叫不出名称的编码只能原样显示
        let options = kind_options(&kinds, Some("custom_kind"));
        let shown = format!("custom_kind{UNLISTED_KIND}");
        assert!(
            options
                .iter()
                .any(|(code, label)| code == "custom_kind" && *label == shown)
        );
        // 字典里登记过的不受影响：启用的照字典显示，停用的只有它正是当前值时才补上并标明"已停用"
        let label_of = |options: &[(String, String)], code: &str| -> Option<String> {
            options
                .iter()
                .find(|(value, _)| value == code)
                .map(|(_, label)| label.clone())
        };
        assert!(!options.iter().any(|(code, _)| code == "elderly_support"));
        assert_eq!(
            label_of(&options, "child_education").as_deref(),
            Some("子女教育")
        );
        let options = kind_options(&kinds, Some("elderly_support"));
        assert_eq!(
            label_of(&options, "elderly_support").as_deref(),
            Some("赡养老人（已停用）")
        );
    }
}

// ---------- 行 ----------

/// 预扣率表的一级：三个输入框。
struct BracketRow {
    /// 上限那一格。没有上限的那一级是一个只读的框，写着"无上限"。
    up_to: Entity<InputState>,
    /// 这一级是不是没有上限（只有最后一级可以）。决定上限那一格是只读的"无上限"还是能填的输入框。
    unbounded: bool,
    /// 预扣率。
    rate: Entity<InputState>,
    /// 速算扣除数。
    quick: Entity<InputState>,
}

/// 扣除参考标准的一行：项目下拉、参考标准、说明。
struct StandardRow {
    /// 扣除项目。
    kind: Choice,
    /// 每月的参考标准；空着表示没有每月的标准。
    amount: Entity<InputState>,
    /// 说明。
    note: Entity<InputState>,
}

/// 预扣率表一级里的三个输入框此刻的文字（界面测试用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BracketTexts {
    /// 上限的文字；没有上限的那一级是 `None`。
    pub up_to: Option<String>,
    /// 预扣率的文字。
    pub rate: String,
    /// 速算扣除数的文字。
    pub quick: String,
}

/// 扣除参考标准一行里的内容（界面测试用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandardTexts {
    /// 扣除项目的编码；下拉里没有可选的项时是 `None`。
    pub kind: Option<String>,
    /// 这一行下拉里的全部选项（编码和显示的名称）。
    pub kind_options: Vec<(String, String)>,
    /// 参考标准的文字；空串表示没有每月的标准。
    pub amount: String,
    /// 说明。
    pub note: String,
}

/// 打开编辑器时要页面给的东西（界面分册 2.4.3）。
pub(super) struct EditorSource<'a> {
    /// 服务层给的这一键的全部版本和参考值：现行的一版从这里带出。
    pub(super) view: &'a PayRuleView,
    /// 一打开就把参考值填进各行（页面上结构化三项的「按现行政策填入」）。
    pub(super) prefill: bool,
    /// 字典「扣除项目」的取值（编码、名称、是否启用）；只有扣除标准编辑器用。
    pub(super) kinds: Vec<(String, String, bool)>,
    /// 编辑中的工资月份里最晚的那一个，按本参数的归期算（没有编辑中的月份时是 `None`）。
    pub(super) last_open_month: Option<YearMonth>,
}

/// 结构化参数的编辑器（对话框内容）。
pub struct StructuredEditor {
    /// 哪一个参数。
    kind: EditorKind,
    /// 登记清单里的那一项。
    spec: &'static RuleSpec,
    /// 参考值（"按现行政策填入"用）；法定节假日没有。
    reference: Option<String>,
    /// 打开时的现行一版：生效月份、说明从它带出，也用来判断"改没改"。
    current: Option<PayRule>,
    /// 预扣率表的各级。
    brackets: Vec<BracketRow>,
    /// 扣除参考标准的各行。
    standards: Vec<StandardRow>,
    /// 法定节假日的多行输入框。
    holidays: Option<Entity<TextareaState>>,
    /// 字典「扣除项目」的全部取值：编码、名称、是否启用。
    kinds: Vec<(String, String, bool)>,
    /// 自（生效月份）。
    from: Entity<MonthFieldState>,
    /// 这一版的说明（可不填）。
    note: Entity<InputState>,
    /// 编辑中的工资月份里最晚的那一个（按本参数的归期）：生效月份不晚于它的改动会动到那些月份，要提醒。
    last_open_month: Option<YearMonth>,
    /// 刚点过「按现行政策填入」、还没有保存：提醒一句。
    filled: bool,
    /// 某一行某一格的问题（保存前查出来的）。
    field_problem: Option<(usize, Slot, String)>,
    /// 不属于某一格的问题：一级都没有、服务层拒绝时的话。
    form_problem: Option<String>,
    /// 生效月份的问题：没填，或者认不出来。
    from_problem: Option<String>,
    /// 上一次记下的生效月份栏里的文字（打开、填入、改动时记）。年月栏打开、关掉年历也会通知，拿它分辨月份是不是
    /// 真的变了——没变就不清提示（清提示只认内容改动，AGENTS.md 第 10 节）。
    seen_from: String,
}

// ---------- 小件 ----------

fn input_text(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().trim().to_string()
}

/// 建一个单行输入框。
fn input(
    value: &str,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<StructuredEditor>,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(value.to_string())
            .placeholder(placeholder)
    })
}

/// 输入框里的金额文字换成"分"：空着、认不出都是问题，文字给使用者看（认不出的来自领域层）。
fn amount(text: &str) -> Result<i64, String> {
    match money::parse_cents(text) {
        Ok(Some(cents)) => Ok(cents),
        Ok(None) => Err(BLANK_AMOUNT.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// 带固定宽度的一格：控件在上，出错的说明（有才画）紧挨着在下面，在这一格的宽度里折行。
fn cell(width: f32, control: AnyElement, line: Option<AnyElement>) -> Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .v_flex()
        .gap_1()
        .child(control)
        .children(line)
}

/// 各列名称那一行里的一格。
fn heading(title: &'static str, width: f32, muted: Hsla) -> Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .text_xs()
        .text_color(muted)
        .child(title)
}

/// 年月栏下面画的那一行：出错的说明（红）优先，其次是提醒（橙）。
enum Under {
    Problem(String),
    Hint(String),
}

/// 法定节假日的文字此刻认出几个日期、第一处认不出的在第几行。
struct HolidaysStatus {
    /// 认出来的日期个数（没去重）。
    recognized: usize,
    /// 第一处认不出的：行号（从 1 数）和领域层说的原因。
    first_bad: Option<(usize, String)>,
}

/// 逐行认法定节假日的文字（和保存时用的是同一个领域层函数）。空行跳过，行号照所有的行数。
fn holidays_status(text: &str) -> HolidaysStatus {
    let mut status = HolidaysStatus {
        recognized: 0,
        first_bad: None,
    };
    for (ix, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match hr_domain::dates::parse_day(line, "holiday") {
            Ok(_) => status.recognized += 1,
            Err(error) => {
                status.first_bad = Some((ix + 1, error.message));
                return status;
            }
        }
    }
    status
}

// ---------------------------------------------------------------------------
// 建立
// ---------------------------------------------------------------------------

impl StructuredEditor {
    /// 打开编辑器。`source.prefill` 为真时一打开就把参考值填进各行（页面上结构化三项的「按现行政策填入」）、生效月份带成
    /// 当前月；否则各行是现行那一版的内容，生效月份、说明也从它带出。两种情况都要使用者核对、点保存才写库。
    ///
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
            kinds,
            last_open_month,
        } = source;
        let current = view.current.clone();
        let reference = view.reference.clone();
        let from_text = match (&current, prefill) {
            (Some(rule), _) => rule.effective_from.display(),
            // 填入参考值时生效月份带成当前月（和页面上能直接填的参数行一样）
            (None, true) => YearMonth::of(hr_domain::clock::today()).display(),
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
            brackets: Vec::new(),
            standards: Vec::new(),
            holidays: None,
            kinds,
            from,
            note,
            last_open_month,
            filled: false,
            field_problem: None,
            form_problem: None,
            from_problem: None,
            seen_from: from_text,
        };
        // 在年月栏里打字：输入框的事件。只认内容改动，光标移进、移出不清提示（见 support::content_changed）。
        // 年月栏自己（`MonthFieldState`）只在开、关年历和选月时通知，打字它不管，所以里面的输入框要另外订阅
        // （一期员工表单、WP21 的对话框都是两条路都盯）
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
        // 年历里选中一个月是程序填值，不发输入框的事件（AGENTS.md 第 10 节），所以另外盯着年月栏自己
        cx.observe_in(&editor.from, window, |this, _, _, cx| this.month_edited(cx))
            .detach();
        Self::listen(cx, &editor.note, window);
        match kind {
            EditorKind::Holidays => {
                // 现行那一版的日期用领域层的解码函数拆出来，每行一个；解码不了时是空的，把领域层的话画在表单下面
                let mut text = String::new();
                if !value_text.is_empty() {
                    match pay_rule::parse_holidays(&value_text) {
                        Ok(days) => {
                            text = days
                                .iter()
                                .map(|day| hr_domain::dates::format_day(*day))
                                .collect::<Vec<_>>()
                                .join("\n");
                        }
                        Err(error) => {
                            editor.form_problem =
                                Some(format!("现行的一版读不出来，下面是空的：{}", error.message));
                        }
                    }
                }
                let area = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .default_value(text)
                        .placeholder("每行一个日期，如 2027-01-01")
                });
                cx.subscribe_in(&area, window, |this, _, event: &InputEvent, _, cx| {
                    if support::content_changed(event) {
                        this.holidays_edited(cx);
                    }
                })
                .detach();
                editor.holidays = Some(area);
            }
            EditorKind::WithholdingTable | EditorKind::DeductionStandards => {
                // 各行用领域层的解码函数拆出来；解码不了时一行都不建，把领域层的话画在表单下面
                if !value_text.is_empty()
                    && let Err(error) = editor.load_rows(&value_text, window, cx)
                {
                    editor.form_problem =
                        Some(format!("现行的一版读不出来，下面是空的：{}", error.message));
                }
            }
        }
        if prefill {
            editor.fill(window, cx);
        }
        editor
    }

    /// 按值文本重建各行（领域层的 `parse_*` 解码；解码不了时原样报错，原来的行不动）。
    fn load_rows(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), DomainError> {
        match self.kind {
            EditorKind::WithholdingTable => {
                let table = pay_rule::parse_withholding_table(value)?;
                self.brackets = table
                    .brackets
                    .into_iter()
                    .map(|bracket| Self::bracket_row(bracket, window, cx))
                    .collect();
            }
            EditorKind::DeductionStandards => {
                let standards = pay_rule::parse_deduction_standards(value)?;
                self.standards = standards
                    .into_iter()
                    .map(|standard| Self::standard_row(standard, &self.kinds, window, cx))
                    .collect();
            }
            // 法定节假日没有行
            EditorKind::Holidays => {}
        }
        Ok(())
    }

    /// 订阅一个输入框：内容一改就清掉这一格上一次的提示。
    fn listen(cx: &mut Context<Self>, input: &Entity<InputState>, window: &mut Window) {
        cx.subscribe_in(
            input,
            window,
            move |this, input, event: &InputEvent, _, cx| {
                if support::content_changed(event) {
                    this.input_edited(input, cx);
                }
            },
        )
        .detach();
    }

    fn bracket_row(
        bracket: WithholdingBracket,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> BracketRow {
        let (up_to_text, unbounded) = match bracket.up_to_cents {
            None => (NO_UPPER_LIMIT.to_string(), true),
            Some(cents) => (money::format_cents(cents), false),
        };
        let up_to = input(&up_to_text, UP_TO_PLACEHOLDER, window, cx);
        let rate = input(&bracket.rate.to_string(), RATE_PLACEHOLDER, window, cx);
        let quick = input(
            &money::format_cents(bracket.quick_deduction_cents),
            "",
            window,
            cx,
        );
        for state in [&up_to, &rate, &quick] {
            Self::listen(cx, state, window);
        }
        BracketRow {
            up_to,
            unbounded,
            rate,
            quick,
        }
    }

    fn standard_row(
        standard: DeductionStandard,
        kinds: &[(String, String, bool)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> StandardRow {
        let options = kind_options(kinds, Some(&standard.kind));
        let kind = Choice::new(&options, Some(&standard.kind), window, cx);
        let amount_text = standard
            .monthly_cents
            .map_or_else(String::new, money::format_cents);
        let amount = input(&amount_text, AMOUNT_PLACEHOLDER, window, cx);
        let note = input(&standard.note, "", window, cx);
        for state in [&amount, &note] {
            Self::listen(cx, state, window);
        }
        let row = StandardRow { kind, amount, note };
        Self::listen_kind(cx, &row.kind, window);
        row
    }

    /// 订阅一行的项目下拉：使用者选了一项就清掉这一格上一次的提示。
    fn listen_kind(cx: &mut Context<Self>, kind: &Choice, window: &mut Window) {
        let select = kind.entity().clone();
        cx.subscribe_in(
            &select,
            window,
            move |this, select, _: &SelectEvent<Vec<String>>, _, cx| this.select_edited(select, cx),
        )
        .detach();
    }

    // -----------------------------------------------------------------------
    // 动作
    // -----------------------------------------------------------------------

    /// 「按现行政策填入」：用参考值的各行换掉表里的各行，生效月份空着时带成当前月。**不保存、不写库**——填完由使用者
    /// 核对、点保存（二期开发方案 1.5 第 1 条）。法定节假日没有参考值，什么都不做。
    pub fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reference) = self.reference.clone() else {
            return;
        };
        let loaded = match self.kind {
            EditorKind::WithholdingTable => {
                pay_rule::parse_withholding_table(&reference).map(|table| {
                    self.brackets = table
                        .brackets
                        .into_iter()
                        .map(|bracket| Self::bracket_row(bracket, window, cx))
                        .collect()
                })
            }
            EditorKind::DeductionStandards => {
                pay_rule::parse_deduction_standards(&reference).map(|standards| {
                    self.standards = standards
                        .into_iter()
                        .map(|standard| Self::standard_row(standard, &self.kinds, window, cx))
                        .collect()
                })
            }
            EditorKind::Holidays => return,
        };
        match loaded {
            Ok(()) => {
                self.clear_problems();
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

    /// 「添加一级 / 添加一项」：加在最后。
    ///
    /// 预扣率表里新的一级是没有上限的那一级，原来最后的一级不再是最后一级、要变成有上限的一级：它的上限换成空的可填的
    /// 输入框，由使用者补填；新一级的预扣率、速算扣除数也留空待填。扣除标准的新一行预选一个还没用到的项目（都用过了
    /// 就选第一个启用的）。法定节假日没有行，什么都不做。
    pub fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.kind {
            EditorKind::WithholdingTable => {
                if let Some(last) = self.brackets.last_mut()
                    && last.unbounded
                {
                    last.up_to = input("", UP_TO_PLACEHOLDER, window, cx);
                    last.unbounded = false;
                    Self::listen(cx, &last.up_to, window);
                }
                let up_to = input(NO_UPPER_LIMIT, UP_TO_PLACEHOLDER, window, cx);
                let rate = input("", RATE_PLACEHOLDER, window, cx);
                let quick = input("", "", window, cx);
                for state in [&up_to, &rate, &quick] {
                    Self::listen(cx, state, window);
                }
                self.brackets.push(BracketRow {
                    up_to,
                    unbounded: true,
                    rate,
                    quick,
                });
            }
            EditorKind::DeductionStandards => {
                let used: Vec<String> = self
                    .standards
                    .iter()
                    .filter_map(|row| row.kind.code(cx))
                    .collect();
                let enabled: Vec<&String> = self
                    .kinds
                    .iter()
                    .filter(|(_, _, enabled)| *enabled)
                    .map(|(code, _, _)| code)
                    .collect();
                let fresh = enabled
                    .iter()
                    .copied()
                    .find(|code| !used.contains(*code))
                    .or_else(|| enabled.first().copied())
                    .cloned();
                let options = kind_options(&self.kinds, None);
                let kind = Choice::new(&options, fresh.as_deref(), window, cx);
                let amount = input("", AMOUNT_PLACEHOLDER, window, cx);
                let note = input("", "", window, cx);
                for state in [&amount, &note] {
                    Self::listen(cx, state, window);
                }
                Self::listen_kind(cx, &kind, window);
                self.standards.push(StandardRow { kind, amount, note });
            }
            EditorKind::Holidays => return,
        }
        // 行号变了，原来记着的"第几行"对不上了
        self.clear_problems();
        cx.notify();
    }

    /// 某一行的「移除」。只是从编辑器里拿掉这一行，没有保存就不写库；减到一行都没有也行，保存时由领域层拦住。
    /// 法定节假日没有行，什么都不做。
    pub fn remove_row(&mut self, row: usize, cx: &mut Context<Self>) {
        match self.kind {
            EditorKind::WithholdingTable => {
                if row >= self.brackets.len() {
                    return;
                }
                self.brackets.remove(row);
            }
            EditorKind::DeductionStandards => {
                if row >= self.standards.len() {
                    return;
                }
                self.standards.remove(row);
            }
            EditorKind::Holidays => return,
        }
        // 行号变了，原来记着的"第几行"对不上了
        self.clear_problems();
        cx.notify();
    }

    /// 某个输入框的内容改了：清掉那一格上一次的提示（说明、这一版的说明没有挂在下面的提示，只清整个表单的）。
    fn input_edited(&mut self, input: &Entity<InputState>, cx: &mut Context<Self>) {
        if let Some((row, slot)) = self.slot_of(input) {
            self.clear_field(row, slot);
        }
        self.form_problem = None;
        self.filled = false;
        cx.notify();
    }

    /// 某一行的项目下拉选了一项。
    fn select_edited(&mut self, select: &Entity<SelectState<Vec<String>>>, cx: &mut Context<Self>) {
        if let Some(row) = self
            .standards
            .iter()
            .position(|row| row.kind.entity() == select)
        {
            self.clear_field(row, Slot::Kind);
        }
        self.form_problem = None;
        self.filled = false;
        cx.notify();
    }

    /// 生效月份变了（在框里打字，或者在年历里选了一个月）：清掉它下面上一次的提示。年月栏打开、翻年、关掉年历时
    /// 也会通知，但那不算月份变了，提示留着。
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

    /// 法定节假日的文字改了。
    fn holidays_edited(&mut self, cx: &mut Context<Self>) {
        self.clear_field(0, Slot::Holidays);
        self.form_problem = None;
        self.filled = false;
        cx.notify();
    }

    /// 这个输入框是哪一行哪一格。
    fn slot_of(&self, input: &Entity<InputState>) -> Option<(usize, Slot)> {
        for (ix, row) in self.brackets.iter().enumerate() {
            if &row.up_to == input {
                return Some((ix, Slot::UpTo));
            }
            if &row.rate == input {
                return Some((ix, Slot::Rate));
            }
            if &row.quick == input {
                return Some((ix, Slot::Quick));
            }
        }
        for (ix, row) in self.standards.iter().enumerate() {
            if &row.amount == input {
                return Some((ix, Slot::Monthly));
            }
            if &row.note == input {
                return Some((ix, Slot::Note));
            }
        }
        None
    }

    fn clear_field(&mut self, row: usize, slot: Slot) {
        if self
            .field_problem
            .as_ref()
            .is_some_and(|(at_row, at_slot, _)| *at_row == row && *at_slot == slot)
        {
            self.field_problem = None;
        }
    }

    /// 清掉全部提示（填入、加行、减行之后行号和内容都变了）。
    fn clear_problems(&mut self) {
        self.field_problem = None;
        self.form_problem = None;
        self.from_problem = None;
        self.filled = false;
    }

    /// 把保存前查出来的问题画回去：落在某一格就画到那一格下面、光标放过去，否则画在整个表单下面。
    pub(super) fn show_problem(
        &mut self,
        problem: Located,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = match problem {
            Located::Field { row, slot, message } => {
                self.field_problem = Some((row, slot, message));
                Some((row, slot))
            }
            Located::Whole { message } => {
                self.form_problem = Some(message);
                None
            }
        };
        self.focus_slot(at, window, cx);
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

    /// 把光标放到某一格上。
    fn focus_slot(&self, at: Option<(usize, Slot)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, slot)) = at else {
            return;
        };
        let input = match (slot, self.brackets.get(row), self.standards.get(row)) {
            (Slot::UpTo, Some(bracket), _) => (!bracket.unbounded).then_some(&bracket.up_to),
            (Slot::Rate, Some(bracket), _) => Some(&bracket.rate),
            (Slot::Quick, Some(bracket), _) => Some(&bracket.quick),
            (Slot::Monthly, _, Some(standard)) => Some(&standard.amount),
            (Slot::Note, _, Some(standard)) => Some(&standard.note),
            _ => None,
        };
        if let Some(input) = input {
            input.update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        match slot {
            Slot::Kind => {
                if let Some(standard) = self.standards.get(row) {
                    standard
                        .kind
                        .entity()
                        .update(cx, |state, cx| state.focus(window, cx));
                }
            }
            Slot::Holidays => {
                if let Some(area) = &self.holidays {
                    area.update(cx, |area, cx| area.focus(window, cx));
                }
            }
            _ => {}
        }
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

    /// 此刻有几行（法定节假日没有行，是 0）。
    pub fn row_count(&self) -> usize {
        match self.kind {
            EditorKind::WithholdingTable => self.brackets.len(),
            EditorKind::DeductionStandards => self.standards.len(),
            EditorKind::Holidays => 0,
        }
    }

    /// 预扣率表某一级三个输入框里的文字；没有这一级、或者不是预扣率表时是 `None`。
    pub fn bracket(&self, row: usize, cx: &App) -> Option<BracketTexts> {
        let bracket = self.brackets.get(row)?;
        Some(BracketTexts {
            up_to: (!bracket.unbounded).then(|| input_text(&bracket.up_to, cx)),
            rate: input_text(&bracket.rate, cx),
            quick: input_text(&bracket.quick, cx),
        })
    }

    /// 扣除标准某一行里的内容；没有这一行、或者不是扣除标准时是 `None`。
    pub fn standard(&self, row: usize, cx: &App) -> Option<StandardTexts> {
        let standard = self.standards.get(row)?;
        let code = standard.kind.code(cx);
        Some(StandardTexts {
            kind_options: kind_options(&self.kinds, code.as_deref()),
            kind: code,
            amount: input_text(&standard.amount, cx),
            note: input_text(&standard.note, cx),
        })
    }

    /// 法定节假日多行输入框里的文字（不是法定节假日编辑器时是空串）。
    pub fn holidays_text(&self, cx: &App) -> String {
        self.holidays
            .as_ref()
            .map_or_else(String::new, |area| area.read(cx).value().to_string())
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

    /// 不属于某一格的问题（一级都没有、服务层拒绝时的话）。
    pub fn problem(&self) -> Option<String> {
        self.form_problem.clone()
    }

    /// 生效月份的问题。
    pub fn from_problem(&self) -> Option<String> {
        self.from_problem.clone()
    }

    /// 某一行某一格的问题：第几行（从 0 数）、哪一格、说明。
    pub fn field_problem(&self) -> Option<(usize, Slot, String)> {
        self.field_problem.clone()
    }

    /// 填的值或生效月份和现行的那一版不一样（说明改没改不算）；还没有任何值的时候，填了内容才算。
    fn value_changed(&self, cx: &App) -> bool {
        let typed = self.value_text(cx);
        match &self.current {
            None => match &typed {
                Ok(value) => !self.is_blank(value),
                Err(_) => !self.is_blank_rows(cx),
            },
            Some(current) => {
                if YearMonth::parse(&self.from_text(cx)) != Some(current.effective_from) {
                    return true;
                }
                match &typed {
                    Ok(value) => !self.same_value(value, &current.value_text),
                    Err(_) => true,
                }
            }
        }
    }

    /// 编辑器里一行内容都没有（法定节假日是一个日期都没有）。
    fn is_blank_rows(&self, cx: &App) -> bool {
        match self.kind {
            EditorKind::WithholdingTable => self.brackets.is_empty(),
            EditorKind::DeductionStandards => self.standards.is_empty(),
            EditorKind::Holidays => self.holidays_text(cx).trim().is_empty(),
        }
    }

    /// 拼出来的值文本是不是"什么都没有"：法定节假日的空清单是，别的两项不会拼出空的。
    fn is_blank(&self, value: &str) -> bool {
        self.kind == EditorKind::Holidays
            && pay_rule::parse_holidays(value).is_ok_and(|days| days.is_empty())
    }

    /// 两个值文本是不是同一个值：都用领域层的解码函数解出来比（存的写法可以不一样，比如 `0.10` 和 `0.1`）；
    /// 有一个解不出来就比文字。
    fn same_value(&self, left: &str, right: &str) -> bool {
        match self.kind {
            EditorKind::WithholdingTable => match (
                pay_rule::parse_withholding_table(left),
                pay_rule::parse_withholding_table(right),
            ) {
                (Ok(left), Ok(right)) => left == right,
                _ => left.trim() == right.trim(),
            },
            EditorKind::DeductionStandards => match (
                pay_rule::parse_deduction_standards(left),
                pay_rule::parse_deduction_standards(right),
            ) {
                (Ok(left), Ok(right)) => left == right,
                _ => left.trim() == right.trim(),
            },
            EditorKind::Holidays => match (
                pay_rule::parse_holidays(left),
                pay_rule::parse_holidays(right),
            ) {
                (Ok(left), Ok(right)) => left == right,
                _ => left.trim() == right.trim(),
            },
        }
    }

    /// 生效月份的提醒（界面分册 2.4.1）：值或生效月份**改过**、而且生效月份不晚于编辑中的月份里最晚的那一个（按本参数的
    /// 归期比）时才有。
    pub fn from_hint(&self, cx: &App) -> Option<String> {
        if !self.value_changed(cx) {
            return None;
        }
        let from = YearMonth::parse(&self.from_text(cx))?;
        self.last_open_month
            .filter(|last| from <= *last)
            .map(|_| FROM_HINT.to_string())
    }

    /// 此刻各行拼成的值文本（领域层的 `format_*`）。每一格先经领域层的函数认成数；合不合规矩也由领域层说，并且是
    /// 逐行说的——把到这一行为止的内容交给它看，它说的就落在这一行（见 [`Self::typed_table`]）。不合法时的文字是它的。
    pub(super) fn value_text(&self, cx: &App) -> Result<String, Located> {
        let value = match self.kind {
            EditorKind::WithholdingTable => {
                pay_rule::format_withholding_table(&self.typed_table(cx)?)
            }
            EditorKind::DeductionStandards => {
                pay_rule::format_deduction_standards(&self.typed_standards(cx)?)
            }
            EditorKind::Holidays => pay_rule::format_holidays(&self.typed_days(cx)?),
        };
        // 各行都逐行过了；整张表再看一遍——"一级都没有"这类只有整张表才看得出来的，也由领域层说
        match pay_rule::validate_rule(self.spec.key, &value) {
            Ok(()) => Ok(value),
            Err(error) => Err(Located::Whole {
                message: error.message,
            }),
        }
    }

    /// 把到第 `row` 级为止的各级交给领域层看（[`pay_rule::validate_rule`]）。前面各级都已逐级过了，所以它说的只会是
    /// 这一级的事：画到 `slot` 那一格下面。
    fn bracket_rule_so_far(
        &self,
        so_far: Vec<WithholdingBracket>,
        row: usize,
        slot: Slot,
    ) -> Result<(), Located> {
        let table = WithholdingTable { brackets: so_far };
        pay_rule::validate_rule(self.spec.key, &pay_rule::format_withholding_table(&table)).map_err(
            |error| Located::Field {
                row,
                slot,
                message: error.message,
            },
        )
    }

    /// 预扣率表的各级：输入框里的文字经领域层的函数认成数，一级一级地交给领域层看。
    ///
    /// 每一级的先后和领域层自己检查的先后一样：上限认不认得出 → 上限合不合规矩（要大于 0、大于前一级，只有最后一级
    /// 可以没有上限）→ 预扣率 → 速算扣除数 → 速算扣除数不是负数。文字全是领域层的，界面不另写一句、也不自己判哪一级
    /// 乱了序。
    fn typed_table(&self, cx: &App) -> Result<WithholdingTable, Located> {
        const UNIT: &str = "级";
        let mut brackets: Vec<WithholdingBracket> = Vec::with_capacity(self.brackets.len());
        for (ix, row) in self.brackets.iter().enumerate() {
            let is_last = ix + 1 == self.brackets.len();
            let up_to_cents =
                if row.unbounded {
                    None
                } else {
                    // 有上限的那一格空着也表示没有上限：是不是只有最后一级可以，由领域层说
                    let text = input_text(&row.up_to, cx);
                    if text.is_empty() {
                        None
                    } else {
                        Some(amount(&text).map_err(|message| {
                            Located::unrecognized(ix, UNIT, Slot::UpTo, message)
                        })?)
                    }
                };
            // 上限合不合规矩由领域层说：把到这一级为止的各级交给它看。这一级的预扣率、速算扣除数还没认，先放 0
            // （界面层不直接依赖 rust_decimal，0 也从领域层的解析函数拿）；这一级不是最后一级时后面补一个没有上限的
            // 占位级，领域层才不会把它当成最后一级
            let mut so_far = brackets.clone();
            so_far.push(WithholdingBracket {
                up_to_cents,
                rate: pay_rule::parse_ratio("0").unwrap_or_default(),
                quick_deduction_cents: 0,
            });
            if !is_last {
                so_far.push(WithholdingBracket {
                    up_to_cents: None,
                    rate: pay_rule::parse_ratio("0").unwrap_or_default(),
                    quick_deduction_cents: 0,
                });
            }
            self.bracket_rule_so_far(so_far, ix, Slot::UpTo)?;
            let rate_text = input_text(&row.rate, cx);
            let rate = if rate_text.is_empty() {
                return Err(Located::unrecognized(
                    ix,
                    UNIT,
                    Slot::Rate,
                    BLANK_RATE.to_string(),
                ));
            } else {
                pay_rule::parse_ratio(&rate_text)
                    .map_err(|error| Located::unrecognized(ix, UNIT, Slot::Rate, error.message))?
            };
            let quick_deduction_cents = amount(&input_text(&row.quick, cx))
                .map_err(|message| Located::unrecognized(ix, UNIT, Slot::Quick, message))?;
            // 速算扣除数不能是负数，也是领域层说
            let mut so_far = brackets.clone();
            so_far.push(WithholdingBracket {
                up_to_cents,
                rate,
                quick_deduction_cents,
            });
            if !is_last {
                so_far.push(WithholdingBracket {
                    up_to_cents: None,
                    rate: pay_rule::parse_ratio("0").unwrap_or_default(),
                    quick_deduction_cents: 0,
                });
            }
            self.bracket_rule_so_far(so_far, ix, Slot::Quick)?;
            brackets.push(WithholdingBracket {
                up_to_cents,
                rate,
                quick_deduction_cents,
            });
        }
        Ok(WithholdingTable { brackets })
    }

    /// 扣除标准的各行：参考标准的文字经领域层的函数认成数，一行一行地交给领域层看（项目没选、和前面的行重复、
    /// 参考标准是负数，先后和文字都是它的）。`slot` 只用来决定画到这一行的哪一格下面。
    fn typed_standards(&self, cx: &App) -> Result<Vec<DeductionStandard>, Located> {
        const UNIT: &str = "行";
        let mut standards: Vec<DeductionStandard> = Vec::with_capacity(self.standards.len());
        for (ix, row) in self.standards.iter().enumerate() {
            // 留空表示没有每月的标准（比如大病医疗）
            let text = input_text(&row.amount, cx);
            let monthly_cents =
                if text.is_empty() {
                    None
                } else {
                    Some(amount(&text).map_err(|message| {
                        Located::unrecognized(ix, UNIT, Slot::Monthly, message)
                    })?)
                };
            standards.push(DeductionStandard {
                kind: row.kind.code(cx).unwrap_or_default(),
                monthly_cents,
                note: input_text(&row.note, cx),
            });
            if let Err(error) = pay_rule::validate_rule(
                self.spec.key,
                &pay_rule::format_deduction_standards(&standards),
            ) {
                let mine = &standards[ix];
                let about_kind = mine.kind.trim().is_empty()
                    || standards[..ix].iter().any(|other| other.kind == mine.kind);
                return Err(Located::Field {
                    row: ix,
                    slot: if about_kind {
                        Slot::Kind
                    } else {
                        Slot::Monthly
                    },
                    message: error.message,
                });
            }
        }
        Ok(standards)
    }

    /// 法定节假日的各个日期：逐行用领域层的 `parse_day` 认，认不出的那一行报出来。
    fn typed_days(&self, cx: &App) -> Result<Vec<hr_domain::civil::Date>, Located> {
        let mut days = Vec::new();
        for (ix, line) in self.holidays_text(cx).lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let day =
                hr_domain::dates::parse_day(line, "holiday").map_err(|error| Located::Field {
                    row: 0,
                    slot: Slot::Holidays,
                    message: format!("第 {} 行不是日期：{}", ix + 1, error.message),
                })?;
            days.push(day);
        }
        Ok(days)
    }

    // -----------------------------------------------------------------------
    // 往控件里填（界面测试用）
    // -----------------------------------------------------------------------

    /// 把预扣率表某一级的某一格填成 `text`。没有上限的那一级的上限是只读的，填不进去。
    pub fn type_bracket(
        &mut self,
        row: usize,
        slot: Slot,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = match (slot, self.brackets.get(row)) {
            (Slot::UpTo, Some(bracket)) if !bracket.unbounded => Some(bracket.up_to.clone()),
            (Slot::Rate, Some(bracket)) => Some(bracket.rate.clone()),
            (Slot::Quick, Some(bracket)) => Some(bracket.quick.clone()),
            _ => None,
        };
        self.type_into(state, Some((row, slot)), text, window, cx);
    }

    /// 把扣除标准某一行的参考标准或说明填成 `text`。
    pub fn type_standard(
        &mut self,
        row: usize,
        slot: Slot,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = match (slot, self.standards.get(row)) {
            (Slot::Monthly, Some(standard)) => Some(standard.amount.clone()),
            (Slot::Note, Some(standard)) => Some(standard.note.clone()),
            _ => None,
        };
        self.type_into(state, Some((row, slot)), text, window, cx);
    }

    /// 往一个输入框里填（程序填值不发输入框的事件，所以顺手清掉这一格的提示）。
    fn type_into(
        &mut self,
        state: Option<Entity<InputState>>,
        at: Option<(usize, Slot)>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = state else {
            return;
        };
        state.update(cx, |input, cx| input.set_value(text, window, cx));
        if let Some((row, slot)) = at {
            self.clear_field(row, slot);
        }
        self.form_problem = None;
        self.filled = false;
        cx.notify();
    }

    /// 把扣除标准某一行的项目选成 `code`（字典里的编码）。
    pub fn select_kind(
        &mut self,
        row: usize,
        code: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(standard) = self.standards.get(row) else {
            return;
        };
        standard.kind.select(code, window, cx);
        self.clear_field(row, Slot::Kind);
        self.form_problem = None;
        self.filled = false;
        cx.notify();
    }

    /// 把法定节假日的文字填成 `text`。
    pub fn type_holidays(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(area) = self.holidays.clone() else {
            return;
        };
        area.update(cx, |area, cx| area.set_value(text, window, cx));
        self.clear_field(0, Slot::Holidays);
        self.form_problem = None;
        self.filled = false;
        cx.notify();
    }

    /// 把生效月份填成 `month`（`YYYY-MM`）。只是程序填值，不发输入框的事件，**也不清提示**——"在年月栏里打字会清掉
    /// 提示"得靠测试里真打字的 `type_into` 来验，这里顺手清掉的话那条路测不到。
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

    fn has_problem(&self, row: usize, slot: Slot) -> bool {
        self.field_problem
            .as_ref()
            .is_some_and(|(at_row, at_slot, _)| *at_row == row && *at_slot == slot)
    }

    /// 某一格下面的出错说明（有才画）。
    fn field_line(&self, row: usize, slot: Slot, cx: &App) -> Option<AnyElement> {
        let (_, _, text) = self
            .field_problem
            .as_ref()
            .filter(|(at_row, at_slot, _)| *at_row == row && *at_slot == slot)?;
        Some(
            widgets::problem_line(support::problem_id(slot_id(self.kind, row, slot)), text, cx)
                .into_any_element(),
        )
    }

    // -----------------------------------------------------------------------
    // 版面
    // -----------------------------------------------------------------------

    /// 顶部：说明在左，右边是「按现行政策填入」（有参考值才有）和「添加」；填入之后提醒一句。
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.kind;
        let muted = cx.theme().muted_foreground;
        let mut buttons = div().h_flex().flex_shrink_0().gap_2();
        if self.reference.is_some() {
            buttons = buttons.child(
                standard_button(id_of(kind, "-fill"))
                    .label("按现行政策填入")
                    .on_click(cx.listener(|this, _, window, cx| this.fill(window, cx))),
            );
        }
        if !kind.add_label().is_empty() {
            buttons = buttons.child(
                standard_button(id_of(kind, "-add"))
                    .label(kind.add_label())
                    .on_click(cx.listener(|this, _, window, cx| this.add_row(window, cx))),
            );
        }
        let header = div()
            .h_flex()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(muted)
                    .child(kind.note()),
            )
            .child(buttons);
        let hint = self.filled.then(|| {
            widgets::hint_line(id_of(kind, "-fill-hint"), FILLED_HINT, cx).into_any_element()
        });
        div()
            .v_flex()
            .gap_2()
            .child(header)
            .children(hint)
            .into_any_element()
    }

    /// 「移除」那一格。
    fn remove_cell(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        div()
            .w(px(REMOVE_WIDTH))
            .flex_shrink_0()
            .h(CONTROL_HEIGHT)
            .flex()
            .items_center()
            .justify_end()
            .child(
                standard_button(fixed(format!("{}-remove-{row}", self.kind.prefix())))
                    .label("移除")
                    .on_click(cx.listener(move |this, _, _, cx| this.remove_row(row, cx))),
            )
            .into_any_element()
    }

    /// 预扣率表：各列的名称一行，下面每一级一行。
    fn render_brackets(&self, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.kind;
        let muted = cx.theme().muted_foreground;
        let columns = div()
            .h_flex()
            .gap_3()
            .child(heading("级次", LEVEL_WIDTH, muted))
            .child(heading("上限（元）", UP_TO_WIDTH, muted))
            .child(heading("预扣率", RATE_WIDTH, muted))
            .child(heading("速算扣除数（元）", QUICK_WIDTH, muted))
            .child(div().flex_1())
            .child(div().w(px(REMOVE_WIDTH)));
        let mut list = div().v_flex().gap_2().child(columns);
        for ix in 0..self.brackets.len() {
            list = list.child(self.render_bracket(ix, cx));
        }
        if self.brackets.is_empty() {
            list = list.child(
                div()
                    .id(id_of(kind, "-empty"))
                    .test_support()
                    .text_sm()
                    .text_color(muted)
                    .child(NO_BRACKETS),
            );
        }
        list.into_any_element()
    }

    /// 预扣率表的一级：级次、上限、预扣率、速算扣除数，「移除」靠右。
    fn render_bracket(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.kind;
        let Some(row) = self.brackets.get(ix) else {
            return div().into_any_element();
        };
        let up_to_id = slot_id(kind, ix, Slot::UpTo);
        let up_to: AnyElement = if row.unbounded {
            // 最后一级没有上限：只读的框，样子不变、光标进得去、能选中复制（同一期的只读输入框）
            standard_input(&row.up_to)
                .readonly(true)
                .id(up_to_id)
                .into_any_element()
        } else {
            support::text_input(&row.up_to, up_to_id, self.has_problem(ix, Slot::UpTo), cx)
                .into_any_element()
        };
        let rate = support::text_input(
            &row.rate,
            slot_id(kind, ix, Slot::Rate),
            self.has_problem(ix, Slot::Rate),
            cx,
        )
        .into_any_element();
        let quick = support::text_input(
            &row.quick,
            slot_id(kind, ix, Slot::Quick),
            self.has_problem(ix, Slot::Quick),
            cx,
        )
        .into_any_element();
        div()
            .id(row_id(kind, ix))
            .test_support()
            .h_flex()
            .items_start()
            .gap_3()
            .child(
                div()
                    .w(px(LEVEL_WIDTH))
                    .flex_shrink_0()
                    .h(CONTROL_HEIGHT)
                    .flex()
                    .items_center()
                    .text_sm()
                    .child(format!("第 {} 级", ix + 1)),
            )
            .child(cell(
                UP_TO_WIDTH,
                up_to,
                self.field_line(ix, Slot::UpTo, cx),
            ))
            .child(cell(RATE_WIDTH, rate, self.field_line(ix, Slot::Rate, cx)))
            .child(cell(
                QUICK_WIDTH,
                quick,
                self.field_line(ix, Slot::Quick, cx),
            ))
            .child(div().flex_1())
            .child(self.remove_cell(ix, cx))
            .into_any_element()
    }

    /// 扣除标准：各列的名称一行，下面每一项一行。
    fn render_standards(&self, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.kind;
        let muted = cx.theme().muted_foreground;
        let columns = div()
            .h_flex()
            .gap_3()
            .child(heading("项目", KIND_WIDTH, muted))
            .child(heading("参考标准（元 / 月）", AMOUNT_WIDTH, muted))
            .child(div().flex_1().text_xs().text_color(muted).child("说明"))
            .child(div().w(px(REMOVE_WIDTH)));
        let mut list = div().v_flex().gap_2().child(columns);
        for ix in 0..self.standards.len() {
            list = list.child(self.render_standard(ix, cx));
        }
        if self.standards.is_empty() {
            list = list.child(
                div()
                    .id(id_of(kind, "-empty"))
                    .test_support()
                    .text_sm()
                    .text_color(muted)
                    .child(NO_STANDARDS),
            );
        }
        list.into_any_element()
    }

    /// 扣除标准的一项：项目、参考标准、说明，「移除」靠右。
    fn render_standard(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.kind;
        let Some(row) = self.standards.get(ix) else {
            return div().into_any_element();
        };
        let kind_control = row
            .kind
            .control(slot_id(kind, ix, Slot::Kind))
            .into_any_element();
        let amount = support::text_input(
            &row.amount,
            slot_id(kind, ix, Slot::Monthly),
            self.has_problem(ix, Slot::Monthly),
            cx,
        )
        .into_any_element();
        div()
            .id(row_id(kind, ix))
            .test_support()
            .h_flex()
            .items_start()
            .gap_3()
            .child(cell(
                KIND_WIDTH,
                kind_control,
                self.field_line(ix, Slot::Kind, cx),
            ))
            .child(cell(
                AMOUNT_WIDTH,
                amount,
                self.field_line(ix, Slot::Monthly, cx),
            ))
            .child(div().flex_1().min_w_0().child(support::text_input(
                &row.note,
                slot_id(kind, ix, Slot::Note),
                false,
                cx,
            )))
            .child(self.remove_cell(ix, cx))
            .into_any_element()
    }

    /// 法定节假日：一个多行输入框，下面实时显示认出几个日期、哪一行认不出。
    fn render_holidays(&self, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.kind;
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let Some(area) = &self.holidays else {
            return div().into_any_element();
        };
        let text = area.read(cx).value().to_string();
        let status = holidays_status(&text);
        let has_problem = self.has_problem(0, Slot::Holidays);
        // 实时的核对提示（橙色）只在有认不出的行、而且出错的说明（红色）没有画着的时候才画
        let live: Option<AnyElement> = if has_problem {
            None
        } else if let Some((line, reason)) = status.first_bad {
            Some(
                widgets::hint_line(
                    id_of(kind, "-hint"),
                    &format!(
                        "认出 {} 个日期；第 {line} 行不是日期：{reason}",
                        status.recognized
                    ),
                    cx,
                )
                .into_any_element(),
            )
        } else {
            let text = if status.recognized == 0 {
                "还没有填日期；留空就是没有法定节假日。".to_string()
            } else {
                format!("认出 {} 个日期", status.recognized)
            };
            Some(
                div()
                    .id(id_of(kind, "-count"))
                    .test_support()
                    .text_xs()
                    .text_color(muted)
                    .child(text)
                    .into_any_element(),
            )
        };
        let area_control = div().id(id_of(kind, "-text")).test_support().child(
            Textarea::new(area)
                .h(px(HOLIDAYS_AREA_HEIGHT))
                .aria_label("法定节假日的日期，每行一个")
                .when(has_problem, |area| area.border_color(theme.danger)),
        );
        div()
            .v_flex()
            .gap_2()
            .child(widgets::field("日期（每行一个）", area_control, cx))
            .children(self.field_line(0, Slot::Holidays, cx))
            .children(live)
            .into_any_element()
    }

    /// 最下面：生效月份（必填）和这一版的说明（可不填）。年月栏下面是它的出错说明，没有出错而生效月份会动到已经建了的
    /// 月份时是一句提醒。
    fn render_month_and_note(&self, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.kind;
        let from_id = id_of(kind, "-from");
        let has_from_problem = self.from_problem.is_some();
        let month = field()
            .label(kind.month_label())
            .required(true)
            .child(month_control(from_id, &self.from, has_from_problem, cx));
        // 说明画在字段的绘制闭包里（画的时候才有主题色）：带编号的元素每次绘制现画，`AnyElement` 不能克隆
        let under: Option<Under> = match (self.from_problem.clone(), self.from_hint(cx)) {
            (Some(text), _) => Some(Under::Problem(text)),
            (None, Some(text)) => Some(Under::Hint(text)),
            (None, None) => None,
        };
        let month = match under {
            Some(under) => month.description_fn(move |_, cx| match &under {
                Under::Problem(text) => {
                    widgets::problem_line(support::problem_id(from_id), text, cx).into_any_element()
                }
                Under::Hint(text) => {
                    widgets::hint_line(support::hint_id(from_id), text, cx).into_any_element()
                }
            }),
            None => month,
        };
        Form::new()
            .columns(2)
            .child(month)
            .child(support::text_field(
                id_of(kind, "-version-note"),
                "说明（可不填）",
                &self.note,
                false,
                None,
                cx,
            ))
            .into_any_element()
    }
}

impl Render for StructuredEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = self.kind;
        let rows = match kind {
            EditorKind::WithholdingTable => self.render_brackets(cx),
            EditorKind::DeductionStandards => self.render_standards(cx),
            EditorKind::Holidays => self.render_holidays(cx),
        };
        // 不属于某一格的问题画在最下面（AGENTS.md 第 10 节：带编号的元素先画好，不放进组件库的闭包）
        let problem = self.form_problem.as_ref().map(|text| {
            widgets::problem_line(id_of(kind, "-problem"), text, cx).into_any_element()
        });
        div()
            .id(kind.form_id())
            .test_support()
            .v_flex()
            .gap_3()
            .p_4()
            .child(self.render_header(cx))
            .child(rows)
            .child(self.render_month_and_note(cx))
            .children(problem)
    }
}
