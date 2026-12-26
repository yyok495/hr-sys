//! 工资表页的社保覆盖与社保缴费明细导出（二期第 2 步工作包 S9）。
//!
//! 启用自动计算之后，K / M / O / 大病 / P 五列是按参保、基数和比例算出来的计算格：双击改不了，
//! 个别要改的数走这里——"改为手工数"（[`SocialOverrideForm`]，服务层 `override_social` 写覆盖值、
//! 留原因）和"恢复系统数"（带原因框的确认流程，在页面上）。这里不算任何一个数：系统算的数、
//! 这一格改没改过，都是页面从服务层的 `PayrollView` 里读出来的。
//!
//! 同一个文件里还有"导出社保缴费明细"的确认框（[`SocialExportForm`]）：长表一人一险种一行，
//! 身份证号默认按掩码导出、勾了完整值要多一句警示（照工资表导出的同一套），写文件在后台。

use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::WindowExt;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::Form;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, ElementId, Entity, InteractiveElement,
    IntoElement, ParentElement, Render, Styled, TestSupportExt as _, WeakEntity, Window, div, px,
};

use hr_app::EmployeeId;
use hr_domain::money::{format_cents, parse_cents};
use hr_domain::pay_model::PayMonth;

use crate::metrics::standard_button;
use crate::support::{self, form_dialog, text_field};
use crate::widgets;

use super::PayrollPage;
use super::view::plain_cents;

/// 对话框的宽度（同"移出名单"这类小表单）。
const FORM_WIDTH: gpui_kit::Pixels = px(560.);

/// 这个人这个月算不出来时的那句话（没有系统数，仍然允许填手工数——服务层允许）。
const UNCALCULATED_NOTE: &str = "这个人这个月算不出来（缺缴费基数、参数这类）：可以先填一个手工数，\
     等算得出来之后，再选中这一格用「恢复系统数」改回系统算的数。";

// ---------------------------------------------------------------------------
// 改为手工数
// ---------------------------------------------------------------------------

/// 选中的一格社保计算项：谁、哪一项、系统数。打开对话框之前，页面从表格选中的格里取好
/// （[`PayrollPage::selected_social_cell`]）。
pub(crate) struct SocialCell {
    pub month: PayMonth,
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    pub item_code: String,
    pub item_label: String,
    /// 系统算的数；这个人算不出来时是 `None`。
    pub system_cents: Option<i64>,
    /// 现在这一格生效的数；算不出来时是 `None`，手工数从空填起。
    pub current_cents: Option<i64>,
    /// 这一格是不是已经改过（工具条照它决定要不要再给"恢复系统数…"）。
    pub overridden: bool,
}

/// "改为手工数"对话框的内容：哪个人、哪一项、系统算的数是多少，加上手工数和原因两个必填项。
///
/// 一期的通用表单放不下"系统算的数"这一行，照导出对话框的样子自己拼：按钮在右下（规范"保存在右下"），
/// 调服务层在页面上（[`PayrollPage::save_social_override`]）。
pub struct SocialOverrideForm {
    month: PayMonth,
    employee: EmployeeId,
    employee_no: String,
    name: String,
    item_code: String,
    item_label: String,
    /// 系统算的数；这个人算不出来时是 `None`。
    system_cents: Option<i64>,
    /// 现在这一格生效的数；没有数时是 `None`。
    current_cents: Option<i64>,
    /// 这一格是不是已经被改成过手工数。是才提醒"已经是手工数"——没覆盖过的格生效的就是系统数，
    /// 对它说"已经是手工数"会把系统算的数当成手工的。
    overridden: bool,
    amount: Entity<InputState>,
    reason: Entity<InputState>,
    amount_problem: Option<String>,
    reason_problem: Option<String>,
    /// 不属于哪个字段的问题（服务层拒绝时的话），写在表单最下面。
    problem: Option<String>,
}

impl SocialOverrideForm {
    pub(crate) fn new(cell: SocialCell, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let amount = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("0.00");
            // 再改一次时输入框里带着现在的手工数（进入编辑带原文的同一习惯）
            if let Some(cents) = cell.current_cents {
                input.set_value(plain_cents(cents), window, cx);
            }
            input
        });
        let reason = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如：补缴分摊，这个月先按手工数扣（编造示例）")
        });
        // 内容一改就清上一次的提示（只认内容改动：拿到光标不算，`AGENTS.md` 第 10 节）
        subscribe_clear(&amount, window, cx, Self::clear_amount_problem);
        subscribe_clear(&reason, window, cx, Self::clear_reason_problem);
        Self {
            month: cell.month,
            employee: cell.employee,
            employee_no: cell.employee_no,
            name: cell.name,
            item_code: cell.item_code,
            item_label: cell.item_label,
            system_cents: cell.system_cents,
            current_cents: cell.current_cents,
            overridden: cell.overridden,
            amount,
            reason,
            amount_problem: None,
            reason_problem: None,
            problem: None,
        }
    }

    /// 哪个月份（界面测试用）。
    pub fn month(&self) -> PayMonth {
        self.month
    }

    /// 系统算的数（界面测试用）；算不出来是 `None`。
    pub fn system_cents(&self) -> Option<i64> {
        self.system_cents
    }

    /// 手工数一栏的问题。
    pub fn amount_problem(&self) -> Option<&str> {
        self.amount_problem.as_deref()
    }

    /// 原因一栏的问题。
    pub fn reason_problem(&self) -> Option<&str> {
        self.reason_problem.as_deref()
    }

    /// 整个表单的问题（服务层拒绝时的话）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 把手工数填进输入框（界面测试用）。
    pub fn set_amount(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.amount
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.clear_amount_problem(cx);
    }

    /// 把原因填进输入框（界面测试用）。
    pub fn set_reason(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.reason
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.clear_reason_problem(cx);
    }

    fn clear_amount_problem(&mut self, cx: &mut Context<Self>) {
        if self.amount_problem.take().is_some() {
            cx.notify();
        }
    }

    fn clear_reason_problem(&mut self, cx: &mut Context<Self>) {
        if self.reason_problem.take().is_some() {
            cx.notify();
        }
    }

    /// 读出填的手工数和原因，就地把必填、写法、负数查一遍，提示写回字段下面。
    /// 都填得对时返回（分, 原因）；有问题时是 `None`。
    pub fn validate(&mut self, cx: &mut Context<Self>) -> Option<(i64, String)> {
        let text = self.amount.read(cx).value().trim().to_string();
        let cents = match parse_cents(&text) {
            Ok(Some(cents)) if cents < 0 => {
                self.amount_problem = Some("社保个人部分是扣款项，请填 0 或正数".to_string());
                None
            }
            Ok(Some(cents)) => Some(cents),
            Ok(None) => {
                self.amount_problem = Some("请填写手工数".to_string());
                None
            }
            Err(_) => {
                self.amount_problem = Some("不是金额，请写成 1234.56 这样的数字".to_string());
                None
            }
        };
        let reason = self.reason.read(cx).value().trim().to_string();
        if reason.is_empty() {
            self.reason_problem = Some("请填写原因，原因会记进操作日志".to_string());
        }
        let ok = cents.is_some() && !reason.is_empty();
        cx.notify();
        ok.then(|| (cents.expect("上面查过了"), reason))
    }

    /// 服务层拒绝时的话，写在表单最下面（对话框不关）。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// 这一格是哪个月、谁、哪一项（保存时调服务层用）；没有目标时是 `None`。
    pub(crate) fn target(&self) -> Option<(PayMonth, EmployeeId, String)> {
        Some((self.month, self.employee, self.item_code.clone()))
    }

    /// 这个人的名字和项目的名称（成功通知里用）。
    pub(crate) fn labels(&self) -> (String, String) {
        (self.name.clone(), self.item_label.clone())
    }
}

/// 订阅一个输入框：内容一改就跑 `clear`（清掉那一栏的上一次提示）。
fn subscribe_clear(
    state: &Entity<InputState>,
    window: &mut Window,
    cx: &mut Context<SocialOverrideForm>,
    clear: fn(&mut SocialOverrideForm, &mut Context<SocialOverrideForm>),
) {
    let state = state.clone();
    cx.subscribe_in(&state, window, move |this, _, event: &InputEvent, _, cx| {
        if support::content_changed(event) {
            clear(this, cx);
        }
    })
    .detach();
}

impl Render for SocialOverrideForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let system = match self.system_cents {
            Some(cents) => format!("系统算的数：{}", format_cents(cents)),
            None => UNCALCULATED_NOTE.to_string(),
        };
        let amount_problem = self.amount_problem.clone();
        let reason_problem = self.reason_problem.clone();
        let problem = self.problem.clone();
        let form = Form::new()
            .columns(1)
            .child(text_field(
                "social-override-amount",
                "手工数（元）",
                &self.amount,
                true,
                amount_problem.as_deref(),
                cx,
            ))
            .child(text_field(
                "social-override-reason",
                "原因",
                &self.reason,
                true,
                reason_problem.as_deref(),
                cx,
            ));
        div()
            .id("social-override-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            // 谁、哪一项、系统数：三行说明（文字登记给测试，照 close_dialogs 的 text_line）
            .child({
                let text = format!("{}（{}）", self.name, self.employee_no);
                div()
                    .id("social-override-person")
                    .test_support()
                    .text_sm()
                    .child(text.clone())
                    .test_text(text)
            })
            .child({
                let text = format!("工资项目：{}", self.item_label);
                div()
                    .id("social-override-item")
                    .test_support()
                    .text_sm()
                    .child(text.clone())
                    .test_text(text)
            })
            .child({
                div()
                    .id("social-override-system")
                    .test_support()
                    .text_sm()
                    .when(self.system_cents.is_none(), |line| line.text_color(muted))
                    .child(system.clone())
                    .test_text(system)
            })
            // 只有这一格真的被改成过手工数才提醒（系统数也在上面单独一行）：对没覆盖过的格说
            // "已经是手工数"，会把系统算的数当成手工的（2026-12-26 真实窗口里打开张三丰的系统数 66.05 看到的）
            .when(self.overridden, |body| {
                body.when_some(self.current_cents, |body, cents| {
                    body.child(
                        div()
                            .id("social-override-current")
                            .test_support()
                            .text_xs()
                            .text_color(muted)
                            .child(format!(
                                "这一格现在已经是手工数 {}，保存之后换成新填的数。",
                                format_cents(cents)
                            )),
                    )
                })
            })
            .child(form)
            .children(problem.map(|text| form_problem("social-override-problem", &text, cx)))
    }
}

/// 当场画好的一行红字说明（`problem_line` 放进闭包会报错，`AGENTS.md` 第 10 节；写法同 `editing.rs`）。
fn form_problem(id: &'static str, text: &str, cx: &App) -> AnyElement {
    widgets::problem_line(id, text, cx).into_any_element()
}

/// 把对话框内容里按钮的点击交给页面去做（服务层只有页面拿着；写法同 `editing.rs` 的 `to_page`）。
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

/// 打开"改为手工数"的对话框：`support::form_dialog`（内容区限高滚动），确认键"保存"。
pub(crate) fn open_social_override_dialog(
    form: &Entity<SocialOverrideForm>,
    page: &WeakEntity<PayrollPage>,
    window: &mut Window,
    cx: &mut App,
) {
    let on_confirm = {
        let page = page.clone();
        move |window: &mut Window, cx: &mut App| {
            if let Some(page) = page.upgrade() {
                page.update(cx, |page, cx| page.save_social_override(window, cx));
            }
        }
    };
    form_dialog(
        "改为手工数",
        FORM_WIDTH,
        form,
        ("social-override-confirm", "保存", false),
        on_confirm,
        window,
        cx,
    );
}

// ---------------------------------------------------------------------------
// 导出社保缴费明细
// ---------------------------------------------------------------------------

/// "导出社保缴费明细"确认框的内容：这次导出什么、身份证号按不按完整值（照工资表导出的同一套）。
pub struct SocialExportForm {
    page: WeakEntity<PayrollPage>,
    /// 这个月的说明，一条一行（打开时拼好）。
    lines: Vec<String>,
    /// 导出身份证号的完整值。
    reveal: bool,
    /// 取不到建议文件名时的话（月份已经作废……），写在按钮上面。
    problem: Option<String>,
}

impl SocialExportForm {
    pub(crate) fn new(page: WeakEntity<PayrollPage>, lines: Vec<String>) -> Self {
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
}

impl Render for SocialExportForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut list = div().v_flex().gap_2();
        for (ix, line) in self.lines.iter().enumerate() {
            list = list.child(
                div()
                    .id(ElementId::from(("social-export-line", ix)))
                    .text_sm()
                    .min_w_0()
                    .child(line.clone()),
            );
        }
        // 勾了完整值：按钮换成实心红，多一句要紧的话（照工资表导出）
        let choose = standard_button("social-export-choose")
            .label("选择保存位置")
            .map(|button| {
                if self.reveal {
                    button.danger()
                } else {
                    button.primary()
                }
            })
            .on_click(to_page(&self.page, PayrollPage::choose_social_export_path));
        let warning = self.reveal.then(|| {
            div()
                .id("social-export-reveal-warning")
                .test_support()
                .child(widgets::warning_line(
                    "social-export-reveal-line",
                    "文件里有敏感信息，请妥善保管；这次导出会记进操作日志（含“导出完整值”）。",
                    cx,
                ))
                .into_any_element()
        });
        let problem = self
            .problem
            .as_deref()
            .map(|text| form_problem("social-export-problem", text, cx));
        div()
            .id("social-export-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            .child(list)
            .child(
                Checkbox::new("social-export-reveal")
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
                        standard_button("social-export-cancel")
                            .label("取消")
                            .on_click(to_page(&self.page, PayrollPage::close_social_export)),
                    )
                    .child(choose),
            )
    }
}

/// 打开导出的确认框：自己拼（没有页脚，按钮在内容里，照工资表导出的对话框）。
pub(crate) fn open_social_export_dialog(
    form: &Entity<SocialExportForm>,
    window: &mut Window,
    cx: &mut App,
) {
    let body = form.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("导出社保缴费明细")
            .w(px(520.))
            .child(body.clone())
    });
}
