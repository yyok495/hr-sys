//! 员工详情"工资社保"页签：这个人某一年度（年度可切换）的工资、社保逐月明细。
//!
//! 数据来自 `HrService::employee_pay_year`（一条条 [`MonthFacts`]，和"工资及社保报表"
//! 共用同一套事实），界面只摆出来，不做计算：全年合计取 `hr_domain::report::summarize`
//! 的合计行，工资项目的名称与顺序从 `service.payroll` 的项目清单里读，都是读取。
//! 做成 GPUI 实体是因为它要自己响应"换年度""点选某个月"：状态在 [`PayYearPane`] 上，
//! 员工档案页在它变化时重画详情（见 `EmployeesPage::new` 里的 observe）。

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, IndexPath, Sizable as _, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Pixels, StatefulInteractiveElement as _, Styled, TestSupportExt, Window, div,
    px,
};

use hr_app::{EmployeeId, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::money::format_cents;
use hr_domain::pay_model::PayMonth;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::report::{self, summarize};
use hr_domain::report::{MonthFacts, ReportCell, ReportDimension, ReportFilter, SocialFact, col};

use crate::grid::{self, GridCell, GridColumn, GridTable, TagKind};
use crate::metrics::{CONTROL_HEIGHT, HEADER_ROW_HEIGHT, ROW_HEIGHT};
use crate::widgets;

use super::EmployeesPage;

/// 标题行的小标题文字（页签的门面，年度下拉挂在它右边）。
const PANE_TITLE: &str = "工资与社保（按年度）";
/// 合计块里"名称：值"的标签栏宽度：按最长的"社保公积金（个人）"（9 个全角字）定宽，标签不折行。
const TOTAL_LABEL_WIDTH: f32 = 132.;
/// 年度下拉的固定宽度："2026" 4 个字符加下拉箭头放得下，也给标题留出地方。
const YEAR_SELECT_WIDTH: f32 = 112.;

/// "工资社保"页签的内容实体。
pub struct PayYearPane {
    /// 取数用的服务；第一次 [`Self::show`] 时存下——换年度、点月份都发生在实体自己的回调里，
    /// 那些回调拿不到页面手里的 `Arc<HrService>`。
    service: Option<Arc<HrService>>,
    /// 现在显示的是谁。
    employee: Option<EmployeeId>,
    /// 现在的年度；库里没有工资数据、还没选过时是 `None`。
    year: Option<i32>,
    /// 年度切换的备选：全库有工资数据的年份，新的在前。
    years: Vec<i32>,
    /// 备选年份和年度下拉还没对齐。取数路径上（`show`）没有 window，改不了下拉的选项，
    /// 同步放到页面收到通知时的回调里做（[`Self::sync_years_if_stale`]）。
    years_stale: bool,
    /// 这个人这一年的逐月事实。
    facts: Vec<MonthFacts>,
    /// 全年合计（`summarize` 合计行的金额）；这一年还没有记录、或没取到数时是 `None`。
    totals: Option<YearTotals>,
    /// 各月的工资项目清单（名称 + 显示顺序），从 `payroll` 读来；明细里按它摆项目。
    item_labels: BTreeMap<YearMonth, Vec<ItemLabel>>,
    /// 点选中的月份（明细块显示它）。
    selected_month: Option<YearMonth>,
    /// 年度下拉。
    year_select: Entity<SelectState<Vec<String>>>,
    /// 逐月表（行 = 有工资表的月份）。
    table: Entity<TableState<GridTable>>,
    /// 取数失败的原因（直接可显示）；没有问题时是 `None`。
    problem: Option<String>,
}

/// 一个月的工资项目清单里的一项：编码、名称、显示顺序（`payroll` 的 `items` 读来）。
struct ItemLabel {
    code: String,
    name: String,
    sort_order: u32,
}

/// 全年合计的七个金额（单位"分"）。都来自 `summarize` 的合计行，界面不自己加。
#[derive(Debug, Clone, Copy)]
struct YearTotals {
    gross: i64,
    social_person: i64,
    tax: i64,
    union: i64,
    net: i64,
    social_unit: i64,
    cost: i64,
}

impl YearTotals {
    /// 从一张汇总表的合计行按列编码取出各金额；取不到合计行（不会发生）时是 `None`。
    fn from_table(table: &report::ReportTable) -> Option<Self> {
        let row = table.rows.iter().find(|row| row.is_total)?;
        let money = |key: &str| -> Option<i64> {
            let ix = table.columns.iter().position(|column| column.key == key)?;
            match row.cells.get(ix) {
                Some(ReportCell::Money(cents)) => Some(*cents),
                _ => None,
            }
        };
        Some(Self {
            gross: money(col::GROSS)?,
            social_person: money(col::SOCIAL_PERSON)?,
            tax: money(col::TAX)?,
            union: money(col::UNION)?,
            net: money(col::NET)?,
            social_unit: money(col::SOCIAL_UNIT)?,
            cost: money(col::COST)?,
        })
    }
}

impl PayYearPane {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let year_select = cx.new(|cx| SelectState::new(Vec::<String>::new(), None, window, cx));
        // 逐月表的列：月份、状态、应发、实发，基准宽度合计 324px——360px 的详情分栏里
        // 不出横向滚动条（任务书的定数）
        let columns = vec![
            GridColumn::new("month", "月份", 72.),
            GridColumn::new("status", "状态", 60.),
            GridColumn::right("gross", "应发工资", 96.),
            GridColumn::right("net", "实发工资", 96.),
        ];
        let table = grid::new_table(columns, true, window, cx);

        // 年度下拉：使用者选了一个年份就重新取数（程序里 set_selected_index 不发 Confirm，
        // 这个回调只会是使用者点的，见 AGENTS.md 第 10 节）
        cx.subscribe_in(
            &year_select,
            window,
            |this, _, event: &SelectEvent<Vec<String>>, _window, cx| {
                let SelectEvent::Confirm(Some(text)) = event else {
                    return;
                };
                let Ok(year) = text.parse::<i32>() else {
                    return;
                };
                let Some(service) = this.service.clone() else {
                    return;
                };
                this.set_year(year, service, cx);
            },
        )
        .detach();
        // 逐月表：点一行，下面的明细换成那个月（不重新取数）
        cx.subscribe_in(
            &table,
            window,
            |this, _, event: &TableEvent, _window, cx| {
                if let TableEvent::SelectRow(row_ix) = event {
                    this.pick_row(*row_ix, cx);
                }
            },
        )
        .detach();

        Self {
            service: None,
            employee: None,
            year: None,
            years: Vec::new(),
            years_stale: false,
            facts: Vec::new(),
            totals: None,
            item_labels: BTreeMap::new(),
            selected_month: None,
            year_select,
            table,
            problem: None,
        }
    }

    /// 选中的人变了、或数据可能变了：重新取数。年度默认停在现在看的那一年，第一次看停在
    /// 最新的一年。下拉里还没有的备选年份由页面的 observe 回调补（[`Self::sync_years_if_stale`]）：
    /// 这里没有 window，改不了下拉的选项。
    pub fn show(&mut self, service: Arc<HrService>, employee: EmployeeId, cx: &mut Context<Self>) {
        self.service = Some(service);
        self.employee = Some(employee);
        self.problem = None;
        // 备选年份取全库的（这个人某年没有记录时也能切到别的年份去看）
        self.years = self
            .service
            .as_ref()
            .map(|service| service.pay_report_years())
            .unwrap_or_default();
        self.years_stale = true;
        match self.year.or_else(|| self.years.first().copied()) {
            Some(year) => self.load_year(year, cx),
            None => {
                // 库里一个工资月份都没有：不是错，界面显示"没有记录"
                self.year = None;
                self.clear_data();
            }
        }
        cx.notify();
    }

    /// 换一个年度并重新取数（年度下拉的 Confirm 回调和界面测试都走这里）。
    pub fn set_year(&mut self, year: i32, service: Arc<HrService>, cx: &mut Context<Self>) {
        self.service = Some(service);
        self.load_year(year, cx);
    }

    /// 年度下拉的备选跟 `years` 对齐。页面在收到本实体的通知时调用（那条路径上有 window）：
    /// `show` 取到新的备选年份时自己改不了下拉，先记个标记，等这里补。
    pub fn sync_years_if_stale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.years_stale {
            return;
        }
        self.years_stale = false;
        let labels: Vec<String> = self.years.iter().map(|year| year.to_string()).collect();
        let selected = self
            .year
            .and_then(|year| self.years.iter().position(|found| *found == year));
        // set_items / set_selected_index 只会通知下拉自己（不发 Confirm），不会再绕回页面
        self.year_select.update(cx, |select, cx| {
            select.set_items(labels, window, cx);
            select.set_selected_index(selected.map(IndexPath::new), window, cx);
        });
    }

    /// 重新取这一年的数：逐月事实、全年合计、各月工资项目的名称；默认选中最新一个月。
    fn load_year(&mut self, year: i32, cx: &mut Context<Self>) {
        self.year = Some(year);
        self.selected_month = None;
        self.problem = None;
        self.totals = None;
        let Some(service) = self.service.clone() else {
            self.clear_data();
            self.refresh_table_rows(cx);
            cx.notify();
            return;
        };
        let Some(employee) = self.employee else {
            self.clear_data();
            self.refresh_table_rows(cx);
            cx.notify();
            return;
        };
        let facts = match service.employee_pay_year(employee, year) {
            Ok(facts) => facts,
            Err(error) => {
                // 取不到就不显示旧数据，原因原样给出
                self.clear_data();
                self.problem = Some(error.to_string());
                self.refresh_table_rows(cx);
                cx.notify();
                return;
            }
        };
        // 全年合计：口径在 hr-domain（summarize 的合计行），界面只按列编码取数
        let Some(filter) = year_filter(year) else {
            self.clear_data();
            self.problem = Some("年份超出范围，算不出全年合计".to_string());
            self.refresh_table_rows(cx);
            cx.notify();
            return;
        };
        match summarize(&facts, ReportDimension::All, &filter) {
            Ok(table) => self.totals = YearTotals::from_table(&table),
            Err(error) => {
                self.clear_data();
                self.problem = Some(error.to_string());
                self.refresh_table_rows(cx);
                cx.notify();
                return;
            }
        }
        // 各月工资项目的名称与顺序：从 payroll 的项目清单读（一个人一年最多 12 个月）
        let mut labels = BTreeMap::new();
        for fact in &facts {
            if labels.contains_key(&fact.month) {
                continue;
            }
            labels.insert(fact.month, month_item_labels(&service, fact.month));
        }
        self.item_labels = labels;
        self.facts = facts;
        // 默认选中这一年最晚的一个月（set_selected_row 会再发一次 SelectRow，设的是同一个月）
        self.selected_month = self.facts.last().map(|fact| fact.month);
        self.refresh_table_rows(cx);
        if let Some(last) = self.facts.len().checked_sub(1) {
            self.table
                .update(cx, |table, cx| table.set_selected_row(last, cx));
        }
        cx.notify();
    }

    /// 清掉逐月数据（取数失败或还没选中人时）；下拉的备选年份不动。
    fn clear_data(&mut self) {
        self.facts.clear();
        self.totals = None;
        self.item_labels.clear();
        self.selected_month = None;
    }

    /// 表格里点了一行：明细换成那个月，取数不变。
    fn pick_row(&mut self, row_ix: usize, cx: &mut Context<Self>) {
        let Some(month) = self.month_rows().get(row_ix).copied() else {
            return;
        };
        self.selected_month = Some(month);
        cx.notify();
    }

    // --- 给测试和调用的读取方法 ---

    /// 现在显示的是谁。
    pub fn employee(&self) -> Option<EmployeeId> {
        self.employee
    }

    /// 现在的年度。
    pub fn year(&self) -> Option<i32> {
        self.year
    }

    /// 年度切换的备选：全库有工资数据的年份，新的在前。
    pub fn years(&self) -> &[i32] {
        &self.years
    }

    /// 这个人这一年的逐月事实。
    pub fn facts(&self) -> &[MonthFacts] {
        &self.facts
    }

    /// 点选中的月份。
    pub fn selected_month(&self) -> Option<YearMonth> {
        self.selected_month
    }

    /// 逐月表里从上到下的月份（这一年里有工资表的月份，从早到晚）。
    pub fn month_rows(&self) -> Vec<YearMonth> {
        self.facts.iter().map(|fact| fact.month).collect()
    }

    /// 全年应发工资（单位"分"）；这一年还没有记录、或没取到数时是 `None`。
    pub fn total(&self) -> Option<i64> {
        self.totals.map(|totals| totals.gross)
    }

    // --- 渲染 ---

    /// 详情分栏里的内容。`width` 是详情分栏现在的宽度（默认 360px、可拖宽），
    /// 排版按它来，别按整窗宽度。
    pub fn render_pane(&mut self, width: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut pane = div()
            .id("pay-year-pane")
            .test_support()
            .v_flex()
            // 块之间只隔 4px：1366 × 768 下这个分栏只有三百多像素高，上面每省一点，
            // 逐月表就能多露出一点月份行（2026-12-27 真实窗口截图：隔 8px 时一行都露不出来）
            .gap_1()
            .child(self.render_year_header(cx))
            // 闭包参数标成 String（不标会被推断成 &str，编译不过——AGENTS.md 第 10 节的老坑）
            .when_some(self.problem.clone(), |pane, problem: String| {
                pane.child(widgets::error_banner(&problem, cx))
            });

        // 库里一个工资月份都没有：只显示引导，下面各块都不画
        if self.years.is_empty() {
            return pane
                .child(
                    div()
                        .id("employee-pay-empty")
                        .test_support()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("还没有工资表，暂时没有工资和社保记录。"),
                )
                .into_any_element();
        }

        // 全年合计（这一年还没有记录时不画空合计）
        if let Some(totals) = self.totals {
            pane = pane.child(self.render_totals(width, totals, cx));
        }
        if self.facts.is_empty() {
            if self.problem.is_none() {
                pane = pane.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("这一年还没有工资记录。"),
                );
            }
        } else {
            pane = pane.child(self.render_month_table(cx));
            if let Some(note) = self.render_editing_note(cx) {
                pane = pane.child(note);
            }
            pane = pane.child(self.render_selected_month(cx));
        }
        pane.into_any_element()
    }

    /// 标题行：小标题在左，年度下拉在右。
    fn render_year_header(&self, cx: &App) -> AnyElement {
        div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            // 标题占剩余宽度、下拉固定宽：分栏再窄也互不挤掉
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(widgets::section_title(PANE_TITLE, cx)),
            )
            .child(
                div().flex_shrink_0().w(px(YEAR_SELECT_WIDTH)).child(
                    Select::new(&self.year_select)
                        .id("employee-pay-year")
                        .h(CONTROL_HEIGHT),
                ),
            )
            .into_any_element()
    }

    /// 全年合计：几行"名称：值"，宽了按两对一行排（金额都来自 `summarize` 的合计行）。
    /// 应发工资那一格带编号和无障碍名称：界面测试靠它对照数值（无头窗口里主页面被
    /// 视图保留，文字快照里没有它的文字——AGENTS.md 第 10 节）。
    fn render_totals(&self, width: Pixels, totals: YearTotals, cx: &App) -> AnyElement {
        let gross_text = format_cents(totals.gross);
        let gross_value = div()
            .id("employee-pay-total-gross")
            .aria_label(gross_text.clone())
            .test_support()
            .child(gross_text);
        let list = DescriptionList::horizontal()
            // 小一档只是把行距从 4px 收到 2px（字号不变）：七行合计省出十几像素给下面的逐月表
            .small()
            .columns(pairs_for(width))
            .label_width(px(TOTAL_LABEL_WIDTH))
            .bordered(false)
            .child(DescriptionItem::new("应发工资").value(gross_value.into_any_element()))
            .child(
                DescriptionItem::new("社保公积金（个人）")
                    .value(format_cents(totals.social_person)),
            )
            .child(DescriptionItem::new("个税").value(format_cents(totals.tax)))
            .child(DescriptionItem::new("工会经费").value(format_cents(totals.union)))
            .child(DescriptionItem::new("实发工资").value(format_cents(totals.net)))
            .child(
                DescriptionItem::new("社保公积金（单位）").value(format_cents(totals.social_unit)),
            )
            .child(DescriptionItem::new("费用合计").value(format_cents(totals.cost)));
        div()
            .id("employee-pay-total")
            .test_support()
            .v_flex()
            .gap_1()
            .child(list)
            // 只解释"费用合计"这一个自造的口径，一句话占一行；"编辑中的月份还会变"的提醒
            // 挪到逐月表下面（render_editing_note），别在这里折成两行把月份行挤出可视区
            .child(
                div()
                    .text_xs()
                    .line_height(px(18.))
                    .text_color(cx.theme().muted_foreground)
                    .child("费用合计 = 应发工资 + 社保公积金（单位）。"),
            )
            .into_any_element()
    }

    /// 逐月表下面的一句提醒：这一年里有编辑中的月份才画——它们的数和全年合计都还会变。
    /// 放在表格下面而不放在合计块里：360px 的分栏里它在上面要占一到两行，
    /// 正好把月份行挤出可视区（2026-12-27 真实窗口截图）。
    fn render_editing_note(&self, cx: &App) -> Option<AnyElement> {
        if self.facts.iter().all(|fact| fact.closed) {
            return None;
        }
        Some(
            div()
                .id("employee-pay-editing-note")
                .test_support()
                .text_xs()
                .line_height(px(18.))
                .text_color(cx.theme().muted_foreground)
                .child("标「编辑中」的月份数字还会变，全年合计跟着变。")
                .into_any_element(),
        )
    }

    /// 逐月表：行 = 这一年里有工资表的月份。高度给死——滚动体里的内容禁止收缩，
    /// 表格靠 `h_full` 拿不到高度，会缩成表头那么高（AGENTS.md 第 10 节）。
    fn render_month_table(&self, cx: &Context<Self>) -> AnyElement {
        let rows = self.facts.len();
        div()
            .id("employee-pay-table")
            .test_support()
            .flex_shrink_0()
            .h(px(f32::from(HEADER_ROW_HEIGHT)
                + f32::from(ROW_HEIGHT) * rows as f32
                + 2.))
            .child(grid::host(&self.table, &cx.entity()))
            .into_any_element()
    }

    /// 点选月份的明细：标题、当月工资项目逐项、分险种社保。
    fn render_selected_month(&self, cx: &Context<Self>) -> AnyElement {
        let mut block = div()
            .id("employee-pay-month")
            .test_support()
            .v_flex()
            .gap_2();
        let Some(month) = self.selected_month else {
            return block.into_any_element();
        };
        let Some(fact) = self.facts.iter().find(|fact| fact.month == month) else {
            return block.into_any_element();
        };
        let title = month_title_text(fact);
        block = block
            .child(
                // 带无障碍名称：界面测试靠它确认标题（无头窗口里主页面文字不进快照）
                div()
                    .id("employee-pay-month-title")
                    .test_support()
                    .aria_label(title.clone())
                    .text_sm()
                    .font_semibold()
                    .child(title),
            )
            .child(self.render_month_items(fact, cx))
            .child(self.render_month_social(fact, cx));
        block.into_any_element()
    }

    /// 当月工资项目：名称在左、金额在右，按工资项目的显示顺序排；
    /// 编码在项目清单里找不到的排在最后、显示编码本身。应发、实发两行加粗。
    fn render_month_items(&self, fact: &MonthFacts, cx: &App) -> AnyElement {
        let mut section = div()
            .id("employee-pay-items")
            .test_support()
            .v_flex()
            .child(widgets::section_title("工资项目", cx));
        // 不计发的月份没有工资项目：只说明原因，不列项目
        if !fact.included {
            return section
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("这个月不计发：{}", fact.off_reason)),
                )
                .into_any_element();
        }
        for (code, name, cents, bold) in month_item_rows(fact, self.item_labels.get(&fact.month)) {
            // 应发工资的金额带编号和无障碍名称（界面测试对照用，同屏只有明细这一个）。
            // 带 test_support 的元素在测试构建里被包一层，两个分支各自完整构建
            let is_gross = code == pay_item::GROSS_PAY;
            let amount_text = format_cents(cents);
            let amount = if is_gross {
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .when(bold, |line| line.font_semibold())
                    .id("employee-pay-item-gross")
                    .aria_label(amount_text.clone())
                    .test_support()
                    .child(amount_text)
                    .into_any_element()
            } else {
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .when(bold, |line| line.font_semibold())
                    .child(amount_text)
                    .into_any_element()
            };
            section = section.child(
                div()
                    .h_flex()
                    .items_baseline()
                    .justify_between()
                    .gap_2()
                    .child(
                        // 名称占剩余宽度、长了折行；金额不让它挤走
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .when(bold, |line| line.font_semibold())
                            .child(name),
                    )
                    .child(amount),
            );
        }
        section.into_any_element()
    }

    /// 当月社保公积金：每个险种一行（标题 = 险种名，说明 = 基数与大病加项，
    /// 右侧两行 = 个人、单位）。算不出来画"—"，不画 0.00。
    /// 险种名的元素带编号和无障碍名称：界面测试靠它确认画的是哪个险种。
    fn render_month_social(&self, fact: &MonthFacts, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let mut section = div()
            .id("employee-pay-social")
            .test_support()
            .v_flex()
            .child(widgets::section_title("社保公积金", cx));
        if fact.social.is_empty() {
            return section
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("这个月没有参保记录。"),
                )
                .into_any_element();
        }
        for (ix, social) in fact.social.iter().enumerate() {
            // "其他单位缴"：本单位对应的代扣格不出数，挂个标签说明缴在哪
            let tag = social
                .other_unit
                .then(|| grid::status_tag(TagKind::Info, "其他单位缴", cx).into_any_element());
            let person = social
                .person_cents
                .map_or_else(|| "—".to_string(), format_cents);
            let unit = social
                .unit_cents
                .map_or_else(|| "—".to_string(), format_cents);
            let trailing = div()
                .v_flex()
                .items_end()
                .flex_shrink_0()
                .text_sm()
                .child(format!("个人 {person}"))
                .child(format!("单位 {unit}"));
            let note = social_note(social);
            let mut line = div()
                .v_flex()
                .gap_1()
                .py_2()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .id(ElementId::from(format!(
                                            "employee-pay-social-kind-{ix}"
                                        )))
                                        .aria_label(social.kind_name.clone())
                                        .test_support()
                                        .min_w_0()
                                        .text_sm()
                                        .child(social.kind_name.clone()),
                                )
                                .children(tag),
                        )
                        .child(trailing),
                );
            if !note.is_empty() {
                line = line.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(note),
                );
            }
            section = section.child(line);
        }
        section.into_any_element()
    }

    /// 把逐月表的行换成现在的 `facts`。
    fn refresh_table_rows(&mut self, cx: &mut Context<Self>) {
        let rows: Vec<Vec<GridCell>> = self.facts.iter().map(month_row_cells).collect();
        grid::show_rows(&self.table, rows, cx);
    }
}

impl EmployeesPage {
    /// "工资社保"页签的实体（界面测试读它的现状、驱动取数用）。
    pub fn pay_year_pane(&self) -> Entity<PayYearPane> {
        self.pay_year.clone()
    }
}

// ---------- 小函数（不碰实体状态，方便单独看口径） ----------

/// 一整年的筛选区间（1 月到 12 月，编辑中的月份也算）；年份超出范围时是 `None`
/// （`employee_pay_year` 会先报错，这里只是兜底）。
fn year_filter(year: i32) -> Option<ReportFilter> {
    let year = i16::try_from(year).ok()?;
    Some(ReportFilter {
        from: YearMonth::new(year, 1),
        to: YearMonth::new(year, 12),
        closed_only: false,
        department_ids: None,
    })
}

/// 一个月的工资项目清单（名称 + 显示顺序），从 `payroll` 的 `items` 读来。
/// 读取失败（这个月刚好坏了）按空处理：明细里找不到名称的编码会显示编码本身。
fn month_item_labels(service: &HrService, month: YearMonth) -> Vec<ItemLabel> {
    let mut labels: Vec<ItemLabel> = service
        .payroll(PayMonth(month))
        .map(|view| {
            view.items
                .into_iter()
                .map(|item| ItemLabel {
                    code: item.code,
                    name: item.name,
                    sort_order: item.sort_order,
                })
                .collect()
        })
        .unwrap_or_default();
    labels.sort_by_key(|label| label.sort_order);
    labels
}

/// 当月明细里的项目行：`(编码, 名称, 金额, 是否加粗)`。按项目清单的顺序摆有金额的编码，
/// 清单里没有的编码排在最后、显示编码本身；应发、实发两行加粗。
fn month_item_rows(
    fact: &MonthFacts,
    labels: Option<&Vec<ItemLabel>>,
) -> Vec<(String, String, i64, bool)> {
    let mut rows: Vec<(String, String, i64, bool)> = Vec::new();
    let mut used: Vec<&str> = Vec::new();
    for label in labels.into_iter().flatten() {
        if let Some(cents) = fact.amounts.get(&label.code) {
            let bold = label.code == pay_item::GROSS_PAY || label.code == pay_item::NET_PAY;
            rows.push((label.code.clone(), label.name.clone(), *cents, bold));
            used.push(label.code.as_str());
        }
    }
    for (code, cents) in &fact.amounts {
        if !used.contains(&code.as_str()) {
            rows.push((code.clone(), code.clone(), *cents, false));
        }
    }
    rows
}

/// 合计块一行排几对：标签栏按最长的"社保公积金（个人）"定 [`TOTAL_LABEL_WIDTH`]，
/// 一对至少标签加大约五个字的值。360px 的分栏里一行一对，拖宽了才两对。
fn pairs_for(width: Pixels) -> usize {
    let content = (f32::from(width) - 32.).max(0.);
    let pair = TOTAL_LABEL_WIDTH + 100.;
    ((content / pair) as usize).clamp(1, 2)
}

/// 明细标题："2026-11（已封账）"、"2026-11（编辑中，数字还会变）"、
/// "2026-11 · 不计发：借调"。
fn month_title_text(fact: &MonthFacts) -> String {
    if fact.included {
        if fact.closed {
            format!("{}（已封账）", fact.month.display())
        } else {
            format!("{}（编辑中，数字还会变）", fact.month.display())
        }
    } else {
        format!("{} · 不计发：{}", fact.month.display(), fact.off_reason)
    }
}

/// 逐月表状态列的标签颜色：不计发优先（它是行级属性，编辑中是月级属性——
/// 编辑中的月份里也有不计发的行，看行就知道这个人这个月发不发）。
fn row_status_kind(fact: &MonthFacts) -> TagKind {
    if !fact.included {
        TagKind::Neutral
    } else if fact.closed {
        TagKind::Success
    } else {
        TagKind::Warning
    }
}

/// 逐月表状态列的文字（颜色见 [`row_status_kind`]）。
fn row_status_text(fact: &MonthFacts) -> String {
    if fact.included {
        if fact.closed {
            "已封账".to_string()
        } else {
            "编辑中".to_string()
        }
    } else {
        "不计发".to_string()
    }
}

/// 逐月表一行的四个格：月份、状态、应发、实发。不计发的行没有工资数——
/// 两个金额格画"—"（[`GridCell::Empty`]），不画 0.00。
fn month_row_cells(fact: &MonthFacts) -> Vec<GridCell> {
    let money = |cents: i64| -> GridCell {
        if fact.included {
            GridCell::Number(format_cents(cents))
        } else {
            GridCell::Empty
        }
    };
    vec![
        GridCell::text(fact.month.display()),
        GridCell::Tag(row_status_kind(fact), row_status_text(fact)),
        money(fact.gross_cents()),
        money(fact.net_cents()),
    ]
}

/// 一条险种事实的说明：登记的基数；医疗带大病固定加项时补一句。没有数就不画这段。
fn social_note(social: &SocialFact) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(base) = social.base_cents {
        parts.push(format!("基数 {}", format_cents(base)));
    }
    if let Some(illness) = social.illness_cents {
        parts.push(format!("其中大病固定加项 {} 元", format_cents(illness)));
    }
    parts.join("，")
}

// ---------- 单元测试 ----------

#[cfg(test)]
mod tests {
    use super::*;
    use hr_domain::model::EmployeeId;
    use std::collections::BTreeMap;

    /// 造一条事实（金额按"分"直接给）。
    fn fact(month: (i16, i8), included: bool) -> MonthFacts {
        MonthFacts {
            month: YearMonth::new(month.0, month.1).expect("测试月份有效"),
            closed: true,
            employee: EmployeeId(1),
            employee_no: "T0001".to_string(),
            name: "测试甲".to_string(),
            department_id: None,
            department: String::new(),
            category: String::new(),
            grade: String::new(),
            included,
            off_reason: if included {
                String::new()
            } else {
                "借调".to_string()
            },
            amounts: BTreeMap::new(),
            social: Vec::new(),
        }
    }

    /// 计发的行：两个金额格是格式化好的数（右对齐列）。
    #[test]
    fn an_included_row_formats_money() {
        let mut row = fact((2026, 11), true);
        row.amounts.insert(pay_item::GROSS_PAY.to_string(), 123_456);
        row.amounts.insert(pay_item::NET_PAY.to_string(), 100_000);
        let cells = month_row_cells(&row);
        assert_eq!(cells[0], GridCell::text("2026-11"));
        assert_eq!(
            cells[1],
            GridCell::Tag(TagKind::Success, "已封账".to_string())
        );
        assert_eq!(cells[2], GridCell::Number("1,234.56".to_string()));
        assert_eq!(cells[3], GridCell::Number("1,000.00".to_string()));
    }

    /// 不计发的行：状态列是不计发，两个金额格画"—"（GridCell::Empty），不画 0.00。
    #[test]
    fn an_excluded_row_draws_dash_for_money() {
        let row = fact((2026, 12), false);
        let cells = month_row_cells(&row);
        assert_eq!(
            cells[1],
            GridCell::Tag(TagKind::Neutral, "不计发".to_string())
        );
        assert_eq!(cells[2], GridCell::Empty);
        assert_eq!(cells[3], GridCell::Empty);
    }

    /// 编辑中（未封账）的计发行：状态列是"编辑中"。
    #[test]
    fn an_open_row_is_marked_editing() {
        let mut row = fact((2026, 12), true);
        row.closed = false;
        let cells = month_row_cells(&row);
        assert_eq!(
            cells[1],
            GridCell::Tag(TagKind::Warning, "编辑中".to_string())
        );
    }

    /// 明细的项目行：按项目清单的顺序排，清单里没有的编码排在最后、显示编码本身；
    /// 应发、实发两行加粗。
    #[test]
    fn item_rows_follow_the_sort_order_and_bolds_the_subtotals() {
        let mut row = fact((2026, 11), true);
        row.amounts.insert(pay_item::GROSS_PAY.to_string(), 100_000);
        row.amounts.insert(pay_item::NET_PAY.to_string(), 80_000);
        row.amounts.insert("hand_made".to_string(), 5_00);
        let labels = vec![
            ItemLabel {
                code: pay_item::GROSS_PAY.to_string(),
                name: "应发工资".to_string(),
                sort_order: 1,
            },
            ItemLabel {
                code: "other".to_string(),
                name: "别的项目".to_string(),
                sort_order: 2,
            },
            ItemLabel {
                code: pay_item::NET_PAY.to_string(),
                name: "实发工资".to_string(),
                sort_order: 3,
            },
        ];
        let rows = month_item_rows(&row, Some(&labels));
        // "别的项目"没有金额：不出现；hand_made 不在清单里，排最后、显示编码
        let codes: Vec<&str> = rows.iter().map(|(code, ..)| code.as_str()).collect();
        assert_eq!(
            codes,
            vec![pay_item::GROSS_PAY, pay_item::NET_PAY, "hand_made"]
        );
        assert_eq!(rows[0].1, "应发工资");
        assert!(rows[0].3, "应发工资加粗");
        assert_eq!(rows[1].1, "实发工资");
        assert!(rows[1].3, "实发工资加粗");
        assert_eq!(rows[2].1, "hand_made", "清单里没有的编码显示编码本身");
        assert!(!rows[2].3);
    }

    /// 合计块一行排几对：默认宽度的分栏（可用 328px）一行一对，分栏拖到能放下
    /// 两对（内容区 464px = 2 × 232px）才两对。
    #[test]
    fn total_pairs_follow_the_pane_width() {
        assert_eq!(pairs_for(px(280.)), 1);
        assert_eq!(pairs_for(px(360.)), 1);
        assert_eq!(pairs_for(px(495.)), 1);
        assert_eq!(pairs_for(px(496.)), 2);
        assert_eq!(pairs_for(px(2000.)), 2);
    }
}
