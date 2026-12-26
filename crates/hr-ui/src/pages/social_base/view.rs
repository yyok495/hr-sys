//! 缴费基数页面的展示装配：列表的行和汇总、页头和卡片、筛选行、底部操作行，以及"新增 / 修改缴费基数"
//! 对话框的内容。
//!
//! 这里只摆现成的东西，不给任何数做计算：金额用 `hr_domain::money::format_cents` 摆出来；"上年度月平均
//! 应发"的合计、月数和算不出的原因来自服务层的 [`PrevYearAvg`]，原样显示。"用参考值填入"只是把参考值
//! 抄进基数一栏，填完仍可修改——采不采用由使用者定。
//!
//! 页面的状态、取数和调服务层在 [`super`]。对话框的内容 [`BaseForm`] 只管收集输入和显示就地提示，
//! 点"保存"之后的事交给页面。

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::{Field, Form, field};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme, Disableable, IndexPath, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, TestSupportExt, Window, div, px,
};

use hr_app::pay::social::{FIELD_AMOUNT, FIELD_EMPLOYEE, FIELD_END_MONTH};
use hr_app::pay::view::{PrevYearAvg, SocialBaseRow};
use hr_app::{EmployeeId, HrService};
use hr_domain::Issues;
use hr_domain::dates::YearMonth;
use hr_domain::money::format_cents;
use hr_domain::pay_model::{SocialBase, SocialBaseId, SocialKind};

use crate::grid::{self, GridCell, GridColumn, TagKind};
use crate::metrics::{CONTROL_HEIGHT, standard_button};
use crate::support::{
    Choice, FormReader, MonthFieldState, SearchableNames, choice_field, content_changed, hint_id,
    month_control, month_field, names_select, problem_id, text_input,
};
use crate::widgets;

use super::{DEPARTMENT_WIDTH, KEYWORD_WIDTH, KIND_WIDTH, SocialBasePage};

/// 底部操作行左边的那一句。
const FOOTER_HINT: &str =
    "单击一段后可以修改、作废（作废要填原因）。已封账月份存的基数不变，改了只影响之后的月份。";

// ---------------------------------------------------------------------------
// 列表：行、排序
// ---------------------------------------------------------------------------

/// 列表的列。基准宽度按 1366 × 768 下表格的实际宽度（约 1080px）定，合计 1064px：
/// 基准宽度之和超过表格宽度时各列不缩、出横向滚动条（`table_fit`），最右的列会被挤出可视区；
/// 表格更宽时多出来的宽度按基准宽度的比例分给各列。
pub(super) const COLUMNS: [GridColumn; 11] = [
    GridColumn::new("employee_no", "工号", 86.),
    GridColumn::new("name", "姓名", 72.),
    GridColumn::new("department", "部门", 100.),
    GridColumn::new("kind", "险种", 92.),
    GridColumn::right("base", "缴费基数", 112.),
    GridColumn::right("start", "自", 88.),
    GridColumn::right("end", "至", 88.),
    GridColumn::right("avg", "上年度月平均应发", 112.),
    GridColumn::new("ref_note", "参考值说明", 150.),
    GridColumn::new("note", "备注", 88.),
    GridColumn::new("status", "状态", 76.),
];

/// 把服务层给的行排成列表的顺序：按工号，同一个人的挨在一起；同一个人里险种按参保信息页的显示顺序、
/// 各自按"自"从新到旧，已作废的排在同一组最后。
pub(super) fn sort_rows(rows: &mut [SocialBaseRow]) {
    let kind_order = |kind: SocialKind| {
        SocialKind::ALL
            .iter()
            .position(|found| *found == kind)
            .unwrap_or(usize::MAX)
    };
    rows.sort_by(|left, right| {
        left.employee_no
            .cmp(&right.employee_no)
            .then_with(|| kind_order(left.base.kind).cmp(&kind_order(right.base.kind)))
            .then_with(|| right.base.start_month.cmp(&left.base.start_month))
            .then_with(|| left.base.voided.cmp(&right.base.voided))
    });
}

/// 摆进表格的行，顺序同显示的行。已作废的段整行用次要色（灰掉），只留"已作废"的标签。
pub(super) fn grid_rows(shown: &[SocialBaseRow]) -> Vec<Vec<GridCell>> {
    shown
        .iter()
        .map(|row| {
            let base = &row.base;
            let voided = base.voided;
            // 已作废的段文字用次要色
            let text = |value: String| {
                if voided {
                    GridCell::Muted(value)
                } else {
                    GridCell::text(value)
                }
            };
            let end = base
                .end_month
                .map_or_else(|| "一直有效".to_string(), |month| month.display());
            let status = if voided {
                GridCell::Tag(TagKind::Danger, "已作废".to_string())
            } else {
                GridCell::Tag(TagKind::Success, "有效".to_string())
            };
            let (avg, ref_note) = reference_cells(&row.prev_year_avg);
            let amount = |voided: bool, cents: i64| {
                if voided {
                    GridCell::Muted(format_cents(cents))
                } else {
                    GridCell::Number(format_cents(cents))
                }
            };
            vec![
                if voided {
                    GridCell::Muted(row.employee_no.clone())
                } else {
                    GridCell::Mono(row.employee_no.clone())
                },
                text(row.name.clone()),
                text(row.department.clone()),
                text(base.kind.label().to_string()),
                amount(voided, base.base_cents),
                text(base.start_month.display()),
                text(end),
                avg,
                ref_note,
                GridCell::Muted(base.note.clone()),
                status,
            ]
        })
        .collect()
}

/// 参考值列的两格：月平均（没有是"—"）和旁边的说明（合计、月数，或算不出的原因）。
///
/// 算不出的原因取服务层说明的头一句，压缩成短词摆进格子里；完整的说明在修改对话框里能看到
/// （`PrevYearAvg.note` 的两种句式由服务层的单元测试盯着）。
fn reference_cells(avg: &PrevYearAvg) -> (GridCell, GridCell) {
    match avg.avg_cents {
        Some(cents) => (
            GridCell::Number(format_cents(cents)),
            GridCell::Muted(format!(
                "合计 {} · {} 个月",
                format_cents(avg.total_cents),
                avg.months
            )),
        ),
        None => (GridCell::Empty, GridCell::Muted(reference_reason(avg))),
    }
}

/// 算不出参考值时的短原因（摆进格子的一句；完整的在对话框里）。
fn reference_reason(avg: &PrevYearAvg) -> String {
    if avg.note.contains("还没有已封账") {
        format!("{}年无已封账月份", avg.year)
    } else if avg.note.contains("没有这个人的应发工资记录") {
        format!("{}年无他的应发记录", avg.year)
    } else {
        // 服务层以后加了别的说明：原样给出，太长时截到格子里放得下的样子（按字符不按字节）
        const MAX: usize = 14;
        let mut text: String = avg.note.chars().take(MAX).collect();
        if avg.note.chars().count() > MAX {
            text.push('…');
        }
        text
    }
}

/// 确认框里指明作废的是哪一段："某某（工号）的养老保险缴费基数：自 2027-01 起至 2027-12（4,403.00）。"
/// 作废确认框里可以写金额（它不是操作日志；日志由服务层记，那边不写）。
pub(super) fn segment_line(row: &SocialBaseRow) -> String {
    let base = &row.base;
    let period = base.end_month.map_or_else(
        || format!("自 {} 起一直有效", base.start_month.display()),
        |end| format!("自 {} 起至 {}", base.start_month.display(), end.display()),
    );
    format!(
        "{}（{}）的{}缴费基数：{period}，{}。",
        row.name,
        row.employee_no,
        base.kind.label(),
        format_cents(base.base_cents)
    )
}

// ---------------------------------------------------------------------------
// 页面的绘制
// ---------------------------------------------------------------------------

impl Render for SocialBasePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(self.render_header(cx))
            .child(self.render_card(cx))
    }
}

impl SocialBasePage {
    /// 页头：大标题加一句说明。和 `widgets::page_header` 一个样子，只是多了给测试定位的编号。
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .flex_shrink_0()
            .v_flex()
            .gap_1()
            .child(
                div()
                    .id("sb-title")
                    .test_support()
                    .text_size(crate::metrics::TITLE_SIZE)
                    .line_height(px(28.))
                    .font_semibold()
                    .child("缴费基数"),
            )
            .child(
                div()
                    .id("sb-subtitle")
                    .test_support()
                    .text_sm()
                    .text_color(muted)
                    .child(self.subtitle()),
            )
            .into_any_element()
    }

    /// 卡片：标题行（汇总、右上角的两个按钮）、筛选行、取数失败的说明、表格或空状态、底部操作行。
    fn render_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let summary = div()
            .id("sb-summary")
            .test_support()
            .min_w_0()
            .text_xs()
            .text_color(muted)
            .child(self.summary_text());
        // 规范约定：新增在右上。批量调整是次要操作，新增是主操作
        let actions = div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                div().h_flex().child(
                    standard_button("sb-batch")
                        .secondary()
                        .label("批量调整…")
                        .on_click(cx.listener(|this, _, window, cx| this.open_batch(window, cx))),
                ),
            )
            .child(
                div().h_flex().child(
                    standard_button("sb-add")
                        .primary()
                        .label("新增…")
                        .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx))),
                ),
            );
        let mut card = widgets::card(cx)
            .flex_1()
            .min_h_0()
            .child(widgets::card_header_actions_with(
                "缴费基数",
                summary,
                actions,
            ))
            .child(self.render_filters(cx));
        if let Some(error) = &self.load_error {
            card = card.child(widgets::error_banner(error, cx));
        }
        if self.shown.is_empty() {
            // 取不到数的时候只留说明条（原因写在条上），不再叠一句"还没有缴费基数"
            if self.load_error.is_none() {
                card = card.child(
                    div()
                        .id("sb-empty")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .child(self.empty_state()),
                );
            }
        } else {
            // 表格直接放在卡片里（`grid::host` 自带撑满高度），外面不再套容器，表格才有高度
            card = card
                .child(grid::host(&self.table, &cx.entity()))
                .child(self.render_footer(cx));
        }
        card.into_any_element()
    }

    /// 筛选行：部门、险种、姓名或工号的关键字，加"含作废"的勾选框。
    fn render_filters(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .h_flex()
            .items_end()
            .gap_4()
            .flex_wrap()
            .px_4()
            .pb_3()
            .flex_shrink_0()
            .child(widgets::field(
                "部门",
                div().w(DEPARTMENT_WIDTH).child(
                    Select::new(&self.department_pick)
                        .id("sb-dept")
                        .h(CONTROL_HEIGHT),
                ),
                cx,
            ))
            .child(widgets::field(
                "险种",
                div().w(KIND_WIDTH).child(self.kind.control("sb-kind")),
                cx,
            ))
            .child(widgets::field(
                "姓名或工号",
                div()
                    .w(KEYWORD_WIDTH)
                    .child(text_input(&self.keyword, "sb-keyword", false, cx)),
                cx,
            ))
            .child(
                div()
                    .id("sb-voided-toggle")
                    .test_support()
                    .h_flex()
                    .items_center()
                    .pb_1()
                    .child(
                        Checkbox::new("sb-show-voided")
                            .label("含作废")
                            .checked(self.show_voided)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.show_voided = *checked;
                                this.refetch(cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    /// 没有可列的段时卡片中间的说明：按筛选条件说清楚是"还没有人登记"还是"筛选条件下没有"。
    fn empty_state(&self) -> AnyElement {
        let description = if self.filter_active {
            "没有符合筛选条件的缴费基数。换个险种或部门试试；勾上「含作废」可以看到已作废的记录。"
                .to_string()
        } else {
            "还没有登记缴费基数。点右上角的「新增…」给员工登记，或「批量调整…」按部门一次调整。"
                .to_string()
        };
        widgets::empty_state(IconName::Calculator, "还没有缴费基数。", &description, None)
    }

    /// 底部操作行：左边一句怎么操作，右边"作废…""修改…"（都要先选中一段）。
    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = self.selected_row();
        let voided = selected.is_some_and(|row| row.base.voided);
        let ready = selected.is_some() && !voided;
        // 没选中时两个按钮都禁用，停上去提示先在表里单击一段；选中的是已作废的段时也不能再改
        let tooltip = if voided {
            "这一段已经作废，不能再修改或作废"
        } else {
            "先在表里单击一段"
        };
        div()
            .id("sb-footer")
            .test_support()
            .px_4()
            .py_2()
            .flex_shrink_0()
            .h_flex()
            .items_center()
            .gap_2()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("sb-hint")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(FOOTER_HINT),
            )
            .child(
                crate::metrics::quiet_danger_button("sb-void", cx)
                    .label("作废…")
                    .disabled(!ready)
                    .when(!ready, |button| button.tooltip(tooltip))
                    .on_click(cx.listener(|this, _, window, cx| this.open_void(window, cx))),
            )
            .child(
                standard_button("sb-edit")
                    .primary()
                    .label("修改…")
                    .disabled(!ready)
                    .when(!ready, |button| button.tooltip(tooltip))
                    .on_click(cx.listener(|this, _, window, cx| this.open_edit(window, cx))),
            )
            .into_any_element()
    }
}

impl SocialBasePage {
    // 空状态的文案由 `filter_active` 决定（在 `show` 里按此刻的筛选条件算好），这里不再读控件。
}

// ---------------------------------------------------------------------------
// 新增 / 修改缴费基数（对话框 `sb-form`）
// ---------------------------------------------------------------------------

/// "自（起始月份）"一栏的字段名（服务层对这一栏没有专门的常量：空着、认不出的月份在界面就拦下了）。
pub const FIELD_START_MONTH: &str = "start_month";

/// 出错说明里对"自"一栏的叫法（和 `FormReader` 拼出来的一句话一致）。
const FROM_LABEL: &str = "起始月份";
/// 出错说明里对"至"一栏的叫法。
const TO_LABEL: &str = "截止月份";

/// 表单里填好的一段缴费基数（还没交给服务层）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub employee: EmployeeId,
    pub kind: SocialKind,
    /// 基数，单位"分"。
    pub base_cents: i64,
    pub start: YearMonth,
    pub end: Option<YearMonth>,
    pub note: String,
}

/// 界面自己查出来的表单问题：字段名和原因（写回表单、画在字段下面）。
pub type FieldProblems = Vec<(&'static str, String)>;

/// 人员下拉、新增表单的"人员"里的一项：员工编号、姓名、部门和摆出来的文字（"姓名（工号）· 部门"）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonOption {
    pub id: EmployeeId,
    pub name: String,
    pub employee_no: String,
    pub department: String,
    /// 摆出来的文字。
    pub label: String,
}

/// 下拉里摆一个人的样子（只列在册的）。
pub(super) fn person_option(
    id: EmployeeId,
    name: &str,
    employee_no: &str,
    department: &str,
) -> PersonOption {
    PersonOption {
        id,
        name: name.to_string(),
        employee_no: employee_no.to_string(),
        department: department.to_string(),
        label: format!("{name}（{employee_no}）· {department}"),
    }
}

/// 险种下拉里的项：存库的文字和名称。
const KIND_OPTIONS: [(&str, &str); 6] = [
    (SocialKind::Pension.as_str(), "养老保险"),
    (SocialKind::Medical.as_str(), "医疗保险"),
    (SocialKind::Unemployment.as_str(), "失业保险"),
    (SocialKind::Maternity.as_str(), "生育保险"),
    (SocialKind::Injury.as_str(), "工伤保险"),
    (SocialKind::Hpf.as_str(), "住房公积金"),
];

/// 新增 / 修改缴费基数的对话框内容。
///
/// 只管收集输入和显示就地提示；保存由页面去做，被拒时页面把问题写回来：按字段的问题画在字段下面，
/// 不属于某个字段的（同人同险种的段重叠……）画在整个表单下面。
pub struct BaseForm {
    /// 正在修改的那一段；新增时是 `None`。
    editing: Option<SocialBase>,
    /// 选人的下拉：新增时是在册的员工（可搜索），修改时只有这个人一项、控件锁定。
    people: Entity<SelectState<SearchableNames>>,
    /// 下拉各项对应的人，顺序与下拉一致。
    options: Vec<PersonOption>,
    /// 险种下拉（修改时不能换险种，画面上只显示文字）。
    kind: Choice,
    amount: Entity<InputState>,
    from: Entity<MonthFieldState>,
    to: Entity<MonthFieldState>,
    note: Entity<TextareaState>,
    /// 服务层句柄：选中的人变了之后取他的"上年度月平均应发"参考值。
    service: Arc<HrService>,
    /// 选中的人的参考值；还没取到（没选人）是 `None`。
    reference: Option<Result<PrevYearAvg, String>>,
    /// 界面自己查出来的问题。
    errors: FieldProblems,
    /// 不属于某个字段的问题，写在表单最下面。
    problem: Option<String>,
    /// 服务层把这一段当成一个整体拒绝（同人同险种的段重叠……）：说明写在表单下面，两个月份栏描红。
    segment_conflict: bool,
}

/// 金额输入框里的初值："分"写成不带千分位的元（`150000.00`）。带千分位的数在输入框里删改起来别扭
/// （删掉一位，逗号还留在原处）。只是整数上的换算，不过浮点。
fn plain_cents(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let absolute = cents.unsigned_abs();
    format!("{sign}{}.{:02}", absolute / 100, absolute % 100)
}

/// 一个输入框里的文字，去掉首尾空白。
fn text_of(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().trim().to_string()
}

impl BaseForm {
    /// `editing` 是要修改的那一段（`None` 是新增）；`people` 是新增时可选的人（修改时只要带着这个人一项）。
    pub fn new(
        editing: Option<&SocialBase>,
        people: Vec<PersonOption>,
        service: Arc<HrService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 修改时人员不可改：下拉里只有这个人一项，控件锁定
        let labels: Vec<String> = match editing {
            Some(_) => people
                .iter()
                .take(1)
                .map(|person| person.label.clone())
                .collect(),
            None => people.iter().map(|person| person.label.clone()).collect(),
        };
        let people_state = cx.new(|cx| {
            // 新增时要在一两百个人里找，下拉可以搜索；修改时只有一项，用不着
            names_select(labels, editing.map(|_| 0), window, cx).searchable(editing.is_none())
        });
        let kind_options: Vec<(String, String)> = KIND_OPTIONS
            .iter()
            .map(|(code, name)| ((*code).to_string(), (*name).to_string()))
            .collect();
        let kind = Choice::new(
            &kind_options,
            Some(editing.map_or(SocialKind::Pension.as_str(), |base| base.kind.as_str())),
            window,
            cx,
        );
        let amount = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(
                    editing.map_or_else(String::new, |base| plain_cents(base.base_cents)),
                )
                .placeholder("例如 4403.00")
        });
        let from_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(editing.map_or_else(String::new, |base| base.start_month.display()))
                .placeholder("YYYY-MM")
        });
        let from = cx.new(|_| MonthFieldState::wrap(from_input.clone()));
        let to_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(
                    editing
                        .and_then(|base| base.end_month)
                        .map_or_else(String::new, |month| month.display()),
                )
                .placeholder("不填表示一直有效")
        });
        let to = cx.new(|_| MonthFieldState::wrap(to_input.clone()));
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(editing.map_or_else(String::new, |base| base.note.clone()))
                .placeholder("可以留空")
        });

        // 任何一项一改，上一次的出错提示就该消失；选了人还要把他的参考值取来
        cx.subscribe_in(
            &people_state,
            window,
            |this, _, _: &SelectEvent<SearchableNames>, window, cx| {
                this.person_chosen(window, cx);
                this.clear_problems(cx);
            },
        )
        .detach();
        for state in [&from_input, &to_input, &amount] {
            // 只认内容改动：光标移进、移出不清提示（见 support::content_changed）
            cx.subscribe_in(state, window, |this, _, event: &InputEvent, _, cx| {
                if content_changed(event) {
                    this.clear_problems(cx);
                }
            })
            .detach();
        }
        cx.subscribe_in(&note, window, |this, _, event: &InputEvent, _, cx| {
            if content_changed(event) {
                this.clear_problems(cx);
            }
        })
        .detach();
        // 从年历里选中一个月是程序填值，不发输入框的事件，但年月栏的实体会通知：盯着它清掉上一次的提示
        for state in [&from, &to] {
            cx.observe_in(state, window, |this, _, _, cx| this.clear_problems(cx))
                .detach();
        }

        let mut form = Self {
            editing: editing.cloned(),
            people: people_state,
            options: people,
            kind,
            amount,
            from,
            to,
            note,
            service,
            reference: None,
            errors: Vec::new(),
            problem: None,
            segment_conflict: false,
        };
        // 修改时人员是固定的：打开就把他的参考值取来
        if let Some(base) = editing {
            form.fetch_reference(base.employee_id, cx);
        }
        form
    }

    /// 是不是新增。
    pub fn is_new(&self) -> bool {
        self.editing.is_none()
    }

    /// 正在修改的那一段；新增时是 `None`。
    pub fn editing(&self) -> Option<&SocialBase> {
        self.editing.as_ref()
    }

    /// 选中的人：修改时就是那一段所属的人；新增时看下拉选了谁，没选是 `None`。
    pub fn selected_employee(&self, cx: &App) -> Option<EmployeeId> {
        if let Some(base) = &self.editing {
            return Some(base.employee_id);
        }
        let ix = self.people.read(cx).selected_index(cx)?.row;
        self.options.get(ix).map(|person| person.id)
    }

    /// 选中的人的姓名；说不准是谁时是 `None`。
    pub fn person_name(&self, cx: &App) -> Option<&str> {
        let found = match &self.editing {
            Some(base) => self
                .options
                .iter()
                .find(|person| person.id == base.employee_id),
            None => self
                .people
                .read(cx)
                .selected_index(cx)
                .and_then(|ix| self.options.get(ix.row)),
        };
        found.map(|person| person.name.as_str())
    }

    /// 选中的险种。
    pub fn chosen_kind(&self, cx: &App) -> SocialKind {
        self.kind
            .code(cx)
            .and_then(|code| SocialKind::from_text(&code))
            .unwrap_or(SocialKind::Pension)
    }

    /// 取选中的人的"上年度月平均应发"（按当前年份的上一年算）。只读；取失败把原因记下来给人看。
    fn fetch_reference(&mut self, employee: EmployeeId, cx: &mut Context<Self>) {
        let year = hr_domain::clock::today().year() - 1;
        self.reference = Some(
            self.service
                .prev_year_avg_gross(employee, year)
                .map_err(|error| error.to_string()),
        );
        cx.notify();
    }

    /// 人员下拉选中项变了：把这个人参考值取来（"用参考值填入"和下面那句说明用它）。
    fn person_chosen(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(employee) = self.selected_employee(cx) {
            self.fetch_reference(employee, cx);
        }
    }

    /// "用参考值填入"：把选中的人的月平均应发抄进基数一栏（填完仍可修改）。没有参考值时什么都不做。
    pub fn fill_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(avg)) = self.reference.as_ref() else {
            return;
        };
        let Some(cents) = avg.avg_cents else {
            return;
        };
        self.amount.update(cx, |input, cx| {
            input.set_value(plain_cents(cents), window, cx)
        });
        self.clear_problems(cx);
    }

    /// 读表单。有问题时按表单上的先后逐项列出（字段名、原因）：没选人、基数不是数或为负、月份认不出、
    /// 截止早于起始。基数沿用 `FormReader::cents`，认不出的文字由它报。
    pub fn read(&self, cx: &App) -> Result<Draft, FieldProblems> {
        let mut reader = FormReader::new(cx);
        let kind = self.chosen_kind(cx);
        let employee = self.selected_employee(cx);
        let amount = reader.cents(&self.amount, FIELD_AMOUNT, "缴费基数");
        let from = reader.month(self.from.read(cx).input(), FIELD_START_MONTH, FROM_LABEL);
        let to = reader.month(self.to.read(cx).input(), FIELD_END_MONTH, TO_LABEL);
        let mut errors = FieldProblems::new();
        if employee.is_none() {
            errors.push((FIELD_EMPLOYEE, "请选择人员".to_string()));
        }
        // 读的时候记下的问题按"基数、自、至"的顺序，这里按表单上的先后归到各栏
        let recorded = |field: &'static str| {
            reader
                .errors
                .iter()
                .find(|(found, _)| *found == field)
                .cloned()
        };
        match recorded(FIELD_AMOUNT) {
            Some(problem) => errors.push(problem),
            None => match amount {
                // 空着、或者只写了一个"-"：`parse_cents` 当成没填
                None => errors.push((FIELD_AMOUNT, "请填写缴费基数".to_string())),
                Some(cents) if cents < 0 => {
                    errors.push((FIELD_AMOUNT, "缴费基数不能是负数".to_string()));
                }
                Some(_) => {}
            },
        }
        match recorded(FIELD_START_MONTH) {
            Some(problem) => errors.push(problem),
            None if from.is_none() => {
                errors.push((FIELD_START_MONTH, format!("请填写{FROM_LABEL}")))
            }
            None => {}
        }
        match recorded(FIELD_END_MONTH) {
            Some(problem) => errors.push(problem),
            // 两个月都认得出来才比；认不出的那一栏已经记了问题，这时手里的月份不算
            None if matches!((from, to), (Some(from), Some(to)) if to < from) => {
                errors.push((FIELD_END_MONTH, format!("{TO_LABEL}不能早于{FROM_LABEL}")));
            }
            None => {}
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        // 走到这里三样都读到了（读不到的都已经记进了问题）；真有漏网的也按有问题处理，不往下走
        let (Some(employee), Some(amount), Some(from)) = (employee, amount, from) else {
            return Err(errors);
        };
        Ok(Draft {
            employee,
            kind,
            base_cents: amount,
            start: from,
            end: to,
            note: self.note.read(cx).value().trim().to_string(),
        })
    }

    /// 把读出来的内容拼成要交给服务层的那一段。新增的编号是 0（保存后由服务层回填）；作废标记
    /// 服务层会自己定（一律不采信，作废只走作废的用例），这里只是把字段补齐。
    pub fn base(&self, draft: Draft) -> SocialBase {
        SocialBase {
            id: self
                .editing
                .as_ref()
                .map_or(SocialBaseId(0), |base| base.id),
            employee_id: draft.employee,
            kind: draft.kind,
            base_cents: draft.base_cents,
            start_month: draft.start,
            end_month: draft.end,
            note: draft.note,
            voided: false,
        }
    }

    /// 界面自己查出来的问题写回表单，光标送到第一个出错的字段上。
    pub fn set_errors(
        &mut self,
        errors: FieldProblems,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.errors = errors;
        self.problem = None;
        self.segment_conflict = false;
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 服务层按字段报回的问题写回表单：认得的字段（人员、基数、截止月份）画在字段下面，其余的写在表单下面。
    pub fn set_issues(&mut self, issues: Issues, window: &mut Window, cx: &mut Context<Self>) {
        let mut errors = FieldProblems::new();
        let mut general = Vec::new();
        for error in issues.errors {
            match error.field {
                Some(FIELD_EMPLOYEE) => errors.push((FIELD_EMPLOYEE, error.message)),
                Some(FIELD_AMOUNT) => errors.push((FIELD_AMOUNT, error.message)),
                Some(FIELD_END_MONTH) => errors.push((FIELD_END_MONTH, error.message)),
                _ => general.push(error.message),
            }
        }
        self.errors = errors;
        self.problem = (!general.is_empty()).then(|| general.join(" "));
        self.segment_conflict = false;
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 服务层把这一段当成一个整体拒绝（同人同险种的两段时间重叠）：服务层不针对表单上的某一栏，
    /// 说明写在表单下面；冲突的是日期段，两个月份栏一并描红。
    pub fn set_conflict(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        self.errors.clear();
        self.problem = Some(message);
        self.segment_conflict = true;
        // 光标放到"自"上：多数时候要改的是新一段的起始月份
        let from = self.from.read(cx).input().clone();
        from.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// 不属于这个表单任何一栏的拒绝（这一段已经被别人改掉、作废了……），写在表单最下面。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.errors.clear();
        self.segment_conflict = false;
        self.problem = Some(problem);
        cx.notify();
    }

    fn clear_problems(&mut self, cx: &mut Context<Self>) {
        if !self.errors.is_empty() || self.problem.is_some() {
            self.errors.clear();
            self.problem = None;
            self.segment_conflict = false;
            cx.notify();
        }
    }

    /// 光标送到第一个出错的字段上（保存失败后光标正好停在那里，输入框要保持红框）。
    fn focus_first_problem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&(field, _)) = self.errors.first() else {
            return;
        };
        if field == FIELD_EMPLOYEE {
            self.people
                .update(cx, |people, cx| people.focus(window, cx));
            return;
        }
        // 不认识的字段名也落到"至"上：服务层以后加了别的检查时，不至于把光标丢掉
        let state: Entity<InputState> = if field == FIELD_AMOUNT {
            self.amount.clone()
        } else if field == FIELD_START_MONTH {
            self.from.read(cx).input().clone()
        } else {
            self.to.read(cx).input().clone()
        };
        state.update(cx, |input, cx| input.focus(window, cx));
    }

    /// 某几个字段的出错说明（画在字段下面用）。
    fn error(&self, fields: &[&'static str]) -> Option<String> {
        self.errors
            .iter()
            .find(|(field, _)| fields.contains(field))
            .map(|(_, problem)| problem.clone())
    }

    // --- 界面测试读、填 ---------------------------------------------------------

    /// 选中某个人（界面测试用）；不在下拉里时什么都不动。程序改选中项不发下拉的事件，所以这里替界面
    /// 把选中的人的参考值取来、清掉上一次的提示（界面上是人从下拉里选，事件会做这两件事）。
    pub fn select_employee(
        &mut self,
        employee: EmployeeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.options.iter().position(|person| person.id == employee) {
            self.people.update(cx, |people, cx| {
                people.set_selected_index(Some(IndexPath::new(ix)), window, cx)
            });
            self.fetch_reference(employee, cx);
        }
        self.clear_problems(cx);
    }

    /// 往表单里填一项（界面测试用）：`field` 是校验时用的字段名（基数、起始月份、截止月份），险种填
    /// `kind`（按存库的文字选），备注填 `note`；人员用 [`BaseForm::select_employee`]。
    /// 程序填值不发事件，所以这里替界面把"内容改了之后"的事走一遍：清掉上一次的提示。
    pub fn fill(
        &mut self,
        field: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let write = |state: &Entity<InputState>, window: &mut Window, cx: &mut Context<Self>| {
            state.update(cx, |input, cx| {
                input.set_value(value.to_string(), window, cx)
            });
        };
        // 先把要写的输入框拿出来：同一个表达式里既读实体又改实体，借用会打架
        let month_input =
            |state: &Entity<MonthFieldState>, cx: &App| state.read(cx).input().clone();
        match field {
            FIELD_AMOUNT => write(&self.amount, window, cx),
            FIELD_START_MONTH => {
                let state = month_input(&self.from, cx);
                write(&state, window, cx)
            }
            FIELD_END_MONTH => {
                let state = month_input(&self.to, cx);
                write(&state, window, cx)
            }
            "kind" => self.kind.select(value, window, cx),
            "note" => self
                .note
                .update(cx, |note, cx| note.set_value(value, window, cx)),
            _ => {}
        }
        self.clear_problems(cx);
        cx.notify();
    }

    /// 某个字段此刻的问题说明（界面测试用）。
    pub fn problem_of(&self, field: &'static str) -> Option<String> {
        self.error(&[field])
    }

    /// 写在表单最下面的那条问题（界面测试用）。
    pub fn general_problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 此刻是不是"段重叠"的状态：两个月份栏描红（界面测试用）。
    pub fn segment_conflict(&self) -> bool {
        self.segment_conflict
    }

    /// 基数输入框里的文字（界面测试用）。
    pub fn amount_text(&self, cx: &App) -> String {
        text_of(&self.amount, cx)
    }

    /// 险种的下拉（界面测试按存库的文字选一项用）。
    pub fn kind(&self) -> &Choice {
        &self.kind
    }

    /// 此刻选中的人的参考值（界面测试用）；还没取到、取失败时是 `None`。
    pub fn reference(&self) -> Option<&Result<PrevYearAvg, String>> {
        self.reference.as_ref()
    }

    // --- 字段 -------------------------------------------------------------------

    fn person_field(&self) -> Field {
        let error = self.error(&[FIELD_EMPLOYEE]);
        field()
            .label("人员")
            .required(true)
            .child(
                Select::new(&self.people)
                    .id("sb-employee")
                    .placeholder("请选择")
                    .w_full()
                    .h(CONTROL_HEIGHT)
                    .disabled(self.editing.is_some()),
            )
            .when_some(error, |this, error| {
                // 画的时候才取主题色（字段构造函数手里没有 cx）
                this.description_fn(move |_, cx| {
                    widgets::problem_line(problem_id("sb-employee"), &error, cx)
                })
            })
    }

    fn kind_field(&self, cx: &App) -> Field {
        if self.editing.is_some() {
            // 修改时不能换险种（服务层也拦）：显示成一行文字
            field().label("险种").child(
                div()
                    .text_sm()
                    .child(self.chosen_kind(cx).label().to_string()),
            )
        } else {
            choice_field("sb-kind-field", "险种", &self.kind, None)
        }
    }

    /// 基数一栏（按钮的监听器在这里才接得上：`Context<Self>` 只有 Render 里有）。
    fn amount_field_with(&self, cx: &mut Context<Self>) -> Field {
        let error = self.error(&[FIELD_AMOUNT]);
        let can_fill = self
            .reference
            .as_ref()
            .is_some_and(|found| found.as_ref().is_ok_and(|avg| avg.avg_cents.is_some()));
        let fill = standard_button("sb-ref-fill")
            .ghost()
            .label("用参考值填入")
            .disabled(!can_fill)
            .when(!can_fill, |button| {
                button.tooltip("先选人；这个人没有可用的参考值时这一项是灰的")
            })
            .on_click(cx.listener(|this, _, window, cx| this.fill_reference(window, cx)));
        field()
            .label("缴费基数（元/月）")
            .required(true)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(text_input(
                        &self.amount,
                        "sb-amount",
                        error.is_some(),
                        cx,
                    )))
                    .child(div().h_flex().flex_shrink_0().child(fill)),
            )
            .description_fn(move |_, cx| {
                div().v_flex().gap_1().children(error.clone().map(|error| {
                    widgets::problem_line(problem_id("sb-amount"), &error, cx).into_any_element()
                }))
            })
    }
}

impl Render for BaseForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let reference_line = self.reference_text();
        let form = Form::new()
            .columns(2)
            .child(self.person_field())
            .child(self.kind_field(cx))
            .child(self.amount_field_with(cx))
            .child(self.month(
                "sb-from",
                "自（起始月份）",
                &self.from,
                true,
                FIELD_START_MONTH,
                cx,
            ))
            .child(self.month(
                "sb-to",
                "至（截止月份，可不填）",
                &self.to,
                false,
                FIELD_END_MONTH,
                cx,
            ))
            .child(
                field()
                    .label("备注")
                    .child(Textarea::new(&self.note).h(px(76.))),
            );
        let problem = self.problem.clone();
        // 参考值的说明用次要色：它不是出错，只是让人知道这一栏的数从哪来
        let reference = reference_line.map(|text| {
            div()
                .id("sb-reference-note")
                .test_support()
                .text_xs()
                .text_color(muted)
                .child(text)
                .into_any_element()
        });
        // "截断前的登记值"那句核对提醒：橙色（提醒，不是出错）
        let hint = widgets::hint_line(
            hint_id("sb-amount"),
            "登记的是截断上下限之前的值；实际缴的时候低于下限按下限、高于上限按上限。",
            cx,
        )
        .into_any_element();
        let problem = problem.map(|problem| {
            widgets::problem_line("sb-form-problem", &problem, cx).into_any_element()
        });
        div()
            .id("sb-form")
            .test_support()
            .v_flex()
            .gap_3()
            .p_4()
            .child(form)
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(hint)
                    .children(reference)
                    .children(problem),
            )
    }
}

impl BaseForm {
    /// 参考值的那句说明（画在表单下面）：有值写合计和月数，没有写原因，取失败写失败的话。
    fn reference_text(&self) -> Option<String> {
        match self.reference.as_ref()? {
            Ok(avg) if avg.avg_cents.is_some() => {
                let average = avg.avg_cents.expect("上面的条件刚判过有值");
                Some(format!(
                    "参考值：{} 年已封账月份应发合计 {}，共 {} 个月，月平均 {}。点「用参考值填入」填进基数，填完仍可修改。",
                    avg.year,
                    format_cents(avg.total_cents),
                    avg.months,
                    format_cents(average)
                ))
            }
            Ok(avg) if !avg.note.is_empty() => Some(format!("算不出参考值：{}", avg.note)),
            Ok(_) => None,
            Err(error) => Some(format!("参考值取不出来：{error}")),
        }
    }

    /// 年月栏：属于这一栏的出错说明画在下面；只是因为"和别的段冲突"被拒时说明写在表单下面，这里只描红。
    fn month(
        &self,
        id: &'static str,
        label: &'static str,
        state: &Entity<MonthFieldState>,
        required: bool,
        key: &'static str,
        cx: &App,
    ) -> Field {
        match self.error(&[key]) {
            Some(error) => month_field(id, label, state, required, Some(error.as_str()), cx),
            None if self.segment_conflict => field()
                .label(label)
                .required(required)
                .child(month_control(id, state, true, cx)),
            None => month_field(id, label, state, required, None, cx),
        }
    }
}
