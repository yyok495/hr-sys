//! 员工档案页：左侧员工列表（可筛选、可排序），右侧是选中员工的详情。
//!
//! 数据全部来自服务层；这里只负责把筛选条件交给服务层、把结果摆到界面上。
//! 取数失败时列表保持上一次的内容并在卡片里说明原因，不悄悄显示成"没有数据"。
//! 登记、修改、作废和查看完整身份证号在 `actions`，各页签记录的增改在 `record_actions`，
//! 登记表单里的"识别入职表"在 `ocr`。

mod actions;
mod form;
mod ocr;
mod panes;
mod pay_year;
mod record_actions;
mod records;
mod retirement_plan;

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::avatar::Avatar;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::empty::{
    Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::resizable::{
    ResizablePanelEvent, ResizableState, h_resizable, resizable_panel,
};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::{
    Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IndexPath, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, Stateful, Styled, TestSupportExt, Window, div, px,
};

use hr_app::{ContractExpiry, EmployeeDetail, EmployeeFilter, EmployeeId, EmployeeRow, HrService};

use crate::grid::{self, TagKind};
use crate::metrics::{
    CONTROL_HEIGHT, DETAIL_MIN_WIDTH, DETAIL_WIDTH, HEADER_ROW_HEIGHT, LIST_MIN_WIDTH, ROW_HEIGHT,
    SPLIT_GAP, quiet_danger_button, standard_button, standard_input,
};
use crate::support::{DataHub, Navigator, ReasonForm};
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};
use crate::widgets;
use form::EmployeeForm;
/// "工资社保"页签的内容实体；界面测试从外面读它的现状（选中的人、年度、事实、点选的月份）。
pub use pay_year::PayYearPane;
use records::RecordForm;
pub use records::RecordKind;
pub use retirement_plan::RetirementPlanForm;

/// 列表里各列：键、标题、基准宽度、是否右对齐。
///
/// 基准宽度就是各列的最小宽度，这组数在 1366 宽的窗口下正好放得下列表卡片；
/// 窗口更宽时多出来的宽度按基准宽度的比例分给各列（见 `table_fit`），也可以拖动列边界调整。
const COLUMNS: [(&str, &str, f32, bool); 9] = [
    ("photo", "照片", 56., false),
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

/// 详情面板的页签。枚举的顺序就是页签条的顺序（`selected_index(active_tab as usize)` 和
/// [`DetailTab::ALL`] 的下标都靠它），改顺序要两处一起改。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTab {
    Basic,
    Contracts,
    /// 工资与社保的年度明细（2026-12-26 登记；内容在 `pay_year.rs`）。
    /// 排在第三个：详情分栏默认只有 360px，页签条只放得下前六七个页签，排在最后的话
    /// 默认宽度下整个在可视区外（真实窗口截图）；放不下的页签从页签条右端的"更多"按钮里选。
    Pay,
    Education,
    Qualifications,
    Changes,
    Assessments,
    Leave,
}

impl DetailTab {
    pub const ALL: [DetailTab; 8] = [
        DetailTab::Basic,
        DetailTab::Contracts,
        DetailTab::Pay,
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
            DetailTab::Pay => "工资社保",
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
            DetailTab::Pay => "pay",
        }
    }
}

/// 某一格显示的文字。
fn cell_text(row: &EmployeeRow, col_ix: usize) -> String {
    match COLUMNS[col_ix].0 {
        // 照片列没有文字；排序点在这一列时按工号排（和默认顺序一致）
        "photo" => row.employee_no.clone(),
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
    /// 各行的列表小图（JPEG 字节），下标与 `rows` 对齐；没有照片的是 `None`。
    thumbs: Vec<Option<std::sync::Arc<gpui_kit::Image>>>,
    /// 各列宽度，跟着表格的实际宽度伸缩。
    widths: ColumnWidths,
}

impl EmployeeDelegate {
    fn new(rows: Vec<EmployeeRow>, thumbs: Vec<Option<std::sync::Arc<gpui_kit::Image>>>) -> Self {
        let widths = ColumnWidths::new(COLUMNS.iter().map(|(_, _, width, _)| px(*width)));
        Self {
            rows,
            thumbs,
            widths,
        }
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

    // 斑马纹只画在数据行上，见 grid::zebra_row
    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        grid::zebra_row(row_ix, cx)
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
        // 照片列：32px 的圆形小图，没有照片显示"—"。已作废的档案在这一格画红色标签——
        // 姓名那一列只有 80px，标签放在姓名后面会被挤成一条看不清（真实窗口截图看到的）
        if COLUMNS[col_ix].0 == "photo" {
            let cell = div().h_flex();
            if row.is_some_and(|row| row.voided) {
                return cell.child(grid::status_tag(TagKind::Danger, "作废", cx));
            }
            return match self.thumbs.get(row_ix).and_then(Clone::clone) {
                Some(image) => cell.child(gpui_kit::StyledImage::object_fit(
                    gpui_kit::img(image).size(px(32.)).rounded_full(),
                    gpui_kit::ObjectFit::Cover,
                )),
                None => cell.child(div().child("—").text_color(cx.theme().muted_foreground)),
            };
        }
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
    /// 勾选了"显示已作废的档案"：列表里连已作废的一起列出（撤销作废要从这里找到它）。
    show_voided: bool,
    active_tab: DetailTab,
    /// 跳转出口：请外壳切页面（"办理状态变动"）。
    nav: Navigator,
    /// 此刻打开着的对话框内容；界面测试靠它们往表单里填内容、读就地提示。
    open_employee_form: Option<Entity<EmployeeForm>>,
    open_record_form: Option<Entity<RecordForm>>,
    open_reason: Option<Entity<ReasonForm>>,
    /// 此刻打开着的"设置退休计划"对话框内容。
    open_retirement: Option<Entity<RetirementPlanForm>>,
    /// 刚申请查看的完整身份证号；换人或点"隐藏"之后不再显示。
    revealed_id: Option<(EmployeeId, String)>,
    /// 列表和详情之间的分栏状态：拖分隔条改的就是它。宽度每一帧都从这里读，拖动过程中详情跟着重排。
    split: Entity<ResizableState>,
    /// 上次记下来的详情宽度（像素）。拖完之后和它不一样才写进界面设置。
    saved_detail_width: f32,
    /// "工资社保"页签的内容（自己响应换年度、点月份，见 `pay_year`）。
    pay_year: Entity<PayYearPane>,
}

/// 详情分栏的宽度记在哪一条界面设置里（JSON 文本，就是一个数字）。界面设置随备份一起保存，不记操作日志。
pub const DETAIL_WIDTH_SETTING: &str = "ui.employees.detail_width";

/// 从界面设置里读出详情分栏的宽度；没存过、存的不是数字或者离谱地超出范围时，用默认宽度。
fn saved_detail_width(text: Option<&str>) -> f32 {
    text.and_then(|text| text.trim().parse::<f32>().ok())
        .filter(|width| (*width >= f32::from(DETAIL_MIN_WIDTH)) && (*width <= 4000.))
        .unwrap_or(f32::from(DETAIL_WIDTH))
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
            TableState::new(EmployeeDelegate::new(Vec::new(), Vec::new()), window, cx)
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
        let keyword =
            cx.new(|cx| InputState::new(window, cx).placeholder("姓名 / 工号 / 身份证号"));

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

        // 列表和详情之间的分隔条：拖完之后把详情的宽度记进界面设置，下次打开还是这么宽
        let split = cx.new(|_| ResizableState::default());
        cx.subscribe_in(&split, window, |this, _, _: &ResizablePanelEvent, _, cx| {
            this.split_resized(cx)
        })
        .detach();
        let saved = service.setting(DETAIL_WIDTH_SETTING);
        let saved_detail_width = saved_detail_width(saved.ok().flatten().as_deref());
        let pay_year = cx.new(|cx| PayYearPane::new(window, cx));
        // "工资社保"页签换年度、点月份都在它自己的实体里改状态：它一变，详情要跟着重画；
        // 顺带把年度下拉的备选对齐一次（取数路径上没有 window，见 pay_year 里的说明）
        cx.observe_in(&pay_year, window, |this, _, window, cx| {
            this.pay_year
                .update(cx, |pane, cx| pane.sync_years_if_stale(window, cx));
            cx.notify();
        })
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
            show_voided: false,
            active_tab: DetailTab::Basic,
            nav: Navigator::default(),
            open_employee_form: None,
            open_record_form: None,
            open_reason: None,
            open_retirement: None,
            revealed_id: None,
            split,
            saved_detail_width,
            pay_year,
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

    /// 选中员工的现行照片（JPEG 字节）；没有照片、取数失败时是 `None`。
    /// 详情页渲染时按选中人现查：本地 SQLite 单表按主键取一行，比给它单独维护缓存可靠。
    fn selected_photo(&self) -> Option<Vec<u8>> {
        self.selected
            .and_then(|id| self.service.employee_photo(id).ok())
            .flatten()
            .map(|photo| photo.photo)
    }

    /// 直接选中一名员工（全局搜索跳转、界面测试用）。换了人，上一个人申请查看的身份证号不再显示。
    pub fn select(&mut self, id: EmployeeId, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.revealed_id = None;
        self.show_pay_year(id, cx);
        cx.notify();
    }

    /// "工资社保"页签跟着选中的人走：`PayYearPane::show` 每次都重新取数（别的页面改了
    /// 工资数据之后这里也要是最新的，见 `reload`）。
    fn show_pay_year(&mut self, id: EmployeeId, cx: &mut Context<Self>) {
        let service = Arc::clone(&self.service);
        self.pay_year
            .update(cx, |pane, cx| pane.show(service, id, cx));
    }

    /// 勾选或取消"显示已作废的档案"（界面上是列表底部的那一个勾选框；界面测试也用它）。
    pub fn show_voided(&mut self, show: bool, cx: &mut Context<Self>) {
        let was_listed = self
            .selected
            .is_some_and(|id| self.rows.iter().any(|row| row.id == id));
        self.show_voided = show;
        self.apply_filters(cx);
        // 取消勾选时正选着一份已作废的档案：它不在列表里了，详情跟着关掉
        if !show
            && was_listed
            && self
                .selected
                .is_some_and(|id| !self.rows.iter().any(|row| row.id == id))
        {
            self.selected = None;
            self.revealed_id = None;
        }
    }

    /// 跳到一名员工并打开指定的页签（提醒、合同等页面跳转过来）。
    pub fn open(&mut self, id: EmployeeId, tab: DetailTab, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.active_tab = tab;
        self.revealed_id = None;
        self.show_pay_year(id, cx);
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
        // 别的页面改了数据（DataHub 通知到这里）：选中的人没变，"工资社保"页签的
        // 工资数也可能变了（改了工资表、封了账），所以照样重新取数
        if let Some(id) = self.selected {
            self.show_pay_year(id, cx);
        }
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
            include_voided: self.show_voided,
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
        // 列表小图按行取齐：一行一张（有照片的人），没照片的位置是 None。
        // 一次查询拿全，不要渲染时逐行查库
        let ids: Vec<EmployeeId> = rows.iter().map(|row| row.id).collect();
        let thumbs: Vec<Option<std::sync::Arc<gpui_kit::Image>>> =
            match self.service.employee_thumbs(&ids) {
                Ok(found) => {
                    use std::collections::HashMap;
                    let by_id: HashMap<EmployeeId, Vec<u8>> = found.into_iter().collect();
                    rows.iter()
                        .map(|row| {
                            by_id.get(&row.id).map(|bytes| {
                                std::sync::Arc::new(gpui_kit::Image::from_bytes(
                                    gpui_kit::ImageFormat::Jpeg,
                                    bytes.clone(),
                                ))
                            })
                        })
                        .collect()
                }
                // 小图取不到不挡列表：这一列显示"—"
                Err(_) => std::iter::repeat_n(None, rows.len()).collect(),
            };
        self.rows = rows.clone();
        self.table.update(cx, |table, cx| {
            table.delegate_mut().rows = rows;
            table.delegate_mut().thumbs = thumbs;
            table.refresh(cx);
        });
    }

    fn on_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        match event {
            TableEvent::SelectRow(row_ix) => {
                let row_id = self.rows.get(*row_ix).map(|row| row.id);
                if let Some(id) = row_id {
                    // 换了人才清掉：点回同一行时，刚申请查看的号码还在
                    if self.selected != Some(id) {
                        self.revealed_id = None;
                        // "工资社保"页签的数据跟着换人走（点同一行不用重取）
                        self.show_pay_year(id, cx);
                    }
                    self.selected = Some(id);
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

    /// 列表和详情之间的分栏：中间是一条可以拖动的分隔条（组件库的可拖动面板）。
    /// 详情面板按宽度固定，窗口放大、缩小时多出来的、少掉的都由列表承担；窗口窄到列表放不下筛选条时
    /// 详情让位（上限是"容器宽度 − 列表最小宽度"），窗口再放宽，详情回到拖过的宽度。
    fn render_split(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let max_detail = self.max_detail_width(cx);
        h_resizable("employees-split")
            .with_state(&self.split)
            .child(
                resizable_panel()
                    // 列表面板里含右边那条空隙，所以下限比卡片的最小宽度多一条空隙
                    .size_range(LIST_MIN_WIDTH + SPLIT_GAP..Pixels::MAX)
                    .child(
                        // 面板自己不登记测试编号，包一层登记过的容器，界面测试靠它量出两栏的位置和宽度
                        div()
                            .id("employee-list-pane")
                            .test_support()
                            .size_full()
                            .child(self.render_list_card(cx)),
                    ),
            )
            .child(
                resizable_panel()
                    // 初始宽度只在还没排过版时用；之后以分栏状态里记的为准
                    .size(px(self.saved_detail_width))
                    .size_range(DETAIL_MIN_WIDTH..max_detail)
                    .fixed()
                    .child(
                        div()
                            .id("employee-detail-pane")
                            .test_support()
                            .size_full()
                            .child(self.render_detail_card(cx)),
                    ),
            )
    }

    /// 详情分栏现在显示出来的宽度：排过版之后以分栏状态里的为准（拖动过程中每一帧都在变），
    /// 并按当前窗口能给的宽度封顶；还没排过版时是上次保存的宽度。
    pub fn detail_width(&self, cx: &App) -> Pixels {
        let shown = self
            .split
            .read(cx)
            .sizes()
            .get(1)
            .copied()
            .unwrap_or(px(self.saved_detail_width));
        shown.min(self.max_detail_width(cx))
    }

    /// 详情最多能占多宽：分栏容器的宽度减去列表面板的最小宽度。容器还没量出来时不限。
    fn max_detail_width(&self, cx: &App) -> Pixels {
        let container = self.split.read(cx).container_size();
        if container > px(0.) {
            (container - LIST_MIN_WIDTH - SPLIT_GAP).max(DETAIL_MIN_WIDTH)
        } else {
            Pixels::MAX
        }
    }

    /// 分隔条拖完之后：详情的宽度和上次记的不一样，才写进界面设置。写不进去不影响使用，下次回到默认宽度。
    fn split_resized(&mut self, cx: &mut Context<Self>) {
        let Some(width) = self.split.read(cx).sizes().get(1).copied() else {
            return;
        };
        let width = f32::from(width).round();
        if (width - self.saved_detail_width).abs() < 0.5 {
            return;
        }
        self.saved_detail_width = width;
        let _unused = self
            .service
            .set_setting(DETAIL_WIDTH_SETTING, &width.to_string());
        cx.notify();
    }

    /// 左侧卡片：标题、筛选条、表格、底部说明。
    fn render_list_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let subtitle = format!("共 {} 人 · 在职 {} 人", self.total, self.on_duty);
        // 勾了"显示已作废"时行数会比总人数多：说明里写明多出来的是已作废的
        let voided_shown = self.rows.iter().filter(|row| row.voided).count();
        let hint = if self.filter.is_empty() && !self.show_voided {
            format!("显示 {} 人 · 单击一行查看详情，点表头排序", self.rows.len())
        } else {
            let voided = if voided_shown > 0 {
                format!("，含已作废 {} 人", voided_shown)
            } else {
                String::new()
            };
            format!(
                "符合条件 {} 人（共 {} 人{voided}）",
                self.rows.len(),
                self.total
            )
        };

        // 规范约定：新增在右上
        let add = standard_button("employee-add")
            .primary()
            .label("登记新员工")
            .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx)));

        widgets::card(cx)
            .flex_1()
            .h_full()
            // 卡片和详情之间留一条空隙；分隔条的分界线落在空隙的右边、贴着详情卡片的边框
            .mr(SPLIT_GAP)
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
                // 分隔条可以把列表拖窄到 380px，放不下时后面的筛选项换到下一行（不然关键字框被挤出卡片）
                div()
                    .h_flex()
                    .items_end()
                    .flex_wrap()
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
                        div()
                            .w(KEYWORD_WIDTH)
                            .child(standard_input(&self.keyword).id("employee-keyword")),
                        cx,
                    )),
            )
            .child(
                // 列宽跟着表格的实际宽度伸缩，窗口变宽时各列铺满卡片
                table_fit::host(&self.table, &cx.entity()).child(
                    DataTable::new(&self.table)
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
                    // 分隔条可以把列表拖窄（最小 380px），放不下两组文字时右边的勾选框整组换到下一行，
                    // 不和说明叠在一起（真实窗口截图看到的）
                    .flex_wrap()
                    .flex_shrink_0()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().flex_shrink_0().child(hint))
                    .child(
                        // 作废可以撤销（使用者 2026-12-21 定）：勾上它，已作废的档案连同行上的标记一起列出来，
                        // 选中后详情底部只有"撤销作废"。筛选行在 1366 宽的窗口里已经放不下，所以放在这里。
                        div()
                            .id("employee-voided-toggle")
                            .test_support()
                            .h_flex()
                            .items_center()
                            .gap_3()
                            .flex_shrink_0()
                            .child(
                                Checkbox::new("employee-show-voided")
                                    .label("显示已作废的档案")
                                    .checked(self.show_voided)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.show_voided = *checked;
                                        this.apply_filters(cx);
                                    })),
                            )
                            .child(div().child("工龄、合同到期按系统参数里的规则计算")),
                    ),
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
        // 详情多宽，里面的"名称: 值"一行就排几对
        let width = self.detail_width(cx);

        // 宽度由外面的可拖动面板给，卡片自己撑满
        widgets::card(cx)
            .size_full()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .p_4()
                    .pb_3()
                    // 有照片显示照片，加载失败自动回落到姓氏（组件库 Avatar 的行为）
                    .child(self.render_detail_avatar(row.name.clone()))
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
                                    .child(
                                        // 在岗用柔和的成功色，其余状态中性：一列里大半是在岗，
                                        // 实心色块满屏都是，反而看不出谁不在岗
                                        grid::status_tag(
                                            if row.status == "在岗" {
                                                TagKind::Success
                                            } else {
                                                TagKind::Neutral
                                            },
                                            row.status.clone(),
                                            cx,
                                        ),
                                    )
                                    .child(div().id("employee-detail-voided").test_support().when(
                                        row.voided,
                                        |tag| {
                                            tag.child(grid::status_tag(
                                                TagKind::Danger,
                                                "已作废",
                                                cx,
                                            ))
                                        },
                                    )),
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
                // 页签和下面的内容左缘对齐，不然第一个页签贴着卡片的左边线，和"身份信息"等小标题也对不齐
                // （使用者 2026-12-19 指出）。组件库的页签条自带 -1px 的左右内边距，所以这里比内容
                // 的边距（16px）多留 2px，页签文字正好落在内容左缘上
                div().px(px(18.)).child(
                    TabBar::new("employee-detail-tabs")
                        .underline()
                        // 详情分栏默认只有 360px，八个页签放不下（"工资社保"是第八个，2026-12-26 真实窗口
                        // 截图里整个在可视区外）；组件库的页签条放不下时只靠横向滚动、没有任何提示，
                        // 打开"溢出时显示更多按钮"，放不下的页签能从右侧的更多菜单里选到
                        .menu(true)
                        .children(
                            DetailTab::ALL
                                .into_iter()
                                .map(|tab| Tab::new().label(tab.label())),
                        )
                        .selected_index(self.active_tab as usize)
                        .on_click(cx.listener(|this, index: &usize, _, cx| {
                            this.set_tab(DetailTab::ALL[*index], cx);
                        })),
                ),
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
                                    .child(self.render_detail_pane(&detail, width, cx)),
                            )
                            // 带滚动条的滚动容器（普通 overflow_y_scroll 不画滚动条）
                            .overflow_y_scrollbar(),
                    ),
            )
            .child(self.render_detail_footer(&detail, cx))
            .into_any_element()
    }

    /// 详情面板底部的一行操作（规范约定：保存类操作在右下）。没有"删除"：不要的档案只能作废。
    ///
    /// 三个按钮分主次：最常用的"修改"是主按钮，放在最右；"办理状态变动"是次要操作；
    /// "作废"单独放在左边、离主操作远一点，鼠标停上去才变红。作废可以撤销（使用者 2026-12-21 定）。
    ///
    /// 已作废的档案只能看：这一行只剩"撤销作废…"。
    fn render_detail_footer(&self, detail: &EmployeeDetail, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        if detail.row.voided {
            return div()
                .id("employee-detail-actions")
                .test_support()
                .h_flex()
                .items_center()
                .justify_between()
                .flex_shrink_0()
                .gap_2()
                .p_4()
                .pt_3()
                .border_t_1()
                .border_color(theme.border)
                // 说明占剩下的宽度、放不下时折行；按钮不让它挤走（分栏只有 360px 宽）
                .child(div().flex_1().min_w_0().child(muted_note(
                    "这份档案已作废，只能查看。撤销之后原样恢复，工号不变。",
                    &theme,
                )))
                .child(
                    div().flex_shrink_0().child(
                        standard_button("employee-unvoid")
                            .primary()
                            .label("撤销作废…")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_unvoid(window, cx)),
                            ),
                    ),
                )
                .into_any_element();
        }
        // 已离职、退休、未正式入职的人不能再改档案（服务层也会拦），按钮变灰并说明原因
        let editable = hr_domain::status_flow::adjustment_allowed(&detail.row.status_code);
        div()
            .id("employee-detail-actions")
            .test_support()
            .h_flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .p_4()
            .pt_3()
            .border_t_1()
            .border_color(theme.border)
            .child(
                quiet_danger_button("employee-void", cx)
                    .label("作废…")
                    .on_click(cx.listener(|this, _, window, cx| this.open_void(window, cx))),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        standard_button("employee-status-change")
                            .label("办理状态变动")
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.go_status_change(window, cx)
                                }),
                            ),
                    )
                    .child(
                        standard_button("employee-edit")
                            .primary()
                            .label("修改")
                            .disabled(!editable)
                            .when(!editable, |button| {
                                button.tooltip("已离职、退休或未正式入职的人员不能再修改档案")
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_edit(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// 详情页头的头像：有照片显示照片（44px 圆形，加载失败回落姓氏），没照片显示姓氏圆标。
    fn render_detail_avatar(&self, name: String) -> Avatar {
        let avatar = Avatar::new().name(name).with_size(px(44.));
        match self.selected_photo() {
            // gpui 的图片元素认文件字节；JPEG 是库里压缩后的格式
            Some(bytes) => avatar.src(std::sync::Arc::new(gpui_kit::Image::from_bytes(
                gpui_kit::ImageFormat::Jpeg,
                bytes,
            ))),
            None => avatar,
        }
    }

    fn render_no_selection(&self, cx: &mut Context<Self>) -> AnyElement {
        // 宽度由外面的可拖动面板给，卡片自己撑满
        widgets::card(cx)
            .size_full()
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
        // 宽度由外面的可拖动面板给，卡片自己撑满
        widgets::card(cx)
            .size_full()
            .p_4()
            .child(widgets::error_banner(message, cx))
            .child(muted_note(
                "详情暂时读不出来。可以重新单击这名员工，或者到「备份与恢复」查看数据文件是否正常。",
                cx.theme(),
            ))
            .into_any_element()
    }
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
                // 列表和详情之间是一条可以拖动的分隔条，详情的宽度跟着它变。
                // h_flex 默认把子元素纵向居中而不是撑满，分栏要自己要满高度
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(self.render_split(cx)),
            )
    }
}
