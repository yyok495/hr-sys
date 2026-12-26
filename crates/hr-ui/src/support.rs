//! 页面共用的支撑件：数据变更登记、调服务层的统一出口、二次确认、带就地提示的表单项。
//!
//! 界面在这里只做"把结果摆好、把错误说清"，不含任何业务规则。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

// 把自己画的文字登记给界面测试（组件库的文字组件都这么做；正式构建里是空操作）
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::button::{ButtonVariant, ButtonVariants as _};
use gpui_kit::component::combobox::{Caret, Combobox, ComboboxState};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::form::{Field, field};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme, IndexPath, StyledExt, WindowExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext, Context, Div, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, Styled, TestSupportExt, Window, div, px,
};

use crate::metrics::{CONTROL_HEIGHT, standard_button, standard_input};
use crate::nav::Page;
use crate::pages::DetailTab;
use hr_app::{AppError, EmployeeId, HrService};
use hr_domain::roster::RosterColumn;

mod date_field;
pub use date_field::{
    DateFieldState, MonthFieldState, date_control, date_field, month_control, month_field,
};

/// 数据有没有变过的登记处。
///
/// 任何页面改了数据都碰它一下（[`DataHub::touch`]），各页面订阅它、收到后重新取数。
/// 这样在员工档案里补了一份合同，劳动合同页和到期提醒页不用互相知道，切过去时已经是新的。
#[derive(Debug, Default)]
pub struct DataHub {
    /// 改过的次数。
    pub version: u64,
}

impl DataHub {
    /// 有页面改了数据：计数加一，并通知所有订阅的页面。
    pub fn touch(&mut self, cx: &mut Context<Self>) {
        self.version += 1;
        cx.notify();
    }
}

/// 系统"打开文件"对话框的参数（选文件，`multiple` 为真时可以多选）。
///
/// Windows 上 `prompt` 是**确定按钮上的文字**，不是对话框的标题：写进去一整句话，按钮被撑得放不下，
/// 看上去就像没有确定按钮、只能按回车（2026-12-21 使用者反馈）。所以这里不开放自定义，固定用短词；
/// 想说明选的是什么，写在页面的按钮旁或说明文字里。
pub fn pick_files(multiple: bool) -> gpui_kit::PathPromptOptions {
    gpui_kit::PathPromptOptions {
        files: true,
        directories: false,
        multiple,
        prompt: Some("打开".into()),
    }
}

/// 系统"选择文件夹"对话框的参数（理由同 [`pick_files`]）。
pub fn pick_folder() -> gpui_kit::PathPromptOptions {
    gpui_kit::PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("选择文件夹".into()),
    }
}

/// 导出对话框一开始所在的文件夹：当前用户的"文档"文件夹，没有就用数据目录。
///
/// 名册导出和工资表导出共用（原来只有名册页里一个私有函数，二期工资表也要用，所以挪到这里；
/// 二期开发方案 4.2、界面分册 5.11）。
pub fn export_dir(service: &HrService) -> PathBuf {
    let documents = std::env::var_os("USERPROFILE")
        .map(|home| PathBuf::from(home).join("Documents"))
        .filter(|dir| dir.is_dir());
    documents.unwrap_or_else(|| service.data_dir().to_path_buf())
}

/// 调服务层并把结果告诉使用者：失败时弹出红色通知（内容是服务层给的中文说明），
/// 成功时按需弹一条绿色通知。返回成功时的值。
pub fn attempt<T>(
    result: Result<T, AppError>,
    on_ok: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) -> Option<T> {
    match result {
        Ok(value) => {
            if let Some(text) = on_ok {
                window.push_notification(Notification::success(text), cx);
            }
            Some(value)
        }
        Err(error) => {
            window.push_notification(Notification::error(error.to_string()), cx);
            None
        }
    }
}

/// 弹一条成功通知。
pub fn success(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::success(text), cx);
}

/// 弹一条提醒通知（不算出错，但要让人留意）。
pub fn warn(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::warning(text), cx);
}

/// 弹一条出错通知。
pub fn failure(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::error(text), cx);
}

/// 不可逆的操作之前的二次确认。
///
/// `impact` 逐条列出影响范围（改哪些人、改多少条、之前会自动备份到哪里），一条一行；
/// `danger` 为真时确认按钮是红色的（作废、恢复、合并这类撤不回来的操作），并且 `impact` 的
/// 第一条要是最要紧的那句话（见 [`impact_block`]）。
pub fn confirm(
    title: impl Into<SharedString> + 'static,
    impact: Vec<String>,
    ok_text: &'static str,
    danger: bool,
    on_confirm: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let title: SharedString = title.into();
    // 对话框内容可能被重建多次，确认动作只能做一次
    let pending = Rc::new(RefCell::new(Some(on_confirm)));
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let pending = Rc::clone(&pending);
        let body = impact_block(&impact, danger, cx);
        alert
            .confirm()
            .title(title.clone())
            .description(body)
            .ok_text(ok_text)
            .ok_variant(if danger {
                ButtonVariant::Danger
            } else {
                ButtonVariant::Primary
            })
            .cancel_text("取消")
            .width(px(520.))
            .on_ok(move |_, window, cx| {
                if let Some(on_confirm) = pending.borrow_mut().take() {
                    on_confirm(window, cx);
                }
                true
            })
    });
}

/// 二次确认对话框里列影响范围的那一块。
///
/// 撤不回来的操作（`danger`）在最上面单独放一行：红色的警示图标加加粗的一句话，说清"这一步撤不回来、
/// 出了错怎么办"。以前这句话夹在几段说明的中间，和别的段落一个样子，点红色按钮之前不一定会读到。
/// 所以这类对话框的 `impact` 第一条必须是这句话，其余各条才是具体影响。
pub fn impact_block(impact: &[String], danger: bool, cx: &App) -> Div {
    let mut lines = impact.iter();
    let mut block = div().v_flex().gap_2();
    if danger && let Some(key) = lines.next() {
        block = block.child(crate::widgets::warning_line("confirm-warning", key, cx));
    }
    block.children(lines.cloned().map(|line| div().text_sm().child(line)))
}

/// 输入框的事件里，只有"内容改了"才算改动：光标移进、移出（`Focus` / `Blur`）不算。
///
/// 各个表单用输入框的事件来清掉上一次的出错提示。以前任何事件都清，保存失败后程序把光标放到
/// 第一个出错的字段上，那一下的 `Focus` 就把刚写上的出错说明全部清掉了（真实窗口里看到的，
/// 无头测试里复现不出来）。用 Tab 在字段之间移动也会这样，所以各个表单一律只认内容改动。
pub fn content_changed(event: &InputEvent) -> bool {
    matches!(event, InputEvent::Change)
}

/// 表单里的单行文本输入框：标准高度；有错误时描红。
///
/// 出错的输入框拿到光标时也保持红框：组件库默认一拿到光标就换成强调色的边框和光环，
/// 保存失败后光标正好停在第一个出错的字段上，那样它反而是唯一看不出错的。
/// 各个表单（包括自己拼字段的那几个）都从这里取输入框，出错时的样子才一致。
pub fn text_input(
    state: &Entity<InputState>,
    id: &'static str,
    has_error: bool,
    cx: &App,
) -> Input {
    standard_input(state)
        .when(has_error, |input| input.focus_bordered(false))
        .id(id)
        .when(has_error, |input| input.border_color(cx.theme().danger))
}

/// 只读的文本一项：修改档案时的工号。
///
/// 工号保存后不能修改（使用者 2026-12-21 定）。输入框保持平常的样子，光标进得去、能选中复制，
/// 只是不接受修改（组件库的"只读"而不是"禁用"：禁用会变灰、连复制都不行）；下面一行小字说明原因。
pub fn locked_text_field(
    id: &'static str,
    label: &'static str,
    state: &Entity<InputState>,
    note: &'static str,
) -> Field {
    field()
        .label(label)
        .child(standard_input(state).readonly(true).id(id))
        .description_fn(move |_, cx| {
            div()
                .id(note_id(id))
                .test_support()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(note.to_string())
        })
}

/// 只读字段下面那行说明的元素编号：字段编号加 `-note`（界面测试靠它确认说明画出来了）。
pub(crate) fn note_id(field: &'static str) -> ElementId {
    ElementId::from(format!("{field}-note"))
}

/// 字段下面那行出错说明的元素编号：字段编号加 `-problem`（见 [`widgets::problem_line`]）。
pub(crate) fn problem_id(field: &'static str) -> ElementId {
    ElementId::from(format!("{field}-problem"))
}

/// 字段下面那行核对提醒的元素编号：字段编号加 `-hint`（见 [`widgets::hint_line`]）。
pub(crate) fn hint_id(field: &'static str) -> ElementId {
    ElementId::from(format!("{field}-hint"))
}

/// 一项文本输入：说明在左上角，控件在下面；有错误时输入框描红，原因写在下面。
///
/// `id` 是输入框的元素编号，同一个表单里不能重复。
pub fn text_field(
    id: &'static str,
    label: &'static str,
    state: &Entity<InputState>,
    required: bool,
    error: Option<&str>,
    cx: &App,
) -> Field {
    let input = text_input(state, id, error.is_some(), cx);
    field()
        .label(label)
        .required(required)
        .child(input)
        .when_some(error, |this, error| {
            // 画的时候才取主题色（字段构造函数手里没有 cx）
            let error = error.to_string();
            this.description_fn(move |_, cx| {
                crate::widgets::problem_line(problem_id(id), &error, cx)
            })
        })
}

/// 对话框的标题、底部按钮和上下边距合起来大约占这么多；表单内容区的最大高度按它从窗口高度里扣。
const DIALOG_CHROME_HEIGHT: f32 = 180.;

/// 对话框内容区的高度上限（窗口高度扣掉标题、底部按钮和边距）。自己拼的说明性对话框
/// （内容可能比窗口高）用它限高滚动；[`form_dialog`] 内部也是这么算的。
pub fn dialog_body_max_height(window: &Window) -> Pixels {
    window.bounds().size.height - px(DIALOG_CHROME_HEIGHT)
}

/// 带表单的对话框：标题、内容（一个视图实体）、右下角"取消"和一个确认按钮。
///
/// 点确认不会自动关对话框：保存成不成功由调用方决定，有问题时留在对话框里就地提示，
/// 成功后由调用方关掉它。`confirm` 是确认按钮的编号、文字和是否红色（合并、作废这类撤不回来的操作用红色）。
/// `form` 是对话框内容的视图，它自己变化时对话框跟着重画。
///
/// 表单比窗口高的时候（登记新员工的表单在 1366 × 768 的屏幕上就是），内容区在对话框里滚动，
/// 下面的字段和底部的按钮才都够得着。
pub fn form_dialog<F: Render>(
    title: impl Into<SharedString> + 'static,
    width: Pixels,
    form: &Entity<F>,
    confirm: (&'static str, &'static str, bool),
    on_confirm: impl Fn(&mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let title: SharedString = title.into();
    let form = form.clone();
    let confirm_handler = on_confirm;
    window.open_dialog(cx, move |dialog, window, _| {
        let confirm_handler = confirm_handler.clone();
        let confirm_button = standard_button(confirm.0).label(confirm.1).map(|button| {
            if confirm.2 {
                button.danger()
            } else {
                button.primary()
            }
        });
        // 给对话框的标题、底部按钮和上下的边距留出的高度
        let body_max_height = dialog_body_max_height(window);
        dialog
            .title(title.clone())
            .w(width)
            .child(
                div()
                    .id("dialog-body")
                    .test_support()
                    // 高度上限写在里面的滚动容器上（包装器会把它保留到最外层）；
                    // 登记测试用的编号放在外面这层跟随内容高度的容器上
                    .child(
                        div()
                            .max_h(body_max_height)
                            // 表单在滚动容器里禁止收缩，否则一屏装不下时被压扁、字段被裁掉
                            .child(div().flex_shrink_0().child(form.clone()))
                            // 带滚动条的滚动容器（普通 overflow_y_scroll 不画滚动条）
                            .overflow_y_scrollbar(),
                    ),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        standard_button("dialog-cancel")
                            .label("取消")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        confirm_button.on_click(move |_, window, cx| confirm_handler(window, cx)),
                    ),
            )
    });
}

/// 只有一段说明和一个"关闭"按钮的对话框（例如显示刚申请查看的完整身份证号）。
pub fn notice_dialog(
    title: impl Into<SharedString> + 'static,
    lines: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let title: SharedString = title.into();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w(px(520.))
            .child(
                div()
                    .p_4()
                    .v_flex()
                    .gap_2()
                    .children(lines.iter().cloned().map(|line| div().child(line))),
            )
            .footer(
                DialogFooter::new().child(
                    standard_button("dialog-close")
                        .label("关闭")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

/// 带一个原因输入框的对话框内容：作废、撤销作废、撤销变动这类要留痕迹的操作用它收集原因。
///
/// 上面逐条列出这次操作影响什么，原因必填并记进操作日志。[`ReasonForm::new`] 的第一条按警示画
/// （红色的三角图标加粗，用于"这个人不该作废""作废后会消失"这类要紧的话）；[`ReasonForm::calm`]
/// 的各条一样重（用于撤销：第一句是"撤销后恢复成什么样"，不是警示）。
pub struct ReasonForm {
    impact: Vec<String>,
    reason: Entity<InputState>,
    /// 不属于原因输入框的问题；原因没填时直接显示在输入框下面。
    problem: Option<String>,
    /// 第一条按不按警示画。
    warning_first: bool,
}

impl ReasonForm {
    pub fn new(
        impact: Vec<String>,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(impact, placeholder, true, window, cx)
    }

    /// 各条说明一样重的写法：用于撤销这类"恢复原状"的操作。
    pub fn calm(
        impact: Vec<String>,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(impact, placeholder, false, window, cx)
    }

    fn build(
        impact: Vec<String>,
        placeholder: &'static str,
        warning_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reason = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        Self {
            impact,
            reason,
            problem: None,
            warning_first,
        }
    }

    /// 对话框里列出的影响范围（界面测试用）。
    pub fn impact(&self) -> Vec<String> {
        self.impact.clone()
    }

    /// 填写的原因，去掉首尾空白。
    pub fn reason(&self, cx: &App) -> String {
        self.reason.read(cx).value().trim().to_string()
    }

    /// 此刻的问题说明（界面测试用）。
    pub fn problem(&self) -> Option<String> {
        self.problem.clone()
    }

    /// 把原因填进输入框（界面测试用）。
    pub fn set_reason(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.reason
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.problem = None;
    }

    /// 原因输入框一改，上一次的提示就消失。
    pub fn clear_problem(&mut self, cx: &mut Context<Self>) {
        if self.problem.is_some() {
            self.problem = None;
            cx.notify();
        }
    }

    /// 显示一条问题。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }
}

impl Render for ReasonForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("reason-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_4()
            // 要紧的操作（作废）：第一句是警示，其余是具体影响；撤销类的各条一样重
            .child(impact_block(&self.impact, self.warning_first, cx))
            .child(text_field(
                "reason-text",
                "原因",
                &self.reason,
                true,
                self.problem.as_deref(),
                cx,
            ))
    }
}

/// 一个下拉：第一项是"（未填）"，后面每一项是一个编码和它的名称，读出来的是编码。
pub struct Pick {
    state: Entity<SelectState<Vec<String>>>,
    /// "（未填）"之后各项对应的编码，顺序与下拉一致。
    values: Vec<String>,
    /// 各项显示的名称，顺序与下拉一致。
    names: Vec<String>,
}

/// 必填下拉里表示"还没有选"的那一项。
const PLEASE_CHOOSE: &str = "请选择";
/// 下拉里表示"没有填"的那一项。
const NONE_OPTION: &str = "（未填）";

impl Pick {
    /// `selected` 是一开始选中的编码；`None` 时停在"（未填）"上。
    pub fn new(
        options: &[(String, String)],
        selected: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let values: Vec<String> = options.iter().map(|(value, _)| value.clone()).collect();
        // 下拉里各项的名称，第一项是"（未填）"，下标和下拉一致
        let names: Vec<String> = std::iter::once(NONE_OPTION.to_string())
            .chain(options.iter().map(|(_, name)| name.clone()))
            .collect();
        let selected_ix = selected.and_then(|value| values.iter().position(|found| found == value));
        let state = cx.new(|cx| {
            let mut state = SelectState::new(names.clone(), Some(IndexPath::new(0)), window, cx);
            if let Some(ix) = selected_ix {
                state.set_selected_index(Some(IndexPath::new(ix + 1)), window, cx);
            }
            state
        });
        Self {
            state,
            values,
            names,
        }
    }

    /// 选中的编码；选在"（未填）"上时是 `None`。
    pub fn value(&self, cx: &App) -> Option<String> {
        let ix = self.state.read(cx).selected_index(cx)?.row;
        (ix > 0).then(|| self.values[ix - 1].clone())
    }

    /// 选中项显示的名称；选在"（未填）"上时是"（未填）"。
    pub fn name(&self, cx: &App) -> String {
        self.state
            .read(cx)
            .selected_index(cx)
            .and_then(|ix| self.names.get(ix.row).cloned())
            .unwrap_or_else(|| NONE_OPTION.to_string())
    }

    /// 必须选一个的下拉：把第一项"（未填）"改写成"请选择"。
    ///
    /// 必填项停在"（未填）"上，读起来像存了一个叫"未填"的值；"请选择"是在提醒这里还差一步。
    /// 可有可无的项仍然写"（未填）"，那是如实的描述。"请选择"仍然表示没有值，校验时照样算没选。
    pub fn must_choose(mut self, window: &mut Window, cx: &mut App) -> Self {
        if let Some(first) = self.names.first_mut() {
            *first = PLEASE_CHOOSE.to_string();
        }
        let was_blank = self
            .state
            .read(cx)
            .selected_index(cx)
            .is_none_or(|ix| ix.row == 0);
        let names = self.names.clone();
        self.state.update(cx, |state, cx| {
            state.set_items(names, window, cx);
            // 换了名称之后原来选的那一项对不上了，原来停在空项上的重新停回去
            if was_blank {
                state.set_selected_index(Some(IndexPath::new(0)), window, cx);
            }
        });
        self
    }

    /// 把光标送到下拉上。
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }

    /// 按编码选中一项（界面测试用）；没有这个编码时什么都不动。
    pub fn select(&self, value: &str, window: &mut Window, cx: &mut App) {
        if let Some(ix) = self.values.iter().position(|found| found == value) {
            self.state.update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::new(ix + 1)), window, cx)
            });
        }
    }

    /// 它的下拉状态：要订阅"使用者选了一项"的事件时用。
    ///
    /// 程序里 `select` / `set_selected_index` 改选中项不发那个事件，所以订阅它的回调只在
    /// 使用者亲手选了之后触发。
    pub fn entity(&self) -> &Entity<SelectState<Vec<String>>> {
        &self.state
    }

    /// 识别出来的内容对应下拉里的哪一项的编码（入职表识别用）：本来就是编码就直接用，
    /// 是名称就对名称；对不上、或者对得上不止一项时是 `None`。
    pub fn code_for(&self, recognized: &str) -> Option<String> {
        if self.values.iter().any(|value| value == recognized) {
            return Some(recognized.to_string());
        }
        let options: Vec<(String, String)> = self
            .values
            .iter()
            .cloned()
            .zip(self.names.iter().skip(1).cloned())
            .collect();
        hr_app::ocr::unique_option(&options, recognized)
    }

    fn control(&self, id: &'static str, disabled: bool) -> Select<Vec<String>> {
        Select::new(&self.state)
            .id(id)
            .w_full()
            .h(CONTROL_HEIGHT)
            .disabled(disabled)
    }
}

/// 一项下拉：说明在左上角，控件在下面；有错误时原因写在下面。
///
/// `locked` 为真时控件只读（例如修改档案时不在这里改的几项）。
pub fn pick_field(
    id: &'static str,
    label: &'static str,
    pick: &Pick,
    required: bool,
    locked: bool,
    error: Option<&str>,
) -> Field {
    field()
        .label(label)
        .required(required)
        .child(pick.control(id, locked))
        .when_some(error, |this, error| {
            // 画的时候才取主题色（字段构造函数手里没有 cx）
            let error = error.to_string();
            this.description_fn(move |_, cx| {
                crate::widgets::problem_line(problem_id(id), &error, cx)
            })
        })
}

/// 读表单时顺手收集问题：哪一项认不出来就记下"字段名 + 原因"，由页面写回表单就地显示。
pub struct FormReader<'a> {
    cx: &'a App,
    /// 界面自己查出来的问题：字段名和原因。
    pub errors: Vec<(&'static str, String)>,
}

impl<'a> FormReader<'a> {
    pub fn new(cx: &'a App) -> Self {
        Self {
            cx,
            errors: Vec::new(),
        }
    }

    /// 输入框里的文字，去掉首尾空白。
    pub fn text(&self, state: &Entity<InputState>) -> String {
        state.read(self.cx).value().trim().to_string()
    }

    /// 日期；留空当作没填。写得认不出来时记一条问题并返回 `None`。
    pub fn day(
        &mut self,
        state: &Entity<InputState>,
        field: &'static str,
        label: &str,
    ) -> Option<hr_domain::civil::Date> {
        let raw = self.text(state);
        if raw.is_empty() {
            return None;
        }
        match hr_domain::dates::parse_date_text(&raw) {
            Some(hr_domain::dates::ParsedDate::Day(date)) => Some(date),
            _ => {
                self.errors
                    .push((field, format!("{label}要写成 2026-03-15 这样的日期")));
                None
            }
        }
    }

    /// 必填的日期：留空或认不出来都记一条问题，并先用今天占位。
    ///
    /// 领域模型的日期字段不带"空"，所以认不出来时也要给出一个值；只要记了问题，
    /// 页面就不会拿这份内容去保存，占位的值到不了数据库。
    pub fn required_day(
        &mut self,
        state: &Entity<InputState>,
        field: &'static str,
        label: &str,
    ) -> hr_domain::civil::Date {
        self.day(state, field, label).unwrap_or_else(|| {
            if self.text(state).is_empty() {
                self.errors.push((field, format!("请填写{label}")));
            }
            hr_domain::clock::today()
        })
    }

    /// 必填的年份：留空或认不出来都记一条问题，并先用 0 占位（道理同 [`FormReader::required_day`]）。
    pub fn required_year(
        &mut self,
        state: &Entity<InputState>,
        field: &'static str,
        label: &str,
    ) -> i16 {
        self.year(state, field, label).unwrap_or_else(|| {
            if self.text(state).is_empty() {
                self.errors.push((field, format!("请填写{label}")));
            }
            0
        })
    }

    /// 年月；留空当作没填。写得认不出来时记一条问题并返回 `None`。
    pub fn month(
        &mut self,
        state: &Entity<InputState>,
        field: &'static str,
        label: &str,
    ) -> Option<hr_domain::dates::YearMonth> {
        let raw = self.text(state);
        if raw.is_empty() {
            return None;
        }
        match hr_domain::dates::YearMonth::parse(&raw) {
            Some(month) => Some(month),
            None => {
                self.errors
                    .push((field, format!("{label}要写成 2026-03 这样的年月")));
                None
            }
        }
    }

    /// 四位数的年份；留空当作没填。
    pub fn year(
        &mut self,
        state: &Entity<InputState>,
        field: &'static str,
        label: &str,
    ) -> Option<i16> {
        let raw = self.text(state);
        if raw.is_empty() {
            return None;
        }
        match raw.parse::<i16>() {
            Ok(year) if (1900..=9999).contains(&year) => Some(year),
            _ => {
                self.errors
                    .push((field, format!("{label}要写成 2026 这样的四位数年份")));
                None
            }
        }
    }

    /// 金额（元）；留空当作没填。返回的是"分"。
    pub fn cents(
        &mut self,
        state: &Entity<InputState>,
        field: &'static str,
        label: &str,
    ) -> Option<i64> {
        match hr_domain::money::parse_cents(&self.text(state)) {
            Ok(cents) => cents,
            Err(error) => {
                self.errors.push((field, format!("{label}：{error}")));
                None
            }
        }
    }
}

/// 页面请外壳去做的事。页面不认识外壳，跳转一律把请求交给外壳登记的回调（[`Navigator`]）。
pub enum Go {
    /// 切到某个页面。
    Page(Page),
    /// 到员工档案打开某人，并停在指定的页签。
    Employee(EmployeeId, DetailTab),
    /// 到「状态变动」给某人办理。
    StatusChange(EmployeeId),
    /// 到「薪酬标准」查这个人的标准。
    SalaryStandard(EmployeeId),
}

/// 页面把跳转请求交给外壳的通道。带上窗口：外壳要让某个页面选中一个人时，得往那个页面的下拉里写。
pub type Bridge = Rc<dyn Fn(Go, &mut Window, &mut App)>;

/// 页面里的跳转出口。外壳建好之后把回调登记进来（`connect`），之前调用 `go` 什么也不发生。
#[derive(Default)]
pub struct Navigator {
    bridge: Option<Bridge>,
}

impl Navigator {
    pub fn connect(&mut self, bridge: Bridge) {
        self.bridge = Some(bridge);
    }

    pub fn go(&self, to: Go, window: &mut Window, cx: &mut App) {
        if let Some(bridge) = &self.bridge {
            bridge(to, window, cx);
        }
    }
}

/// 一个下拉：每项是一个编码和它的名称，读出来的是编码。
///
/// 和 [`Pick`] 不同，这里没有"（未填）"：第一项就是第一个可选项，用在必须选一个的地方
/// （变动为哪种状态、离职原因）。选项可以整批换（[`Choice::replace`]），用在一个下拉跟着
/// 另一个下拉变的场合。
pub struct Choice {
    state: Entity<SelectState<Vec<String>>>,
    /// 各项对应的编码，顺序与下拉一致。
    codes: Vec<String>,
    /// 各项显示的名称，顺序与下拉一致。
    names: Vec<String>,
}

impl Choice {
    /// `selected` 是一开始选中的编码；没给或不在选项里时选第一项。选项是空的时候下拉里什么都没有。
    pub fn new(
        options: &[(String, String)],
        selected: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let state = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let mut choice = Self {
            state,
            codes: Vec::new(),
            names: Vec::new(),
        };
        choice.replace(options, selected, window, cx);
        choice
    }

    /// 换一批选项；`selected` 是要选中的编码，不在新选项里时选第一项。
    pub fn replace(
        &mut self,
        options: &[(String, String)],
        selected: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let names: Vec<String> = options.iter().map(|(_, name)| name.clone()).collect();
        let ix = selected
            .and_then(|code| options.iter().position(|(value, _)| value == code))
            .or(if options.is_empty() { None } else { Some(0) });
        self.codes = options.iter().map(|(code, _)| code.clone()).collect();
        self.names = names.clone();
        self.state.update(cx, |state, cx| {
            state.set_items(names, window, cx);
            state.set_selected_index(ix.map(IndexPath::new), window, cx);
        });
    }

    /// 选中的编码；没有选项时是 `None`。
    pub fn code(&self, cx: &App) -> Option<String> {
        let ix = self.state.read(cx).selected_index(cx)?.row;
        self.codes.get(ix).cloned()
    }

    /// 选中项显示的名称；没有选项时是空串。
    pub fn name(&self, cx: &App) -> String {
        let ix = self.state.read(cx).selected_index(cx).map(|ix| ix.row);
        ix.and_then(|ix| self.names.get(ix).cloned())
            .unwrap_or_default()
    }

    /// 按编码选中一项（界面测试用）；没有这个编码时什么都不动。
    pub fn select(&self, code: &str, window: &mut Window, cx: &mut App) {
        if let Some(ix) = self.codes.iter().position(|found| found == code) {
            self.state.update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::new(ix)), window, cx)
            });
        }
    }

    /// 下拉的实体：要订阅它的选择事件时用。
    pub fn entity(&self) -> &Entity<SelectState<Vec<String>>> {
        &self.state
    }

    /// 下拉控件：铺满所在的一栏。`id` 在同一屏里不能重复，一行一个下拉时把行号拼进去。
    pub fn control(&self, id: impl Into<ElementId>) -> Select<Vec<String>> {
        Select::new(&self.state).id(id).w_full().h(CONTROL_HEIGHT)
    }
}

/// 一项必选的下拉：说明在左上角，控件在下面；有错误时原因写在下面。
pub fn choice_field(
    id: &'static str,
    label: &'static str,
    choice: &Choice,
    error: Option<&str>,
) -> Field {
    field()
        .label(label)
        .required(true)
        .child(choice.control(id))
        .when_some(error, |this, error| {
            // 画的时候才取主题色（字段构造函数手里没有 cx）
            let error = error.to_string();
            this.description_fn(move |_, cx| {
                crate::widgets::problem_line(problem_id(id), &error, cx)
            })
        })
}

// ---------- 带搜索框的下拉 ----------

/// 带搜索框的下拉（`Select`）用的数据源：每一项是一段文字。
///
/// 下拉的数据源要是普通列表（`Vec<String>`），搜索框就是摆设：组件库只给 `SearchableVec` 做了筛选
/// （`searchable_list/vec.rs`；2026-12-26 使用者在个税资料页的人员下拉里发现，当时十个带搜索框的下拉都是这样）。
/// 凡是 `.searchable(true)` 的下拉，数据源一律用它，整批换选项写 `set_items(SearchableNames::new(..))`。
/// 取值只有几项、不带搜索框的下拉不受影响。
///
/// 搜索后选中一项，组件库会清掉搜索词、把选中项换算回完整列表里的位置（`select.rs` 确认选择的回调里），
/// 所以按位置读选中项（`selected_index`）的页面不用改；回归测试在 `tests/searchable_select.rs`。
pub type SearchableNames = SearchableVec<String>;

/// 建一个以 [`SearchableNames`] 为数据源的下拉状态，不带搜索框：`labels` 是各项的文字，`selected` 是一开始停在第几项
/// （`None` 是什么都不选）。带搜索框的用 [`searchable_select`]。
pub fn names_select(
    labels: Vec<String>,
    selected: Option<usize>,
    window: &mut Window,
    cx: &mut Context<SelectState<SearchableNames>>,
) -> SelectState<SearchableNames> {
    SelectState::new(
        SearchableNames::new(labels),
        selected.map(IndexPath::new),
        window,
        cx,
    )
}

/// 建一个带搜索框的下拉状态（输入关键字后只剩匹配的项）。参数同 [`names_select`]。
pub fn searchable_select(
    labels: Vec<String>,
    selected: Option<usize>,
    window: &mut Window,
    cx: &mut Context<SelectState<SearchableNames>>,
) -> SelectState<SearchableNames> {
    names_select(labels, selected, window, cx).searchable(true)
}

// ---------- 可搜索的多选框 ----------

/// 多选框下拉底部脚上的两个文字按钮（[`pick_many_field`] 的 `footer`）：把搜索框此刻筛出来的人都选上、全部取消选中
/// （二期一次性发放的"人员"一栏，界面分册 5.3）。
///
/// 编号和文字由调用方定（同一屏里不能重复）；点击做的事在这里——选中的状态只存在组件库的下拉里，外面不另记一份。
/// `None` 就不画脚（下拉里没有这一条分隔线）。
#[derive(Debug, Clone)]
pub struct PickManyFooter {
    pub select_all_id: &'static str,
    pub select_all_text: &'static str,
    pub clear_id: &'static str,
    pub clear_text: &'static str,
}

/// 可搜索的多选框：一次选很多人。组件库的 `Combobox`（多选、可搜索），一期没有用过它。
///
/// 选项和 [`Pick`] 一样是"编码 + 名称"，读出来的是编码。下拉里按名称搜（不分大小写的包含），点一项是勾上或取消，
/// 下拉不关，按 Esc 或点外面才关。组件库按**名称**认每一项，所以同一组选项里名称不能重复（选人时名称带着工号：
/// "姓名（工号）· 部门"）。
///
/// 数据源用组件库的 `SearchableVec<String>`（原因见 [`SearchableNames`]）：分册 0.4 写的 `Vec<String>` 也实现了数据源的接口，
/// 但它的搜索是空操作（`searchable_list/vec.rs` 里只有 `SearchableVec` 真的筛选），搜索框会成了摆设。
///
/// 保存时从 [`Self::values`] 现读，不靠事件记住的值：程序里改选中项（[`Self::set_values`]、脚上的"全选"）不发事件
/// （`AGENTS.md` 第 10 节"程序填值不发事件"）；要知道选中变了，订阅事件之外还得盯着它的实体（`observe`）。
pub struct PickMany {
    state: Entity<ComboboxState<SearchableVec<String>>>,
    /// 各项的编码和名称，顺序与下拉一致。
    options: Vec<(String, String)>,
    /// 一项都没选时触发框里的提示。
    placeholder: &'static str,
}

impl PickMany {
    /// `options` 是"（编码, 名称）"，一开始一项都没选。
    pub fn new(options: &[(String, String)], window: &mut Window, cx: &mut App) -> Self {
        let titles: Vec<String> = options.iter().map(|(_, title)| title.clone()).collect();
        let state = cx.new(|cx| {
            ComboboxState::new(SearchableVec::new(titles), Vec::new(), window, cx)
                .multiple(true)
                .searchable(true)
        });
        Self {
            state,
            options: options.to_vec(),
            placeholder: "请选择，可输入关键字查找",
        }
    }

    /// 一项都没选时触发框里的提示。
    pub fn placeholder(mut self, placeholder: &'static str) -> Self {
        self.placeholder = placeholder;
        self
    }

    /// 选中的编码，按选项的先后（不是点的先后）。
    pub fn values(&self, cx: &App) -> Vec<String> {
        let selected = self.state.read(cx).selected_values();
        self.options
            .iter()
            .filter(|(_, title)| selected.contains(title))
            .map(|(value, _)| value.clone())
            .collect()
    }

    /// 程序里改选中（界面测试、被拒之后把某个人去掉）：不发事件，也不清搜索框之外的别的东西。不在选项里的编码忽略。
    pub fn set_values(&mut self, values: &[String], window: &mut Window, cx: &mut App) {
        // 组件库按值找位置，只在搜索框此刻筛出来的里面找：先把搜索框清空，才找得到每一项
        let titles: Vec<String> = self
            .options
            .iter()
            .filter(|(value, _)| values.contains(value))
            .map(|(_, title)| title.clone())
            .collect();
        self.state.update(cx, |state, cx| {
            state.set_selected_values(&titles, window, cx)
        });
    }

    /// 全部取消选中（下拉底部脚上的"清空"）。组件库会为它发一次"选中变了"的事件。
    pub fn clear(&mut self, cx: &mut App) {
        self.state.update(cx, |state, cx| state.clear_selection(cx));
    }

    /// 把光标送到多选框上。
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }

    /// 它的状态实体：要订阅"选中变了"的事件、或者盯着它的实体时用。
    pub fn entity(&self) -> &Entity<ComboboxState<SearchableVec<String>>> {
        &self.state
    }

    /// 触发框根节点的元素编号：组件库给多选框写死的编号（"multi-combo-box" 加状态实体的编号，同屏几个多选框不会重复）。
    /// 界面测试点它展开下拉、读它展开没有（`expanded()`）。
    pub fn trigger_id(&self) -> ElementId {
        ElementId::from(("multi-combo-box", self.state.entity_id()))
    }

    /// 多选框控件：触发框只有一行高（选了三十个人也不会把表单撑高，完整的名单展开下拉看），右边画下拉箭头
    /// （自己画了触发框之后组件库不再画箭头，见组件库 `combobox.rs` 的 `render`）；`locked` 时只读；`footer` 是下拉底部的脚。
    fn control(&self, locked: bool, footer: Option<&PickManyFooter>) -> impl IntoElement {
        Combobox::new(&self.state)
            .placeholder(self.placeholder)
            .search_placeholder("输入关键字查找")
            .disabled(locked)
            .cleanable(false)
            .render_trigger(move |trigger, _, cx| trigger_body(trigger, locked, cx))
            .when_some(footer.cloned(), |combobox, footer| {
                let state = self.state.clone();
                let titles: Rc<[String]> = self
                    .options
                    .iter()
                    .map(|(_, title)| title.clone())
                    .collect();
                combobox.footer(move |_, _| footer_row(&state, &titles, &footer))
            })
            // 控件统一高度（`metrics::CONTROL_HEIGHT`）；组件库按"根字号 × 倍数"算，默认只有 32px
            .h(CONTROL_HEIGHT)
    }
}

/// 触发框里的那一行：没选是提示（次要色）；选了写"已选 N 人：某一、某二…"（`locked` 时只写选中的那些，前面不加"已选"）。
/// 整行不换行、超出裁掉——选的人再多也只有一行。
fn trigger_body(
    trigger: &gpui_kit::component::combobox::ComboboxTriggerContext<'_, SearchableVec<String>>,
    locked: bool,
    cx: &App,
) -> Div {
    let selected: Vec<&str> = trigger
        .selection()
        .iter()
        .map(|(_, title)| title.as_str())
        .collect();
    let empty = selected.is_empty();
    let text: SharedString = if empty {
        trigger
            .placeholder()
            .cloned()
            .unwrap_or_else(|| "请选择".into())
    } else if locked {
        selected.join("、").into()
    } else {
        format!("已选 {} 人：{}", selected.len(), selected.join("、")).into()
    };
    div()
        .w_full()
        .min_w_0()
        .h_flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(empty, |line| line.text_color(cx.theme().muted_foreground))
                .child(text.clone())
                // 触发框里的文字登记给界面测试：测试读得到"已选几人、画的是谁"
                .test_text(text),
        )
        .child(Caret::new(trigger.size()).text_color(cx.theme().muted_foreground))
}

/// 下拉底部的脚：左边"全选筛选出来的人"、右边"清空"。
fn footer_row(
    state: &Entity<ComboboxState<SearchableVec<String>>>,
    titles: &[String],
    footer: &PickManyFooter,
) -> Div {
    let select_all = {
        let state = state.clone();
        let titles = titles.to_vec();
        standard_button(footer.select_all_id)
            .ghost()
            .label(footer.select_all_text)
            .on_click(move |_, _, cx| {
                state.update(cx, |state, cx| select_filtered(state, &titles, cx));
            })
    };
    let clear = {
        let state = state.clone();
        standard_button(footer.clear_id)
            .ghost()
            .label(footer.clear_text)
            .on_click(move |_, _, cx| state.update(cx, |state, cx| state.clear_selection(cx)))
    };
    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .px_2()
        .py_1()
        .child(select_all)
        .child(clear)
}

/// 把搜索框此刻筛出来的人都选上。筛法照组件库对文字项的规矩（不分大小写的包含），和下拉自己筛出来的一行一行对得上；
/// 下拉里的位置是"筛出来之后的第几个"，所以边数边记。
///
/// 这里只加不减：已经选着的、此刻被筛掉的人不动（"全选筛选出来的人"是往选中里添，不是换成筛出来的这些）。
fn select_filtered(
    state: &mut ComboboxState<SearchableVec<String>>,
    titles: &[String],
    cx: &mut Context<ComboboxState<SearchableVec<String>>>,
) {
    // 下拉按去掉首尾空白的文字筛（组件库 `ListState` 的搜索），这里也去掉
    let query = state.query(cx).trim().to_string();
    let mut shown = 0usize;
    for title in titles {
        // 写全限定名：`str` 自带一个同名的 `matches`（返回迭代器），点号调到的是它
        if SearchableListItem::matches(title, &query) {
            state.add_selected_index(IndexPath::new(shown), cx);
            shown += 1;
        }
    }
}

/// 一项可搜索的多选：说明在左上角，控件在下面（标准高度）；有错误时原因写在下面。
///
/// `locked` 为真时控件只读（例如修改一笔补差时人员锁定成那一个人）；`footer` 给了就在下拉底部画两个文字按钮。
/// `id` 是控件外面那层容器的编号（触发框自己的编号是组件库定的，见 [`PickMany::trigger_id`]），出错说明的编号
/// 由它拼出来。返回的是 `Field`，只能作为 `Form::new().columns(n).child(..)` 的子元素。
pub fn pick_many_field(
    id: &'static str,
    label: &'static str,
    pick: &PickMany,
    required: bool,
    locked: bool,
    error: Option<&str>,
    footer: Option<&PickManyFooter>,
) -> Field {
    field()
        .label(label)
        .required(required)
        .child(
            div()
                .id(id)
                .test_support()
                .w_full()
                .h(CONTROL_HEIGHT)
                .child(pick.control(locked, footer)),
        )
        .when_some(error, |this, error| {
            // 画的时候才取主题色（字段构造函数手里没有 cx）
            let error = error.to_string();
            this.description_fn(move |_, cx| {
                crate::widgets::problem_line(problem_id(id), &error, cx)
            })
        })
}

/// 组织信息的可选项（编号或编码的文字形式，加名称），给各类表单的下拉用。
pub struct OrgOptions {
    pub departments: Vec<(String, String)>,
    pub positions: Vec<(String, String)>,
    pub grades: Vec<(String, String)>,
    pub categories: Vec<(String, String)>,
}

/// 选项里只留启用的那些，再补上 `current` 现在用的那一项（标上"已停用"）。
///
/// 不补的话，下拉里找不到现在用的那一项，一保存就被当成清空了。
pub fn with_current(
    all: Vec<(String, String, bool)>,
    current: Option<&str>,
) -> Vec<(String, String)> {
    let mut options: Vec<(String, String)> = all
        .iter()
        .filter(|(_, _, active)| *active)
        .map(|(code, name, _)| (code.clone(), name.clone()))
        .collect();
    if let Some(current) = current
        && let Some((code, name, _)) = all.iter().find(|(code, _, _)| code == current)
        && !options.iter().any(|(value, _)| value == current)
    {
        options.push((code.clone(), format!("{name}（已停用）")));
    }
    options
}

/// 某一种组织档案的全部条目：编号（文字）、名称、是否启用。
pub fn listed<T>(
    items: Vec<T>,
    parts: impl Fn(T) -> (String, String, bool),
) -> Vec<(String, String, bool)> {
    items.into_iter().map(parts).collect()
}

/// 名册的一列在界面上用的说明（导入第二步的下拉、名册预览的表头、选列对话框）。
///
/// 两层表头的列把上一层写在前面（"内退月生活费 · 税前金额"）；表头文字和别的列重复时
/// （在职名册的两列"毕业院校和专业"），用各自左边那列的学历类型区分开，再分不出就带上列的键。
pub fn roster_label(columns: &[RosterColumn], ix: usize) -> String {
    let column = &columns[ix];
    let base = match column.group {
        Some(group) => format!("{group} · {}", column.header),
        None => column.header.clone(),
    };
    let duplicated = columns
        .iter()
        .filter(|other| other.group == column.group && other.header == column.header)
        .count()
        > 1;
    if !duplicated {
        return base;
    }
    // 两列"毕业院校和专业"各自跟在"全日制学历学位 / 在职学历学位"后面，键是"<学历列的键>_school"
    let owner = columns
        .get(ix.wrapping_sub(1))
        .filter(|previous| column.key == format!("{}_school", previous.key));
    match owner {
        Some(previous) => format!("{base}（{}）", previous.header),
        None => format!("{base}（{}）", column.key),
    }
}

impl OrgOptions {
    /// 读出启用的部门、职务、职级、人员类别，再加上 `current` 现在用的那几项。
    pub fn load(
        service: &HrService,
        current: &hr_domain::model::EmployeeInput,
    ) -> Result<Self, AppError> {
        let departments = listed(service.departments()?, |item| {
            (
                item.id.0.to_string(),
                item.name,
                item.status == hr_app::ItemStatus::Active,
            )
        });
        let positions = listed(service.positions()?, |item| {
            (
                item.id.0.to_string(),
                item.name,
                item.status == hr_app::ItemStatus::Active,
            )
        });
        let grades = listed(service.job_grades()?, |item| {
            (
                item.id.0.to_string(),
                item.name,
                item.status == hr_app::ItemStatus::Active,
            )
        });
        let categories = listed(
            service.dictionary_items(hr_domain::model::codes::dict::PERSON_CATEGORY)?,
            |item| (item.code, item.name, item.enabled),
        );
        Ok(Self {
            departments: with_current(
                departments,
                current.department_id.map(|id| id.0.to_string()).as_deref(),
            ),
            positions: with_current(
                positions,
                current.position_id.map(|id| id.0.to_string()).as_deref(),
            ),
            grades: with_current(
                grades,
                current.job_grade_id.map(|id| id.0.to_string()).as_deref(),
            ),
            categories: with_current(categories, current.category_code.as_deref()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 对话框的按钮文字必须短：Windows 上 `prompt` 就是确定按钮上的字，长了按钮放不下、像没有一样。
    #[test]
    fn file_dialog_button_labels_stay_short() {
        for options in [pick_files(false), pick_files(true), pick_folder()] {
            let label = options.prompt.expect("有按钮文字");
            assert!(label.chars().count() <= 6, "按钮文字太长：{label}");
        }
        assert!(pick_files(false).files && !pick_files(false).directories);
        assert!(!pick_folder().files && pick_folder().directories);
    }
}
