//! "工资及社保报表"页：按部门 / 人员类别 / 职级 / 逐人等维度、按"从年月到年月"的期间
//! 汇总工资与社保的报表。
//!
//! 数据与汇总逻辑全在共用底座里（`hr-app` 的 `pay::report` 取事实与导出、`hr-domain` 的
//! `report` 做汇总与分月），这里只采集筛选条件、把结果表摆出来、接导出和逐人跳转；
//! 任何筛选条件一变就同步重算（数据量小），不设"统计"按钮。画面在 [`view`] 子模块里。

mod view;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableEvent, TableState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext, Context, Div, Entity, IntoElement, ParentElement as _, Stateful, Styled as _,
    Window, div, px,
};

use hr_app::pay::report::DepartmentOption;
use hr_app::{AppError, EmployeeId, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::model::DepartmentId;
use hr_domain::money::format_cents;
use hr_domain::report::{
    ReportCell, ReportCellKind, ReportDimension, ReportFilter, ReportMeasure, ReportTable,
    cell_order, col,
};

use crate::grid;
use crate::pages::DetailTab;
use crate::support::{
    self, Bridge, Choice, DataHub, Go, MonthFieldState, Navigator, SearchableNames,
    searchable_select,
};
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};

/// 统计维度下拉的选项（编码，显示文字）。编码只在本页面里流转，取数前翻译成
/// [`ReportDimension`]。
const DIMENSION_OPTIONS: [(&str, &str); 4] = [
    ("department", "按部门"),
    ("category", "按人员类别"),
    ("grade", "按职级"),
    ("employee", "按人员（逐人）"),
];

/// 显示方式下拉的选项：汇总（每个维度值一行 + 合计）和分月（行 = 维度值，列 = 各月）。
const MODE_OPTIONS: [(&str, &str); 2] = [("summary", "汇总"), ("monthly", "分月")];

/// 指标下拉的选项（只在"分月"时显示）。底座交代过：计发人月数是给图表算人均用的，
/// 不在这张报表里列。
const MEASURE_OPTIONS: [(&str, &str); 8] = [
    ("headcount", "人数"),
    ("gross", "应发工资"),
    ("net", "实发工资"),
    ("social_person", "社保公积金（个人）"),
    ("social_unit", "社保公积金（单位）"),
    ("tax", "个税"),
    ("union", "工会经费"),
    ("cost", "费用合计"),
];

/// 编码翻译成统计维度；认不出的编码按默认的"按部门"（下拉的选项都来自本文件，到不了这里）。
fn dimension_of(code: &str) -> ReportDimension {
    match code {
        "category" => ReportDimension::Category,
        "grade" => ReportDimension::Grade,
        "employee" => ReportDimension::Employee,
        _ => ReportDimension::Department,
    }
}

/// 编码翻译成指标；认不出的按"人数"（同上，防御一下）。
fn measure_of(code: &str) -> ReportMeasure {
    match code {
        "gross" => ReportMeasure::Gross,
        "net" => ReportMeasure::Net,
        "social_person" => ReportMeasure::SocialPerson,
        "social_unit" => ReportMeasure::SocialUnit,
        "tax" => ReportMeasure::Tax,
        "union" => ReportMeasure::Union,
        "cost" => ReportMeasure::Cost,
        _ => ReportMeasure::Headcount,
    }
}

/// 年月栏里现在填的年月；留空或还没写完整时是 `None`。
fn month_text(state: &Entity<MonthFieldState>, cx: &App) -> Option<YearMonth> {
    let raw = state.read(cx).input().read(cx).value().trim().to_string();
    if raw.is_empty() {
        return None;
    }
    YearMonth::parse(&raw)
}

/// 一列的基准宽度（也是最窄宽度）。汇总模式按部门 9 列合计 996px、逐人 10 列 1066px，
/// 1366 × 768 下表格约 1096px 宽，不出横向滚动条；分月模式月份多了允许横向滚动。
///
/// 金额列不是一律 104px（2026-12-26 真实窗口截图）：“社保公积金（个人）”“社保公积金（单位）”
/// 两个表头有九个字，104px 放不下，和左边的“应发工资”“实发工资”连成一串。
fn column_base(key: &str, dimension: ReportDimension) -> f32 {
    match key {
        col::LABEL => {
            if dimension == ReportDimension::Employee {
                110.
            } else {
                140.
            }
        }
        col::DEPARTMENT => 100.,
        col::HEADCOUNT => 56.,
        col::GROSS | col::NET => 108.,
        col::SOCIAL_PERSON | col::SOCIAL_UNIT => 146.,
        col::TAX => 84.,
        col::UNION => 96.,
        // 费用合计；分月模式的月份列（表头最长是“2026-12（编辑中）”）和“合计”列
        _ => 120.,
    }
}

/// 结果表各列的（编码, 表头），按顺序。编码和表头一起比：按部门 / 按人员类别 / 按职级三种维度的
/// 列编码一模一样，只有第一列的表头不同——只比编码的话换了维度表头还留着上一个维度的名字
/// （2026-12-26 真实窗口截图：按人员类别汇总时第一列还写着“部门”）。
fn column_signature(table: &ReportTable) -> Vec<(String, String)> {
    table
        .columns
        .iter()
        .map(|column| (column.key.clone(), column.label.clone()))
        .collect()
}

// ---------------------------------------------------------------------------
// 表格：通用表（`grid.rs`）的格型没有"加粗"这种摆法，合计行要整行加粗，照它的样子
// 自己摆一份；斑马纹、列宽伸缩、末列收口都复用共用的件。
// ---------------------------------------------------------------------------

/// 报表表格里的一列：键和表头来自领域层的结果表，宽度对齐由界面定。
struct ReportColumnSpec {
    key: String,
    label: String,
    base: f32,
    /// 数字列右对齐。
    right: bool,
}

/// 报表表格里的一行：领域层的格（画的时候再格式化）、它在结果表里的行号、逐人维度的员工编号、
/// 是不是合计行。
#[derive(Clone)]
struct ReportGridRow {
    /// 在结果表（`ReportTable::rows`）里的行号：导出时按表格里此刻的行序重排结果表。
    source: usize,
    cells: Vec<ReportCell>,
    /// 逐人维度时有值：双击这一行、选中后点"查看这个人"都靠它（按行记，排序之后也对）。
    employee: Option<EmployeeId>,
    total: bool,
}

/// 报表的表格数据。
struct ReportGrid {
    columns: Vec<ReportColumnSpec>,
    rows: Vec<ReportGridRow>,
    /// 领域层排好的原始顺序：点表头排序的"默认"档回到它。
    default_rows: Vec<ReportGridRow>,
    widths: ColumnWidths,
}

impl ReportGrid {
    fn new(columns: Vec<ReportColumnSpec>) -> Self {
        let widths = ColumnWidths::new(columns.iter().map(|column| px(column.base)));
        Self {
            columns,
            rows: Vec::new(),
            default_rows: Vec::new(),
            widths,
        }
    }

    /// 换掉全部的行，同时记下这就是默认顺序。
    fn set_rows(&mut self, rows: Vec<ReportGridRow>) {
        debug_assert!(
            rows.iter().all(|row| row.cells.len() == self.columns.len()),
            "每一行的格数要和列数一致"
        );
        self.default_rows = rows.clone();
        self.rows = rows;
    }

    /// 按第 `col_ix` 列排数据行，合计行始终留在最后（和领域层 `sort_rows`、导出的行序一致）。
    /// 稳定排序：两格一样时保持原来的先后。
    fn sort_displayed(&mut self, col_ix: usize, descending: bool) {
        let mut data: Vec<ReportGridRow> = Vec::with_capacity(self.rows.len());
        let mut totals: Vec<ReportGridRow> = Vec::new();
        for row in self.rows.drain(..) {
            if row.total {
                totals.push(row);
            } else {
                data.push(row);
            }
        }
        data.sort_by(|left, right| {
            cell_order(left.cells.get(col_ix), right.cells.get(col_ix), descending)
        });
        data.extend(totals);
        self.rows = data;
    }
}

impl FitsColumns for ReportGrid {
    fn column_widths(&mut self) -> &mut ColumnWidths {
        &mut self.widths
    }
}

impl TableDelegate for ReportGrid {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = &self.columns[col_ix];
        Column::new(column.key.as_str(), column.label.as_str())
            // 点表头排序：升序、降序、回到默认顺序；合计行始终在最后
            .sortable()
            .resizable(true)
            .movable(false)
            .width(self.widths.get(col_ix))
            .min_width(px(MIN_COLUMN_WIDTH))
            .when(column.right, |column| column.text_right())
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        grid::zebra_row(row_ix, cx)
    }

    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        table_fit::trailing_column()
    }

    /// 点表头右端的排序图标。比较规则在领域层（`cell_order`），和导出用的 `sort_rows` 一致。
    /// 排序打乱了行号，原来选中的那一行现在可能是另一个人，所以把表格的选中清掉。
    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        match sort {
            ColumnSort::Default => self.rows = self.default_rows.clone(),
            ColumnSort::Ascending => self.sort_displayed(col_ix, false),
            ColumnSort::Descending => self.sort_displayed(col_ix, true),
        }
        // 这里是表格实体正在更新时调进来的，不能再进它自己的更新（会报"已经在更新中"）；
        // 等这一轮更新结束再清选中
        cx.defer_in(window, |table, _, cx| table.clear_selection(cx));
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        // 合计行整行加粗，一眼分清"合计"和数据行
        let total = self.rows.get(row_ix).is_some_and(|row| row.total);
        // 数字列（金额、人数）：整月没有工资表的格画成弱化的"—"，不是 0 也不是空白
        let numeric = self.columns.get(col_ix).is_some_and(|column| column.right);
        let mut cell = div();
        if total {
            cell = cell.font_semibold();
        }
        let shown = cell_text(
            self.rows.get(row_ix).and_then(|row| row.cells.get(col_ix)),
            numeric,
        );
        match shown {
            CellText::Text(text) => cell.child(text),
            CellText::Dash => cell.text_color(cx.theme().muted_foreground).child("—"),
            CellText::Blank => cell.child(" "),
        }
    }
}

/// 一格在表格里画的文字。
#[derive(Debug, PartialEq, Eq)]
enum CellText {
    Text(String),
    /// 数字列里没有值：这个月没有工资表。
    Dash,
    /// 文字列里的空格（合计行的名称列以外的留白）。
    Blank,
}

/// 领域层的一格画成什么：金额千分位两位小数，人数是整数；数字列（金额、人数）里的空字符串
/// 表示"这个月没有工资表"，画成"—"而不是 0 或空白（评审：分月表里缺的月份原来是留白，
/// 看的人分不清是没有工资表还是金额为 0）。
fn cell_text(cell: Option<&ReportCell>, numeric: bool) -> CellText {
    match cell {
        Some(ReportCell::Text(text)) if !text.is_empty() => CellText::Text(text.clone()),
        Some(ReportCell::Text(_)) if numeric => CellText::Dash,
        Some(ReportCell::Money(cents)) => CellText::Text(format_cents(*cents)),
        Some(ReportCell::Count(count)) => CellText::Text(count.to_string()),
        _ => CellText::Blank,
    }
}

/// 建一张报表表格。
fn new_grid(
    columns: Vec<ReportColumnSpec>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TableState<ReportGrid>> {
    cx.new(|cx| {
        TableState::new(ReportGrid::new(columns), window, cx)
            .row_selectable(true)
            .cell_selectable(false)
            .col_selectable(false)
    })
}

// ---------------------------------------------------------------------------
// 页面
// ---------------------------------------------------------------------------

/// "工资及社保报表"页。
pub struct PayReportPage {
    /// 服务层句柄（公开成字段，界面测试也读得到）。
    pub service: Arc<HrService>,
    /// 数据变化登记处：别的页面改了工资数据，这里要重新取数时用它。
    pub hub: Entity<DataHub>,
    nav: Navigator,
    /// 起始月份（筛选控件的状态实体公开给界面测试）。
    pub from: Entity<MonthFieldState>,
    /// 结束月份。
    pub to: Entity<MonthFieldState>,
    /// 统计维度。
    pub dimension: Entity<Choice>,
    /// 显示方式（汇总 / 分月）。
    pub mode: Entity<Choice>,
    /// 指标（只在"分月"时显示）。
    pub measure: Entity<Choice>,
    /// 组织范围（带搜索的下拉；状态实体公开给界面测试）。
    pub department: Entity<SelectState<SearchableNames>>,
    /// 组织范围下拉各下标对应的部门编号；第一项 `None` 是"全部部门"。
    department_ids: Vec<Option<DepartmentId>>,
    /// 只看已封账的月份。
    closed_only: bool,
    /// 现在统计用的维度（从下拉读出后存一份，getter 不用拿 `cx`）。
    current_dimension: ReportDimension,
    /// 最近一次成功统计用的筛选；导出文件名也从它取期间。
    last_filter: ReportFilter,
    /// 最近一次的统计结果。
    table: Option<ReportTable>,
    /// 结果表格。
    grid: Entity<TableState<ReportGrid>>,
    /// 现在表格的各列（编码、表头）；变了才重建表格，没变只换行。
    grid_signature: Vec<(String, String)>,
    /// 正在后台导出。
    busy: bool,
    /// 服务层报的错误（如"起始月份不能晚于结束月份"），这时不画表格。
    problem: Option<String>,
    /// 库里有没有工资月份（决定空状态的文案）。
    has_months: bool,
    /// 上一次取数时的全部筛选条件；条件没变就不重取（编辑中的月份每次都要现算，能省则省）。
    last_signature: Option<String>,
}

/// 下拉的选项要"编码 + 文字"一对，把本文件的常量表翻译过去。
fn options_of(table: &[(&str, &str)]) -> Vec<(String, String)> {
    table
        .iter()
        .map(|(code, label)| ((*code).to_string(), (*label).to_string()))
        .collect()
}

impl PayReportPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 默认期间：库里最早到最晚的工资月份；一个都没有时年月栏先空着（空状态给引导）
        let span = service.pay_month_span();
        let default_from = span.as_ref().map(|(from, _)| from.display());
        let default_to = span.as_ref().map(|(_, to)| to.display());
        let from_input = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder("YYYY-MM");
            match &default_from {
                Some(text) => input.default_value(text.as_str()),
                None => input,
            }
        });
        let to_input = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder("YYYY-MM");
            match &default_to {
                Some(text) => input.default_value(text.as_str()),
                None => input,
            }
        });
        let from = cx.new(|_| MonthFieldState::wrap(from_input.clone()));
        let to = cx.new(|_| MonthFieldState::wrap(to_input.clone()));
        // 年月框里打字（一个字符一个 Change 事件）：每次都按现在的条件重算
        for input in [from_input, to_input] {
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                if support::content_changed(event) {
                    this.reload(false, window, cx);
                }
            })
            .detach();
        }
        // 年历里选中一个月：年历只改输入框的文字、不发输入框的事件（程序填值不发事件），
        // 所以盯着年月栏自己
        for state in [&from, &to] {
            let state = state.clone();
            cx.observe_in(&state, window, |this, _, window, cx| {
                this.reload(false, window, cx)
            })
            .detach();
        }

        let dimension = cx.new(|cx| {
            Choice::new(
                &options_of(&DIMENSION_OPTIONS),
                Some("department"),
                window,
                cx,
            )
        });
        let mode =
            cx.new(|cx| Choice::new(&options_of(&MODE_OPTIONS), Some("summary"), window, cx));
        let measure =
            cx.new(|cx| Choice::new(&options_of(&MEASURE_OPTIONS), Some("headcount"), window, cx));
        // 订阅的是 Choice 里包着的下拉状态（Choice 自己不发事件，见 support.rs）
        for choice in [&dimension, &mode, &measure] {
            let state = choice.read(cx).entity().clone();
            cx.subscribe_in(
                &state,
                window,
                |this, _, _: &SelectEvent<Vec<String>>, window, cx| {
                    this.reload(false, window, cx);
                },
            )
            .detach();
        }

        // 组织范围：第一项"全部部门"，后面是带层级缩进的部门
        let mut labels = vec!["全部部门".to_string()];
        let mut department_ids = vec![None];
        let options: Vec<DepartmentOption> = service.department_options();
        for option in &options {
            labels.push(option.label.clone());
            department_ids.push(Some(option.id));
        }
        let department = cx.new(|cx| searchable_select(labels, Some(0), window, cx));
        cx.subscribe_in(
            &department,
            window,
            |this, _, _: &SelectEvent<SearchableNames>, window, cx| {
                this.reload(false, window, cx);
            },
        )
        .detach();

        let grid = new_grid(Vec::new(), window, cx);
        // 数据变了（别的页面建了工资月份、封了账……）：重新统计
        let observed = hub.clone();
        cx.observe_in(&observed, window, |this, _, window, cx| {
            this.reload(true, window, cx)
        })
        .detach();

        let mut page = Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
            from,
            to,
            dimension,
            mode,
            measure,
            department,
            department_ids,
            closed_only: false,
            current_dimension: ReportDimension::Department,
            last_filter: ReportFilter::default(),
            table: None,
            grid,
            grid_signature: Vec::new(),
            busy: false,
            problem: None,
            has_months: span.is_some(),
            last_signature: None,
        };
        page.reload(true, window, cx);
        page
    }

    /// 外壳建好之后登记跳转通道：逐人报表里点一个人到他的档案。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    // --- 取数 ---------------------------------------------------------------

    /// 全部筛选条件拼成一行字：条件没变就不重取（编辑中的月份每次取数都要现算）。
    fn signature(&self, cx: &App) -> String {
        let from = self
            .from
            .read(cx)
            .input()
            .read(cx)
            .value()
            .trim()
            .to_string();
        let to = self.to.read(cx).input().read(cx).value().trim().to_string();
        let dimension = self.dimension.read(cx).code(cx).unwrap_or_default();
        let mode = self.mode.read(cx).code(cx).unwrap_or_default();
        let measure = self.measure.read(cx).code(cx).unwrap_or_default();
        let department = self.department.read(cx).selected_index(cx).map(|ix| ix.row);
        format!(
            "{from}|{to}|{dimension}|{mode}|{measure}|{department:?}|{}",
            self.closed_only
        )
    }

    /// 组织范围下拉里选中的部门及其所有下级（"含下级"在界面展开，口径 5）；"全部部门"是 `None`。
    fn department_set(&self, cx: &App) -> Option<HashSet<DepartmentId>> {
        let ix = self.department.read(cx).selected_index(cx).map(|ix| ix.row);
        let id = ix
            .and_then(|ix| self.department_ids.get(ix).copied())
            .flatten()?;
        Some(self.service.expand_department(id).into_iter().collect())
    }

    /// 按现在的筛选条件重新统计。`force` 为真时不看条件有没有变（数据被别的页面改过，
    /// 条件没变也要重取）。
    fn reload(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let signature = self.signature(cx);
        if !force && self.last_signature.as_deref() == Some(signature.as_str()) {
            return;
        }
        self.problem = None;
        // 起止两个年月都认得出来才重算；还没填完整的先保留上一次的结果、不报错
        let from = month_text(&self.from, cx);
        let to = month_text(&self.to, cx);
        let (Some(from), Some(to)) = (from, to) else {
            cx.notify();
            return;
        };
        let dimension = dimension_of(&self.dimension.read(cx).code(cx).unwrap_or_default());
        let measure = if self.mode.read(cx).code(cx).as_deref() == Some("monthly") {
            Some(measure_of(
                &self.measure.read(cx).code(cx).unwrap_or_default(),
            ))
        } else {
            None
        };
        let filter = ReportFilter {
            from: Some(from),
            to: Some(to),
            closed_only: self.closed_only,
            department_ids: self.department_set(cx),
        };
        match self.service.pay_report(filter.clone(), dimension, measure) {
            Ok(table) => {
                // 列变了（换了维度或显示方式）才重建表格；只换了期间就只换行
                let rebuild = self.grid_signature != column_signature(&table);
                self.last_filter = filter;
                self.current_dimension = dimension;
                self.table = Some(table);
                self.has_months = true;
                self.last_signature = Some(signature);
                if rebuild {
                    self.rebuild_table(window, cx);
                }
                self.show_rows(cx);
            }
            // 服务层的错误原样摆出来（"起始月份不能晚于结束月份"等），表格不画
            Err(error) => self.problem = Some(error.to_string()),
        }
        cx.notify();
    }

    /// 按现在的结果表重建表格（列的定义变了：维度、显示方式换了）。
    fn rebuild_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table.as_ref() else {
            return;
        };
        let dimension = self.current_dimension;
        let columns: Vec<ReportColumnSpec> = table
            .columns
            .iter()
            .map(|column| ReportColumnSpec {
                key: column.key.clone(),
                label: column.label.clone(),
                base: column_base(&column.key, dimension),
                // 文字列左对齐，金额、人数右对齐
                right: column.kind != ReportCellKind::Text,
            })
            .collect();
        self.grid_signature = column_signature(table);
        let grid = new_grid(columns, window, cx);
        cx.subscribe_in(&grid, window, |this, _, event: &TableEvent, window, cx| {
            this.on_table_event(event, window, cx);
        })
        .detach();
        // 表格自己变了（点表头排序后清掉了选中）页面也要重画："查看这个人"按钮跟着收起
        let observed = grid.clone();
        cx.observe(&observed, |_, _, cx| cx.notify()).detach();
        self.grid = grid;
    }

    /// 期间里整月没有工资表的月份的说明（"2026-09、2026-10 没有工资表，表里画“—”"）；
    /// 没有缺的月份、还没统计出来时是 `None`。
    pub fn missing_months_text(&self) -> Option<String> {
        let months = &self.table.as_ref()?.months_without_facts;
        if months.is_empty() {
            return None;
        }
        let listed = months
            .iter()
            .map(|month| month.display())
            .collect::<Vec<_>>()
            .join("、");
        Some(format!("{listed} 没有工资表，表里画“—”。"))
    }

    /// 把结果表的行摆进表格：格还是领域层的原样，画的时候再格式化；合计行做上记号（画的时候整行加粗）。
    fn show_rows(&self, cx: &mut App) {
        let Some(table) = self.table.as_ref() else {
            return;
        };
        let rows: Vec<ReportGridRow> = table
            .rows
            .iter()
            .enumerate()
            .map(|(source, row)| ReportGridRow {
                source,
                cells: row.cells.clone(),
                employee: row.employee,
                total: row.is_total,
            })
            .collect();
        self.grid.update(cx, |grid, cx| {
            grid.delegate_mut().set_rows(rows);
            grid.refresh(cx);
        });
    }

    fn on_table_event(&mut self, event: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // 选中变了：逐人模式下说明行右边的"查看这个人的工资社保…"跟着出没
            // （按钮读表格此刻选中的行，点表头排序之后也对）
            TableEvent::SelectRow(_) => cx.notify(),
            // 双击直接跳（组件库有这个事件，一起支持）
            TableEvent::DoubleClickedRow(row_ix) => self.open_row(*row_ix, window, cx),
            _ => {}
        }
    }

    /// 到表格第 `row_ix` 行那个人的档案（停在"工资社保"页签）。合计行没有员工编号，点了不动。
    fn open_row(&mut self, row_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(employee) = self.row_employee(row_ix, cx) {
            self.nav
                .go(Go::Employee(employee, DetailTab::Pay), window, cx);
        }
    }

    /// 表格第 `row_ix` 行对应的人：按表格里此刻的行序找。
    fn row_employee(&self, row_ix: usize, cx: &App) -> Option<EmployeeId> {
        self.grid
            .read(cx)
            .delegate()
            .rows
            .get(row_ix)
            .and_then(|row| row.employee)
    }

    /// 说明行右边的"查看这个人的工资社保…"：跳到表格里选中的那个人。
    pub fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row_ix) = self.grid.read(cx).selected_row() {
            self.open_row(row_ix, window, cx);
        }
    }

    /// 表格里此刻选中的行是不是一个能跳的人（逐人模式里才有按钮）。
    pub fn selected_employee(&self, cx: &App) -> Option<EmployeeId> {
        self.grid
            .read(cx)
            .selected_row()
            .and_then(|row_ix| self.row_employee(row_ix, cx))
    }

    /// 界面测试用：按表格里此刻的行序读第一列的文字（看排序的结果）。
    pub fn displayed_labels(&self, cx: &App) -> Vec<String> {
        self.grid
            .read(cx)
            .delegate()
            .rows
            .iter()
            .filter_map(|row| match row.cells.first() {
                Some(ReportCell::Text(text)) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    // --- 筛选条件的程序入口（界面测试也用） ----------------------------------

    /// 改起始月份输入框并重新统计（程序填值不发事件，所以这里自己调一次）。
    pub fn set_from(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.from.read(cx).input().clone();
        input.update(cx, |input, cx| input.set_value(text, window, cx));
        self.reload(false, window, cx);
    }

    /// 改结束月份输入框并重新统计。
    pub fn set_to(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.to.read(cx).input().clone();
        input.update(cx, |input, cx| input.set_value(text, window, cx));
        self.reload(false, window, cx);
    }

    /// 勾或取消"只看已封账的月份"并重新统计。
    pub fn set_closed_only(&mut self, checked: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.closed_only = checked;
        self.reload(false, window, cx);
    }

    /// 换统计维度并重新统计（下拉的程序改法不发事件，界面测试从这里走）。
    pub fn pick_dimension(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        let choice = self.dimension.clone();
        choice.update(cx, |choice, cx| choice.select(code, window, cx));
        self.reload(false, window, cx);
    }

    /// 换显示方式并重新统计。
    pub fn pick_mode(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        let choice = self.mode.clone();
        choice.update(cx, |choice, cx| choice.select(code, window, cx));
        self.reload(false, window, cx);
    }

    /// 换指标并重新统计。
    pub fn pick_measure(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        let choice = self.measure.clone();
        choice.update(cx, |choice, cx| choice.select(code, window, cx));
        self.reload(false, window, cx);
    }

    /// 按下标选组织范围并重新统计（0 是"全部部门"）。
    pub fn pick_department(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let department = self.department.clone();
        department.update(cx, |state, cx| {
            state.set_selected_index(Some(gpui_kit::component::IndexPath::new(ix)), window, cx);
        });
        self.reload(false, window, cx);
    }

    // --- 导出 ---------------------------------------------------------------

    /// 有可以导出的结果（有表、除合计外还有行）。
    fn has_result(&self) -> bool {
        self.table.is_some() && self.row_count() > 0
    }

    /// 点"导出 Excel"：直接弹"另存为"（导出不算不可逆，不用二次确认），
    /// 选好位置后在后台写文件；取消时什么都不做。
    fn pick_export_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.has_result() {
            return;
        }
        let name = self.export_file_name();
        let dir = support::export_dir(&self.service);
        let receiver = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let _ = this.update_in(cx, |page, window, cx| page.export_to(path, window, cx));
        })
        .detach();
    }

    /// 建议的文件名：`工资及社保报表_按部门_202608-202612.xlsx`（维度文字照底座的写法，
    /// 期间取现在统计用的起止月份）。
    fn export_file_name(&self) -> String {
        let (from, to) = match (self.last_filter.from, self.last_filter.to) {
            (Some(from), Some(to)) => (from, to),
            // 没统计成功过（按钮不该点得到）：兜底用库里现有期间，再没有就占一个年代
            _ => self.service.pay_month_span().unwrap_or((
                YearMonth::new(1970, 1).expect("一月是合法月份"),
                YearMonth::new(1970, 12).expect("十二月是合法月份"),
            )),
        };
        let dimension = self.current_dimension.title_text();
        format!(
            "工资及社保报表_{dimension}_{}{:02}-{}{:02}.xlsx",
            from.year, from.month, to.year, to.month
        )
    }

    /// 导出到指定的文件（界面测试直接调，不弹"另存为"）。写文件放在后台线程。
    pub fn export_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut table) = self.table.clone() else {
            return;
        };
        // 导出跟界面上的排序走：按表格里此刻的行序重排结果表（合计行还在最后）
        let order: Vec<usize> = self
            .grid
            .read(cx)
            .delegate()
            .rows
            .iter()
            .map(|row| row.source)
            .collect();
        if !order.is_empty() {
            table.rows = order
                .iter()
                .map(|&source| table.rows[source].clone())
                .collect();
        }
        self.busy = true;
        cx.notify();
        let service = Arc::clone(&self.service);
        let target = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.export_report(&table, &path) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.export_done(result, target, window, cx)
            });
        })
        .detach();
    }

    fn export_done(
        &mut self,
        result: Result<(), AppError>,
        target: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(()) => support::success(format!("已导出到 {}", target.display()), window, cx),
            Err(error) => support::failure(format!("导出没有完成：{error}"), window, cx),
        }
        cx.notify();
    }

    // --- 界面测试读状态 -------------------------------------------------------

    /// 最近一次的统计结果；还没有时是 `None`。
    pub fn table(&self) -> Option<&ReportTable> {
        self.table.as_ref()
    }

    /// 数据行的行数（不含末尾的合计行）。
    pub fn row_count(&self) -> usize {
        self.table.as_ref().map_or(0, |table| {
            table.rows.iter().filter(|row| !row.is_total).count()
        })
    }

    /// 最近一次成功统计用的筛选条件。
    pub fn filter(&self) -> ReportFilter {
        self.last_filter.clone()
    }

    /// 现在的统计维度。
    pub fn dimension(&self) -> ReportDimension {
        self.current_dimension
    }

    /// 是否正在后台导出。
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// 此刻的错误说明（服务层原话）；没有时是 `None`。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 库里有没有工资月份（空状态的两种文案靠它分）。
    pub fn has_months(&self) -> bool {
        self.has_months
    }
}

#[cfg(test)]
mod tests {
    use super::{CellText, ReportCell, ReportColumnSpec, ReportGrid, ReportGridRow, cell_text};

    fn money(cents: i64) -> ReportCell {
        ReportCell::Money(cents)
    }

    #[test]
    fn a_blank_numeric_cell_is_a_dash_not_zero_or_nothing() {
        // 数字列里的空字符串 = 这个月没有工资表
        assert_eq!(
            cell_text(Some(&ReportCell::Text(String::new())), true),
            CellText::Dash
        );
        // 文字列里的空字符串照旧留白；没有这一格也留白
        assert_eq!(
            cell_text(Some(&ReportCell::Text(String::new())), false),
            CellText::Blank
        );
        assert_eq!(cell_text(None, true), CellText::Blank);
        assert_eq!(
            cell_text(Some(&money(123_456)), true),
            CellText::Text("1,234.56".to_string())
        );
        assert_eq!(
            cell_text(Some(&ReportCell::Count(3)), true),
            CellText::Text("3".to_string())
        );
    }

    /// 点表头排序时合计行留在最后；行里记的原始行号跟着行走（导出按它重排）。
    #[test]
    fn sorting_displayed_rows_keeps_the_total_last() {
        let columns = ["label", "amount"]
            .iter()
            .enumerate()
            .map(|(ix, key)| ReportColumnSpec {
                key: (*key).to_string(),
                label: (*key).to_string(),
                base: 100.,
                right: ix == 1,
            })
            .collect();
        let row = |source: usize, label: &str, cents: i64, total: bool| ReportGridRow {
            source,
            cells: vec![ReportCell::Text(label.to_string()), money(cents)],
            employee: None,
            total,
        };
        let mut grid = ReportGrid::new(columns);
        grid.set_rows(vec![
            row(0, "甲", 300, false),
            row(1, "乙", 100, false),
            row(2, "丙", 200, false),
            row(3, "合计", 600, true),
        ]);

        grid.sort_displayed(1, true);
        let order = |grid: &ReportGrid| -> Vec<(usize, String)> {
            grid.rows
                .iter()
                .map(|row| {
                    let ReportCell::Text(label) = &row.cells[0] else {
                        panic!("第一格应是文字");
                    };
                    (row.source, label.clone())
                })
                .collect()
        };
        assert_eq!(
            order(&grid),
            [
                (0, "甲".to_string()),
                (2, "丙".to_string()),
                (1, "乙".to_string()),
                (3, "合计".to_string())
            ]
        );

        grid.sort_displayed(1, false);
        assert_eq!(
            order(&grid),
            [
                (1, "乙".to_string()),
                (2, "丙".to_string()),
                (0, "甲".to_string()),
                (3, "合计".to_string())
            ]
        );
    }
}
