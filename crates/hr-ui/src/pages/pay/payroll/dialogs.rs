//! 工资表页面的对话框：新建工资月份、本月不计发的原因、名单与核对（含"加入人员"和"移出名单"的确认框）、
//! 选择列、导出工资表、实发为负的处理说明。
//!
//! 作废月份的确认框用的是现成的 [`crate::support::ReasonForm`]，由页面直接打开，这里不另写。
//!
//! 带表单的对话框用 [`crate::support::form_dialog`]（内容区限高滚动）；带表格的自己拼：内容区另起编号
//! （"<对话框编号>-body"，不用 `form_dialog` 的 `dialog-body`），关闭按钮用 `dialog-close`。同一时刻只开一个
//! `form_dialog`——嵌套时底下那层自己拼、上面那层才用它（界面分册 0.2、6.1）。
//!
//! 对话框内容只管收集输入和显示就地提示；调服务层的事都在页面上（[`to_page`] 把按钮的点击交给页面）。

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::form::{Form, field};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IndexPath, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, ElementId, Entity, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, Stateful, Styled, TestSupportExt, WeakEntity,
    Window, div, px,
};

use hr_app::pay::view::{
    DiffRow, MemberDiff, MemberLabel, MemberRefresh, PayLineView, PayWarningView, PeriodDefaults,
};
use hr_app::{EmployeeId, EmployeeRow};
use hr_domain::civil::Date;
use hr_domain::money::format_cents;
use hr_domain::pay_model::{PayMonth, TaxPeriod};

use crate::grid::{self, GridCell, GridColumn, GridTable, TagKind};
use crate::metrics::{self, CONTROL_HEIGHT, INLINE_CONTROL_HEIGHT, inline_button, standard_button};
use crate::support::{
    self, DateFieldState, FormReader, MonthFieldState, Pick, SearchableNames, content_changed,
    date_field, month_field, pick_field, problem_id, searchable_select,
};
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};
use crate::widgets;

use super::PayrollPage;
use super::view::{ColumnChoice, ExportLine, FIXED_KEYS};

/// 对话框的标题栏、底部按钮和上下边距合起来大约占这么多像素；自己拼的对话框，内容区的高度从窗口高度里扣
/// （和 `support::form_dialog` 里的是同一个约数）。
const DIALOG_CHROME_HEIGHT: f32 = 180.;

/// 把对话框里按钮的点击交给页面去做（服务层只有页面拿着）。
fn to_page(
    page: &WeakEntity<PayrollPage>,
    action: fn(&mut PayrollPage, &mut Window, &mut Context<PayrollPage>),
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let page = page.clone();
    move |_, window, cx| {
        if let Some(page) = page.upgrade() {
            page.update(cx, |page, cx| action(page, window, cx));
        }
    }
}

/// 一个输入框里的文字，去掉首尾空白。
fn text_of(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().trim().to_string()
}

/// 表单里不属于某个字段的问题（服务层拒绝时的话）：有才画成一行红色的出错说明。
///
/// 不放进组件库 `when_some` 的闭包里：`problem_line` 的返回类型在那里会被判成借用了闭包的参数
/// （AGENTS.md 第 10 节）。这里当场画好，交出去的是画好的元素。
fn form_problem(id: &'static str, problem: Option<&str>, cx: &App) -> Option<AnyElement> {
    problem.map(|problem| widgets::problem_line(id, problem, cx).into_any_element())
}

/// 界面自己查出来的表单问题：字段编号和原因（写回表单、画在字段下面）。
type FieldProblems = Vec<(&'static str, String)>;

// ===========================================================================
// 新建工资月份（界面分册 5.1）
// ===========================================================================

/// 新建工资月份对话框的内容。三个字段都是服务层预填的（`next_period_defaults`）：月份只在库里一个月份都没有时
/// 能改，计划发放日期和税款所属期都能改；税款所属期在没被改过之前跟着计划发放日期带出。
pub struct PeriodForm {
    month: Entity<MonthFieldState>,
    month_editable: bool,
    pay_date: Entity<DateFieldState>,
    tax_period: Entity<MonthFieldState>,
    /// 使用者改过税款所属期之后，它不再跟着计划发放日期变。
    tax_period_touched: bool,
    /// 上一次看到的计划发放日期栏、税款所属期栏里的文字。在栏里打字有输入框的事件；从日历、年历里选中是程序填值，
    /// 不发输入框的事件（AGENTS.md 第 10 节），只能盯着这两个栏的实体——而打开、关闭弹层时它们也会通知，
    /// 所以要靠比文字才知道是不是真的改了。税款所属期那一栏记的还有表单自己跟着带出时写进去的文字。
    seen_pay_date: String,
    seen_tax_period: String,
    defaults: PeriodDefaults,
    /// 库里最后一个月份（含已作废的），说明行里用。
    last_month: Option<PayMonth>,
    /// 界面自己查出来的问题：字段编号和原因。
    errors: FieldProblems,
    /// 服务层拒绝时的话（同一个月已经建过、不是接在最后一个月之后……），写在表单最下面。
    problem: Option<String>,
}

impl PeriodForm {
    pub fn new(
        defaults: PeriodDefaults,
        month_editable: bool,
        last_month: Option<PayMonth>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let month_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(defaults.month.display())
                .placeholder("YYYY-MM")
        });
        let month = cx.new(|_| MonthFieldState::wrap(month_input.clone()));
        let pay_date_text = defaults
            .pay_date
            .map(|date| date.to_string())
            // 没设发薪日时服务层给的是空的，留给人填
            .unwrap_or_default();
        let pay_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(pay_date_text.clone())
                .placeholder("YYYY-MM-DD")
        });
        let pay_date = cx.new(|_| DateFieldState::wrap(pay_input.clone()));
        let tax_period_text = defaults
            .tax_period
            .map(|period| period.display())
            .unwrap_or_default();
        let tax_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(tax_period_text.clone())
                .placeholder("YYYY-MM")
        });
        let tax_period = cx.new(|_| MonthFieldState::wrap(tax_input.clone()));
        // 在栏里打字：输入框的事件。只认内容改动，光标移进、移出不清提示（见 support::content_changed）
        cx.subscribe_in(
            &pay_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if content_changed(event) {
                    this.pay_date_edited(window, cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(&tax_input, window, |this, _, event: &InputEvent, _, cx| {
            if content_changed(event) {
                this.tax_period_edited(cx);
            }
        })
        .detach();
        // 从日历、年历里选中：程序填值，不发输入框的事件，但栏的实体会通知。页面自己的月份栏也是这样盯的
        // （`PayrollPage::listen`）。不盯的话，点日历把发放日期改到别的月，税款所属期还停在原来的月上
        cx.observe_in(&pay_date, window, |this, _, window, cx| {
            this.pay_date_edited(window, cx)
        })
        .detach();
        cx.observe_in(&tax_period, window, |this, _, _, cx| {
            this.tax_period_edited(cx)
        })
        .detach();
        cx.subscribe_in(
            &month_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if content_changed(event) {
                    this.clear_problems(cx);
                }
            },
        )
        .detach();
        Self {
            month,
            month_editable,
            pay_date,
            tax_period,
            tax_period_touched: false,
            seen_pay_date: pay_date_text,
            seen_tax_period: tax_period_text,
            defaults,
            last_month,
            errors: Vec::new(),
            problem: None,
        }
    }

    /// 计划发放日期栏里的文字变了（在栏里打字，或者从日历里选中）。打开、关闭日历也会走到这里，文字没变就什么都不做。
    /// 没改过税款所属期的话，让它跟着带出（取发放日期所在的月，不是业务计算）。
    fn pay_date_edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.pay_date_text(cx);
        if text == self.seen_pay_date {
            return;
        }
        self.seen_pay_date = text;
        self.clear_problems(cx);
        if self.tax_period_touched {
            return;
        }
        let Some(day) = self.pay_date.read(cx).selected_day(cx) else {
            return;
        };
        let text = TaxPeriod::of(day).display();
        self.write_tax_period(&text, window, cx);
    }

    /// 税款所属期栏里的文字被改了（在栏里打字，或者从年历里选中）：从这以后它不再跟着计划发放日期变。
    /// 打开、关闭年历也会走到这里；表单自己写进去的文字已经记下了，不会被当成使用者改的。
    fn tax_period_edited(&mut self, cx: &mut Context<Self>) {
        let text = self.tax_period_text(cx);
        if text == self.seen_tax_period {
            return;
        }
        self.seen_tax_period = text;
        self.tax_period_touched = true;
        self.clear_problems(cx);
    }

    /// 表单自己把税款所属期写进去（跟着计划发放日期带出）。程序填值不发输入框的事件，栏的实体也不通知，
    /// 所以这里顺手把写进去的文字记下来。
    fn write_tax_period(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let tax_period = self.tax_period.read(cx).input().clone();
        tax_period.update(cx, |input, cx| {
            input.set_value(text.to_string(), window, cx)
        });
        self.seen_tax_period = text.to_string();
    }

    /// 读表单：工资月份、计划发放日期、税款所属期。有问题时逐项列出（字段编号、原因）。
    pub fn read(&self, cx: &App) -> Result<(PayMonth, Date, TaxPeriod), FieldProblems> {
        let mut reader = FormReader::new(cx);
        let month = reader.month(self.month.read(cx).input(), "period-month", "工资月份");
        let pay_date = reader.required_day(
            self.pay_date.read(cx).input(),
            "period-pay-date",
            "计划发放日期",
        );
        let tax_raw = reader.text(self.tax_period.read(cx).input());
        let tax_period = reader.month(
            self.tax_period.read(cx).input(),
            "period-tax-period",
            "税款所属期",
        );
        let mut errors = reader.errors;
        if tax_raw.is_empty() {
            errors.push(("period-tax-period", "请填写税款所属期".to_string()));
        }
        let Some(month) = month else {
            if !errors.iter().any(|(field, _)| *field == "period-month") {
                errors.push(("period-month", "请填写工资月份".to_string()));
            }
            return Err(errors);
        };
        let month = PayMonth(month);
        // 计划发放日期不能在这个月之前：和服务层是同一条规矩，在这里先拦下才能把原因写到字段下面。
        // 日期那一栏已经记了问题（没填、认不出来）时不再比：那时手里是占位的今天，比出来的不算
        let dated = self.pay_date.read(cx).selected_day(cx);
        if !errors.iter().any(|(field, _)| *field == "period-pay-date")
            && dated.is_some_and(|date| month.first_day().is_some_and(|first| date < first))
        {
            errors.push((
                "period-pay-date",
                "计划发放日期不能在这个月之前".to_string(),
            ));
        }
        let Some(tax_period) = tax_period else {
            return Err(errors);
        };
        if !errors.is_empty() {
            return Err(errors);
        }
        Ok((month, pay_date, TaxPeriod(tax_period)))
    }

    /// 把读出来的问题写回表单，光标送到第一个出错的字段上。
    pub fn set_errors(
        &mut self,
        errors: FieldProblems,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.errors = errors;
        self.problem = None;
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 服务层拒绝时的话，写在表单最下面。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.errors.clear();
        self.problem = Some(problem);
        cx.notify();
    }

    /// 光标送到第一个出错的字段上（保存失败后光标正好停在那里，输入框要保持红框）。
    fn focus_first_problem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.errors.first().map(|(field, _)| *field) else {
            return;
        };
        let state: &Entity<InputState> = match field {
            "period-month" => self.month.read(cx).input(),
            "period-pay-date" => self.pay_date.read(cx).input(),
            "period-tax-period" => self.tax_period.read(cx).input(),
            _ => return,
        };
        let state = state.clone();
        state.update(cx, |input, cx| input.focus(window, cx));
    }

    fn clear_problems(&mut self, cx: &mut Context<Self>) {
        if !self.errors.is_empty() || self.problem.is_some() {
            self.errors.clear();
            self.problem = None;
            cx.notify();
        }
    }

    /// 某几个字段的出错说明（画在字段下面用）。
    fn error(&self, fields: &[&'static str]) -> Option<String> {
        self.errors
            .iter()
            .find(|(field, _)| fields.contains(field))
            .map(|(_, problem)| problem.clone())
    }

    // --- 界面测试读、填 ---

    /// 工资月份栏里的文字。
    pub fn month_text(&self, cx: &App) -> String {
        text_of(self.month.read(cx).input(), cx)
    }

    /// 计划发放日期栏里的文字。
    pub fn pay_date_text(&self, cx: &App) -> String {
        text_of(self.pay_date.read(cx).input(), cx)
    }

    /// 税款所属期栏里的文字。
    pub fn tax_period_text(&self, cx: &App) -> String {
        text_of(self.tax_period.read(cx).input(), cx)
    }

    /// 工资月份能不能改（库里一个月份都没有时才能）。
    pub fn month_editable(&self) -> bool {
        self.month_editable
    }

    /// 服务层预填的那个月份。
    pub fn default_month(&self) -> PayMonth {
        self.defaults.month
    }

    /// 此刻写在表单最下面的问题（界面测试用）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 改计划发放日期栏里的文字（界面测试用）。程序填值既不发输入框的事件、栏的实体也不通知，
    /// 所以这里替界面把“日期改了之后”的事走一遍：清掉上一次的提示、带出税款所属期，和从日历里选中的结果一样。
    pub fn set_pay_date(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.pay_date.read(cx).input().clone();
        state.update(cx, |input, cx| input.set_value(text, window, cx));
        self.pay_date_edited(window, cx);
    }

    /// 改税款所属期栏里的文字（界面测试用）。同样替界面走一遍：从这以后它不再跟着计划发放日期变。
    pub fn set_tax_period(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.tax_period.read(cx).input().clone();
        state.update(cx, |input, cx| input.set_value(text, window, cx));
        self.tax_period_edited(cx);
    }

    /// 改工资月份栏里的文字（界面测试用）。
    pub fn set_month(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.month.read(cx).input().clone();
        state.update(cx, |input, cx| input.set_value(text, window, cx));
        self.clear_problems(cx);
    }
}

impl Render for PeriodForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let month_error = self.error(&["period-month"]);
        // 本地的变量别叫 month_field：会和 support::month_field 那个函数重名
        let month: gpui_kit::component::form::Field = if self.month_editable {
            month_field(
                "period-month",
                "工资月份",
                &self.month,
                true,
                month_error.as_deref(),
                cx,
            )
        } else {
            support::locked_text_field(
                "period-month",
                "工资月份",
                self.month.read(cx).input(),
                "下一个月份由系统按最后一个月份推出来，只能接在它后面。",
            )
        };
        let form = Form::new()
            .columns(2)
            .child(month)
            .child(date_field(
                "period-pay-date",
                "计划发放日期",
                &self.pay_date,
                true,
                self.error(&["period-pay-date"]).as_deref(),
                cx,
            ))
            .child(month_field(
                "period-tax-period",
                "税款所属期",
                &self.tax_period,
                true,
                self.error(&["period-tax-period"]).as_deref(),
                cx,
            ));
        let note = match self.last_month {
            Some(last) => format!(
                "同一个月份只能建一次，也只能接在最后一个月份（{}）之后。名单按员工档案自动取；之后填手工项、点「计算」。计划发放日期填在这个月之前是不行的。",
                last.display()
            ),
            None => "同一个月份只能建一次。名单按员工档案自动取；之后填手工项、点「计算」。计划发放日期填在这个月之前是不行的。"
                .to_string(),
        };
        let problem = form_problem("period-problem", self.problem.as_deref(), cx);
        div()
            .id("period-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            .child(form)
            .child(
                div()
                    .id("period-note")
                    .test_support()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(note),
            )
            .children(problem)
    }
}

// ===========================================================================
// 本月不计发的原因（界面分册 5.2）
// ===========================================================================

/// "本月不计发"的原因的对话框内容：在表格"本月计发"一列把开关关掉时弹出。
pub struct OffForm {
    month: PayMonth,
    employee: EmployeeId,
    name: String,
    reason: Pick,
    note: Entity<TextareaState>,
    /// 没选原因时的提示。
    reason_problem: Option<String>,
    /// 服务层拒绝时的话。
    problem: Option<String>,
}

impl OffForm {
    /// `reasons` 是字典「不计发原因」里启用的取值（编码、名称）。
    pub fn new(
        month: PayMonth,
        employee: EmployeeId,
        name: String,
        reasons: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 必填的下拉停在"请选择"上
        let reason = Pick::new(&reasons, None, window, cx).must_choose(window, cx);
        cx.subscribe_in(
            reason.entity(),
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.clear_problems(cx),
        )
        .detach();
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("可以留空；社保的个人部分这个月从哪里收，记在这里")
        });
        cx.subscribe_in(&note, window, |this, _, event: &InputEvent, _, cx| {
            if content_changed(event) {
                this.clear_problems(cx)
            }
        })
        .detach();
        Self {
            month,
            employee,
            name,
            reason,
            note,
            reason_problem: None,
            problem: None,
        }
    }

    /// 选中的原因编码；还停在"请选择"上是 `None`。
    pub fn reason(&self, cx: &App) -> Option<String> {
        self.reason.value(cx)
    }

    /// 它的下拉（界面测试按编码选一项用）。
    pub fn pick(&self) -> &Pick {
        &self.reason
    }

    /// 这个人的姓名。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 哪个月、谁。
    pub fn target(&self) -> (PayMonth, EmployeeId) {
        (self.month, self.employee)
    }

    /// 补充说明，去掉首尾空白。
    pub fn note(&self, cx: &App) -> String {
        self.note.read(cx).value().trim().to_string()
    }

    /// 没选原因时就地提示，光标送到下拉上。
    pub fn set_reason_problem(
        &mut self,
        problem: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reason_problem = Some(problem.to_string());
        self.problem = None;
        self.reason.focus(window, cx);
        cx.notify();
    }

    /// 服务层拒绝时的话，写在表单最下面。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.reason_problem = None;
        self.problem = Some(problem);
        cx.notify();
    }

    fn clear_problems(&mut self, cx: &mut Context<Self>) {
        if self.reason_problem.is_some() || self.problem.is_some() {
            self.reason_problem = None;
            self.problem = None;
            cx.notify();
        }
    }

    /// 改补充说明（界面测试用）。程序填值不发事件，所以上一次的提示由这里清。
    pub fn set_note(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.note
            .update(cx, |note, cx| note.set_value(text, window, cx));
        self.clear_problems(cx);
    }

    /// 此刻"没选原因"的提示（界面测试用）。
    pub fn reason_problem(&self) -> Option<&str> {
        self.reason_problem.as_deref()
    }
}

impl Render for OffForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = Form::new()
            .columns(1)
            .child(pick_field(
                "off-reason",
                "不计发的原因",
                &self.reason,
                true,
                false,
                self.reason_problem.as_deref(),
            ))
            .child(
                field()
                    .label("补充说明")
                    .child(Textarea::new(&self.note).h(px(76.))),
            );
        let problem = form_problem("off-problem", self.problem.as_deref(), cx);
        div()
            .id("off-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            .child(widgets::warning_line(
                "off-warning",
                &format!(
                    "关掉后，{}本月不计算、不导出，档案里的状态不变；可以随时打开恢复计发。",
                    self.name
                ),
                cx,
            ))
            .child(
                div()
                    .text_sm()
                    .child("社保的个人部分这个月从哪里收，请另外记在补充说明里。"),
            )
            .child(div().text_sm().child("这次操作（含原因）会记进操作日志。"))
            .child(form)
            .children(problem)
    }
}

// ===========================================================================
// 名单与核对（界面分册 2.1.6）
// ===========================================================================

/// "手工加入的人"小表的高度：两三行加表头，再多在表里滚。
const MANUAL_TABLE_HEIGHT: gpui_kit::Pixels = px(150.);

/// 差异表的列：工号、姓名、档案状态、哪一类、原因。
///
/// 五列的基准宽度合计 792px，不超过对话框（定宽 860）里表格的宽度：列宽只在表格更宽时按比例加宽，更窄时
/// 保持基准宽度、由表格横向滚动——原来"原因"是 380px，合计 832px，表格底部因此多出一条横向滚动条。
fn diff_columns() -> Vec<GridColumn> {
    vec![
        GridColumn::new("employee_no", "工号", 92.),
        GridColumn::new("name", "姓名", 80.),
        GridColumn::new("status", "档案状态", 110.),
        GridColumn::new("kind", "哪一类", 170.),
        GridColumn::new("explanation", "原因", 340.),
    ]
}

/// "手工加入的人"小表的列。
fn manual_columns() -> Vec<GridColumn> {
    vec![
        GridColumn::new("employee_no", "工号", 92.),
        GridColumn::new("name", "姓名", 80.),
        GridColumn::new("department", "部门", 160.),
        GridColumn::new("included", "本月计发", 220.),
    ]
}

/// "名单与核对"对话框的内容：名单和在职名册的差异、重新取名单的结果、手工加入的人（可以从这里移出）。
pub struct MembersForm {
    page: WeakEntity<PayrollPage>,
    month: PayMonth,
    /// 这个月还能不能改名单（编辑中才可以）。
    editable: bool,
    diff: Option<MemberDiff>,
    diff_table: Entity<TableState<GridTable>>,
    manual: Vec<PayLineView>,
    manual_table: Entity<TableState<GridTable>>,
    /// "手工加入的人"小表里选中的行。
    selected: Option<usize>,
    refresh: Option<MemberRefresh>,
    /// 不属于某个按钮的问题（重新取名单被拒……）。
    problem: Option<String>,
    /// 移出名单被拒时的话，写在"移出名单"按钮下面。
    remove_problem: Option<String>,
}

impl MembersForm {
    pub fn new(
        page: WeakEntity<PayrollPage>,
        month: PayMonth,
        editable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let diff_table = grid::new_table(diff_columns(), true, window, cx);
        let manual_table = grid::new_table(manual_columns(), true, window, cx);
        cx.subscribe_in(
            &manual_table,
            window,
            |this, _, event: &TableEvent, _, cx| this.on_table_event(event, cx),
        )
        .detach();
        Self {
            page,
            month,
            editable,
            diff: None,
            diff_table,
            manual: Vec::new(),
            manual_table,
            selected: None,
            refresh: None,
            problem: None,
            remove_problem: None,
        }
    }

    /// 哪个月的名单。
    pub fn month(&self) -> PayMonth {
        self.month
    }

    /// 换一份差异（取不到时给 `None`）。
    pub fn set_diff(&mut self, diff: Option<MemberDiff>, cx: &mut Context<Self>) {
        self.diff = diff.clone();
        let rows = diff.as_ref().map(diff_rows).unwrap_or_default();
        grid::show_rows(&self.diff_table, rows, cx);
        cx.notify();
    }

    /// 换"手工加入的人"（名单里 `joined_by` 是手工加入的行）。
    pub fn set_manual(&mut self, lines: Vec<PayLineView>, cx: &mut Context<Self>) {
        self.manual = lines;
        // 选中的那一行不在了（移出之后）：清掉选择，"移出名单"按钮跟着变灰
        if self.selected.is_some_and(|ix| ix >= self.manual.len()) {
            self.selected = None;
        }
        let rows: Vec<Vec<GridCell>> = self
            .manual
            .iter()
            .map(|line| {
                let included = if line.included {
                    "计发".to_string()
                } else if line.off_reason.is_empty() {
                    "不计发".to_string()
                } else {
                    format!("不计发：{}", line.off_reason)
                };
                vec![
                    GridCell::text(line.employee_no.clone()),
                    GridCell::text(line.name.clone()),
                    GridCell::text(line.department.clone()),
                    GridCell::text(included),
                ]
            })
            .collect();
        grid::show_rows(&self.manual_table, rows, cx);
        cx.notify();
    }

    /// 重新取名单之后的结果。
    pub fn set_refresh(&mut self, refresh: MemberRefresh, cx: &mut Context<Self>) {
        self.refresh = Some(refresh);
        self.problem = None;
        cx.notify();
    }

    /// 不属于某个按钮的问题。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// 移出名单被拒时的话（例如原因空着）。
    pub fn set_remove_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.remove_problem = Some(problem);
        cx.notify();
    }

    /// "手工加入的人"小表里选中的那个人；没选是 `None`。
    pub fn selected(&self) -> Option<&PayLineView> {
        self.selected.and_then(|ix| self.manual.get(ix))
    }

    /// 手工加入的人：（工号、姓名）。
    pub fn manual(&self) -> Vec<(String, String)> {
        self.manual
            .iter()
            .map(|line| (line.employee_no.clone(), line.name.clone()))
            .collect()
    }

    /// 选中"手工加入的人"小表里的第 `ix` 行（界面测试用）。
    pub fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.manual.get(ix).is_none() {
            return;
        }
        // 表格原来选的不是这一行才回写：回写会让表格再回报一次选中，回报只记下、不再回写，
        // 否则两个实体一来一回通知个不停
        if self.selected != Some(ix) {
            self.manual_table
                .update(cx, |table, cx| table.set_selected_row(ix, cx));
        }
        self.follow_selection(ix, cx);
    }

    /// 跟着表格的选中走：记下选中的行、清掉上一次移出被拒的话。
    fn follow_selection(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = Some(ix);
        self.remove_problem = None;
        cx.notify();
    }

    /// 差异的汇总一句。
    pub fn diff_summary(&self) -> String {
        self.diff.as_ref().map_or_else(
            || "名单的差异还取不到。".to_string(),
            |diff| {
                format!(
                    "名册里有、没计发：{} 人 · 计发了、不在名册里：{} 人 · 对不上：{} 人",
                    diff.in_roster_not_paid.len(),
                    diff.paid_not_in_roster.len(),
                    diff.unexplained.len()
                )
            },
        )
    }

    /// 重新取名单的结果，逐项（标签、内容）；还没取过是空的。
    pub fn refresh_lines(&self) -> Vec<(String, String)> {
        self.refresh.as_ref().map(refresh_lines).unwrap_or_default()
    }

    fn on_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        if let TableEvent::SelectRow(row_ix) = event {
            // 只跟着记下，不回写表格：回写会再发一次这个事件，一来一回停不下来
            self.follow_selection(*row_ix, cx);
        }
    }
}

/// 差异表的三组行，按顺序排进同一张表，用"哪一类"一列的标签区分；对不上的整行原因用红色。
fn diff_rows(diff: &MemberDiff) -> Vec<Vec<GridCell>> {
    fn push(
        rows: &mut Vec<Vec<GridCell>>,
        list: &[DiffRow],
        kind: TagKind,
        label: &str,
        problem: bool,
    ) {
        for row in list {
            let explanation = if problem {
                GridCell::Problem(row.explanation.clone())
            } else {
                GridCell::text(row.explanation.clone())
            };
            rows.push(vec![
                GridCell::text(row.employee_no.clone()),
                GridCell::text(row.name.clone()),
                GridCell::text(row.status.clone()),
                GridCell::Tag(kind, label.to_string()),
                explanation,
            ]);
        }
    }
    let mut rows = Vec::new();
    push(
        &mut rows,
        &diff.in_roster_not_paid,
        TagKind::Neutral,
        "名册里有、没计发",
        false,
    );
    push(
        &mut rows,
        &diff.paid_not_in_roster,
        TagKind::Neutral,
        "计发了、不在名册里",
        false,
    );
    push(
        &mut rows,
        &diff.unexplained,
        TagKind::Danger,
        "对不上",
        true,
    );
    rows
}

/// 重新取名单的结果逐项（标签、内容）；带名字的三项最多列 5 个名字，多的写"等 N 人"。
fn refresh_lines(report: &MemberRefresh) -> Vec<(String, String)> {
    let unchanged = report.added.is_empty()
        && report.removed.is_empty()
        && report.reactivated.is_empty()
        && report.kept_off == 0
        && report.deactivated == 0;
    if unchanged {
        return vec![("重新取名单".to_string(), "名单没有变化。".to_string())];
    }
    vec![
        ("新增".to_string(), named(&report.added)),
        ("移出".to_string(), named(&report.removed)),
        ("重新进入".to_string(), named(&report.reactivated)),
        (
            "保留的已关掉的计发开关".to_string(),
            format!("{} 个", report.kept_off),
        ),
        (
            "名单口径或部门跟着变".to_string(),
            format!("{} 行", report.deactivated),
        ),
    ]
}

/// "N 人：某一、某二……"；超过 5 个只列 5 个再写"等 N 人"。
fn named(people: &[MemberLabel]) -> String {
    if people.is_empty() {
        return "0 人".to_string();
    }
    let mut names: Vec<String> = people.iter().take(5).map(|who| who.name.clone()).collect();
    if people.len() > 5 {
        names.push(format!("等 {} 人", people.len()));
    }
    format!("{} 人：{}", people.len(), names.join("、"))
}

impl Render for MembersForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let me = cx.entity();
        // 重新取名单点了直接做、不弹确认：它随时可以再取，不算不可逆
        let refresh = standard_button("members-refresh")
            .secondary()
            .label("重新取名单")
            .disabled(!self.editable)
            .on_click(to_page(&self.page, PayrollPage::refresh_members));
        let add = standard_button("members-add")
            .label("加入人员…")
            .disabled(!self.editable)
            .on_click(to_page(&self.page, PayrollPage::open_add_member));
        let remove = metrics::quiet_danger_button("members-remove", cx)
            .label("移出名单…")
            .disabled(!self.editable || self.selected.is_none())
            .on_click(to_page(&self.page, PayrollPage::ask_remove_member));
        let remove_problem =
            form_problem("members-remove-problem", self.remove_problem.as_deref(), cx);
        let problem = form_problem("members-problem", self.problem.as_deref(), cx);
        let refresh_block = self.refresh.as_ref().map(|report| {
            let items: Vec<DescriptionItem> = refresh_lines(report)
                .into_iter()
                .map(|(label, value)| DescriptionItem::new(label).value(value))
                .collect();
            div()
                .id("members-refresh-result")
                .test_support()
                .flex_shrink_0()
                .child(
                    DescriptionList::horizontal()
                        .columns(2)
                        .label_width(px(208.))
                        .bordered(false)
                        .children(items),
                )
                .into_any_element()
        });
        let manual_block: AnyElement = if self.manual.is_empty() {
            div()
                .id("members-manual")
                .test_support()
                .flex_shrink_0()
                .text_sm()
                .text_color(muted)
                .child("这个月没有手工加入的人。")
                .into_any_element()
        } else {
            div()
                .id("members-manual")
                .test_support()
                .flex_shrink_0()
                .h(MANUAL_TABLE_HEIGHT)
                .child(grid::host(&self.manual_table, &me))
                .into_any_element()
        };
        div()
            .id("members-form")
            .test_support()
            .size_full()
            .v_flex()
            .gap_2()
            .p_4()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().font_semibold().child("名单与核对"))
                    .child(div().flex_1())
                    .child(refresh)
                    .child(add)
                    .child(remove),
            )
            .children(remove_problem)
            .children(problem)
            .child(div().text_xs().text_color(muted).child(
                "这个月的名单在新建时取自员工档案。档案有变动（新入职、离职、办内退）要点「重新取名单」，已关掉的计发开关会保留；已封账的月份不能重取。手工加入的人重新取名单也不会被移出；要停发可以关掉他的计发开关，或者选中他点「移出名单」（要填原因）。",
            ))
            .child(
                div()
                    .id("members-diff-summary")
                    .test_support()
                    .text_sm()
                    .child(self.diff_summary()),
            )
            // 差异表拿剩下的高度；表格外面不再套别的容器，它才有高度
            .child(
                div()
                    .id("members-diff")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(grid::host(&self.diff_table, &me)),
            )
            .children(refresh_block)
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(format!("手工加入的人（{}）", self.manual.len())),
            )
            .child(manual_block)
    }
}

/// 打开"名单与核对"的对话框：自己拼（底部只要"关闭"，不用 `form_dialog`），内容区定高，里面的两张表才有高度。
/// 它上面还要叠"加入人员"和"移出名单"的确认框，那两层才用 `form_dialog`。
pub(super) fn open_members_dialog(
    form: &Entity<MembersForm>,
    page: &WeakEntity<PayrollPage>,
    window: &mut Window,
    cx: &mut App,
) {
    let body = form.clone();
    let page = page.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let height = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
        dialog
            .title("名单与核对")
            .w(px(860.))
            .child(
                div()
                    .id("members-body")
                    .test_support()
                    .h(height)
                    .child(body.clone()),
            )
            .footer(
                DialogFooter::new().child(
                    standard_button("dialog-close")
                        .label("关闭")
                        .on_click(to_page(&page, PayrollPage::close_members)),
                ),
            )
    });
}

// ===========================================================================
// 加入人员（嵌套在"名单与核对"上面，界面分册 2.1.6）
// ===========================================================================

/// "加入人员"的对话框内容：一个可搜索的下拉，选项是档案里不在本月名单里的人。
pub struct AddMemberForm {
    page: WeakEntity<PayrollPage>,
    month: PayMonth,
    people: Entity<SelectState<SearchableNames>>,
    /// 下拉各项对应的员工编号，顺序与下拉一致。
    ids: Vec<EmployeeId>,
    /// 服务层拒绝时的话，显示在下拉框下面。
    problem: Option<String>,
    /// 这个人按状态不进工资表、又没有薪酬标准：下面多一个"去薪酬标准"的按钮。
    needs_standard: bool,
}

impl AddMemberForm {
    /// `candidates` 是档案里不在本月名单里的人。
    pub fn new(
        page: WeakEntity<PayrollPage>,
        month: PayMonth,
        candidates: &[EmployeeRow],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let names: Vec<String> = candidates
            .iter()
            .map(|row| format!("{}（{}）· {}", row.name, row.employee_no, row.status))
            .collect();
        let people = cx.new(|cx| searchable_select(names, None, window, cx));
        cx.subscribe_in(
            &people,
            window,
            |this, _, _: &SelectEvent<SearchableNames>, _, cx| this.clear_problem(cx),
        )
        .detach();
        Self {
            page,
            month,
            people,
            ids: candidates.iter().map(|row| row.id).collect(),
            problem: None,
            needs_standard: false,
        }
    }

    /// 哪个月的名单。
    pub fn month(&self) -> PayMonth {
        self.month
    }

    /// 下拉里选中的人；没选是 `None`。
    pub fn selected(&self, cx: &App) -> Option<EmployeeId> {
        let ix = self.people.read(cx).selected_index(cx)?.row;
        self.ids.get(ix).copied()
    }

    /// 选中某个人（界面测试用）；不在选项里时什么都不动。程序改选中项不发下拉的事件，
    /// 所以上一次的提示由这里清（界面上是人从下拉里选，事件会清）。
    pub fn select(&mut self, employee: EmployeeId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.ids.iter().position(|found| *found == employee) {
            self.people.update(cx, |people, cx| {
                people.set_selected_index(Some(IndexPath::new(ix)), window, cx)
            });
            self.clear_problem(cx);
        }
    }

    /// 此刻服务层拒绝的那句话（界面测试用）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 服务层拒绝时的话；`needs_standard` 为真时多一个"去薪酬标准"的按钮。
    pub fn set_problem(&mut self, problem: String, needs_standard: bool, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        self.needs_standard = needs_standard;
        cx.notify();
    }

    fn clear_problem(&mut self, cx: &mut Context<Self>) {
        if self.problem.is_some() {
            self.problem = None;
            self.needs_standard = false;
            cx.notify();
        }
    }
}

impl Render for AddMemberForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page.clone();
        div()
            .id("members-add-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            .child(
                Form::new().columns(1).child(
                    field()
                        .label("人员")
                        .required(true)
                        .child(
                            Select::new(&self.people)
                                .id("members-add-person")
                                .placeholder("输入姓名或工号查找")
                                .w_full()
                                .h(CONTROL_HEIGHT),
                        )
                        .when_some(self.problem.clone(), |this, problem| {
                            // 画的时候才取主题色（字段构造函数手里没有 cx）
                            this.description_fn(move |_, cx| {
                                widgets::problem_line(
                                    problem_id("members-add-person"),
                                    &problem,
                                    cx,
                                )
                            })
                        }),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("手工加入的人记进操作日志；以后重新取名单也不会把他移出。"),
            )
            .when(self.needs_standard, |body| {
                body.child(
                    div().h_flex().child(
                        standard_button("members-add-go-standards")
                            .label("去薪酬标准")
                            .on_click(to_page(&page, PayrollPage::leave_for_salary_standards)),
                    ),
                )
            })
    }
}

// ===========================================================================
// 选择列（界面分册 2.1.5）
// ===========================================================================

/// 列清单最多这么高，再多就在对话框里滚动。
const LIST_HEIGHT: gpui_kit::Pixels = px(420.);
/// 列清单一行放几个格子。
const LIST_COLUMNS: u16 = 3;

/// 显示哪些列、先后如何记在界面设置的哪一条里（JSON 文本：项目编码的清单）。随备份保存，不记操作日志。
pub(super) const COLUMNS_SETTING: &str = "ui.payroll.columns";

/// 选择列的对话框内容：全部的列排成三列的格子，勾上的显示；每项旁边的箭头调整先后。
///
/// 只是一份临时的顺序和勾选；点对话框的确认按钮才由页面存进界面设置。和一期名册页的选列对话框是一个做法，
/// 那个是 `roster` 模块私有的、按名册的列定型，所以这里照着另写一个。
pub struct PayColumnsForm {
    /// 全部的列（固定四列在前），下标是这一项在 `order`、`visible` 里的编号。
    columns: Vec<ColumnChoice>,
    /// 各行显示的是哪一列，按现在的先后。
    order: Vec<usize>,
    /// 各列是否显示，下标同 `columns`。
    visible: Vec<bool>,
}

impl PayColumnsForm {
    /// `shown` 是存下来的清单（勾上的列的键，按先后）；没存过时给 `None`，全部显示。
    pub(super) fn new(columns: Vec<ColumnChoice>, shown: Option<&[String]>) -> Self {
        let mut visible = vec![false; columns.len()];
        // 固定列排在最前：表格里它们必须在最前（组件库的要求），清单里也照这个顺序
        let mut order: Vec<usize> = (0..columns.len()).filter(|ix| columns[*ix].fixed).collect();
        if let Some(shown) = shown {
            for key in shown {
                if let Some(ix) = columns.iter().position(|column| &column.key == key)
                    && !order.contains(&ix)
                {
                    visible[ix] = true;
                    order.push(ix);
                }
            }
        }
        for ix in 0..columns.len() {
            // 没存过清单时全部显示；固定列不管清单里有没有总是显示
            visible[ix] |= shown.is_none() || columns[ix].fixed;
            // 清单里没有的（没勾上的、后来新加的项目）排在后面，方便再把它们勾回来
            if !order.contains(&ix) {
                order.push(ix);
            }
        }
        Self {
            columns,
            order,
            visible,
        }
    }

    /// 勾上的列的键，按先后（保存和界面测试用）；固定列也在里面。
    pub fn shown_keys(&self) -> Vec<String> {
        self.order
            .iter()
            .filter(|ix| self.visible[**ix])
            .map(|ix| self.columns[*ix].key.clone())
            .collect()
    }

    /// 勾上或取消勾选一列；固定列不能取消。
    pub fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.toggle_key(key) {
            cx.notify();
        }
    }

    /// [`Self::toggle`] 里改状态的那一半：改动了才返回真（单元测试不开窗口就能调）。
    fn toggle_key(&mut self, key: &str) -> bool {
        let Some(ix) = self.index(key).filter(|ix| !self.columns[*ix].fixed) else {
            return false;
        };
        self.visible[ix] = !self.visible[ix];
        true
    }

    /// 把一列往前或往后挪一位（界面测试用）；固定列不挪，已经在边上时什么都不动。
    pub fn move_column(&mut self, key: &str, earlier: bool, cx: &mut Context<Self>) {
        if self.move_column_key(key, earlier) {
            cx.notify();
        }
    }

    /// [`Self::move_column`] 里改状态的那一半；挪动了才返回真。
    fn move_column_key(&mut self, key: &str, earlier: bool) -> bool {
        let Some(ix) = self.index(key).filter(|ix| !self.columns[*ix].fixed) else {
            return false;
        };
        let Some(position) = self.order.iter().position(|found| *found == ix) else {
            return false;
        };
        let target = if earlier {
            position.checked_sub(1)
        } else {
            Some(position + 1).filter(|target| *target < self.order.len())
        };
        // 固定列必须排在最前：要挪过去的位置上是固定列就不挪
        match target {
            Some(target) if !self.columns[self.order[target]].fixed && target != position => {
                self.order.swap(position, target);
                true
            }
            _ => false,
        }
    }

    /// 全部勾上（先后不变）。
    pub fn show_all(&mut self, cx: &mut Context<Self>) {
        if self.show_all_keys() {
            cx.notify();
        }
    }

    /// [`Self::show_all`] 里改状态的那一半；有变化才返回真。
    fn show_all_keys(&mut self) -> bool {
        let changed = self.visible.iter().any(|shown| !*shown);
        self.visible.iter_mut().for_each(|shown| *shown = true);
        changed
    }

    /// 固定列以外的全部取消勾选（先后不变）。
    pub fn hide_all(&mut self, cx: &mut Context<Self>) {
        if self.hide_all_keys() {
            cx.notify();
        }
    }

    /// [`Self::hide_all`] 里改状态的那一半；有变化才返回真。
    fn hide_all_keys(&mut self) -> bool {
        let mut changed = false;
        for (ix, shown) in self.visible.iter_mut().enumerate() {
            if !self.columns[ix].fixed {
                changed |= *shown;
                *shown = false;
            }
        }
        changed
    }

    fn index(&self, key: &str) -> Option<usize> {
        self.columns.iter().position(|column| column.key == key)
    }
}

/// 把列的清单写成 JSON：`["annual_salary","fixed_wage"]`。
///
/// 项目编码只由小写字母、数字、下划线组成（预置的编码，使用者新增的是 `custom_001`），用不到转义；
/// 真遇到引号或反斜杠就把这一项丢掉，免得写出读不回来的文本。
pub(super) fn encode_column_keys(keys: &[String]) -> String {
    let mut text = String::from("[");
    for key in keys.iter().filter(|key| !key.contains(['"', '\\'])) {
        if text.len() > 1 {
            text.push(',');
        }
        text.push('"');
        text.push_str(key);
        text.push('"');
    }
    text.push(']');
    text
}

/// 从界面设置里读出列的清单。没存过是 `None`（按全部显示）；存的不是这种样子（认不出来）时也是 `None`，
/// 不去猜。`[]` 是"固定列以外一个都不显示"。
pub(super) fn decode_column_keys(text: Option<&str>) -> Option<Vec<String>> {
    let text = text?.trim();
    let body = text.strip_prefix('[')?.strip_suffix(']')?.trim();
    if body.is_empty() {
        return Some(Vec::new());
    }
    let mut keys = Vec::new();
    let mut rest = body;
    loop {
        let quoted = rest.strip_prefix('"')?;
        let end = quoted.find('"')?;
        keys.push(quoted[..end].to_string());
        rest = quoted[end + 1..].trim_start();
        match rest.strip_prefix(',') {
            Some(tail) => rest = tail.trim_start(),
            None => break,
        }
    }
    // 引号后面直接找下一个引号：带反斜杠转义的读不准，当成认不出来
    (rest.is_empty() && !keys.iter().any(|key| key.contains('\\'))).then_some(keys)
}

impl Render for PayColumnsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let total = self.order.len();
        let first_movable = self
            .order
            .iter()
            .position(|ix| !self.columns[*ix].fixed)
            .unwrap_or(0);
        let cells: Vec<AnyElement> = self
            .order
            .iter()
            .enumerate()
            .map(|(position, ix)| {
                let column = &self.columns[*ix];
                let key = column.key.clone();
                let fixed = column.fixed;
                // 格子只有一百多像素宽，很长的列名放不下：超出部分用省略号，鼠标停上去看全称
                let label: SharedString = column.title.clone().into();
                let checkbox = if fixed {
                    Checkbox::new(format!("column-visible-{key}"))
                        .label(label.clone())
                        .tooltip("固定列总是显示")
                        .checked(true)
                        .disabled(true)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .into_any_element()
                } else {
                    // 各个闭包各拿一份键：闭包按值捕获，共用一份会被第一个搬走
                    let toggle_key = key.clone();
                    Checkbox::new(format!("column-visible-{key}"))
                        .label(label.clone())
                        .tooltip(label.clone())
                        .checked(self.visible[*ix])
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle_key, cx)))
                        .into_any_element()
                };
                let (up_key, down_key) = (key.clone(), key.clone());
                div()
                    .id(format!("column-row-{key}"))
                    .test_support()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .py_1()
                    .child(checkbox)
                    // 先后就是从左到右、从上到下的次序：箭头是把这一列往前、往后挪一位
                    .child(
                        inline_button(format!("column-up-{key}"))
                            .icon(Icon::new(IconName::ChevronLeft).xsmall())
                            .w(INLINE_CONTROL_HEIGHT)
                            .accessibility_label("往前挪一位")
                            .tooltip("往前挪一位")
                            .disabled(fixed || position <= first_movable)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_column(&up_key, true, cx)
                            })),
                    )
                    .child(
                        inline_button(format!("column-down-{key}"))
                            .icon(Icon::new(IconName::ChevronRight).xsmall())
                            .w(INLINE_CONTROL_HEIGHT)
                            .accessibility_label("往后挪一位")
                            .tooltip("往后挪一位")
                            .disabled(fixed || position + 1 == total)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_column(&down_key, false, cx)
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let shown = self.shown_keys().len();
        div()
            .id("columns-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(format!(
                        "共 {} 列，已勾上 {shown} 列。",
                        self.columns.len()
                    ))
                    .child(div().flex_1())
                    .child(
                        standard_button("columns-show-all")
                            .label("全选")
                            .disabled(shown == self.columns.len())
                            .on_click(cx.listener(|this, _, _, cx| this.show_all(cx))),
                    )
                    .child(
                        standard_button("columns-hide-all")
                            .label("全不选")
                            .disabled(shown == FIXED_KEYS.len())
                            .on_click(cx.listener(|this, _, _, cx| this.hide_all(cx))),
                    ),
            )
            .child(
                div().id("columns-list").test_support().child(
                    // 三列的格子，从左到右、从上到下就是列的先后；一行一列的话二十多项要滚很久
                    div()
                        .grid()
                        .grid_cols(LIST_COLUMNS)
                        .gap_x_3()
                        .max_h(LIST_HEIGHT)
                        .children(cells)
                        // 带滚动条的滚动容器（普通 overflow_y_scroll 不画滚动条）
                        .overflow_y_scrollbar(),
                ),
            )
            .child(div().text_xs().text_color(muted).child(
                "勾上的显示在工资表里；用每项旁边的箭头调整先后。工号、姓名、部门名称、本月计发四列总是显示、排在最前。拖动表头之间的边界可以调列宽。",
            ))
    }
}

// ===========================================================================
// 导出工资表（界面分册 5.11）
// ===========================================================================

/// 导出工资表的对话框内容：这次导出什么、身份证号按不按完整值，和两个按钮。
///
/// 一期的 `support::confirm` 放不下勾选框，所以自己拼：没有页脚，"取消"和"选择保存位置"都在内容里
/// （按钮在右下，规范"保存在右下"）。调服务层、弹"另存为"都在页面上。
pub struct ExportForm {
    page: WeakEntity<PayrollPage>,
    /// 这次导出什么，一条一行（[`export_lines`]）。
    lines: Vec<ExportLine>,
    /// 导出身份证号的完整值。
    reveal: bool,
    /// 取不到建议文件名时的话（月份已经作废、还没有算过……），写在按钮上面。
    problem: Option<String>,
}

impl ExportForm {
    /// `lines` 是这次导出什么（[`export_lines`]）。
    pub(super) fn new(page: WeakEntity<PayrollPage>, lines: Vec<ExportLine>) -> Self {
        Self {
            page,
            lines,
            reveal: false,
            problem: None,
        }
    }

    /// 要不要导出身份证号的完整值。
    pub fn reveal(&self) -> bool {
        self.reveal
    }

    /// 此刻的问题说明（界面测试用）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 取不到建议文件名时的话。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// 改勾选框（界面测试用）。
    pub fn set_reveal(&mut self, reveal: bool, cx: &mut Context<Self>) {
        self.reveal = reveal;
        self.problem = None;
        cx.notify();
    }
}

impl Render for ExportForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut list = div().v_flex().gap_2();
        // 橙色提醒第一条的编号是 export-warning，再多的加序号
        let mut warning_ix = 0usize;
        for line in &self.lines {
            let row: AnyElement = match line {
                ExportLine::Plain(text) => div()
                    .text_sm()
                    .min_w_0()
                    .child(text.clone())
                    .into_any_element(),
                ExportLine::Warning(text) => {
                    warning_ix += 1;
                    let id = if warning_ix == 1 {
                        ElementId::from("export-warning")
                    } else {
                        ElementId::from(format!("export-warning-{warning_ix}"))
                    };
                    // `hint_line` 放进闭包里会报错（AGENTS.md 第 10 节），这里直接调
                    widgets::hint_line(id, text, cx).into_any_element()
                }
            };
            list = list.child(row);
        }
        // 勾了完整值：按钮换成实心红，多一句要紧的话
        let choose = standard_button("export-choose")
            .label("选择保存位置")
            .map(|button| {
                if self.reveal {
                    button.danger()
                } else {
                    button.primary()
                }
            })
            .on_click(to_page(&self.page, PayrollPage::choose_export_path));
        let warning = match self.reveal {
            true => Some(
                div()
                    .id("export-reveal-warning")
                    .test_support()
                    .child(widgets::warning_line(
                        "export-reveal-line",
                        "文件里有敏感信息，请妥善保管；这次导出会记进操作日志（含“导出完整值”）。",
                        cx,
                    ))
                    .into_any_element(),
            ),
            false => None,
        };
        let problem = form_problem("export-problem", self.problem.as_deref(), cx);
        div()
            .id("export-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            .child(list)
            .child(
                Checkbox::new("export-reveal")
                    .label("导出身份证号的完整值")
                    .checked(self.reveal)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.reveal = *checked;
                        this.problem = None;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("选好位置后在后台写文件，写完弹一条通知。"),
            )
            .children(warning)
            .children(problem)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        standard_button("export-cancel")
                            .label("取消")
                            .on_click(to_page(&self.page, PayrollPage::close_export)),
                    )
                    .child(choose),
            )
    }
}

/// 打开导出的对话框：自己拼（没有页脚，按钮在内容里）。
pub(super) fn open_export_dialog(form: &Entity<ExportForm>, window: &mut Window, cx: &mut App) {
    let body = form.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title("导出工资表").w(px(520.)).child(body.clone())
    });
}

// ===========================================================================
// 实发为负的处理说明（界面分册 5.4）
// ===========================================================================

/// 这个对话框内容区的高度（窗口比它还矮时按窗口算）。
const NEGATIVE_BODY_HEIGHT: gpui_kit::Pixels = px(360.);

/// 实发为负的表里的一行。
#[derive(Debug, Clone)]
struct NegativeRow {
    employee: EmployeeId,
    employee_no: String,
    name: String,
    net_cents: Option<i64>,
    /// 已经填过的处理说明；没填是空串。
    note: String,
}

/// 实发为负的表：没写处理说明的行整行用警示色，实发工资一律红字。一期的通用表格不能按行上色，
/// 所以自己写委托（列宽跟着表格伸缩的做法和它一样）。
struct NegativeTable {
    columns: Vec<GridColumn>,
    rows: Vec<NegativeRow>,
    widths: ColumnWidths,
}

impl NegativeTable {
    fn new(columns: Vec<GridColumn>) -> Self {
        let widths = ColumnWidths::new(columns.iter().map(|column| px(column.base)));
        Self {
            columns,
            rows: Vec::new(),
            widths,
        }
    }

    fn set_rows(&mut self, rows: Vec<NegativeRow>) {
        self.rows = rows;
    }
}

impl FitsColumns for NegativeTable {
    fn column_widths(&mut self) -> &mut ColumnWidths {
        &mut self.widths
    }
}

impl TableDelegate for NegativeTable {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        // 没写处理说明的行整行警示色：这些是还没处理的
        let warning = cx.theme().warning;
        let line = grid::zebra_row(row_ix, cx);
        match self.rows.get(row_ix) {
            Some(row) if row.note.is_empty() => line.text_color(warning),
            _ => line,
        }
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = &self.columns[col_ix];
        Column::new(column.key, column.title.as_ref())
            .resizable(true)
            .movable(false)
            .width(self.widths.get(col_ix))
            .min_width(px(MIN_COLUMN_WIDTH))
            .when(column.align == grid::Align::Right, |column| {
                column.text_right()
            })
    }

    // 各列铺满表格之后，末尾不再留组件库默认的空隙
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        table_fit::trailing_column()
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(row) = self.rows.get(row_ix) else {
            return div()
                .child("—")
                .text_color(theme.muted_foreground)
                .into_any_element();
        };
        let text = match self.columns.get(col_ix).map(|column| column.key) {
            Some("employee_no") => row.employee_no.clone(),
            Some("name") => row.name.clone(),
            // 实发为负是"错误与不可逆"那一种要紧的数：红字
            Some("net_pay") => {
                return div()
                    .child(row.net_cents.map_or_else(String::new, format_cents))
                    .text_color(theme.danger)
                    .into_any_element();
            }
            // 没填说明的显示"—"，跟着整行的警示色
            Some("note") if row.note.is_empty() => "—".to_string(),
            Some("note") => row.note.clone(),
            _ => String::new(),
        };
        div().child(text).into_any_element()
    }
}

/// 实发为负的对话框内容：上面是这个月实发为负的行，选中一行，下面写（或改）这一行的处理说明。
pub struct NegativeForm {
    page: WeakEntity<PayrollPage>,
    month: PayMonth,
    table: Entity<TableState<NegativeTable>>,
    rows: Vec<NegativeRow>,
    /// 选中的行。
    selected: Option<usize>,
    note: Entity<TextareaState>,
    /// 说明空着就点保存时的提示。
    problem: Option<String>,
}

impl NegativeForm {
    /// `rows` 是 `PayrollView.warnings` 里实发为负的那些，原样排。
    pub fn new(
        page: WeakEntity<PayrollPage>,
        month: PayMonth,
        rows: Vec<PayWarningView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let columns = negative_columns();
        let table = cx.new(|cx| {
            TableState::new(NegativeTable::new(columns), window, cx)
                .row_selectable(true)
                .cell_selectable(false)
                .col_selectable(false)
                .sortable(false)
        });
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, window, cx| {
            this.on_table_event(event, window, cx)
        })
        .detach();
        let note = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder("例如：这个月的欠扣记成一笔，下个月补扣")
        });
        cx.subscribe_in(&note, window, |this, _, event: &InputEvent, _, cx| {
            // 只认内容改动：光标移进、移出不清提示（见 support::content_changed）
            if content_changed(event) && this.problem.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        let mut form = Self {
            page,
            month,
            table,
            rows: Vec::new(),
            selected: None,
            note,
            problem: None,
        };
        form.set_rows(rows, window, cx);
        form
    }

    /// 哪个月。
    pub fn month(&self) -> PayMonth {
        self.month
    }

    /// 换一批行（打开对话框和写完说明之后）；选中的人还在就还选着他，否则选第一行。
    pub fn set_rows(
        &mut self,
        warnings: Vec<PayWarningView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rows = warnings
            .into_iter()
            .map(|warning| NegativeRow {
                employee: warning.employee,
                employee_no: warning.employee_no,
                name: warning.name,
                net_cents: warning.net_cents,
                note: warning.negative_note,
            })
            .collect();
        let rows = self.rows.clone();
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_rows(rows);
            table.refresh(cx);
        });
        let selected = self
            .selected
            .filter(|ix| *ix < self.rows.len())
            .or_else(|| (!self.rows.is_empty()).then_some(0));
        self.selected = None;
        match selected {
            Some(ix) => self.select(ix, window, cx),
            None => {
                self.selected = None;
                self.note
                    .update(cx, |note, cx| note.set_value("", window, cx));
                cx.notify();
            }
        }
    }

    /// 选中第 `ix` 行（界面测试也用它）；说明栏换成这一行已经填过的说明。
    pub fn select(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows.get(ix).is_none() {
            return;
        }
        // 表格原来选的不是这一行才回写：回写会让表格再回报一次选中，回报只换说明栏、不再回写，
        // 否则两个实体一来一回通知个不停
        if self.selected != Some(ix) {
            self.table
                .update(cx, |table, cx| table.set_selected_row(ix, cx));
        }
        self.follow_selection(ix, window, cx);
    }

    /// 跟着表格的选中走：记下选中的行，说明栏换成这一行已经填过的说明。
    fn follow_selection(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix) else {
            return;
        };
        self.selected = Some(ix);
        self.problem = None;
        let text = row.note.clone();
        self.note
            .update(cx, |note, cx| note.set_value(text, window, cx));
        cx.notify();
    }

    /// 要保存的这一行：哪个月、谁、说明（去掉首尾空白）；没选中是 `None`。
    pub fn target(&self, cx: &App) -> Option<(PayMonth, EmployeeId, String)> {
        let row = self.rows.get(self.selected?)?;
        Some((self.month, row.employee, self.note_text(cx)))
    }

    /// 说明栏里的文字，去掉首尾空白。
    pub fn note_text(&self, cx: &App) -> String {
        self.note.read(cx).value().trim().to_string()
    }

    /// 此刻的问题说明（界面测试用）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 说明空着就点保存时就地提示，光标送到说明栏。
    pub fn set_problem(&mut self, problem: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = Some(problem.to_string());
        self.note.update(cx, |note, cx| note.focus(window, cx));
        cx.notify();
    }

    /// 改说明栏里的文字（界面测试用）。程序填值不发事件，所以上一次的提示由这里清。
    pub fn set_note(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.note
            .update(cx, |note, cx| note.set_value(text, window, cx));
        self.problem = None;
        cx.notify();
    }

    fn on_table_event(&mut self, event: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let TableEvent::SelectRow(row_ix) = event {
            // 只换说明栏，不回写表格：回写会再发一次这个事件，一来一回停不下来
            self.follow_selection(*row_ix, window, cx);
        }
    }
}

/// 实发为负的表的列（界面分册 5.4）。
fn negative_columns() -> Vec<GridColumn> {
    vec![
        GridColumn::new("employee_no", "工号", 92.),
        GridColumn::new("name", "姓名", 80.),
        GridColumn::right("net_pay", "实发工资", 130.),
        GridColumn::new("note", "处理说明", 300.),
    ]
}

impl Render for NegativeForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let save = standard_button("negative-save")
            .primary()
            .label("保存说明")
            .disabled(self.selected.is_none())
            .on_click(to_page(&self.page, PayrollPage::save_negative_note));
        let problem = form_problem("negative-note-problem", self.problem.as_deref(), cx);
        let who = self.selected.and_then(|ix| self.rows.get(ix)).map_or_else(
            || String::from("处理说明"),
            |row| format!("{}的处理说明", row.name),
        );
        div()
            .id("negative-form")
            .test_support()
            .size_full()
            .v_flex()
            .gap_2()
            .p_4()
            .child(widgets::hint_line(
                "negative-hint",
                "实发为负的行处理之前不能封账。办法二选一：① 把负数记成一笔欠扣，在下个月登记一笔不计税的补扣（「一次性发放…」→ 补扣 → 不计税 → 补扣欠扣）；② 在这里写明手工处理的办法。",
                cx,
            ))
            // 表格拿剩下的高度；外面不再套别的容器，它才有高度。`table_fit::host` 只是量宽度、分列宽的容器，
            // 表格本身要作为它的子元素放进去（同一期 grid::host 的写法）——少了这一句容器是空的，表画不出来
            .child(
                div()
                    .id("negative-table")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(
                        table_fit::host(&self.table, &me).child(
                            DataTable::new(&self.table)
                                .bordered(false)
                                .with_size(metrics::ROW_HEIGHT)
                                .header_row_height(metrics::HEADER_ROW_HEIGHT),
                        ),
                    ),
            )
            .child(div().flex_shrink_0().text_sm().child(who))
            .child(
                div()
                    .id("negative-note")
                    .test_support()
                    .flex_shrink_0()
                    .child(Textarea::new(&self.note).h(px(76.))),
            )
            .children(problem)
            .child(div().flex_shrink_0().h_flex().justify_end().child(save))
    }
}

/// 打开"实发为负的处理说明"的对话框：自己拼（底部只要"关闭"），内容区定高，表格才有高度。
/// 内容区高 360，但不超过"窗口高度减去对话框的标题、底部按钮和边距"。
pub(super) fn open_negative_dialog(
    form: &Entity<NegativeForm>,
    page: &WeakEntity<PayrollPage>,
    window: &mut Window,
    cx: &mut App,
) {
    let body = form.clone();
    let page = page.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let available = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
        let height = if available < NEGATIVE_BODY_HEIGHT {
            available
        } else {
            NEGATIVE_BODY_HEIGHT
        };
        dialog
            .title("实发为负的处理说明")
            .w(px(760.))
            .child(
                div()
                    .id("negative-body")
                    .test_support()
                    .h(height)
                    .child(body.clone()),
            )
            .footer(
                DialogFooter::new().child(
                    standard_button("dialog-close")
                        .label("关闭")
                        .on_click(to_page(&page, PayrollPage::close_negative)),
                ),
            )
    });
}

// ---------------------------------------------------------------------------
// 单元测试：列清单的编解码、选列对话框的先后（都不用开窗口）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_string).collect()
    }

    fn column(key: &str, fixed: bool) -> ColumnChoice {
        ColumnChoice {
            key: key.to_string(),
            title: key.to_string(),
            fixed,
        }
    }

    #[test]
    fn column_keys_round_trip_through_the_setting() {
        let list = keys("annual_salary fixed_wage remark");
        let json = encode_column_keys(&list);
        assert_eq!(json, r#"["annual_salary","fixed_wage","remark"]"#);
        assert_eq!(decode_column_keys(Some(&json)), Some(list));
        // 一项都没有：固定列以外一个都不显示
        assert_eq!(decode_column_keys(Some("[]")), Some(Vec::new()));
    }

    #[test]
    fn unreadable_settings_mean_no_saved_list() {
        assert_eq!(decode_column_keys(None), None);
        assert_eq!(decode_column_keys(Some("")), None);
        assert_eq!(decode_column_keys(Some("annual_salary")), None);
        // 逗号后面没有下一项、两项之间少逗号、缺右括号：都当成认不出来，不去猜
        assert_eq!(decode_column_keys(Some(r#"["a",]"#)), None);
        assert_eq!(decode_column_keys(Some(r#"["a" "b"]"#)), None);
        assert_eq!(decode_column_keys(Some(r#"["a""#)), None);
        // 带反斜杠转义的读不准，也当成认不出来
        assert_eq!(decode_column_keys(Some(r#"["a\\b"]"#)), None);
    }

    #[test]
    fn keys_that_cannot_be_stored_are_dropped() {
        let mut list = keys("plain");
        list.push("has\"quote".to_string());
        list.push("back\\slash".to_string());
        assert_eq!(encode_column_keys(&list), r#"["plain"]"#);
        assert_eq!(encode_column_keys(&[]), "[]");
    }

    #[test]
    fn the_form_keeps_fixed_columns_first_and_always_shown() {
        let columns = vec![
            column("employee_no", true),
            column("name", true),
            column("department", true),
            column("included", true),
            column("fixed_wage", false),
            column("remark", false),
        ];
        // 没存过：全部显示，先后照原来的
        let all = PayColumnsForm::new(columns.clone(), None);
        assert_eq!(
            all.shown_keys(),
            keys("employee_no name department included fixed_wage remark")
        );
        // 存过：只显示清单里的，先后照清单；固定列总在最前，清单里没有的排在后面
        let shown = keys("remark fixed_wage");
        let some = PayColumnsForm::new(columns, Some(&shown));
        assert_eq!(
            some.shown_keys(),
            keys("employee_no name department included remark fixed_wage")
        );
        assert_eq!(some.order, vec![0, 1, 2, 3, 5, 4]);
    }

    #[test]
    fn fixed_columns_cannot_be_hidden_or_moved() {
        let mut form = PayColumnsForm::new(
            vec![
                column("employee_no", true),
                column("name", true),
                column("fixed_wage", false),
                column("remark", false),
            ],
            None,
        );
        form.hide_all_keys();
        assert_eq!(form.shown_keys(), keys("employee_no name"));
        // 固定列：挪不动，也取消不了
        assert!(!form.move_column_key("name", false));
        assert!(!form.toggle_key("name"));
        assert_eq!(form.order, vec![0, 1, 2, 3]);
        // 第一个能挪的列往前挪会碰到固定列：不挪
        assert!(!form.move_column_key("fixed_wage", true));
        assert_eq!(form.order, vec![0, 1, 2, 3]);
        // 最后一个再往后挪没有位置
        assert!(!form.move_column_key("remark", false));
        assert!(form.move_column_key("remark", true));
        assert_eq!(form.order, vec![0, 1, 3, 2]);
        // "全选"把藏着的都勾上，先后不变；已经全部勾着时什么都不改
        assert!(form.show_all_keys());
        assert_eq!(
            form.shown_keys(),
            keys("employee_no name remark fixed_wage")
        );
        assert!(!form.show_all_keys());
        // "全不选"只收掉固定列以外的；已经都收掉时什么都不改
        assert!(form.hide_all_keys());
        assert!(!form.hide_all_keys());
        assert_eq!(form.shown_keys(), keys("employee_no name"));
        // 不存在的键什么都不动
        assert!(!form.toggle_key("no_such_column"));
        assert!(!form.move_column_key("no_such_column", true));
    }
}
