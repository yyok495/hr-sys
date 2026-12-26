//! 薪酬标准页面的展示装配：列表的行和汇总、页头和卡片、底部操作行，以及"新增 / 修改薪酬标准"对话框的内容
//! （界面分册 2.2）。
//!
//! 这里只摆现成的东西，不给任何数做计算：金额用 `hr_domain::money::format_cents` 摆出来；"现行 / 未生效 / 历史"
//! 是按"今天所在的月份"做的显示上的分类；表单最下面"原来的一段自动截止到 ×× 月"那句说明和服务层是同一条
//! 衔接规矩，写在这里只是为了让人保存之前就看得到，真正怎么衔接仍由服务层决定。
//!
//! 页面的状态、取数和调服务层在 [`super`]。对话框的内容 [`StandardForm`] 只管收集输入和显示就地提示，
//! 点"保存"之后的事交给页面。

use std::collections::HashMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::form::{Field, Form, field};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme, Disableable, IndexPath, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, TestSupportExt, Window, div, px,
};

use hr_app::EmployeeId;
use hr_app::pay::standards::{FIELD_AMOUNT, FIELD_EFFECTIVE_TO, FIELD_EMPLOYEE};
use hr_app::pay::view::SalaryStandardRow;
use hr_domain::Issues;
use hr_domain::dates::YearMonth;
use hr_domain::money::format_cents;
use hr_domain::pay_model::{PayMethod, SalaryStandard, SalaryStandardId, StandardSource};

use crate::grid::{self, GridCell, GridColumn, TagKind};
use crate::metrics::{self, CONTROL_HEIGHT, standard_button};
use crate::support::{
    Choice, FormReader, MonthFieldState, SearchableNames, choice_field, content_changed, hint_id,
    month_control, month_field, names_select, problem_id, text_input,
};
use crate::widgets;

use super::{METHOD_WIDTH, PEOPLE_WIDTH, SalaryStandardsPage};

// ---------------------------------------------------------------------------
// 列表：行、分类、汇总
// ---------------------------------------------------------------------------

/// 列表的列（界面分册 2.2 的表）。基准宽度按 1366 × 768 下表格的实际宽度（约 1080px）定，加起来 1076px：
/// 基准宽度之和超过表格宽度时各列不缩、出横向滚动条（`table_fit`），最右的"状态""备注"会被挤出可视区
/// （2026-12-25 真实窗口截图看到的）；表格更宽时多出来的宽度按基准宽度的比例分给各列。
pub(super) const COLUMNS: [GridColumn; 11] = [
    GridColumn::new("employee_no", "工号", 86.),
    GridColumn::new("name", "姓名", 72.),
    GridColumn::new("department", "部门", 104.),
    GridColumn::new("method", "发法", 112.),
    GridColumn::right("annual", "年度薪酬", 118.),
    GridColumn::right("monthly", "每月金额", 116.),
    GridColumn::right("effective_from", "自", 90.),
    GridColumn::right("effective_to", "至", 90.),
    GridColumn::new("source", "来源", 100.),
    GridColumn::new("status", "状态", 88.),
    GridColumn::new("note", "备注", 100.),
];

/// 一段在今天的分类。只是显示上的分类（界面分册 2.2）：看"今天所在的工资月份"落不落在这一段的起止里。
///
/// 界面分册只分了现行 / 历史 / 已作废；照那个分法，下个月才生效的一段（提前登记的调薪）会被标成"历史"，
/// 所以多分出一类"未生效"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentState {
    /// 今天所在的月份落在这一段里。
    Current,
    /// 生效月份还没到。
    Upcoming,
    /// 截止月份已经过了。
    History,
    /// 已经作废。
    Voided,
}

/// 今天所在的月份（按系统日期）。
pub(super) fn today() -> YearMonth {
    hr_domain::pay_model::PayMonth::of(hr_domain::clock::today()).0
}

/// 这一段在今天属于哪一类。
pub(super) fn state_of(standard: &SalaryStandard, today: YearMonth) -> SegmentState {
    if standard.voided {
        SegmentState::Voided
    } else if standard.effective_from > today {
        SegmentState::Upcoming
    } else if standard
        .effective_to
        .is_none_or(|effective_to| today <= effective_to)
    {
        SegmentState::Current
    } else {
        SegmentState::History
    }
}

/// 把服务层给的行排成列表的顺序：按工号，同一个人的挨在一起；同一个人里没作废的在前，各自按"自"从新到旧。
pub(super) fn sort_rows(rows: &mut [SalaryStandardRow]) {
    rows.sort_by(|left, right| {
        left.employee_no
            .cmp(&right.employee_no)
            .then_with(|| left.standard.voided.cmp(&right.standard.voided))
            .then_with(|| {
                right
                    .standard
                    .effective_from
                    .cmp(&left.standard.effective_from)
            })
    });
}

/// 摆进表格的行，顺序同显示的行。已作废的段整行用次要色（灰掉），只留"已作废"的标签。
pub(super) fn grid_rows(shown: &[SalaryStandardRow], today: YearMonth) -> Vec<Vec<GridCell>> {
    shown
        .iter()
        .map(|row| {
            let standard = &row.standard;
            let state = state_of(standard, today);
            let voided = state == SegmentState::Voided;
            // 已作废的段文字用次要色
            let text = |value: String| {
                if voided {
                    GridCell::Muted(value)
                } else {
                    GridCell::text(value)
                }
            };
            // 没有这种金额的格显示"—"，不显示 0.00
            let amount = |method: PayMethod| {
                if standard.method != method {
                    GridCell::Empty
                } else if voided {
                    GridCell::Muted(format_cents(standard.amount_cents))
                } else {
                    GridCell::Number(format_cents(standard.amount_cents))
                }
            };
            let effective_to = standard
                .effective_to
                .map_or_else(|| "一直有效".to_string(), |month| month.display());
            let status = match state {
                SegmentState::Current => GridCell::Tag(TagKind::Success, "现行".to_string()),
                SegmentState::Upcoming => GridCell::Tag(TagKind::Info, "未生效".to_string()),
                SegmentState::History => GridCell::Tag(TagKind::Neutral, "历史".to_string()),
                SegmentState::Voided => GridCell::Tag(TagKind::Danger, "已作废".to_string()),
            };
            vec![
                if voided {
                    GridCell::Muted(row.employee_no.clone())
                } else {
                    GridCell::Mono(row.employee_no.clone())
                },
                text(row.name.clone()),
                text(row.department.clone()),
                text(standard.method.label().to_string()),
                amount(PayMethod::Annual),
                amount(PayMethod::Monthly),
                text(standard.effective_from.display()),
                text(effective_to),
                text(standard.source.label().to_string()),
                status,
                GridCell::Muted(standard.note.clone()),
            ]
        })
        .collect()
}

/// 列表的汇总（卡片标题后面那一句）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Summary {
    /// 有现行标准的人数。
    pub people: usize,
    pub annual: usize,
    pub monthly: usize,
}

/// 数一数有多少人今天所在月份有现行标准、各是哪种发法。一个人只数一次。
pub(super) fn summary(rows: &[SalaryStandardRow], today: YearMonth) -> Summary {
    let mut counted: Vec<EmployeeId> = Vec::new();
    let mut summary = Summary {
        people: 0,
        annual: 0,
        monthly: 0,
    };
    for row in rows {
        let standard = &row.standard;
        if state_of(standard, today) != SegmentState::Current
            || counted.contains(&standard.employee_id)
        {
            continue;
        }
        counted.push(standard.employee_id);
        summary.people += 1;
        match standard.method {
            PayMethod::Annual => summary.annual += 1,
            PayMethod::Monthly => summary.monthly += 1,
        }
    }
    summary
}

/// 汇总的一句话："共 N 人有现行标准 · 年薪制 A 人 · 固定月金额 B 人"。
pub(super) fn summary_text(summary: &Summary) -> String {
    format!(
        "共 {} 人有现行标准 · 年薪制 {} 人 · 固定月金额 {} 人",
        summary.people, summary.annual, summary.monthly
    )
}

// ---------------------------------------------------------------------------
// 人员下拉里的一项
// ---------------------------------------------------------------------------

/// 人员下拉、新增表单的"人员"里的一项：员工编号、姓名和摆出来的文字（"姓名（工号）· 部门"）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonOption {
    pub id: EmployeeId,
    pub name: String,
    /// 摆出来的文字。
    pub label: String,
}

/// 下拉里摆一个人的样子；档案已作废的后面标出来。
pub(super) fn person_option(
    id: EmployeeId,
    name: &str,
    employee_no: &str,
    department: &str,
    voided: bool,
) -> PersonOption {
    PersonOption {
        id,
        name: name.to_string(),
        label: format!(
            "{name}（{employee_no}）· {department}{}",
            if voided { " · 已作废" } else { "" }
        ),
    }
}

// ---------------------------------------------------------------------------
// 页面的绘制
// ---------------------------------------------------------------------------

/// 底部操作行左边的那一句。
const FOOTER_HINT: &str =
    "单击一段后可以修改、作废（作废要填原因）；双击一行只看这个人的各段。已封账月份的工资不变。";

impl Render for SalaryStandardsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(self.render_header(cx))
            .child(self.render_card(cx))
    }
}

impl SalaryStandardsPage {
    /// 页头：大标题加一句说明。和 `widgets::page_header` 一个样子，只是多了给测试定位的编号。
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .flex_shrink_0()
            .v_flex()
            .gap_1()
            .child(
                div()
                    .id("std-title")
                    .test_support()
                    .text_size(metrics::TITLE_SIZE)
                    .line_height(px(28.))
                    .font_semibold()
                    .child("薪酬标准"),
            )
            .child(
                div()
                    .id("std-subtitle")
                    .test_support()
                    .text_sm()
                    .text_color(muted)
                    .child(self.subtitle()),
            )
            .into_any_element()
    }

    /// 卡片：标题行（汇总、右上角的两个按钮）、筛选行、追溯提示、取数失败的说明、表格或空状态、底部操作行。
    fn render_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let summary = div()
            .id("std-summary")
            .test_support()
            .min_w_0()
            .text_xs()
            .text_color(muted)
            .child(self.summary_text());
        // 规范约定：新增在右上。批量导入是次要操作，新增是主操作
        let actions = div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                div().h_flex().child(
                    standard_button("std-import")
                        .secondary()
                        .label("批量导入…")
                        .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx))),
                ),
            )
            .child(
                div().h_flex().child(
                    standard_button("std-add")
                        .primary()
                        .label("新增…")
                        .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx))),
                ),
            );
        let mut card = widgets::card(cx)
            .flex_1()
            .min_h_0()
            .child(widgets::card_header_actions_with(
                "薪酬标准",
                summary,
                actions,
            ))
            .child(self.render_filters(cx))
            .children(self.render_traceback(cx));
        if let Some(error) = &self.load_error {
            card = card.child(widgets::error_banner(error, cx));
        }
        if self.shown.is_empty() {
            // 取不到数的时候只留说明条（原因写在条上），不再叠一句"还没有薪酬标准"
            if self.load_error.is_none() {
                card = card.child(
                    div()
                        .id("std-empty")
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

    /// 筛选行：人员（可搜索的下拉，第一项"全部人员"）、发法。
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
                "人员",
                div().w(PEOPLE_WIDTH).child(
                    Select::new(&self.person_pick)
                        .id("std-person")
                        .placeholder("输入姓名或工号查找")
                        .h(CONTROL_HEIGHT),
                ),
                cx,
            ))
            .child(widgets::field(
                "发法",
                div()
                    .w(METHOD_WIDTH)
                    .child(self.method.control("std-method")),
                cx,
            ))
            .into_any_element()
    }

    /// 保存后服务层返回的追溯提示（可关的提示条，服务层给几句就画几条）；没有提示就不画。
    fn render_traceback(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.traceback.is_empty() {
            return None;
        }
        let page = cx.entity();
        Some(
            div()
                .id("std-banner-traceback")
                .test_support()
                .flex_shrink_0()
                .v_flex()
                .gap_2()
                .px_4()
                .pb_2()
                .children(self.traceback.iter().enumerate().map(|(ix, hint)| {
                    let page = page.clone();
                    Alert::warning(
                        ElementId::from(format!("std-banner-traceback-alert-{ix}")),
                        hint.clone(),
                    )
                    .title("薪酬标准已保存，请留意")
                    .on_close(move |_, _, cx| {
                        page.update(cx, |page, cx| page.dismiss_traceback(cx))
                    })
                }))
                .into_any_element(),
        )
    }

    /// 没有可列的段时卡片中间的说明：按筛选条件说清楚是"还没有人登记"还是"这个人 / 这种发法没有"。
    fn empty_state(&self) -> AnyElement {
        let description = match self.person {
            // 从别的页面带着人过来、他还没有薪酬标准：写明是谁，引导去"新增"
            Some(id) => self
                .people
                .iter()
                .find(|person| person.id == id)
                .map_or_else(
                    || "这个人还没有薪酬标准。点右上角的「新增…」给他登记。".to_string(),
                    |person| {
                        format!(
                            "{}还没有薪酬标准。点右上角的「新增…」给他登记。",
                            person.name
                        )
                    },
                ),
            None if self.method_filter.is_some() => {
                "没有这种发法的薪酬标准，换个发法试试。".to_string()
            }
            None => "点「新增…」给员工登记，或「批量导入…」一次导入。".to_string(),
        };
        widgets::empty_state(IconName::HandCoins, "还没有薪酬标准。", &description, None)
    }

    /// 底部操作行：左边一句怎么操作，右边"作废…""修改…"（都要先选中一段）。
    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = self.selected_row();
        let voided = selected.is_some_and(|row| row.standard.voided);
        let ready = selected.is_some() && !voided;
        // 没选中时两个按钮都禁用，停上去提示先在表里单击一段；选中的是已作废的段时也不能再改
        let tooltip = if voided {
            "这一段已经作废，不能再修改或作废"
        } else {
            "先在表里单击一段"
        };
        div()
            .id("std-footer")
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
                    .id("std-hint")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(FOOTER_HINT),
            )
            .child(
                metrics::quiet_danger_button("std-void", cx)
                    .label("作废…")
                    .disabled(!ready)
                    .when(!ready, |button| button.tooltip(tooltip))
                    .on_click(cx.listener(|this, _, window, cx| this.open_void(window, cx))),
            )
            .child(
                standard_button("std-edit")
                    .primary()
                    .label("修改…")
                    .disabled(!ready)
                    .when(!ready, |button| button.tooltip(tooltip))
                    .on_click(cx.listener(|this, _, window, cx| this.open_edit(window, cx))),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 新增 / 修改薪酬标准（对话框 `std-form`，界面分册 2.2.1）
// ---------------------------------------------------------------------------

/// "自（生效月份）"一栏的字段名。服务层对这一栏没有专门的常量（空着、认不出的月份在界面就拦下了，
/// 不会交到服务层）。
pub const FIELD_FROM: &str = "effective_from";

/// "发法"下拉里的两项：存库的文字和名称。
const METHOD_OPTIONS: [(&str, &str); 2] = [
    (PayMethod::Annual.as_str(), "年薪制"),
    (PayMethod::Monthly.as_str(), "固定月金额"),
];

/// 出错说明里对"自"一栏的叫法（和 `FormReader` 拼出来的一句话一致）。
const FROM_LABEL: &str = "生效月份";
/// 出错说明里对"至"一栏的叫法。
const TO_LABEL: &str = "截止月份";

/// 金额栏下面那句核对提醒（年薪制）：不写具体百分比，比例是参数。
const ANNUAL_HINT: &str = "固定工资、预发绩效按「工资规则」里的比例由这个数按月折算。";
/// 金额栏下面那句核对提醒（固定月金额）。
const MONTHLY_HINT: &str = "每月按这个数发放；不足整月的按「工资规则」里的折算办法算。";

/// 表单里填好的一段薪酬标准（还没交给服务层）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub employee: EmployeeId,
    pub method: PayMethod,
    /// 金额，单位"分"。
    pub amount_cents: i64,
    pub effective_from: YearMonth,
    pub effective_to: Option<YearMonth>,
    pub note: String,
}

/// 界面自己查出来的表单问题：字段名和原因（写回表单、画在字段下面）。
pub type FieldProblems = Vec<(&'static str, String)>;

/// 新增 / 修改薪酬标准的对话框内容。
///
/// 只管收集输入和显示就地提示；保存由页面去做，被拒时页面把问题写回来：按字段的问题画在字段下面，
/// 不属于某个字段的（和这个人别的段重叠……）画在整个表单下面。
pub struct StandardForm {
    /// 正在修改的那一段；新增时是 `None`。
    editing: Option<SalaryStandard>,
    /// 选人的下拉：新增时是档案里没作废的员工（可搜索），修改时只有这个人一项、控件只读。
    people: Entity<SelectState<SearchableNames>>,
    /// 下拉各项对应的人，顺序与下拉一致。
    options: Vec<PersonOption>,
    method: Choice,
    amount: Entity<InputState>,
    from: Entity<MonthFieldState>,
    to: Entity<MonthFieldState>,
    note: Entity<TextareaState>,
    /// 每个人现有的各段（没作废的，按生效月份排列）；新增时写"原来的一段自动截止到 ×× 月"的说明用。
    history: HashMap<EmployeeId, Vec<SalaryStandard>>,
    /// 界面自己查出来的问题。
    errors: FieldProblems,
    /// 不属于某个字段的问题，写在表单最下面。
    problem: Option<String>,
    /// 服务层把这一段当成一个整体拒绝（和这个人别的段时间上重叠……）：说明写在表单下面，两个月份栏描红。
    dates_conflict: bool,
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

/// 金额一栏的文字，随发法变：标签、下面的一句说明、核对提醒。
fn amount_texts(method: PayMethod) -> (&'static str, Option<&'static str>, &'static str) {
    match method {
        PayMethod::Annual => (
            "年度薪酬（元）",
            Some("税前、含年终部分，不含单位缴费。"),
            ANNUAL_HINT,
        ),
        PayMethod::Monthly => ("每月金额（元）", None, MONTHLY_HINT),
    }
}

/// 出错说明里对金额一栏的叫法。
fn amount_name(method: PayMethod) -> &'static str {
    match method {
        PayMethod::Annual => "年度薪酬",
        PayMethod::Monthly => "每月金额",
    }
}

impl StandardForm {
    /// `editing` 是要修改的那一段（`None` 是新增）；`people` 是新增时可选的人（修改时只要带着这个人一项）；
    /// `history` 见同名字段的说明。
    pub fn new(
        editing: Option<&SalaryStandard>,
        people: Vec<PersonOption>,
        history: HashMap<EmployeeId, Vec<SalaryStandard>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 修改时人员不可改：下拉里只有这个人一项，控件只读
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
        let method_options: Vec<(String, String)> = METHOD_OPTIONS
            .iter()
            .map(|(code, name)| ((*code).to_string(), (*name).to_string()))
            .collect();
        let method = Choice::new(
            &method_options,
            Some(editing.map_or(PayMethod::Annual.as_str(), |standard| {
                standard.method.as_str()
            })),
            window,
            cx,
        );
        let amount = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(
                    editing.map_or_else(String::new, |standard| plain_cents(standard.amount_cents)),
                )
                .placeholder("例如 150000.00")
        });
        let from_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(
                    editing.map_or_else(String::new, |standard| standard.effective_from.display()),
                )
                .placeholder("YYYY-MM")
        });
        let from = cx.new(|_| MonthFieldState::wrap(from_input.clone()));
        let to_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(
                    editing
                        .and_then(|standard| standard.effective_to)
                        .map_or_else(String::new, |month| month.display()),
                )
                .placeholder("不填表示一直有效")
        });
        let to = cx.new(|_| MonthFieldState::wrap(to_input.clone()));
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(editing.map_or_else(String::new, |standard| standard.note.clone()))
                .placeholder("可以留空")
        });

        // 任何一项一改，上一次的出错提示就该消失
        cx.subscribe_in(
            &people_state,
            window,
            |this, _, _: &SelectEvent<SearchableNames>, _, cx| this.clear_problems(cx),
        )
        .detach();
        let method_state = method.entity().clone();
        cx.subscribe_in(
            &method_state,
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.method_changed(cx),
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
        // 从年历里选中一个月是程序填值，不发输入框的事件，但年月栏的实体会通知：盯着它，
        // 既清掉上一次的提示，也让"原来的一段自动截止到 ×× 月"那行说明跟着新的月份重算
        for state in [&from, &to] {
            cx.observe_in(state, window, |this, _, _, cx| this.month_changed(cx))
                .detach();
        }

        Self {
            editing: editing.cloned(),
            people: people_state,
            options: people,
            method,
            amount,
            from,
            to,
            note,
            history,
            errors: Vec::new(),
            problem: None,
            dates_conflict: false,
        }
    }

    /// 是不是新增。
    pub fn is_new(&self) -> bool {
        self.editing.is_none()
    }

    /// 正在修改的那一段；新增时是 `None`。
    pub fn editing(&self) -> Option<&SalaryStandard> {
        self.editing.as_ref()
    }

    /// 选中的人：修改时就是那一段所属的人；新增时看下拉选了谁，没选是 `None`。
    pub fn selected_employee(&self, cx: &App) -> Option<EmployeeId> {
        if let Some(standard) = &self.editing {
            return Some(standard.employee_id);
        }
        let ix = self.people.read(cx).selected_index(cx)?.row;
        self.options.get(ix).map(|person| person.id)
    }

    /// 选中的人的姓名；说不准是谁时是 `None`。
    pub fn person_name(&self, cx: &App) -> Option<&str> {
        let found = match &self.editing {
            Some(standard) => self
                .options
                .iter()
                .find(|person| person.id == standard.employee_id),
            None => self
                .people
                .read(cx)
                .selected_index(cx)
                .and_then(|ix| self.options.get(ix.row)),
        };
        found.map(|person| person.name.as_str())
    }

    /// 选中的发法。
    pub fn method_code(&self, cx: &App) -> PayMethod {
        self.method
            .code(cx)
            .and_then(|code| PayMethod::from_text(&code))
            .unwrap_or(PayMethod::Annual)
    }

    /// 读表单。有问题时按表单上的先后逐项列出（字段名、原因）：没选人、金额不是数或为负、月份认不出、
    /// 截止早于生效。金额沿用 `FormReader::cents`，认不出的文字由它报。
    pub fn read(&self, cx: &App) -> Result<Draft, FieldProblems> {
        let mut reader = FormReader::new(cx);
        let method = self.method_code(cx);
        let employee = self.selected_employee(cx);
        let amount = reader.cents(&self.amount, FIELD_AMOUNT, amount_name(method));
        let from = reader.month(self.from.read(cx).input(), FIELD_FROM, FROM_LABEL);
        let to = reader.month(self.to.read(cx).input(), FIELD_EFFECTIVE_TO, TO_LABEL);
        let mut errors = FieldProblems::new();
        if employee.is_none() {
            errors.push((FIELD_EMPLOYEE, "请选择人员".to_string()));
        }
        // 读的时候记下的问题按"金额、自、至"的顺序，这里按表单上的先后归到各栏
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
                None => errors.push((FIELD_AMOUNT, format!("请填写{}", amount_name(method)))),
                Some(cents) if cents < 0 => {
                    errors.push((FIELD_AMOUNT, "金额不能是负数".to_string()));
                }
                Some(_) => {}
            },
        }
        match recorded(FIELD_FROM) {
            Some(problem) => errors.push(problem),
            None if from.is_none() => errors.push((FIELD_FROM, format!("请填写{FROM_LABEL}"))),
            None => {}
        }
        match recorded(FIELD_EFFECTIVE_TO) {
            Some(problem) => errors.push(problem),
            // 两个月都认得出来才比；认不出的那一栏已经记了问题，这时手里的月份不算
            None if matches!((from, to), (Some(from), Some(to)) if to < from) => {
                errors.push((
                    FIELD_EFFECTIVE_TO,
                    format!("{TO_LABEL}不能早于{FROM_LABEL}"),
                ));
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
            method,
            amount_cents: amount,
            effective_from: from,
            effective_to: to,
            note: self.note.read(cx).value().trim().to_string(),
        })
    }

    /// 把读出来的内容拼成要交给服务层的那一段。新增的编号是 0（保存后由服务层回填）；来源和作废标记
    /// 服务层会自己定（新增的一律记成"手工登记"，作废只走作废的用例），这里只是把字段补齐。
    pub fn standard(&self, draft: Draft) -> SalaryStandard {
        SalaryStandard {
            id: self
                .editing
                .as_ref()
                .map_or(SalaryStandardId(0), |standard| standard.id),
            employee_id: draft.employee,
            method: draft.method,
            effective_from: draft.effective_from,
            effective_to: draft.effective_to,
            amount_cents: draft.amount_cents,
            source: self
                .editing
                .as_ref()
                .map_or(StandardSource::Manual, |standard| standard.source),
            note: draft.note,
            voided: false,
        }
    }

    /// 表单最下面那行说明：新增的这一段接在这个人现有各段的后面时，保存后原来的一段会自动截止到新一段
    /// 生效月份的上一个月。判断的条件和服务层的衔接规矩是同一条（只处理"接在后面"这一种），这里先说给人看；
    /// 不属于这种情况（在中间插一段、或者这个人还没有标准）就没有这行。
    pub fn cutoff_hint(&self, cx: &App) -> Option<String> {
        if self.editing.is_some() {
            return None;
        }
        let employee = self.selected_employee(cx)?;
        let from = YearMonth::parse(&text_of(self.from.read(cx).input(), cx))?;
        // 现有的各段按生效月份排好，最后一段就是"原来的一段"
        let latest = self.history.get(&employee)?.last()?;
        if from <= latest.effective_from
            || latest
                .effective_to
                .is_some_and(|effective_to| effective_to < from)
        {
            return None;
        }
        let cut_to = from.previous()?.display();
        let name = self.person_name(cx).unwrap_or("这个人");
        let since = latest.effective_from.display();
        Some(match latest.effective_to {
            None => format!("保存后，{name}原来那一段（自 {since} 起）自动截止到 {cut_to}。"),
            Some(effective_to) => format!(
                "保存后，{name}原来那一段（自 {since} 起至 {}）自动截止到 {cut_to}。",
                effective_to.display()
            ),
        })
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
        self.dates_conflict = false;
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 服务层按字段报回的问题写回表单：认得的字段（人员、金额、截止月份）画在字段下面，其余的写在表单下面。
    pub fn set_issues(&mut self, issues: Issues, window: &mut Window, cx: &mut Context<Self>) {
        let mut errors = FieldProblems::new();
        let mut general = Vec::new();
        for error in issues.errors {
            match error.field {
                Some(FIELD_EMPLOYEE) => errors.push((FIELD_EMPLOYEE, error.message)),
                Some(FIELD_AMOUNT) => errors.push((FIELD_AMOUNT, error.message)),
                Some(FIELD_EFFECTIVE_TO) => errors.push((FIELD_EFFECTIVE_TO, error.message)),
                _ => general.push(error.message),
            }
        }
        self.errors = errors;
        self.problem = (!general.is_empty()).then(|| general.join(" "));
        self.dates_conflict = false;
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 服务层把这一段当成一个整体拒绝（最常见的是和这个人别的段时间上重叠）：服务层不针对表单上的某一栏，
    /// 说明写在表单下面；冲突的是日期段，两个月份栏一并描红。
    pub fn set_conflict(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        self.errors.clear();
        self.problem = Some(message);
        self.dates_conflict = true;
        // 光标放到"自"上：多数时候要改的是新一段的生效月份
        let from = self.from.read(cx).input().clone();
        from.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// 不属于这个表单任何一栏的拒绝（这一段已经被别人改掉、作废了……），写在表单最下面。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.errors.clear();
        self.dates_conflict = false;
        self.problem = Some(problem);
        cx.notify();
    }

    fn clear_problems(&mut self, cx: &mut Context<Self>) {
        if !self.errors.is_empty() || self.problem.is_some() {
            self.errors.clear();
            self.problem = None;
            self.dates_conflict = false;
            cx.notify();
        }
    }

    /// 发法换了：金额一栏的标签和说明跟着变，上一次的提示清掉。
    fn method_changed(&mut self, cx: &mut Context<Self>) {
        self.clear_problems(cx);
        cx.notify();
    }

    /// 月份栏变了（从年历里选中、打开或关上年历）：清提示、重画（说明行要按新的月份重算）。
    fn month_changed(&mut self, cx: &mut Context<Self>) {
        self.clear_problems(cx);
        cx.notify();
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
        } else if field == FIELD_FROM {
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
    /// 清掉上一次的提示（界面上是人从下拉里选，事件会清）。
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
        }
        self.clear_problems(cx);
    }

    /// 往表单里填一项（界面测试用）：`field` 是校验时用的字段名（金额、生效月份、截止月份），发法填
    /// `method`（按存库的文字选），备注填 `note`；人员用 [`StandardForm::select_employee`]。
    /// 程序填值不发事件，所以这里替界面把"内容改了之后"的事走一遍：清掉上一次的提示、说明行重算。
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
            FIELD_FROM => {
                let state = month_input(&self.from, cx);
                write(&state, window, cx)
            }
            FIELD_EFFECTIVE_TO => {
                let state = month_input(&self.to, cx);
                write(&state, window, cx)
            }
            "method" => self.method.select(value, window, cx),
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

    /// 此刻是不是"日期段冲突"的状态：两个月份栏描红（界面测试用）。
    pub fn dates_conflict(&self) -> bool {
        self.dates_conflict
    }

    /// 金额输入框里的文字（界面测试用）。
    pub fn amount_text(&self, cx: &App) -> String {
        text_of(&self.amount, cx)
    }

    /// 发法的下拉（界面测试按存库的文字选一项用）。
    pub fn method(&self) -> &Choice {
        &self.method
    }

    // --- 字段 -------------------------------------------------------------------

    fn person_field(&self) -> Field {
        let error = self.error(&[FIELD_EMPLOYEE]);
        field()
            .label("人员")
            .required(true)
            .child(
                Select::new(&self.people)
                    .id("std-employee")
                    .placeholder("请选择")
                    .w_full()
                    .h(CONTROL_HEIGHT)
                    .disabled(self.editing.is_some()),
            )
            .when_some(error, |this, error| {
                // 画的时候才取主题色（字段构造函数手里没有 cx）
                this.description_fn(move |_, cx| {
                    widgets::problem_line(problem_id("std-employee"), &error, cx)
                })
            })
    }

    fn amount_field(
        &self,
        label: &str,
        description: Option<&'static str>,
        hint: &'static str,
        cx: &App,
    ) -> Field {
        let error = self.error(&[FIELD_AMOUNT]);
        field()
            .label(label.to_string())
            .required(true)
            .child(text_input(&self.amount, "std-amount", error.is_some(), cx))
            // 说明、核对提醒、出错说明画在同一个位置：字段的说明只有一个位置，这里一次画全
            .description_fn(move |_, cx| {
                div()
                    .v_flex()
                    .gap_1()
                    .children(description.map(|text| div().child(text)))
                    .child(widgets::hint_line(hint_id("std-amount"), hint, cx))
                    .children(error.clone().map(|error| {
                        widgets::problem_line(problem_id("std-amount"), &error, cx)
                            .into_any_element()
                    }))
            })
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
            None if self.dates_conflict => field()
                .label(label)
                .required(required)
                .child(month_control(id, state, true, cx)),
            None => month_field(id, label, state, required, None, cx),
        }
    }
}

impl Render for StandardForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let method = self.method_code(cx);
        let (label, description, hint) = amount_texts(method);
        let form = Form::new()
            .columns(2)
            .child(self.person_field())
            .child(choice_field("std-method-field", "发法", &self.method, None))
            .child(self.amount_field(label, description, hint, cx))
            .child(self.month(
                "std-from",
                "自（生效月份）",
                &self.from,
                true,
                FIELD_FROM,
                cx,
            ))
            .child(self.month(
                "std-to",
                "至（截止月份，可不填）",
                &self.to,
                false,
                FIELD_EFFECTIVE_TO,
                cx,
            ))
            .child(
                field()
                    .label("备注")
                    .child(Textarea::new(&self.note).h(px(76.))),
            );
        let cutoff_hint = self.cutoff_hint(cx);
        let problem = self.problem.clone();
        // 说明行用次要色：它不是出错，只是提前告诉人保存后会怎样
        let cutoff = cutoff_hint.map(|text| {
            div()
                .id("std-cutoff-hint")
                .test_support()
                .text_xs()
                .text_color(muted)
                .child(text)
                .into_any_element()
        });
        let problem = problem.map(|problem| {
            widgets::problem_line("std-form-problem", &problem, cx).into_any_element()
        });
        div()
            .id("std-form")
            .test_support()
            .v_flex()
            .gap_3()
            .p_4()
            .child(form)
            .child(div().v_flex().gap_2().children(cutoff).children(problem))
    }
}
