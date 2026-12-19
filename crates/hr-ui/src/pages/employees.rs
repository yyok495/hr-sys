//! 员工档案页：左侧员工列表（可筛选、可排序），右侧是选中员工的详情。
//!
//! 数据全部来自服务层；这里只负责把筛选条件交给服务层、把结果摆到界面上。
//! 取数失败时列表保持上一次的内容并在卡片里说明原因，不悄悄显示成"没有数据"。
//! 登记、修改、作废和查看完整身份证号在 `actions`，各页签记录的增改在 `record_actions`。

mod actions;
mod form;
mod panes;
mod record_actions;
mod records;

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::avatar::Avatar;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::empty::{
    Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::{
    Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IndexPath, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, TestSupportExt, Window, div, px,
};

use hr_app::{ContractExpiry, EmployeeDetail, EmployeeFilter, EmployeeId, EmployeeRow, HrService};

use crate::metrics::{
    CONTROL_HEIGHT, DETAIL_WIDTH, HEADER_ROW_HEIGHT, ROW_HEIGHT, quiet_danger_button,
    standard_button,
};
use crate::support::{DataHub, Navigator, ReasonForm};
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};
use crate::widgets;
use form::EmployeeForm;
use records::RecordForm;
pub use records::RecordKind;

/// 列表里各列：键、标题、基准宽度、是否右对齐。
///
/// 基准宽度就是各列的最小宽度，这组数在 1366 宽的窗口下正好放得下列表卡片；
/// 窗口更宽时多出来的宽度按基准宽度的比例分给各列（见 `table_fit`），也可以拖动列边界调整。
const COLUMNS: [(&str, &str, f32, bool); 8] = [
    ("employee_no", "工号", 92., false),
    ("name", "姓名", 80., false),
    ("department", "部门", 96., false),
    ("post", "职务", 84., false),
    ("level", "职级", 92., false),
    ("category", "类别", 56., false),
    ("joined_company_on", "进入本公司", 108., true),
    ("contract", "合同到期", 104., false),
];
const KEY_EMPLOYEE_NO: &str = "employee_no";
const KEY_CONTRACT: &str = "contract";

/// 筛选下拉的第 0 项：不限。
const ALL_OPTION: &str = "全部";

/// 筛选条里三个下拉和关键字框的宽度。
const DEPARTMENT_FILTER_WIDTH: gpui_kit::Pixels = px(148.);
const STATUS_FILTER_WIDTH: gpui_kit::Pixels = px(124.);
const CATEGORY_FILTER_WIDTH: gpui_kit::Pixels = px(132.);
const KEYWORD_WIDTH: gpui_kit::Pixels = px(200.);

/// 详情面板的页签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTab {
    Basic,
    Contracts,
    Education,
    Qualifications,
    Changes,
    Assessments,
    Leave,
}

impl DetailTab {
    pub const ALL: [DetailTab; 7] = [
        DetailTab::Basic,
        DetailTab::Contracts,
        DetailTab::Education,
        DetailTab::Qualifications,
        DetailTab::Changes,
        DetailTab::Assessments,
        DetailTab::Leave,
    ];

    fn label(self) -> &'static str {
        match self {
            DetailTab::Basic => "基本信息",
            DetailTab::Contracts => "合同",
            DetailTab::Education => "教育",
            DetailTab::Qualifications => "职称",
            DetailTab::Changes => "履历",
            DetailTab::Assessments => "考核",
            DetailTab::Leave => "离职内退",
        }
    }

    /// 页签英文简称，用来说明文字以外的元素编号。
    fn key(self) -> &'static str {
        match self {
            DetailTab::Basic => "basic",
            DetailTab::Contracts => "contracts",
            DetailTab::Education => "education",
            DetailTab::Qualifications => "qualifications",
            DetailTab::Changes => "changes",
            DetailTab::Assessments => "assessments",
            DetailTab::Leave => "leave",
        }
    }
}

/// 某一格显示的文字。
fn cell_text(row: &EmployeeRow, col_ix: usize) -> String {
    match COLUMNS[col_ix].0 {
        "employee_no" => row.employee_no.clone(),
        "name" => row.name.clone(),
        "department" => row.department.clone(),
        "post" => row.post.clone(),
        "level" => row.level.clone(),
        "category" => row.category.clone(),
        "joined_company_on" => row.joined_company_on.clone(),
        _ => row.contract.display().to_string(),
    }
}

/// 员工列表的表格委托：负责列定义、排序和画单元格。
struct EmployeeDelegate {
    rows: Vec<EmployeeRow>,
    /// 各列宽度，跟着表格的实际宽度伸缩。
    widths: ColumnWidths,
}

impl EmployeeDelegate {
    fn new(rows: Vec<EmployeeRow>) -> Self {
        let widths = ColumnWidths::new(COLUMNS.iter().map(|(_, _, width, _)| px(*width)));
        Self { rows, widths }
    }
}

impl FitsColumns for EmployeeDelegate {
    fn column_widths(&mut self) -> &mut ColumnWidths {
        &mut self.widths
    }
}

impl TableDelegate for EmployeeDelegate {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let (key, title, _, numeric) = COLUMNS[col_ix];
        Column::new(key, title)
            .sortable()
            .resizable(true)
            .movable(false)
            .width(self.widths.get(col_ix))
            .min_width(px(MIN_COLUMN_WIDTH))
            .when(numeric, |column| column.text_right())
    }

    // 各列铺满表格之后，末尾不再留组件库默认的空隙
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        table_fit::trailing_column()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        // 排序会打乱行号，排完后界面上原来选中的行可能已经不是同一个人，所以由页面在事件里重取
        match sort {
            ColumnSort::Default => self.rows.sort_by(|a, b| a.employee_no.cmp(&b.employee_no)),
            ColumnSort::Ascending => self.rows.sort_by_key(|row| cell_text(row, col_ix)),
            ColumnSort::Descending => self
                .rows
                .sort_by_key(|row| std::cmp::Reverse(cell_text(row, col_ix))),
        }
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let row = self.rows.get(row_ix);
        let text = row.map_or_else(String::new, |row| cell_text(row, col_ix));
        let cell = div().child(text);
        let theme = cx.theme();
        match (COLUMNS[col_ix].0, row) {
            // 工号用等宽字体，上下行容易对齐
            (KEY_EMPLOYEE_NO, _) => cell.font_family(theme.mono_font_family.clone()),
            // 没有到期日的合同用次要色，和有具体日期的区分开
            (KEY_CONTRACT, Some(row)) if !matches!(row.contract, ContractExpiry::Fixed { .. }) => {
                cell.text_color(theme.muted_foreground)
            }
            _ => cell,
        }
    }
}

/// 员工档案页。
pub struct EmployeesPage {
    service: Arc<HrService>,
    hub: Entity<DataHub>,
    filter: EmployeeFilter,
    /// 当前筛选条件下的行，顺序与表格一致。
    rows: Vec<EmployeeRow>,
    /// 上一次取列表有没有失败；失败时卡片顶部说明原因。
    load_error: Option<String>,
    /// 总人数和算作在职的人数（卡片标题后面显示）。
    total: usize,
    on_duty: usize,
    table: Entity<TableState<EmployeeDelegate>>,
    selected: Option<EmployeeId>,
    department: Entity<SelectState<Vec<String>>>,
    status: Entity<SelectState<Vec<String>>>,
    category: Entity<SelectState<Vec<String>>>,
    keyword: Entity<InputState>,
    active_tab: DetailTab,
    /// 跳转出口：请外壳切页面（"办理状态变动"）。
    nav: Navigator,
    /// 此刻打开着的对话框内容；界面测试靠它们往表单里填内容、读就地提示。
    open_employee_form: Option<Entity<EmployeeForm>>,
    open_record_form: Option<Entity<RecordForm>>,
    open_reason: Option<Entity<ReasonForm>>,
    /// 刚申请查看的完整身份证号；换人或点"隐藏"之后不再显示。
    revealed_id: Option<(EmployeeId, String)>,
}

/// 筛选下拉的第 0 项是"全部"。
fn with_all_option(names: Vec<String>) -> Vec<String> {
    std::iter::once(ALL_OPTION.to_string())
        .chain(names)
        .collect()
}

impl EmployeesPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = cx.new(|cx| {
            TableState::new(EmployeeDelegate::new(Vec::new()), window, cx)
                .row_selectable(true)
                .cell_selectable(false)
                .col_selectable(false)
        });

        // 每个下拉的第 0 项是"全部"
        let first = || Some(IndexPath::new(0));
        let empty = || Vec::<String>::new();
        let department = cx.new(|cx| SelectState::new(empty(), first(), window, cx));
        let status = cx.new(|cx| SelectState::new(empty(), first(), window, cx));
        let category = cx.new(|cx| SelectState::new(empty(), first(), window, cx));
        let keyword = cx.new(|cx| InputState::new(window, cx).placeholder("姓名 / 工号"));

        // 选中行 → 右侧详情跟着换人
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, _, cx| {
            this.on_table_event(event, cx);
        })
        .detach();
        // 三个下拉和关键字框一变，就重新筛选
        for select in [&department, &status, &category] {
            cx.subscribe_in(
                select,
                window,
                |this, _, _: &SelectEvent<Vec<String>>, _, cx| {
                    this.apply_filters(cx);
                },
            )
            .detach();
        }
        cx.subscribe_in(&keyword, window, |this, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                this.apply_filters(cx);
            }
        })
        .detach();
        // 别的页面改了数据（登记了新员工、办了离职……），这里的列表和详情跟着更新
        cx.observe_in(hub, window, |this, _, window, cx| this.reload(window, cx))
            .detach();

        let mut page = Self {
            service,
            hub: hub.clone(),
            filter: EmployeeFilter::default(),
            rows: Vec::new(),
            load_error: None,
            total: 0,
            on_duty: 0,
            table,
            selected: None,
            department,
            status,
            category,
            keyword,
            active_tab: DetailTab::Basic,
            nav: Navigator::default(),
            open_employee_form: None,
            open_record_form: None,
            open_reason: None,
            revealed_id: None,
        };
        page.reload(window, cx);
        page
    }

    /// 改了数据之后：登记变更（其余页面会跟着重新取数），自己马上重新取数。
    fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.reload(window, cx);
    }

    /// 当前表格里的行（界面测试用）。
    pub fn visible_rows(&self) -> &[EmployeeRow] {
        &self.rows
    }

    /// 当前选中的员工（界面测试用）。
    pub fn selected_id(&self) -> Option<EmployeeId> {
        self.selected
    }

    /// 直接选中一名员工（全局搜索跳转、界面测试用）。换了人，上一个人申请查看的身份证号不再显示。
    pub fn select(&mut self, id: EmployeeId, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.revealed_id = None;
        cx.notify();
    }

    /// 跳到一名员工并打开指定的页签（提醒、合同等页面跳转过来）。
    pub fn open(&mut self, id: EmployeeId, tab: DetailTab, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.active_tab = tab;
        self.revealed_id = None;
        cx.notify();
    }

    /// 按关键字筛选（全局搜索框回车后调用）。
    pub fn search(&mut self, keyword: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.keyword
            .update(cx, |input, cx| input.set_value(keyword, window, cx));
        self.apply_filters(cx);
    }

    /// 切换详情面板的页签。
    pub fn set_tab(&mut self, tab: DetailTab, cx: &mut Context<Self>) {
        self.active_tab = tab;
        cx.notify();
    }

    /// 重新取数：筛选下拉的选项、人数、当前筛选下的行、选中人的详情。
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let loaded = self
            .service
            .filter_departments()
            .and_then(|departments| {
                Ok((
                    departments,
                    self.service.filter_statuses()?,
                    self.service.filter_categories()?,
                ))
            })
            .and_then(|(departments, statuses, categories)| {
                Ok((
                    departments,
                    statuses,
                    categories,
                    self.service.employees(&EmployeeFilter::default())?.len(),
                    self.service.on_duty_count()?,
                ))
            });
        // 下拉的选项取不到不影响已有的列表；真正取不到数据时下面会报出来
        if let Ok((departments, statuses, categories, total, on_duty)) = loaded {
            for (select, names) in [
                (&self.department, departments),
                (&self.status, statuses),
                (&self.category, categories),
            ] {
                select.update(cx, |select, cx| {
                    select.set_items(with_all_option(names), window, cx);
                    // 刚建好时下拉里还没有选项，选项到位后默认停在"全部"
                    if select.selected_value().is_none() {
                        select.set_selected_value(&ALL_OPTION.to_string(), window, cx);
                    }
                });
            }
            self.total = total;
            self.on_duty = on_duty;
        }
        self.apply_filters(cx);
    }

    /// 把筛选条件交给服务层，刷新表格。
    fn apply_filters(&mut self, cx: &mut Context<Self>) {
        // 下拉选到"全部"等于不限
        let option = |select: &Entity<SelectState<Vec<String>>>, cx: &App| -> Option<String> {
            select
                .read(cx)
                .selected_value()
                .filter(|value| value.as_str() != ALL_OPTION)
                .cloned()
        };
        self.filter = EmployeeFilter {
            department: option(&self.department, cx),
            status: option(&self.status, cx),
            category: option(&self.category, cx),
            keyword: self.keyword.read(cx).value().to_string(),
        };
        match self.service.employees(&self.filter) {
            Ok(rows) => {
                self.load_error = None;
                self.set_rows(rows, cx);
            }
            Err(error) => {
                // 保留上一次的列表，在卡片里说明原因
                self.load_error = Some(error.to_string());
            }
        }
        cx.notify();
    }

    fn set_rows(&mut self, rows: Vec<EmployeeRow>, cx: &mut Context<Self>) {
        self.rows = rows.clone();
        self.table.update(cx, |table, cx| {
            table.delegate_mut().rows = rows;
            table.refresh(cx);
        });
    }

    fn on_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        match event {
            TableEvent::SelectRow(row_ix) => {
                if let Some(row) = self.rows.get(*row_ix) {
                    // 换了人才清掉：点回同一行时，刚申请查看的号码还在
                    if self.selected != Some(row.id) {
                        self.revealed_id = None;
                    }
                    self.selected = Some(row.id);
                    cx.notify();
                }
            }
            // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(&self.table, widths, cx);
            }
            _ => {}
        }
    }

    /// 表格此刻各列的宽度（界面测试用）。
    pub fn column_widths(&self, cx: &App) -> Vec<gpui_kit::Pixels> {
        let table = self.table.read(cx);
        (0..COLUMNS.len())
            .map(|ix| table.col_width(ix).expect("每一列都有宽度"))
            .collect()
    }

    // --- 渲染 ---------------------------------------------------------------

    /// 左侧卡片：标题、筛选条、表格、底部说明。
    fn render_list_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let subtitle = format!("共 {} 人 · 在职 {} 人", self.total, self.on_duty);
        let hint = if self.filter.is_empty() {
            format!("显示 {} 人 · 单击一行查看详情，点表头排序", self.rows.len())
        } else {
            format!("符合条件 {} 人（共 {} 人）", self.rows.len(), self.total)
        };

        // 规范约定：新增在右上
        let add = standard_button("employee-add")
            .primary()
            .label("登记新员工")
            .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx)));

        widgets::card(cx)
            .flex_1()
            .h_full()
            .child(widgets::card_header_actions(
                "员工列表",
                Some(subtitle.into()),
                add,
                cx,
            ))
            .when_some(self.load_error.clone(), |card, error| {
                card.child(widgets::error_banner(&error, cx))
            })
            .child(
                div()
                    .h_flex()
                    .items_end()
                    .gap_3()
                    .px_4()
                    .pb_3()
                    .flex_shrink_0()
                    .child(widgets::field(
                        "部门",
                        div()
                            .w(DEPARTMENT_FILTER_WIDTH)
                            .child(Select::new(&self.department).h(CONTROL_HEIGHT)),
                        cx,
                    ))
                    .child(widgets::field(
                        "状态",
                        div()
                            .w(STATUS_FILTER_WIDTH)
                            .child(Select::new(&self.status).h(CONTROL_HEIGHT)),
                        cx,
                    ))
                    .child(widgets::field(
                        "类别",
                        div()
                            .w(CATEGORY_FILTER_WIDTH)
                            .child(Select::new(&self.category).h(CONTROL_HEIGHT)),
                        cx,
                    ))
                    .child(widgets::field(
                        "关键字",
                        div().w(KEYWORD_WIDTH).child(
                            Input::new(&self.keyword)
                                .id("employee-keyword")
                                .h(CONTROL_HEIGHT),
                        ),
                        cx,
                    )),
            )
            .child(
                // 列宽跟着表格的实际宽度伸缩，窗口变宽时各列铺满卡片
                table_fit::host(&self.table, &cx.entity()).child(
                    DataTable::new(&self.table)
                        .stripe(true)
                        .bordered(false)
                        .with_size(ROW_HEIGHT)
                        .header_row_height(HEADER_ROW_HEIGHT),
                ),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .flex_shrink_0()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().child(hint))
                    .child(div().child("工龄、合同到期按「系统管理 › 系统参数」里的规则计算")),
            )
            .into_any_element()
    }

    /// 右侧卡片：选中员工的详情；没选中时给出引导。
    fn render_detail_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let loaded = self.selected.map(|id| self.service.employee_detail(id));
        let detail = match loaded {
            None => return self.render_no_selection(cx),
            // 取不到详情时在原位说明原因，不显示成"没有选中"
            Some(Err(error)) => return self.render_detail_error(&error.to_string(), cx),
            // 这名员工已经不在了（被作废）：回到"未选中"
            Some(Ok(None)) => return self.render_no_selection(cx),
            Some(Ok(Some(detail))) => detail,
        };
        let theme = cx.theme().clone();
        let row = &detail.row;

        widgets::card(cx)
            .w(DETAIL_WIDTH)
            .flex_shrink_0()
            .h_full()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .p_4()
                    .pb_3()
                    .child(Avatar::new().name(row.name.clone()).with_size(px(44.)))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(18.))
                                            .line_height(px(24.))
                                            .font_semibold()
                                            .child(row.name.clone()),
                                    )
                                    .child(status_tag(&row.status)),
                            )
                            .child(meta_line(
                                format!("{} · {} · {}", row.employee_no, row.department, row.post),
                                &theme,
                            ))
                            .child(meta_line(
                                format!("{} · {}", row.level, row.category),
                                &theme,
                            )),
                    ),
            )
            .child(
                TabBar::new("employee-detail-tabs")
                    .underline()
                    .children(
                        DetailTab::ALL
                            .into_iter()
                            .map(|tab| Tab::new().label(tab.label())),
                    )
                    .selected_index(self.active_tab as usize)
                    .on_click(cx.listener(|this, index: &usize, _, cx| {
                        this.set_tab(DetailTab::ALL[*index], cx);
                    })),
            )
            .child(
                div()
                    .id("employee-detail-body")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .p_4()
                            // 滚动容器里的内容禁止收缩，否则一屏装不下时会被压扁裁掉
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child(self.render_detail_pane(&detail, cx)),
                            )
                            // 带滚动条的滚动容器（普通 overflow_y_scroll 不画滚动条）
                            .overflow_y_scrollbar(),
                    ),
            )
            .child(self.render_detail_footer(&detail, cx))
            .into_any_element()
    }

    /// 详情面板底部的一行操作（规范约定：保存类操作在右下）。没有"删除"：不要的档案只能作废。
    fn render_detail_footer(&self, detail: &EmployeeDetail, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        // 已离职、未正式入职的人不能再改档案（服务层也会拦），按钮变灰并说明原因
        let editable = hr_domain::status_flow::adjustment_allowed(&detail.row.status_code);
        div()
            .id("employee-detail-actions")
            .test_support()
            .h_flex()
            .items_center()
            .justify_end()
            .gap_2()
            .flex_shrink_0()
            .p_4()
            .pt_3()
            .border_t_1()
            .border_color(theme.border)
            .child(
                standard_button("employee-status-change")
                    .label("办理状态变动")
                    .on_click(cx.listener(|this, _, window, cx| this.go_status_change(window, cx))),
            )
            .child(
                standard_button("employee-edit")
                    .label("修改")
                    .disabled(!editable)
                    .when(!editable, |button| {
                        button.tooltip("已离职或未正式入职的人员不能再修改档案")
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.open_edit(window, cx))),
            )
            .child(
                quiet_danger_button("employee-void", cx)
                    .label("作废…")
                    .on_click(cx.listener(|this, _, window, cx| this.open_void(window, cx))),
            )
            .into_any_element()
    }

    fn render_no_selection(&self, cx: &mut Context<Self>) -> AnyElement {
        widgets::card(cx)
            .w(DETAIL_WIDTH)
            .flex_shrink_0()
            .h_full()
            .child(
                div()
                    .id("employee-detail-empty")
                    .test_support()
                    .size_full()
                    .h_flex()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .child(
                        Empty::new().header(
                            EmptyHeader::new()
                                .media(
                                    EmptyMedia::new()
                                        .with_variant(EmptyMediaVariant::Icon)
                                        .child(Icon::new(IconName::User)),
                                )
                                .title(EmptyTitle::new().child("还没有选中员工"))
                                .description(
                                    EmptyDescription::new().child(
                                        "在左侧列表里单击一名员工，这里显示该员工的完整档案。",
                                    ),
                                ),
                        ),
                    ),
            )
            .into_any_element()
    }

    /// 详情读不出来时：在详情分栏里说明原因。
    fn render_detail_error(&self, message: &str, cx: &mut Context<Self>) -> AnyElement {
        widgets::card(cx)
            .w(DETAIL_WIDTH)
            .flex_shrink_0()
            .h_full()
            .p_4()
            .child(widgets::error_banner(message, cx))
            .child(muted_note(
                "详情暂时读不出来。可以重新单击这名员工，或者到「备份与恢复」查看数据文件是否正常。",
                cx.theme(),
            ))
            .into_any_element()
    }
}

/// 状态标签：在岗用成功色，其余用中性色。
fn status_tag(status: &str) -> Tag {
    let tag = if status == "在岗" {
        Tag::success()
    } else {
        Tag::secondary()
    };
    tag.child(status.to_string())
}

/// 空的文字显示成"无"。
fn or_none(text: &str) -> String {
    if text.trim().is_empty() {
        "无".to_string()
    } else {
        text.to_string()
    }
}

/// 金额（"分"）显示成带千分位的元；没有登记时写"未登记"。
fn cents_text(cents: Option<i64>) -> String {
    cents.map_or_else(
        || "未登记".to_string(),
        |cents| format!("{} 元", hr_domain::money::format_cents(cents)),
    )
}

/// 详情头部的一行说明文字。
fn meta_line(text: String, theme: &gpui_kit::component::Theme) -> AnyElement {
    div()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(text)
        .into_any_element()
}

/// 一段次要色的说明文字。
fn muted_note(text: &str, theme: &gpui_kit::component::Theme) -> AnyElement {
    div()
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(text.to_string())
        .into_any_element()
}

impl Render for EmployeesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "员工档案",
                "全部人员只维护这一份档案，四张花名册由它按截止日生成。",
                cx,
            ))
            .child(
                // h_flex 默认把子元素纵向居中而不是撑满，两张卡片要自己要满高度
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .gap_3()
                    .child(self.render_list_card(cx))
                    .child(self.render_detail_card(cx)),
            )
    }
}
