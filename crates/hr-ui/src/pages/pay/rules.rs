//! 工资规则页面：每个规则参数一行——现行值、参考值、历史各版本；按"自某月起"保存一版，作废一版。
//!
//! WP30 做的是能直接填的五种参数行（比例、数值、金额、选择、取整方式）和"历史版本"对话框。结构化的三项
//! （法定节假日、预扣率表、专项附加扣除参考标准）在这里只有一句话概括和两个入口：参数行上的「编辑…」和
//! 结构化三项的「按现行政策填入」都走到 [`PayRulesPage::open_structured_editor`]，打开 [`StructuredEditor`]
//! （`pay/tax_table.rs`，WP31 接力做的）；保存走 [`PayRulesPage::save_structured_editor`]。
//! "工资项目"那一张卡片由 WP32 接力加进来（`pay/items.rs`）：清单、选中的行、开着的表单都在 [`PayRulesPage::items`]
//! 那一栏（[`ItemsSection`]，本文件只管在取数时带着它一起取），动作和版面都在那个文件里。
//!
//! 本文件只有状态、取数和调服务层，版面在 [`view`]。界面不校验值的合法性、也不做任何换算：输入框里填的就是
//! 存库的文字，原样交给服务层；非法值的文字来自领域层（`pay_rule::validate_rule`），这里只把它写到出错的
//! 输入框下面（二期开发方案 3.1.2、界面分册 2.4.1）。
//!
//! 注意：`nav` 与 `connect_shell` 是外壳建好时分发跳转通道的唯一入口（`Pages::connect_shell` 只在启动时
//! 调用一次），接力改写本文件时保留这两个成员。

pub mod view;

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::table::TableState;
use gpui_kit::{App, AppContext, Context, Entity, SharedString, WeakEntity, Window, px};

use hr_app::HrService;
use hr_app::pay::view::PayRuleView;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::pay_model::{PayMonth, PayRule, PayRuleId, PeriodStatus, Rounding, TaxPeriod};
use hr_domain::pay_rule::{self, RuleKind, RuleScope, RuleSpec};

use crate::support::{self, Bridge, Choice, DataHub, MonthFieldState, Navigator};

use self::view::HistoryTable;
use super::items::ItemsSection;
use super::tax_table::{EditorKind, EditorSource, StructuredEditor};

// ---------- 常量 ----------

/// 页头的说明（界面分册 2.4）。
pub(super) const PAGE_DESCRIPTION: &str =
    "算薪和个税用到的比例、标准都在这里维护。每一项带生效月份：旧的月份仍按旧值复算。";
/// 填入参考值之后、还没保存时的提醒。
pub(super) const FILLED_HINT: &str = "已按参考值填入，还没有保存；请核对后点「保存」。";
/// 生效月份会动到已经建了的月份时的提醒（界面分册 2.4.1）。参数行和结构化三项的编辑器（`pay/tax_table.rs`）共用这一句。
pub(super) const FROM_HINT: &str = "这一版改了之后，生效月份之后的编辑中的月份都按新值重算（工资表会提示“结果不是最新的”）；已封账的月份不变。";
/// 作废一版的确认框里最要紧的那句（按警示画；界面分册 2.4.2）。
const VOID_WARNING: &str = "作废后取值回到前一版；编辑中的月份按前一版重算，已封账的月份不变。";
/// 下拉类的参数还没有选时，下拉停在那一项上的文字。
const NOT_CHOSEN: &str = "请选择";
/// 年月输入框的占位文字。
const MONTH_PLACEHOLDER: &str = "YYYY-MM";
/// 说明输入框的占位文字。
const NOTE_PLACEHOLDER: &str = "说明（可不填），例如依据哪份文件";

thread_local! {
    /// 元素编号的登记处（见 [`element_id`]）："键加后缀" → 造好一次就留在进程里的那份文字。
    static ELEMENT_IDS: RefCell<HashMap<String, &'static str>> = RefCell::new(HashMap::new());
}

/// 某个参数某个部件的元素编号：`rule-` 加键（点换成连字符，下划线照留）加后缀，例如 `pay.fixed_ratio` 的保存按钮是
/// `rule-pay-fixed_ratio-save`（界面分册 2.4.1 的规则正文；它的例子里把下划线也写成了连字符，这里跟规则正文和一期
/// `element_prefix` 的做法一致——别的页面要引用这里的编号时按这个来）。
///
/// `support::month_control`、`support::text_input` 这些现成的控件只收 `'static` 的编号，所以每个编号只造一次、
/// 留在进程里：一共十几个键、每个十来个部件，不随页面实例增加。
pub(super) fn element_id(key: &'static str, suffix: &str) -> &'static str {
    let wanted = format!("rule-{}{suffix}", key.replace('.', "-"));
    ELEMENT_IDS.with(|ids| match ids.borrow_mut().entry(wanted.clone()) {
        Entry::Occupied(found) => *found.get(),
        Entry::Vacant(missing) => *missing.insert(Box::leak(wanted.into_boxed_str())),
    })
}

/// 下拉类参数的选项：第一项是"请选择"（编码是空串，表示还没有选），后面是登记清单里的各项。
fn choice_options(spec: &RuleSpec) -> Vec<(String, String)> {
    let mut options = vec![(String::new(), NOT_CHOSEN.to_string())];
    options.extend(match spec.kind {
        RuleKind::Choice(items) => items
            .iter()
            .map(|(code, name)| ((*code).to_string(), (*name).to_string()))
            .collect::<Vec<_>>(),
        RuleKind::Rounding => Rounding::ALL
            .iter()
            .map(|rounding| (rounding.as_str().to_string(), rounding.label().to_string()))
            .collect(),
        _ => Vec::new(),
    });
    options
}

/// 输入框里的占位文字：只提示写法，不做换算。
fn placeholder(spec: &RuleSpec) -> &'static str {
    match spec.kind {
        RuleKind::Ratio => "如 0.40",
        RuleKind::Amount => "如 5000.00",
        RuleKind::Number if spec.key == pay_rule::keys::PAY_DAY => "1 到 31",
        RuleKind::Number if spec.key == pay_rule::keys::PAY_MONTH_LAG => "0 或 1",
        RuleKind::Number => "如 21.75",
        RuleKind::Choice(_) | RuleKind::Rounding | RuleKind::Structured => "",
    }
}

/// 参数在页面上的一行。
struct RuleRow {
    /// 登记清单里的那一项（键、名称、种类、归期）。
    spec: &'static RuleSpec,
    /// 服务层给的这一键的全部版本和参考值。
    view: PayRuleView,
    /// 值的输入框（比例、数值、金额）。
    input: Option<Entity<InputState>>,
    /// 值的下拉（选择、取整方式）。
    choice: Option<Choice>,
    /// 自（生效月份）。结构化的三项没有这一栏——它们的生效月份在各自的编辑器里填（界面分册 2.4.3），
    /// 所以这里不建：行上没有的控件，状态里也不留，免得哪天有人对着一个画不出来的控件算出提醒来。
    from: Option<Entity<MonthFieldState>>,
    /// 说明（可不填）。结构化的三项没有这一栏。
    note: Option<Entity<InputState>>,
    /// 值的问题：服务层拒绝时的话（文字来自领域层）。
    problem: Option<String>,
    /// 生效月份的问题：没填，或者认不出来。
    from_problem: Option<String>,
    /// 刚点过「按现行……填入」、还没有保存：提醒一句。
    filled: bool,
}

impl RuleRow {
    fn new(
        spec: &'static RuleSpec,
        view: PayRuleView,
        window: &mut Window,
        cx: &mut Context<PayRulesPage>,
    ) -> Self {
        let current = view.current.as_ref();
        let (input, choice) = match spec.kind {
            RuleKind::Choice(_) | RuleKind::Rounding => {
                let options = choice_options(spec);
                (
                    None,
                    Some(Choice::new(
                        &options,
                        current.map(|rule| rule.value_text.trim()),
                        window,
                        cx,
                    )),
                )
            }
            RuleKind::Ratio | RuleKind::Number | RuleKind::Amount => {
                let text =
                    current.map_or_else(String::new, |rule| rule.value_text.trim().to_string());
                (
                    Some(cx.new(|cx| {
                        InputState::new(window, cx)
                            .default_value(text)
                            .placeholder(placeholder(spec))
                    })),
                    None,
                )
            }
            RuleKind::Structured => (None, None),
        };
        // 结构化的三项在编辑器里改，生效月份也在那里填：这一行没有「自」栏和说明栏
        let (from, note) = if matches!(spec.kind, RuleKind::Structured) {
            (None, None)
        } else {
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
        };
        Self {
            spec,
            view,
            input,
            choice,
            from,
            note,
            problem: None,
            from_problem: None,
            filled: false,
        }
    }

    fn is_structured(&self) -> bool {
        matches!(self.spec.kind, RuleKind::Structured)
    }

    /// 这一行有没有值的控件（结构化的三项没有：它们的值在编辑器里看）。
    fn has_value_control(&self) -> bool {
        self.input.is_some() || self.choice.is_some()
    }

    /// 此刻填的值：下拉按选中的编码（停在"请选择"上是空串），其余是输入框里的文字；都去掉首尾空白。
    fn typed_value(&self, cx: &App) -> String {
        if let Some(choice) = &self.choice {
            return choice.code(cx).unwrap_or_default();
        }
        self.input.as_ref().map_or_else(String::new, |input| {
            input.read(cx).value().trim().to_string()
        })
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
    /// 编辑中的月份要按新值重算。还没有任何值的时候，填了值就算。
    fn value_changed(&self, cx: &App) -> bool {
        if self.is_structured() {
            return false;
        }
        match &self.view.current {
            Some(current) => {
                self.typed_value(cx) != current.value_text.trim()
                    || self.typed_from(cx) != Some(current.effective_from)
            }
            None => !self.typed_value(cx).is_empty(),
        }
    }

    /// 填的内容和现行的那一版不一样（值、生效月份、说明任一样）；结构化的三项在编辑器里改，这里不算。
    /// 还没有任何值的时候只有填了值才算改过：说明单独保存不下来（值必填）。
    fn dirty(&self, cx: &App) -> bool {
        if self.is_structured() {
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

    /// 这一键还没有任何值、而且有参考值：才有「按现行……填入」（界面分册 2.4.1）。
    fn can_fill(&self) -> bool {
        self.view.current.is_none() && self.view.reference.is_some()
    }
}

/// 工资规则页面。
pub struct PayRulesPage {
    /// 服务层句柄：取数、调服务都经它。
    service: Arc<HrService>,
    /// 数据变更登记处。
    hub: Entity<DataHub>,
    /// 跳转出口：页面里要跳去别的页面时经它把请求交给外壳。
    nav: Navigator,
    /// 各参数的行，按登记清单的顺序。
    rows: Vec<RuleRow>,
    /// 取数失败的原因；失败时一张卡片都不画。
    load_error: Option<String>,
    /// 编辑中的工资月份里最晚的工资月份、最晚的税款所属期：生效月份不晚于它们的改动会动到这些月份，要提醒。
    last_pay_month: Option<PayMonth>,
    last_tax_period: Option<TaxPeriod>,
    /// 下一次重新取数时必须按新数据重建的那一行（刚保存过的：它的输入框要回到现行的那一版）。
    rebuild_key: Option<String>,
    /// 此刻打开着的"历史版本"对话框。
    open_history: Option<Entity<RuleHistory>>,
    /// 此刻打开着的"作废这一版"确认框（叠在历史版本对话框上面）。
    open_void: Option<Entity<support::ReasonForm>>,
    /// 最近一次打开的结构化编辑器（预扣率表、扣除标准、法定节假日）。对话框按 Esc、点外面、点取消关掉时这里不会自动清掉
    /// （`support::form_dialog` 没有关闭的回调，同一期各表单一样），只有保存成功才清；再打开会换上新的。
    open_editor: Option<Entity<StructuredEditor>>,
    /// "工资项目"那一张卡片的状态（清单表、选中的行、开着的表单；WP32，`pay/items.rs`）。重新取数时和参数行一起取，
    /// 改了参数之外的项目也走同一个 [`PayRulesPage::after_change`]。
    pub(super) items: ItemsSection,
}

// ---------------------------------------------------------------------------
// 建立、取数
// ---------------------------------------------------------------------------

impl PayRulesPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 规则参数只有本页能改；订阅登记处是为了库整个换了（恢复备份）之后，各页面一起重新取数
        cx.observe_in(hub, window, |this, _, window, cx| this.reload(window, cx))
            .detach();
        // "工资项目"卡片的状态先建（它要订阅自己的清单表），下面整份搬进页面
        let items = ItemsSection::new(Arc::clone(&service), window, cx);
        let mut page = Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
            rows: Vec::new(),
            load_error: None,
            last_pay_month: None,
            last_tax_period: None,
            rebuild_key: None,
            open_history: None,
            open_void: None,
            open_editor: None,
            items,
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
    /// 现行的那一版没变的行保留原来的输入框：在别的行里填了一半的内容，不会因为保存了这一行、或者登记处通知了
    /// 而丢失。现行版本变了的（刚保存过、生效月份不晚于本月）按新数据重建。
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
        // 工资项目那一张卡片一起取；它取不到同样算整页取数失败（参数行一张卡片都不画）
        if let Err(error) = self.items.load(cx) {
            self.load_error = Some(error);
            self.rows.clear();
            self.rebuild_key = None;
            cx.notify();
            return;
        }
        self.load_error = None;
        self.load_last_months();
        let rebuild = self.rebuild_key.take();
        let mut previous = std::mem::take(&mut self.rows);
        let mut rows: Vec<RuleRow> = Vec::with_capacity(views.len());
        for view in views {
            // pay_rules() 本来就是按登记清单出的；找不到只可能是两边的清单不一样，那一行先不画
            let Some(spec) = pay_rule::spec(&view.key) else {
                continue;
            };
            // 社保的九个键按缴费月份取值，归"缴费参数"页管（二期第 2 步开发方案 1.5、S8）；
            // 在它建好之前，工资规则页不显示它们，免得"按缴费月份取值"的一组和这里的三档混在一起
            if spec.scope == RuleScope::Contribution {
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
                    let row = RuleRow::new(spec, view, window, cx);
                    self.listen_row(&row, window, cx);
                    row
                }
            };
            rows.push(row);
        }
        self.rows = rows;
        cx.notify();
    }

    /// 编辑中的工资月份里最晚的工资月份、最晚的税款所属期：只有编辑中的月份才会因为改参数重算
    /// （已封账的不变，已作废的不再动）；取不到、或者没有编辑中的月份时就是没有。
    fn load_last_months(&mut self) {
        let open: Vec<_> = self
            .service
            .pay_periods()
            .unwrap_or_default()
            .into_iter()
            .filter(|period| period.status == PeriodStatus::Open)
            .collect();
        self.last_pay_month = open.iter().map(|period| period.month).max();
        self.last_tax_period = open.iter().map(|period| period.tax_period).max();
    }

    /// 订阅一行的各个输入框和下拉：内容一改就清掉这一行上一次的提示，并让页面重画（"保存"按钮跟着换成主按钮）。
    fn listen_row(&mut self, row: &RuleRow, window: &mut Window, cx: &mut Context<Self>) {
        let key = row.spec.key;
        let inputs: Vec<Entity<InputState>> =
            row.input.iter().cloned().chain(row.note.clone()).collect();
        for input in inputs {
            cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, _, cx| {
                // 只认内容改动：光标移进、移出不清提示（见 support::content_changed）
                if support::content_changed(event) {
                    this.row_edited(key, cx);
                }
            })
            .detach();
        }
        // 年月栏有两条路：在栏里打字是输入框的事件；年历里选中一个月是程序填值，不发输入框的事件（AGENTS.md 第 10 节），
        // 只通知年月栏自己（`MonthFieldState`）。所以两条路都盯——只盯后者的话，打字改了月份，上一次的提示还挂着
        // （结构化的三项没有这一栏）
        if let Some(from) = &row.from {
            let month_input = from.read(cx).input().clone();
            cx.subscribe_in(
                &month_input,
                window,
                move |this, _, event: &InputEvent, _, cx| {
                    // 只认内容改动：光标移进、移出不清提示（见 support::content_changed）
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

    /// 某一行的内容改了：清掉这一行上一次的提示，重画（"保存"按钮的样式跟着"改没改"变）。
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

    /// 改了参数之后：碰登记处（工资表页据它知道规则变了），自己马上重新取数。改了工资项目（`pay/items.rs`）也走这里。
    pub(super) fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.reload(window, cx);
    }

    /// 生效月份的提醒（界面分册 2.4.1）：这一行填的值或生效月份**改过**、而且生效月份不晚于编辑中的月份里最晚的那一个
    /// （按这一类参数的归期比）时，这一版会动到已经建了的月份，给一句提醒。
    ///
    /// 没改过的行不提醒：这句话说的是"这一版改了之后"会怎样，没改就没有这回事——库里有规则、也建了月份之后，
    /// 不然多半每一行都常驻一句橙色提醒，真正要紧的那一次反而看不出。只改说明也不提醒：取值没变，月份不用重算。
    /// 结构化的三项没有「自」栏（生效月份在编辑器里填），这里永远是 `None`，提醒归编辑器。
    fn effective_month_hint(&self, row: &RuleRow, cx: &App) -> Option<String> {
        if !row.value_changed(cx) {
            return None;
        }
        let from = row.typed_from(cx)?;
        let touches = match row.spec.scope {
            RuleScope::PayMonth => self.last_pay_month.is_some_and(|last| from <= last.0),
            RuleScope::TaxPeriod => self.last_tax_period.is_some_and(|last| from <= last.0),
            // 社保参数按缴费月份取，缴费月份默认等于工资月份（二期方案 5.8）
            RuleScope::Contribution => self.last_pay_month.is_some_and(|last| from <= last.0),
        };
        touches.then(|| FROM_HINT.to_string())
    }

    // -----------------------------------------------------------------------
    // 保存、填入、结构化三项的入口
    // -----------------------------------------------------------------------

    /// 保存某个参数现在填的内容（点"保存"、界面测试用）：按"自某月起"存一版。
    ///
    /// 生效月份必填，由界面认年月；值原样交给服务层，合不合法由领域层说。被拒时不保存，文字写在这一行的输入框下面、
    /// 输入框描红，光标放到出错的输入框上。同一个键同一个生效月份已经有一版的，服务层做的是覆盖。
    pub fn save(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.row_of(key) else {
            return;
        };
        if self.rows[ix].is_structured() {
            return;
        }
        let row = &self.rows[ix];
        let (value, note) = (row.typed_value(cx), row.typed_note(cx));
        let from_text = row.typed_from_text(cx);
        // 能直接保存的行都带「自」栏（结构化的三项上面已经回去了）
        let Some(month_input) = row.from.as_ref().map(|from| from.read(cx).input().clone()) else {
            return;
        };
        let value_input = row.input.clone();
        let label = row.spec.label;

        // 1. 生效月份必填、要是年月
        let Some(from) = YearMonth::parse(&from_text) else {
            self.rows[ix].from_problem = Some(if from_text.is_empty() {
                "请填写自哪个月起".to_string()
            } else {
                format!("自哪个月起要写成 2027-01 这样的年月（现在填的是「{from_text}」）")
            });
            month_input.update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
            return;
        };

        // 2. 交给服务层（值在领域层校验）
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
                if let Some(input) = value_input {
                    input.update(cx, |input, cx| input.focus(window, cx));
                }
                cx.notify();
            }
        }
    }

    /// 「按现行工资表填入 / 按现行政策填入」：只把参考值和当前月份填进这一行的表单，**不保存、不写库**——
    /// 填完"保存"才是主按钮，由使用者核对后自己点（二期开发方案 1.5 第 1 条）。只对还没有任何值、有参考值的参数有效。
    pub fn fill_reference(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.row_of(key) else {
            return;
        };
        if !self.rows[ix].can_fill() {
            return;
        }
        if self.rows[ix].is_structured() {
            // 结构化的三项把参考值填进编辑器的各行
            self.open_structured_editor(key, true, window, cx);
            return;
        }
        let Some(reference) = self.rows[ix].view.reference.clone() else {
            return;
        };
        let month = YearMonth::of(hr_domain::clock::today()).display();
        let value_input = self.rows[ix].input.clone();
        if let Some(input) = &value_input {
            input.update(cx, |input, cx| {
                input.set_value(reference.clone(), window, cx)
            });
        }
        if let Some(choice) = &self.rows[ix].choice {
            choice.select(&reference, window, cx);
        }
        // 能填入参考值的行都带「自」栏（结构化的三项上面已经回去了）
        let Some(month_input) = self.rows[ix]
            .from
            .as_ref()
            .map(|from| from.read(cx).input().clone())
        else {
            return;
        };
        month_input.update(cx, |input, cx| input.set_value(month, window, cx));
        self.rows[ix].problem = None;
        self.rows[ix].from_problem = None;
        self.rows[ix].filled = true;
        cx.notify();
    }

    /// 参数行上的「编辑…」：打开结构化三项的编辑器。
    pub fn open_structured(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_structured_editor(key, false, window, cx);
    }

    /// 结构化三项（法定节假日、预扣率表、专项附加扣除参考标准）编辑器的入口：打开 [`StructuredEditor`]（`pay/tax_table.rs`）。
    /// `prefill` 为真时编辑器一打开就把参考值填进各行（「按现行政策填入」）；两种情况都要使用者核对、在编辑器里点保存才写库
    /// （界面分册 2.4.3）。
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
        // 扣除标准的"项目"下拉要用字典「扣除项目」的取值：读不出来就不开，免得开出一个选不了项目的编辑器
        let kinds = if kind == EditorKind::DeductionStandards {
            let items = match self.service.dictionary_items(codes::dict::DEDUCTION_KIND) {
                Ok(items) => items,
                Err(error) => {
                    support::failure(error.to_string(), window, cx);
                    return;
                }
            };
            support::listed(items, |item| (item.code, item.name, item.enabled))
        } else {
            Vec::new()
        };
        // 编辑中的月份里最晚的那一个，按这一项的归期算：编辑器据此提醒"这一版会动到已经建了的月份"
        let last_open_month = match spec.scope {
            RuleScope::PayMonth => self.last_pay_month.map(|month| month.0),
            RuleScope::TaxPeriod => self.last_tax_period.map(|period| period.0),
            // 社保参数按缴费月份取，缴费月份默认等于工资月份（二期方案 5.8）
            RuleScope::Contribution => self.last_pay_month.map(|month| month.0),
        };
        let source = EditorSource {
            view: &row.view,
            prefill,
            kinds,
            last_open_month,
        };
        let editor = cx.new(|cx| StructuredEditor::new(kind, spec, source, window, cx));
        let page = cx.weak_entity();
        let confirm = kind.save_id();
        let title: SharedString = format!("编辑「{}」", spec.label).into();
        support::form_dialog(
            title,
            px(kind.dialog_width()),
            &editor,
            (confirm, "保存", false),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.save_structured_editor(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_editor = Some(editor);
        cx.notify();
    }

    /// 编辑器里点了"保存"：生效月份必填、要是年月（界面查）；值由编辑器用领域层的 `format_*` 拼好、先过领域层的校验，
    /// 有问题就画回编辑器里对应的那一格下面；都没问题才交给服务层按"自某月起"存一版。成功后关掉对话框、这一行重新取数。
    ///
    /// 同一个键同一个生效月份已经有一版的，服务层做的是覆盖（连同说明）。
    pub(super) fn save_structured_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    // 历史版本、作废一版
    // -----------------------------------------------------------------------

    /// 「历史版本…」：打开这个参数的历史版本对话框（界面分册 2.4.2）。已经开着的话不再开第二个（两层对话框的编号会撞）。
    pub fn open_history(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_history.is_some() {
            return;
        }
        let Some(row) = self.rows.iter().find(|row| row.spec.key == key) else {
            return;
        };
        let page = cx.weak_entity();
        let history =
            cx.new(|cx| RuleHistory::new(page.clone(), row.spec, row.view.clone(), window, cx));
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
            ("rule-void-confirm", "确认作废", true),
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

    /// 这个参数按哪一种月份取值的名称（工资月份 / 税款所属期）。
    pub fn scope_of(&self, key: &str) -> Option<&'static str> {
        self.row_of(key)
            .and_then(|ix| self.rows[ix].view.scope.into())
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

    /// 此刻填在值的控件里的内容：下拉是选中的编码，其余是输入框里的文字。没有这一行、或者这一行没有值的控件
    /// （结构化的三项）时是 `None`。
    pub fn typed_value(&self, key: &str, cx: &App) -> Option<String> {
        let row = self.row_of(key).map(|ix| &self.rows[ix])?;
        row.has_value_control().then(|| row.typed_value(cx))
    }

    /// 此刻填在生效月份里的文字。没有这一行、或者这一行没有「自」栏（结构化的三项）时是 `None`。
    pub fn typed_from(&self, key: &str, cx: &App) -> Option<String> {
        let row = self.row_of(key).map(|ix| &self.rows[ix])?;
        row.from.as_ref().map(|_| row.typed_from_text(cx))
    }

    /// 此刻填在说明里的文字。没有这一行、或者这一行没有说明栏（结构化的三项）时是 `None`。
    pub fn typed_note(&self, key: &str, cx: &App) -> Option<String> {
        let row = self.row_of(key).map(|ix| &self.rows[ix])?;
        row.note.as_ref().map(|_| row.typed_note(cx))
    }

    /// 这个参数现在改没改（"保存"按钮亮不亮）。
    pub fn is_dirty(&self, key: &str, cx: &App) -> bool {
        self.row_of(key).is_some_and(|ix| self.rows[ix].dirty(cx))
    }

    /// 这个参数现在有没有「按现行……填入」按钮。
    pub fn can_fill(&self, key: &str) -> bool {
        self.row_of(key).is_some_and(|ix| self.rows[ix].can_fill())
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

    /// 这一行生效月份的提醒：值或生效月份改过了、而且会动到已经建了的月份时才有；其余时候（没改、只改了说明、
    /// 结构化的三项、生效月份在编辑中的月份之后）是 `None`。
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
    pub fn history(&self) -> Option<&Entity<RuleHistory>> {
        self.open_history.as_ref()
    }

    /// 打开着的"作废这一版"确认框。
    pub fn void_form(&self) -> Option<&Entity<support::ReasonForm>> {
        self.open_void.as_ref()
    }

    /// 最近一次打开的结构化编辑器（预扣率表、扣除标准、法定节假日）。保存成功之后是 `None`；对话框按 Esc、点取消
    /// 关掉时它还在（见 `open_editor` 的说明），界面测试断言"对话框关掉了"要看对话框里的元素还在不在。
    pub fn editor(&self) -> Option<&Entity<StructuredEditor>> {
        self.open_editor.as_ref()
    }

    // -----------------------------------------------------------------------
    // 往控件里填（界面测试用）
    // -----------------------------------------------------------------------

    /// 把某个参数的值填成 `value`（输入框填文字，下拉按编码选中；程序填值不发输入框的事件，所以顺手清提示）。
    pub fn type_value(
        &mut self,
        key: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.row_of(key) else {
            return;
        };
        if let Some(input) = self.rows[ix].input.clone() {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        if let Some(choice) = &self.rows[ix].choice {
            choice.select(value, window, cx);
        }
        self.row_edited(key, cx);
    }

    /// 把某个参数的生效月份填成 `month`（`YYYY-MM`）。结构化的三项没有这一栏，什么都不做。
    pub fn type_from(
        &mut self,
        key: &str,
        month: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.row_of(key).and_then(|ix| {
            self.rows[ix]
                .from
                .as_ref()
                .map(|from| from.read(cx).input().clone())
        }) else {
            return;
        };
        input.update(cx, |input, cx| input.set_value(month, window, cx));
        self.row_edited(key, cx);
    }

    /// 把某个参数的说明填成 `note`。结构化的三项没有这一栏，什么都不做。
    pub fn type_note(
        &mut self,
        key: &str,
        note: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.row_of(key).and_then(|ix| self.rows[ix].note.clone()) else {
            return;
        };
        input.update(cx, |input, cx| input.set_value(note, window, cx));
        self.row_edited(key, cx);
    }
}

// ---------------------------------------------------------------------------
// 历史版本对话框
// ---------------------------------------------------------------------------

/// "历史版本"对话框的内容（界面分册 2.4.2）：一个参数的全部版本，一张只读的表；非现行、未作废的版本可以作废。
pub struct RuleHistory {
    /// 哪一个参数。
    spec: &'static RuleSpec,
    /// 这个参数此刻的全部版本和参考值；作废一版之后由页面重新取数换上。
    view: PayRuleView,
    table: Entity<TableState<HistoryTable>>,
}

impl RuleHistory {
    fn new(
        page: WeakEntity<PayRulesPage>,
        spec: &'static RuleSpec,
        view: PayRuleView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = cx.new(|cx| {
            TableState::new(HistoryTable::new(page, spec), window, cx)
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
