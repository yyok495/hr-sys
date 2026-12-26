//! 参保信息页的展示装配：页头、欠款余额块、参保登记的卡片（筛选、表格、底部操作行）、空状态。
//!
//! 这里只摆现成的东西，不给任何数做计算：金额用 `hr_domain::money::format_cents` 摆出来；
//! 哪些构成流水能从界面上作废，判定在 [`super::entry_voidable`]（手工登记的能，程序自动记的、
//! 从工资补扣的不能）。页面的状态、取数和调服务层在 [`super`]。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::Select;
use gpui_kit::component::{ActiveTheme, Disableable as _, Icon, Sizable as _, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled, TestSupportExt, Window, div, px,
};

use hr_app::pay::view::{ArrearsEntryRow, ArrearsFlow, ArrearsRow, SocialEnrollmentRow};
use hr_domain::money::format_cents;
use hr_domain::pay_model::{ArrearsSource, EnrollStatus};

use crate::grid::{self, GridCell, GridColumn, TagKind};
use crate::metrics::{
    CONTROL_HEIGHT, inline_button, inline_danger_button, quiet_danger_button, standard_button,
};
use crate::widgets;

use super::{ARREARS_MAX_HEIGHT, PERSON_WIDTH, SEARCH_WIDTH, SocialEnrollmentPage};

/// 列表的列。基准宽度按 1366 × 768 下表格的实际宽度（约 1080px）定，加起来 866px：基准宽度之和
/// 超过表格宽度时各列不缩、出横向滚动条（`table_fit`），最右的几列会被挤出可视区；
/// 表格更宽时多出来的宽度按基准宽度的比例分给各列。
pub(super) const COLUMNS: [GridColumn; 8] = [
    GridColumn::new("employee_no", "工号", 86.),
    GridColumn::new("name", "姓名", 72.),
    GridColumn::new("department", "部门", 120.),
    GridColumn::new("kind", "险种", 96.),
    GridColumn::new("status", "参保状态", 96.),
    GridColumn::right("start_month", "起始月份", 88.),
    GridColumn::right("end_month", "截止月份", 88.),
    GridColumn::new("note", "备注", 220.),
];

/// 计算自动记的流水的来源文字（`ArrearsSource::Auto.label()`，const fn）；
/// 欠款块的作废入口靠 [`super::entry_voidable`] 用它判定。
pub const AUTO_SOURCE_LABEL: &str = ArrearsSource::Auto.label();

/// 底部操作行左边的那一句。
const FOOTER_HINT: &str = "单击一段后可以修改、作废（作废要填原因）。已封账月份的工资不变。";

/// 参保登记卡片的最小高度（窗口宽、筛选条占一行时）：标题行、筛选条、表头加两行数据、底部操作行。
/// 窗口够高时卡片照旧占满剩下的地方；窗口矮到连这个高度都给不出时，整页可以滚动（见 [`Render`]）。
const LIST_CARD_MIN_HEIGHT: gpui_kit::Pixels = px(300.);
/// 窗口窄、筛选条折成两行时的最小高度：比上面多出一个筛选行。
const LIST_CARD_MIN_HEIGHT_NARROW: gpui_kit::Pixels = px(420.);
/// 窗口宽度不到这个数时按"筛选条折成两行"算：筛选行各项加起来约 1,050px（部门 400、险种 132、
/// 参保状态 132、搜索 200、勾选框和间距），加上左侧菜单，1366 宽的窗口刚好占一行，再窄就折行。
const NARROW_WINDOW_WIDTH: gpui_kit::Pixels = px(1300.);

impl Render for SocialEnrollmentPage {
    /// 整页可以滚动（使用者 2026-12-26 同意）：1024 × 640 下筛选条折成两行，顶部的欠款余额块再把地方
    /// 占掉，参保登记的表格一行数据都露不出。现在卡片至少有那么高（宽窗口 [`LIST_CARD_MIN_HEIGHT`]、
    /// 窄窗口 [`LIST_CARD_MIN_HEIGHT_NARROW`]），窗口给不出这么多就整页滚动；
    /// 窗口够高时和以前一样一屏放满、不出滚动条。
    ///
    /// 带滚动条的滚动容器要套一层定高的普通容器：登记测试用的编号在外面这层（`se-scroll`）上，
    /// 组件库的包装器不登记编号；里面的内容按窗口的高度铺满（`size_full`），各块最少要多高就多高，
    /// 加起来超过窗口才有得滚（`AGENTS.md` 第 10 节"滚动容器里的子元素要禁止收缩"）。
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = window.viewport_size().width < NARROW_WINDOW_WIDTH;
        let list_min_height = if narrow {
            LIST_CARD_MIN_HEIGHT_NARROW
        } else {
            LIST_CARD_MIN_HEIGHT
        };
        div().v_flex().size_full().child(
            div()
                .id("se-scroll")
                .test_support()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .v_flex()
                        .gap_4()
                        .size_full()
                        .child(self.render_header(cx))
                        .child(self.render_arrears_card(cx))
                        .child(self.render_list_card(cx, list_min_height))
                        .overflow_y_scrollbar(),
                ),
        )
    }
}

impl SocialEnrollmentPage {
    /// 页头：大标题加一句说明。和 `widgets::page_header` 一个样子，只是多了给测试定位的编号。
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .flex_shrink_0()
            .v_flex()
            .gap_1()
            .child(
                div()
                    .id("se-title")
                    .test_support()
                    .text_size(crate::metrics::TITLE_SIZE)
                    .line_height(px(28.))
                    .font_semibold()
                    .child("参保信息"),
            )
            .child(
                div()
                    .id("se-subtitle")
                    .test_support()
                    .text_sm()
                    .text_color(muted)
                    .child(self.subtitle()),
            )
            .into_any_element()
    }

    /// 欠款余额块：页面顶部的一张卡片。没有欠款时只有一句话。
    fn render_arrears_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut card = widgets::card(cx).flex_shrink_0();
        if let Some(error) = &self.arrears_error {
            card = card.child(widgets::error_banner(error, cx));
            return card.into_any_element();
        }
        if self.arrears.is_empty() {
            card = card.child(
                div()
                    .id("se-arrears-empty")
                    .test_support()
                    .px_4()
                    .py_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("当前没有未还清的社保欠款：当月社保个人部分工资不够扣的人，差额记在他名下的欠款里，这里列出、可登记收回。"),
            );
            return card.into_any_element();
        }
        let negative = self
            .arrears
            .iter()
            .filter(|row| row.balance_cents < 0)
            .count();
        let summary = div()
            .id("se-arrears-summary")
            .test_support()
            .min_w_0()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(if negative > 0 {
                format!(
                    "共 {} 人有欠款流水 · 余额为负 {} 人（收回的比欠的多，请核对收回登记）",
                    self.arrears.len(),
                    negative
                )
            } else if self.arrears_folded {
                format!(
                    "共 {} 人有欠款流水，展开后可以看每个人的构成",
                    self.arrears.len()
                )
            } else {
                format!(
                    "共 {} 人有欠款流水，点人名左边的小箭头看构成",
                    self.arrears.len()
                )
            });
        // 标题行右端的"收起 / 展开"：整个块只留这一行，下面的表格能多出好几行（收起过记进界面设置）。
        // 标题行自己排、内边距收紧：套 `widgets::card_header_actions_with` 会垫两层内边距，这一块高出近 30px，
        // 1366 × 768 下面的表格要少露一行（2026-12-26 真实窗口截图看到的）
        let fold = inline_button("se-arrears-fold")
            .label(if self.arrears_folded {
                "展开"
            } else {
                "收起"
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_arrears_block(cx)));
        let header = div()
            .h_flex()
            .items_center()
            .gap_2()
            .px_4()
            .pt_3()
            .pb_2()
            .flex_shrink_0()
            .child(div().text_sm().font_semibold().child("欠款余额"))
            .child(summary)
            .child(div().flex_1().min_w_0())
            .child(fold);
        let mut card = card.child(header);
        if self.arrears_folded {
            return card.into_any_element();
        }
        card = card.child(
            div().id("se-arrears-list").test_support().child(
                div()
                    .max_h(ARREARS_MAX_HEIGHT)
                    .child(
                        div().v_flex().px_4().pb_2().children(
                            self.arrears
                                .iter()
                                .map(|row| self.render_arrears_row(row, cx)),
                        ),
                    )
                    .overflow_y_scrollbar(),
            ),
        );
        card.into_any_element()
    }

    /// 欠款块里的一个人：人名、部门、余额、最早未还月份，左边是展开 / 收起构成的小按钮，
    /// 右边是"登记收回…"；展开时下面跟着构成。
    fn render_arrears_row(&self, row: &ArrearsRow, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let open = self.arrears_open == Some(row.employee);
        let negative = row.balance_cents < 0;
        let balance_color = if negative {
            theme.warning
        } else {
            theme.foreground
        };
        let entity = cx.entity();
        let employee = row.employee;
        let mut block = div()
            .v_flex()
            .flex_shrink_0()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .id(ElementId::from(format!(
                        "se-arrears-row-{}",
                        row.employee.0
                    )))
                    .test_support()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .child(
                        inline_button(format!("se-arrears-toggle-{}", row.employee.0))
                            .icon(
                                Icon::new(if open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .small()
                                .text_color(theme.muted_foreground),
                            )
                            .tooltip(if open { "收起构成" } else { "看构成" })
                            .on_click(move |_, _, cx| {
                                entity.update(cx, |page, cx| page.toggle_arrears(employee, cx));
                            }),
                    )
                    .child(
                        div()
                            .id(ElementId::from(format!(
                                "se-arrears-name-{}",
                                row.employee.0
                            )))
                            .test_support()
                            .text_sm()
                            .child(format!("{}（{}）", row.name, row.employee_no)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(row.department.clone()),
                    )
                    .child(
                        div()
                            .w(px(120.))
                            .text_sm()
                            .text_right()
                            .text_color(balance_color)
                            .child(format_cents(row.balance_cents)),
                    )
                    .child(
                        div()
                            .w(px(96.))
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(row.earliest_month.map_or_else(
                                || "—".to_string(),
                                |month| format!("最早未还 {}", month.display()),
                            )),
                    )
                    .child(
                        inline_button(format!("se-arrears-recover-{}", row.employee.0))
                            .label("登记收回…")
                            .on_click({
                                let entity = cx.entity();
                                move |_, window, cx| {
                                    entity.update(cx, |page, cx| {
                                        // 点击时按人找到欠款块此刻的那一行：收回跟着人走
                                        if let Some(found) = page
                                            .arrears()
                                            .iter()
                                            .find(|row| row.employee == employee)
                                        {
                                            let row = found.clone();
                                            page.open_recover(&row, window, cx);
                                        }
                                    })
                                }
                            }),
                    ),
            );
        if open {
            if negative {
                block = block.child(div().pl(px(36.)).pb_1().child(widgets::warning_line(
                    "se-arrears-negative",
                    "余额是负数：收回的比欠的多，请核对收回的登记。",
                    cx,
                )));
            }
            block = block.child(
                div().v_flex().pl(px(36.)).pb_2().gap_1().children(
                    row.entries
                        .iter()
                        .enumerate()
                        .map(|(ix, entry)| self.render_arrears_entry(row, ix, entry, cx)),
                ),
            );
        }
        block.into_any_element()
    }

    /// 构成里的一笔流水：月份、方向、来源、金额（按绝对值显示，方向看标签）、原因，行尾是
    /// "作废"按钮（手工登记的行）或一句说明（自动记的、从工资补扣的）。
    fn render_arrears_entry(
        &self,
        row: &ArrearsRow,
        ix: usize,
        entry: &ArrearsEntryRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let produced = entry.flow == ArrearsFlow::Produced;
        let tag = grid::status_tag(
            if produced {
                TagKind::Warning
            } else {
                TagKind::Success
            },
            if produced { "欠款产生" } else { "收回" },
            cx,
        );
        let entity = cx.entity();
        let person = format!("{}（{}）", row.name, row.employee_no);
        let voidable = super::entry_voidable(entry);
        div()
            .id(ElementId::from(format!(
                "se-arrears-entry-{}-{ix}",
                row.employee.0
            )))
            .test_support()
            .h_flex()
            .items_center()
            .gap_3()
            .text_xs()
            .child(
                div()
                    .w(px(64.))
                    .text_color(theme.muted_foreground)
                    .child(entry.month.display()),
            )
            .child(div().w(px(72.)).h_flex().child(tag))
            .child(
                div()
                    .w(px(84.))
                    .text_color(theme.muted_foreground)
                    .child(entry.source_label.clone()),
            )
            .child(
                div()
                    .w(px(96.))
                    .text_right()
                    .child(format_cents(entry.amount_cents.abs())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .child(entry.reason.clone()),
            )
            .child(if voidable {
                inline_danger_button(
                    ElementId::from(format!("se-arrears-void-{}-{ix}", row.employee.0)),
                    cx,
                )
                .label("作废")
                .on_click({
                    let entity = entity.clone();
                    let record = entry.record;
                    let person = person.clone();
                    let entry = entry.clone();
                    move |_, window, cx| {
                        let Some(record) = record else {
                            return;
                        };
                        entity.update(cx, |page, cx| {
                            page.open_arrears_void(person.clone(), record, &entry, window, cx);
                        });
                    }
                })
                .into_any_element()
            } else {
                div()
                    .flex_shrink_0()
                    .max_w(px(220.))
                    .text_color(theme.muted_foreground)
                    .child(if entry.record.is_some() {
                        "自动记的随当月重算，不能单独作废".to_string()
                    } else {
                        "工资补扣的收回，作废走「一次性发放与补差」".to_string()
                    })
                    .into_any_element()
            })
            .into_any_element()
    }

    /// 参保登记的卡片：标题行（汇总、右上角的两个按钮）、筛选行、取数失败的说明、
    /// 表格或空状态、底部操作行。`min_height` 是卡片的最小高度（[`Render`] 里按窗口宽窄定）。
    fn render_list_card(&self, cx: &mut Context<Self>, min_height: gpui_kit::Pixels) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let summary = div()
            .id("se-summary")
            .test_support()
            .min_w_0()
            .text_xs()
            .text_color(muted)
            .child(self.summary_text());
        // 规范约定：新增在右上。批量登记是次要操作，新增是主操作
        let actions = div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                div().h_flex().child(
                    standard_button("se-batch")
                        .secondary()
                        .label("批量登记…")
                        .on_click(cx.listener(|this, _, window, cx| this.open_batch(window, cx))),
                ),
            )
            .child(
                div().h_flex().child(
                    standard_button("se-add")
                        .primary()
                        .label("新增…")
                        .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx))),
                ),
            );
        // 卡片占满窗口剩下的高度，但不少于 min_height：窗口再矮就由整页滚动来腾地方
        let mut card = widgets::card(cx)
            .flex_1()
            .min_h(min_height)
            .child(widgets::card_header_actions_with(
                "参保登记",
                summary,
                actions,
            ))
            .child(self.render_filters(cx));
        if let Some(error) = &self.load_error {
            card = card.child(widgets::error_banner(error, cx));
        }
        if self.shown.is_empty() {
            // 取不到数的时候只留说明条（原因写在条上），不再叠一句"还没有参保信息"
            if self.load_error.is_none() {
                card = card.child(
                    div()
                        .id("se-empty")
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

    /// 筛选行：部门（可搜索的下拉）、险种、参保状态、姓名或工号，末尾是"显示已作废"的勾选框
    /// （作废之后唯一一段没了时底部操作行不在，勾选框放在筛选行里才够得着）。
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
                div().w(PERSON_WIDTH).child(
                    Select::new(&self.department_pick)
                        .id("se-department")
                        .placeholder("输入部门查找")
                        .h(CONTROL_HEIGHT),
                ),
                cx,
            ))
            .child(widgets::field(
                "险种",
                div()
                    .w(px(132.))
                    .child(self.kind.control("se-kind").h(CONTROL_HEIGHT)),
                cx,
            ))
            .child(widgets::field(
                "参保状态",
                div()
                    .w(px(132.))
                    .child(self.status.control("se-status-filter").h(CONTROL_HEIGHT)),
                cx,
            ))
            .child(widgets::field(
                "姓名或工号",
                div().w(SEARCH_WIDTH).child(crate::support::text_input(
                    &self.search,
                    "se-search",
                    false,
                    cx,
                )),
                cx,
            ))
            .child(
                div()
                    .id("se-voided-toggle")
                    .test_support()
                    .h(CONTROL_HEIGHT)
                    .h_flex()
                    .items_center()
                    .pb_1()
                    .flex_shrink_0()
                    .child(
                        Checkbox::new("se-show-voided")
                            .label("显示已作废")
                            .checked(self.show_voided)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.set_show_voided(*checked, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    /// 没有可列的段时卡片中间的说明：按筛选条件说清楚是"还没有登记"还是"没有符合筛选条件的"。
    fn empty_state(&self) -> AnyElement {
        let filtered = self.department.is_some()
            || self.kind_filter.is_some()
            || self.status_filter.is_some()
            || !self.search_text.is_empty();
        let description = if filtered {
            "没有符合筛选条件的参保信息，换个条件试试。".to_string()
        } else {
            "还没有参保信息。启用自动计算之前要先登记；基数在「缴费基数」页登记，比例在「缴费参数」页维护。点右上角「新增…」逐个登记，或「批量登记…」按部门一次登记。".to_string()
        };
        widgets::empty_state(IconName::IdCard, "还没有参保信息。", &description, None)
    }

    /// 底部操作行：左边一句怎么操作，右边"作废…""修改…"（都要先选中一段）。
    /// "显示已作废"在筛选行里（作废之后唯一一段没了时这一行不在，勾选框要够得着）。
    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = self.selected_row();
        let voided = selected.is_some_and(|row| row.enrollment.voided);
        let ready = selected.is_some() && !voided;
        // 没选中时两个按钮都禁用，停上去提示先在表里单击一段；选中的是已作废的段时也不能再改
        let tooltip = if voided {
            "这一段已经作废，不能再修改或作废"
        } else {
            "先在表里单击一段"
        };
        div()
            .id("se-footer")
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
                    .id("se-hint")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(FOOTER_HINT),
            )
            .child(
                quiet_danger_button("se-void", cx)
                    .label("作废…")
                    .disabled(!ready)
                    .when(!ready, |button| button.tooltip(tooltip))
                    .on_click(cx.listener(|this, _, window, cx| this.open_void(window, cx))),
            )
            .child(
                standard_button("se-edit")
                    .primary()
                    .label("修改…")
                    .disabled(!ready)
                    .when(!ready, |button| button.tooltip(tooltip))
                    .on_click(cx.listener(|this, _, window, cx| this.open_edit(window, cx))),
            )
            .into_any_element()
    }

    /// 列表的汇总（卡片标题后面那一句）：按没作废的段统计各状态的数量。
    fn summary_text(&self) -> String {
        let mut own = 0usize;
        let mut other = 0usize;
        let mut none_status = 0usize;
        for row in &self.rows {
            if row.enrollment.voided {
                continue;
            }
            match row.enrollment.status {
                EnrollStatus::Own => own += 1,
                EnrollStatus::OtherUnit => other += 1,
                EnrollStatus::None => none_status += 1,
            }
        }
        format!(
            "共 {} 段 · 本单位缴 {} · 其他单位缴 {} · 不缴 {}",
            own + other + none_status,
            own,
            other,
            none_status
        )
    }
}

/// 摆进表格的行，顺序同显示的行。已作废的段整行用次要色（灰掉），参保状态那一格换成"已作废"的标签。
pub(super) fn grid_rows(shown: &[SocialEnrollmentRow]) -> Vec<Vec<GridCell>> {
    shown
        .iter()
        .map(|row| {
            let enrollment = &row.enrollment;
            let voided = enrollment.voided;
            // 已作废的段文字用次要色
            let text = |value: String| {
                if voided {
                    GridCell::Muted(value)
                } else {
                    GridCell::text(value)
                }
            };
            let status = if voided {
                GridCell::Tag(TagKind::Danger, "已作废".to_string())
            } else {
                match enrollment.status {
                    EnrollStatus::Own => {
                        GridCell::Tag(TagKind::Success, enrollment.status.label().to_string())
                    }
                    EnrollStatus::OtherUnit => {
                        GridCell::Tag(TagKind::Info, enrollment.status.label().to_string())
                    }
                    EnrollStatus::None => {
                        GridCell::Tag(TagKind::Neutral, enrollment.status.label().to_string())
                    }
                }
            };
            let end_month = enrollment
                .end_month
                .map_or_else(|| "一直有效".to_string(), |month| month.display());
            vec![
                if voided {
                    GridCell::Muted(row.employee_no.clone())
                } else {
                    GridCell::Mono(row.employee_no.clone())
                },
                text(row.name.clone()),
                text(row.department.clone()),
                text(enrollment.kind.label().to_string()),
                status,
                text(enrollment.start_month.display()),
                text(end_month),
                GridCell::Muted(enrollment.note.clone()),
            ]
        })
        .collect()
}
