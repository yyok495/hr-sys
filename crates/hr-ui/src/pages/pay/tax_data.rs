//! 个税资料页面：专项附加扣除和其他扣除的记录（按人、按月登记，起止月份是**税款所属期**），以及个税期初累计数的小向导
//! （界面分册 2.3）。
//!
//! 一张表列出全部扣除记录（按人；没作废的在前，已作废的灰掉），可以按人筛选；选中一条后可以修改、作废（作废要原因）；
//! 右上角"新增…""导入…""期初累计数…"。
//!
//! 本文件只有界面：状态、取数和调服务层。界面不做任何判断——时段重不重叠、金额超没超过参考标准、日期段落在不落在已封账的
//! 月份、期初累计数合不合法，都由服务层和领域层决定（`hr_app::pay::tax_data`）。界面原样显示服务层返回的话，自己只查
//! "哪一栏空着、认不出"。扣除记录和期初累计数的写用例不针对某个工资月份，不受封账拦截（已封账月份存的金额不变）；
//! 日期段落在已封账的税款所属期时服务层返回提示，这里显示、不拦（二期方案 5.6）。
//!
//! 三个对话框：
//! - 新增 / 修改扣除记录（[`DeductionForm`]，`support::form_dialog`，宽 720）；
//! - 导入扣除记录的预览（[`ImportPreview`]，带表格的对话框，自己拼、宽 920）：导入只走这一条路——先预览、再确认写入；
//! - 期初累计数小向导（[`OpeningWizard`]，三步、带表格的对话框，自己拼、宽 920）。
//!
//! 注意：`connect_shell` 是外壳建好之后给这一页分发跳转通道的入口（`Pages::connect_shell` 只在启动时调用一次，调用处在
//! `pages/mod.rs`，不归这一包改）。这一页现在没有要跳去别处的按钮，`nav` 只在这里登记、留作后用；接力改本文件时两个都保留。

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::form::{Field, Form, field};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::stepper::{Stepper, StepperItem};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::{
    ActiveTheme, Disableable, IndexPath, Sizable, StyledExt as _, WindowExt,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, StatefulInteractiveElement as _, Styled, TestSupportExt, Window,
    div, px,
};

use hr_app::pay::tax_data::{
    FIELD_AMOUNT, FIELD_EMPLOYEE, FIELD_END_MONTH, FIELD_KIND, FIELD_START_MONTH,
};
use hr_app::pay::view::{
    SimpleImportPreview, SimpleImportResult, TaxDeductionRow, TaxOpeningDraft, TaxOpeningReport,
    TaxOpeningWarning,
};
use hr_app::{AppError, EmployeeFilter, EmployeeId, HrService};
use hr_domain::Issues;
use hr_domain::model::codes;
use hr_domain::money::format_cents;
use hr_domain::pay_model::{TaxDeduction, TaxDeductionId, TaxOpening, TaxOpeningId, TaxPeriod};

use crate::grid::{self, GridCell, GridColumn, GridTable};
use crate::metrics::{self, CONTROL_HEIGHT, standard_button};
use crate::support::{
    self, Bridge, DataHub, FormReader, MonthFieldState, Navigator, Pick, ReasonForm,
    SearchableNames, content_changed, hint_id, month_field, names_select, pick_field, problem_id,
    searchable_select, text_input, with_current,
};
use crate::table_fit;
use crate::widgets;

// ---------------------------------------------------------------------------
// 常量
// ---------------------------------------------------------------------------

/// 新增 / 修改对话框的宽度（界面分册 2.3.1）。
const FORM_WIDTH: Pixels = px(720.);
/// 作废确认框的宽度：同一期的原因对话框。
const VOID_WIDTH: Pixels = px(560.);
/// 导入预览、期初累计数向导的宽度（界面分册 2.3.2、2.3.3）。
const WIDE_DIALOG_WIDTH: Pixels = px(920.);

/// 带表格的对话框里，标题栏、底部按钮和上下边距合起来大约占这么多像素；内容区的高度从窗口高度里扣
/// （和 `support::form_dialog` 里的 `DIALOG_CHROME_HEIGHT` 是同一个约数，那个常量没有公开）。
const DIALOG_CHROME_HEIGHT: f32 = 180.;

/// 人员下拉的宽度（同一期状态变动页的选人下拉）。
const PEOPLE_WIDTH: Pixels = px(400.);
/// 期初累计数向导里，右边表单的宽度。
const OPENING_FORM_WIDTH: Pixels = px(340.);

/// 人员下拉的第一项。
const ALL_PEOPLE: &str = "全部人员";

/// 页头下面那句说明。
const SUBTITLE: &str =
    "专项附加扣除和其他扣除按人、按月登记，起止月份按税款所属期填；期初累计数只在启用时用一次。";

/// 保存后的提示条的标题。
const HINT_TITLE: &str = "扣除记录已保存，请留意";

/// 表格下面那行小字（界面分册 2.3）：写死的一句，不取数。
const REFERENCE_NOTE: &str =
    "参考标准（录入提示，不是上限）在「工资规则 › 专项附加扣除参考标准」里维护。";

/// 底部操作行左边的那一句。
const FOOTER_HINT: &str =
    "单击一条后可以修改、作废（作废要填原因）；双击一行只看这个人的扣除。已封账月份的工资不变。";

/// 导入的日期段落在已封账月份里时的提醒（只提醒、不拦，总纲 5.2）。
///
/// 预览分不出哪几行落在已封账的月份——服务层只给计数和问题清单，追溯提示导入不返回（`hr_app::pay::tax_import`
/// 的写入一段），所以这一句固定给、不去数行；全跳过的文件什么都不改，不用提。第一句就是服务层手工保存后给的那句
/// （`hr_app::pay::tax_data::TRACEBACK_HINT`，单元测试盯着两处一致），后半句是封账的规矩（总纲 1.4 第 14 条：
/// 更正只在之后的月份补发或补扣）。
pub const IMPORT_CLOSED_MONTH_NOTE: &str = "导入的记录里若有日期段落在已封账月份的，请留意——这段日期落在已封账的月份：已封账月份的工资不变，从当前编辑中的月份起按累计数补扣回来。";

/// 导入预览里，有问题的行存在时汇总下面那一句红字。
const IMPORT_ERROR_NOTE: &str = "有问题的行要先在文件里改掉，这次不会写入。";
/// 导入预览里一行问题都没有时的说明。
const IMPORT_NO_PROBLEMS: &str = "没有发现问题的行。";
/// 导入预览里关于备份和日志的说明。
const IMPORT_BACKUP_NOTE: &str = "写入之前程序会先自动备份；导入结果记进操作日志。";

/// 期初累计数向导的三步，下标就是步骤条里的序号。序号是步骤条自己画的，标题里不写"第几步"（`AGENTS.md` 第 10 节）。
const OPENING_STEPS: [&str; 3] = ["选年度", "核对", "保存"];

/// 期初累计数向导第一步的说明（界面分册 2.3.2）。
const OPENING_PICK_NOTE: &str =
    "启用正好在年度第一个税款所属期时全部为零，不用录；这个向导只在启用时用一次。";
/// 期初累计数向导第二步的说明。一个数都没填的人不算录过：累计全为零的人要在"累计收入"里填 0.00。
const OPENING_VERIFY_NOTE: &str = "逐人核对、录入扣缴端里的累计数，点「保存并录下一人」记下（只在向导里，不写库）；全部录完再点「下一步」。一个数都没填的不算录过，累计为零的人请在累计收入里填 0.00。";

/// 列表的列（界面分册 2.3 的表）。基准宽度按 1366 × 768 下表格的实际宽度（约 1080px）定，加起来 1052px：
/// 基准宽度之和超过表格宽度时各列不缩、出横向滚动条，最右的"备注"会被挤出可视区（2026-12-25 真实窗口截图发现的，
/// 和薪酬标准表同一回事）；表格更宽时多出来的宽度按基准宽度的比例分给各列。
const COLUMNS: [GridColumn; 9] = [
    GridColumn::new("employee_no", "工号", 86.),
    GridColumn::new("name", "姓名", 72.),
    GridColumn::new("department", "部门", 104.),
    GridColumn::new("kind", "扣除项目", 140.),
    GridColumn::right("amount", "每月金额（元）", 116.),
    GridColumn::right("start_month", "起始（税款所属期）", 138.),
    GridColumn::right("end_month", "结束（税款所属期）", 138.),
    GridColumn::new("status", "状态", 88.),
    GridColumn::new("note", "备注", 170.),
];

/// 导入预览的问题表的列：Excel 行号、说明（文字来自服务层）。
const PROBLEM_COLUMNS: [GridColumn; 2] = [
    GridColumn::right("row", "Excel 行号", 96.),
    GridColumn::new("problem", "说明", 640.),
];

/// 期初累计数向导第二步左边人员表的列。
const OPENING_COLUMNS: [GridColumn; 5] = [
    GridColumn::new("employee_no", "工号", 92.),
    GridColumn::new("name", "姓名", 80.),
    GridColumn::new("department", "部门", 110.),
    GridColumn::right("months", "任职受雇月份数", 130.),
    GridColumn::new("recorded", "是否已录", 90.),
];

// ---------------------------------------------------------------------------
// 小件
// ---------------------------------------------------------------------------

/// 一条扣除记录在今天的分类。只是显示上的分类（界面分册 2.3）：看"今天所在的税款所属期"落不落在这一条的起止里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordState {
    /// 今天所在的税款所属期落在这一条的起止里。
    Current,
    /// 起始的税款所属期还没到。
    Upcoming,
    /// 结束的税款所属期已经过了。
    Expired,
    /// 已经作废。
    Voided,
}

/// 今天所在的税款所属期（按系统日期）。扣除记录的起止都是税款所属期，所以按它判。
fn today_period() -> TaxPeriod {
    TaxPeriod::of(hr_domain::clock::today())
}

/// 这一条在今天属于哪一类。
pub fn state_of(record: &TaxDeduction, today: TaxPeriod) -> RecordState {
    if record.voided {
        RecordState::Voided
    } else if record.start_month > today {
        RecordState::Upcoming
    } else if record.end_month.is_some_and(|end_month| end_month < today) {
        RecordState::Expired
    } else {
        RecordState::Current
    }
}

/// 把服务层给的行排成列表的顺序：按工号，同一个人的挨在一起；同一个人里没作废的在前，各自按起始的税款所属期从新到旧。
fn sort_rows(rows: &mut [TaxDeductionRow]) {
    rows.sort_by(|left, right| {
        left.employee_no
            .cmp(&right.employee_no)
            .then_with(|| left.record.voided.cmp(&right.record.voided))
            .then_with(|| right.record.start_month.cmp(&left.record.start_month))
    });
}

/// 一条记录的日期段的说法："2026-03 至 2026-12"、"2026-03"、"2026-03 起一直有效"。不写金额。
fn range_text(record: &TaxDeduction) -> String {
    let start = record.start_month.display();
    match record.end_month {
        Some(end_month) if end_month == record.start_month => start,
        Some(end_month) => format!("{start} 至 {}", end_month.display()),
        None => format!("{start} 起一直有效"),
    }
}

/// 这次会不会改到扣除记录（有新增或有修改）：改到了才提醒已封账月份的事，只是提醒、不拦。
fn writes_anything(inserted: usize, updated: usize) -> bool {
    inserted + updated > 0
}

/// 人员下拉、新增表单的"人员"里的一项：员工编号、姓名和摆出来的文字（"姓名（工号）· 部门"）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonOption {
    pub id: EmployeeId,
    pub name: String,
    /// 摆出来的文字。
    pub label: String,
}

/// 下拉里摆一个人的样子；档案已作废的后面标出来。和薪酬标准页的同名小件一个写法（那一个没有公开，两个页面
/// 不互相引用）。
fn person_option(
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

/// 一行红色的出错说明；`problem` 为空时什么都不画。
///
/// 当场画好、交出去的是画好的元素：`problem_line` 的返回类型放进组件库 `when_some` 的闭包里会被判成借用了
/// 闭包的参数（`AGENTS.md` 第 10 节）。
fn problem_line_block(id: &'static str, problem: Option<&str>, cx: &App) -> Option<AnyElement> {
    problem.map(|problem| widgets::problem_line(id, problem, cx).into_any_element())
}

/// 一行橙色的提醒；`hint` 为空时什么都不画。道理同 [`problem_line_block`]。
fn hint_line_block(id: &'static str, hint: Option<&str>, cx: &App) -> Option<AnyElement> {
    hint.map(|hint| widgets::hint_line(id, hint, cx).into_any_element())
}

/// 一个输入框里的文字，去掉首尾空白。
fn text_of(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().trim().to_string()
}

/// 金额输入框里的初值："分"写成不带千分位的元（`2000.00`）。带千分位的数在输入框里删改起来别扭
/// （删掉一位，逗号还留在原处）。只是整数上的换算，不过浮点。
fn plain_cents(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let absolute = cents.unsigned_abs();
    format!("{sign}{}.{:02}", absolute / 100, absolute % 100)
}

// ---------------------------------------------------------------------------
// 页面
// ---------------------------------------------------------------------------

/// 个税资料页面。
pub struct TaxDataPage {
    /// 服务层句柄：取数、调服务都经它。
    service: Arc<HrService>,
    /// 数据变更登记处；别的页面改了数据时靠它重新取数。
    hub: Entity<DataHub>,
    /// 跳转出口（外壳登记的通道）。这一页现在没有要跳去别处的按钮，只登记、不使用。
    nav: Navigator,
    table: Entity<TableState<grid::GridTable>>,
    /// 人员下拉（可搜索）：第一项"全部人员"，之后是档案里的人。
    person_pick: Entity<SelectState<SearchableNames>>,
    /// 档案里的人（含已作废的），顺序同人员下拉里"全部人员"之后的各项。
    people: Vec<PersonOption>,
    /// 只看这个人的记录；`None` 是全部人员。
    person: Option<EmployeeId>,
    /// 全部的记录（含已作废的），已排好序。
    rows: Vec<TaxDeductionRow>,
    /// 此刻显示在表里的那些，下标同表格的行。
    shown: Vec<TaxDeductionRow>,
    /// 选中的一条的编号；这一条得显示在表里才算选中。
    selected: Option<TaxDeductionId>,
    /// 保存后服务层返回的提示（追溯、超过参考标准；可关）；只提示、不拦。
    hints: Vec<String>,
    /// 「扣除项目」字典里各取值的名称（含已停用的：已有的记录照旧显示名称）。
    kind_names: HashMap<String, String>,
    /// 取数失败的原因。
    load_error: Option<String>,
    /// 此刻打开着的新增 / 修改对话框；界面测试往里填、读就地提示。
    open_form: Option<Entity<DeductionForm>>,
    /// 此刻打开着的作废确认框，和它要作废的那一条。
    open_void: Option<Entity<ReasonForm>>,
    void_target: Option<TaxDeductionRow>,
    /// 此刻打开着的导入预览对话框；没点过"导入…"时是 `None`。
    open_import: Option<Entity<ImportPreview>>,
    /// 最近一次打开的期初累计数向导（对话框关掉之后句柄还留着，界面测试读结果用）。
    open_opening: Option<Entity<OpeningWizard>>,
}

impl TaxDataPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = grid::new_table(COLUMNS.to_vec(), true, window, cx);
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, window, cx| {
            this.on_table_event(event, window, cx)
        })
        .detach();
        let person_pick =
            cx.new(|cx| searchable_select(vec![ALL_PEOPLE.to_string()], Some(0), window, cx));
        cx.subscribe_in(
            &person_pick,
            window,
            |this, _, _: &SelectEvent<SearchableNames>, _, cx| this.on_person_chosen(cx),
        )
        .detach();
        // 数据变了（这一页改了、导入写了、别的页面改了档案）：重新取数
        let observed = hub.clone();
        cx.observe_in(&observed, window, |this, _, window, cx| {
            this.reload(window, cx)
        })
        .detach();

        let mut page = Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
            table,
            person_pick,
            people: Vec::new(),
            person: None,
            rows: Vec::new(),
            shown: Vec::new(),
            selected: None,
            hints: Vec::new(),
            kind_names: HashMap::new(),
            load_error: None,
            open_form: None,
            open_void: None,
            void_target: None,
            open_import: None,
            open_opening: None,
        };
        page.reload(window, cx);
        page
    }

    /// 外壳建好之后登记跳转通道。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    /// 重新取数：人员下拉的选项、字典里扣除项目的名称、全部记录；再按筛选条件摆进表里。
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut load_error = None;
        // 人员下拉列全部档案（含已作废的：他们的记录还要能单独看）。新增对话框里的人员另取，不含作废的
        match self.service.employees(&EmployeeFilter {
            include_voided: true,
            ..EmployeeFilter::default()
        }) {
            Ok(list) => {
                self.people = list
                    .iter()
                    .map(|row| {
                        person_option(
                            row.id,
                            &row.name,
                            &row.employee_no,
                            &row.department,
                            row.voided,
                        )
                    })
                    .collect();
            }
            Err(error) => load_error = Some(error.to_string()),
        }
        match self.service.dictionary_items(codes::dict::DEDUCTION_KIND) {
            Ok(items) => {
                self.kind_names = items
                    .into_iter()
                    .map(|item| (item.code, item.name))
                    .collect();
            }
            Err(error) => load_error = Some(error.to_string()),
        }
        // 原来只看的人这次不在档案里了：回到"全部人员"
        if self
            .person
            .is_some_and(|id| !self.people.iter().any(|person| person.id == id))
        {
            self.person = None;
        }
        let selected_ix = self
            .person
            .and_then(|id| self.people.iter().position(|person| person.id == id))
            .map_or(0, |ix| ix + 1);
        let names: Vec<String> = std::iter::once(ALL_PEOPLE.to_string())
            .chain(self.people.iter().map(|person| person.label.clone()))
            .collect();
        self.person_pick.update(cx, |select, cx| {
            // 下拉整批换过之后原来的选中项会丢，这里按现在的筛选重新停回去（不发下拉的事件）
            select.set_items(SearchableNames::new(names), window, cx);
            select.set_selected_index(Some(IndexPath::new(selected_ix)), window, cx);
        });
        match self.service.tax_deductions(None) {
            Ok(mut rows) => {
                sort_rows(&mut rows);
                self.rows = rows;
            }
            Err(error) => load_error = Some(error.to_string()),
        }
        self.load_error = load_error;
        self.show(cx);
    }

    /// 按筛选条件把行摆进表里；选中的那一条还在表里就接着选中，被筛掉就不算选中了。
    fn show(&mut self, cx: &mut Context<Self>) {
        let person = self.person;
        self.shown = self
            .rows
            .iter()
            .filter(|row| person.is_none_or(|id| row.record.employee_id == id))
            .cloned()
            .collect();
        self.selected = self
            .selected
            .filter(|id| self.shown.iter().any(|row| row.record.id == *id));
        grid::show_rows(&self.table, grid_rows(&self.shown, &self.kind_names), cx);
        self.sync_table_selection(cx);
        cx.notify();
    }

    /// 让表格里的选中行和页面记着的那一条一致。设选中行时表格会再回报一次选中，那一次只是把同一个编号
    /// 再记一遍，不会一来一回不停。
    fn sync_table_selection(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected_row_index();
        self.table.update(cx, |table, cx| match selected {
            Some(ix) => table.set_selected_row(ix, cx),
            None => table.clear_selection(cx),
        });
    }

    fn on_table_event(&mut self, event: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // 点一行：记下选中的那一条（修改、作废跟着它走）
            TableEvent::SelectRow(row_ix) => {
                self.selected = self.shown.get(*row_ix).map(|row| row.record.id);
            }
            TableEvent::ClearSelection => self.selected = None,
            // 双击一行：只看这个人的记录（走的就是人员下拉那个筛选）
            TableEvent::DoubleClickedRow(row_ix) => {
                if let Some(row) = self.shown.get(*row_ix) {
                    let id = row.record.employee_id;
                    self.filter_person(Some(id), window, cx);
                }
            }
            // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(&self.table, widths, cx);
            }
            _ => {}
        }
    }

    fn on_person_chosen(&mut self, cx: &mut Context<Self>) {
        self.person = self
            .person_pick
            .read(cx)
            .selected_index(cx)
            .and_then(|ix| ix.row.checked_sub(1))
            .and_then(|ix| self.people.get(ix))
            .map(|person| person.id);
        self.show(cx);
    }

    /// 只看某个人的记录；`None` 是全部人员。人员下拉跟着停到那一项上（不发下拉的事件）。
    pub fn filter_person(
        &mut self,
        person: Option<EmployeeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 档案里没有的人不筛（上级传来的编号对不上时照旧列全部）
        self.person = person.filter(|id| self.people.iter().any(|found| found.id == *id));
        let ix = self
            .person
            .and_then(|id| self.people.iter().position(|found| found.id == id))
            .map_or(0, |ix| ix + 1);
        self.person_pick.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::new(ix)), window, cx)
        });
        self.show(cx);
    }

    /// 本页改了数据：碰一下登记处让别的页面重新取数，自己马上重新取一次。
    fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.reload(window, cx);
    }

    /// 某一种扣除在字典里的名称；字典里没有（被删掉了的取值）就原样显示编码。
    fn kind_name(&self, code: &str) -> String {
        self.kind_names
            .get(code)
            .cloned()
            .unwrap_or_else(|| code.to_string())
    }

    // --- 新增 / 修改 -----------------------------------------------------------

    /// 能登记的只有没作废的员工（服务层也这么查）；取不到时弹一句说明、不打开对话框。
    fn editable_people(&self, window: &mut Window, cx: &mut App) -> Option<Vec<PersonOption>> {
        match self.service.employees(&EmployeeFilter::default()) {
            Ok(list) => Some(
                list.iter()
                    .filter(|row| !row.voided)
                    .map(|row| {
                        person_option(row.id, &row.name, &row.employee_no, &row.department, false)
                    })
                    .collect(),
            ),
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                None
            }
        }
    }

    /// 「扣除项目」字典的全部取值（编码、名称、是否启用）；取不到时弹一句说明。
    fn kind_items(&self, window: &mut Window, cx: &mut App) -> Option<Vec<(String, String, bool)>> {
        match self.service.dictionary_items(codes::dict::DEDUCTION_KIND) {
            Ok(items) => Some(
                items
                    .into_iter()
                    .map(|item| (item.code, item.name, item.enabled))
                    .collect(),
            ),
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                None
            }
        }
    }

    /// 打开对话框：标题、确认按钮的文字由调用处给，点确认时回到这一页保存。
    fn open_form(
        &mut self,
        form: Entity<DeductionForm>,
        title: &'static str,
        confirm: (&'static str, &'static str),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.weak_entity();
        support::form_dialog(
            title,
            FORM_WIDTH,
            &form,
            (confirm.0, confirm.1, false),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.confirm_save(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_form = Some(form);
        cx.notify();
    }

    /// 打开"新增扣除记录"的对话框。人员一栏停在"请选择"（界面分册 2.3.1）。
    pub fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(people) = self.editable_people(window, cx) else {
            return;
        };
        let Some(kinds) = self.kind_items(window, cx) else {
            return;
        };
        let form = cx.new(|cx| DeductionForm::new(None, people, kinds, window, cx));
        self.open_form(form, "新增扣除记录", ("tax-save", "保存"), window, cx);
    }

    /// 打开"修改扣除记录"的对话框：要先选中一条；已作废的不能再改。
    pub fn open_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.record.voided {
            return;
        }
        let person = person_option(
            row.record.employee_id,
            &row.name,
            &row.employee_no,
            &row.department,
            false,
        );
        let Some(kinds) = self.kind_items(window, cx) else {
            return;
        };
        let form =
            cx.new(|cx| DeductionForm::new(Some(&row.record), vec![person], kinds, window, cx));
        self.open_form(form, "修改扣除记录", ("tax-save", "保存修改"), window, cx);
    }

    /// 点了对话框里的"保存"：界面先查一遍，有问题就地显示、对话框不关；再交给服务层，被拒时把服务层的话
    /// 写回表单。成功后关对话框、重新取数、弹通知；服务层返回的提示写进横幅并弹一条提醒。
    fn confirm_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_form.clone() else {
            return;
        };
        let draft = match form.read(cx).read(cx) {
            Ok(draft) => draft,
            Err(errors) => {
                form.update(cx, |form, cx| form.set_errors(errors, window, cx));
                return;
            }
        };
        let is_new = form.read(cx).is_new();
        // 通知里不写金额（同一期日志的规矩）
        let name = form
            .read(cx)
            .person_name(cx)
            .unwrap_or("这个人")
            .to_string();
        let kind_name = self.kind_name(&draft.kind);
        let mut record = form.read(cx).record(draft);
        let from = record.start_month.display();
        match self.service.save_tax_deduction(&mut record) {
            Ok(hints) => {
                window.close_dialog(cx);
                self.open_form = None;
                self.hints = hints;
                self.after_change(window, cx);
                // 接着选中刚保存的那一条（被筛选条件筛掉时就不选）
                self.selected = Some(record.id);
                self.show(cx);
                let done = if is_new {
                    format!("已保存 {name}的{kind_name}扣除，自 {from} 起")
                } else {
                    format!("已保存 {name}的{kind_name}扣除（自 {from} 起）的修改")
                };
                support::success(done, window, cx);
                // 提示（追溯、超过参考标准）：横幅里逐条显示，再各弹一条提醒通知。只提示、不拦
                for hint in &self.hints {
                    support::warn(hint.clone(), window, cx);
                }
            }
            // 服务层按字段报回的问题：写回表单
            Err(AppError::Issues(issues)) => {
                form.update(cx, |form, cx| form.set_issues(issues, window, cx));
            }
            Err(error) => {
                let message = error.to_string();
                form.update(cx, |form, cx| form.set_problem(message, cx));
            }
        }
        cx.notify();
    }

    // --- 作废 -------------------------------------------------------------------

    /// "作废…"：要原因，确认键是实心红；确认框里列出作废的是哪一条、影响什么。要先选中一条。
    pub fn open_void(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.record.voided {
            return;
        }
        let kind_name = self.kind_name(&row.record.kind);
        let impact = vec![
            "作废后这条扣除不再参与计算；已封账的税款所属期不变。".to_string(),
            format!(
                "{}（{}）的「{}」，税款所属期 {}。",
                row.name,
                row.employee_no,
                kind_name,
                range_text(&row.record)
            ),
            "这次作废（含原因）会记进操作日志。".to_string(),
        ];
        let form = cx.new(|cx| support::ReasonForm::new(impact, "例如：登记错了", window, cx));
        let page = cx.weak_entity();
        support::form_dialog(
            "作废扣除记录",
            VOID_WIDTH,
            &form,
            ("tax-void-confirm", "确认作废", true),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.confirm_void(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_void = Some(form);
        self.void_target = Some(row);
        cx.notify();
    }

    fn confirm_void(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_void.clone() else {
            return;
        };
        let Some(target) = self.void_target.clone() else {
            return;
        };
        let reason = form.read(cx).reason(cx);
        if reason.is_empty() {
            form.update(cx, |form, cx| {
                form.set_problem("请填写作废的原因，原因会记进操作日志".to_string(), cx)
            });
            return;
        }
        match self.service.void_tax_deduction(target.record.id, &reason) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_void = None;
                self.void_target = None;
                self.after_change(window, cx);
                support::success(
                    format!(
                        "已作废 {}的{}扣除（税款所属期 {} 起）",
                        target.name,
                        self.kind_name(&target.record.kind),
                        target.record.start_month.display()
                    ),
                    window,
                    cx,
                );
            }
            Err(error) => {
                let message = error.to_string();
                form.update(cx, |form, cx| form.set_problem(message, cx));
            }
        }
        cx.notify();
    }

    /// 关掉保存后的提示条。
    pub fn dismiss_hints(&mut self, cx: &mut Context<Self>) {
        self.hints.clear();
        cx.notify();
    }

    // --- 导入、期初累计数 ---------------------------------------------------------

    /// "导入…"：系统弹出选择文件的对话框，选好之后打开预览（读文件、对着库核对都在后台）。
    /// 取消选择、或者打不开选择框时什么都不做。按钮的编号是 `tax-import`。
    fn import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(support::pick_files(false));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let _ = this.update_in(cx, |page, window, cx| {
                page.open_import_file(path, window, cx)
            });
        })
        .detach();
    }

    /// 读指定的文件并打开导入的预览对话框（界面测试用，不弹选择框；选到文件之后也走这里）。
    pub fn open_import_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let preview = ImportPreview::open(Arc::clone(&self.service), &self.hub, path, window, cx);
        self.open_import = Some(preview);
    }

    /// "期初累计数…"：打开小向导（界面分册 2.3.2）。按钮的编号是 `tax-opening`。
    pub fn open_opening(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wizard = OpeningWizard::open(Arc::clone(&self.service), &self.hub, window, cx);
        self.open_opening = Some(wizard);
    }

    // --- 界面测试读状态 -----------------------------------------------------------

    /// 页头下面那句说明。
    pub fn subtitle(&self) -> &'static str {
        SUBTITLE
    }

    /// 卡片标题后面的汇总："共 N 条"。
    pub fn summary_text(&self) -> String {
        format!("共 {} 条", self.shown.len())
    }

    /// 全部的记录（含已作废的），已排好序。
    pub fn rows(&self) -> &[TaxDeductionRow] {
        &self.rows
    }

    /// 此刻显示在表里的那些，下标同表格的行。
    pub fn shown(&self) -> &[TaxDeductionRow] {
        &self.shown
    }

    /// 选中的那一条；没选、或者选中的被筛掉了是 `None`。
    pub fn selected_row(&self) -> Option<&TaxDeductionRow> {
        self.selected_row_index().map(|ix| &self.shown[ix])
    }

    /// 选中的那一条在表里的第几行。
    pub fn selected_row_index(&self) -> Option<usize> {
        self.selected
            .and_then(|id| self.shown.iter().position(|row| row.record.id == id))
    }

    /// 某一条在表里的第几行；不在表里是 `None`。
    pub fn row_of(&self, id: TaxDeductionId) -> Option<usize> {
        self.shown.iter().position(|row| row.record.id == id)
    }

    /// 表里第 `ix` 行的记录在今天属于哪一类（现行 / 未开始 / 已到期 / 已作废）。
    pub fn row_state(&self, ix: usize) -> Option<RecordState> {
        self.shown
            .get(ix)
            .map(|row| state_of(&row.record, today_period()))
    }

    /// 只看哪个人；`None` 是全部人员。
    pub fn person_filter(&self) -> Option<EmployeeId> {
        self.person
    }

    /// 人员下拉此刻停在那一项的文字（"全部人员"或"姓名（工号）· 部门"）。
    pub fn person_pick_label(&self, cx: &App) -> String {
        self.person_pick
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default()
    }

    /// 保存后服务层返回的提示（追溯、超过参考标准）。
    pub fn hints(&self) -> &[String] {
        &self.hints
    }

    /// 取数失败的原因。
    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    /// 列表的表格。
    pub fn table(&self) -> &Entity<TableState<grid::GridTable>> {
        &self.table
    }

    /// 此刻打开着的新增 / 修改对话框。
    pub fn form(&self) -> Option<&Entity<DeductionForm>> {
        self.open_form.as_ref()
    }

    /// 此刻打开着的作废确认框。
    pub fn void_form(&self) -> Option<&Entity<ReasonForm>> {
        self.open_void.as_ref()
    }

    /// 最近一次打开的导入预览对话框；没点过"导入…"时是 `None`。
    pub fn import_preview(&self) -> Option<&Entity<ImportPreview>> {
        self.open_import.as_ref()
    }

    /// 最近一次打开的期初累计数向导；没点过"期初累计数…"时是 `None`。
    pub fn opening_wizard(&self) -> Option<&Entity<OpeningWizard>> {
        self.open_opening.as_ref()
    }
}

/// 摆进表格的行，顺序同显示的行。已作废的记录整行用次要色（灰掉），只留"已作废"的标签。
fn grid_rows(
    shown: &[TaxDeductionRow],
    kind_names: &HashMap<String, String>,
) -> Vec<Vec<GridCell>> {
    let today = today_period();
    shown
        .iter()
        .map(|row| {
            let record = &row.record;
            let voided = record.voided;
            // 已作废的记录文字用次要色
            let text = |value: String| {
                if voided {
                    GridCell::Muted(value)
                } else {
                    GridCell::text(value)
                }
            };
            let kind_name = kind_names
                .get(&record.kind)
                .cloned()
                .unwrap_or_else(|| record.kind.clone());
            let status = match state_of(record, today) {
                RecordState::Current => GridCell::Tag(grid::TagKind::Success, "现行".to_string()),
                RecordState::Upcoming => GridCell::Tag(grid::TagKind::Info, "未开始".to_string()),
                RecordState::Expired => GridCell::Tag(grid::TagKind::Neutral, "已到期".to_string()),
                RecordState::Voided => GridCell::Tag(grid::TagKind::Danger, "已作废".to_string()),
            };
            let amount = if voided {
                GridCell::Muted(format_cents(record.amount_cents))
            } else {
                GridCell::Number(format_cents(record.amount_cents))
            };
            vec![
                if voided {
                    GridCell::Muted(row.employee_no.clone())
                } else {
                    GridCell::Mono(row.employee_no.clone())
                },
                text(row.name.clone()),
                text(row.department.clone()),
                text(kind_name),
                amount,
                text(record.start_month.display()),
                text(
                    record
                        .end_month
                        .map_or_else(|| "一直有效".to_string(), |month| month.display()),
                ),
                status,
                GridCell::Muted(record.note.clone()),
            ]
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 页面的绘制
// ---------------------------------------------------------------------------

impl Render for TaxDataPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(self.render_header(cx))
            .child(self.render_card(cx))
    }
}

impl TaxDataPage {
    /// 页头：大标题加一句说明。和 `widgets::page_header` 一个样子，只是多了给测试定位的编号。
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .flex_shrink_0()
            .v_flex()
            .gap_1()
            .child(
                div()
                    .id("tax-title")
                    .test_support()
                    .text_size(metrics::TITLE_SIZE)
                    .line_height(px(28.))
                    .font_semibold()
                    .child("个税资料"),
            )
            .child(
                div()
                    .id("tax-subtitle")
                    .test_support()
                    .text_sm()
                    .text_color(muted)
                    .child(self.subtitle()),
            )
            .into_any_element()
    }

    /// 卡片：标题行（汇总、右上角的三个按钮）、筛选行、保存后的提示、取数失败的说明、表格或空状态、
    /// 参考标准那行小字、底部操作行。
    fn render_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let summary = div()
            .id("tax-summary")
            .test_support()
            .min_w_0()
            .text_xs()
            .text_color(muted)
            .child(self.summary_text());
        // 规范约定：新增在右上。期初累计数、导入是次要操作，新增是主操作
        let actions = div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                div().h_flex().child(
                    standard_button("tax-opening")
                        .secondary()
                        .label("期初累计数…")
                        .on_click(cx.listener(|this, _, window, cx| this.open_opening(window, cx))),
                ),
            )
            .child(
                div().h_flex().child(
                    standard_button("tax-import")
                        .secondary()
                        .label("导入…")
                        .on_click(cx.listener(|this, _, window, cx| this.import_file(window, cx))),
                ),
            )
            .child(
                div().h_flex().child(
                    standard_button("tax-add")
                        .primary()
                        .label("新增…")
                        .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx))),
                ),
            );
        let mut card = widgets::card(cx)
            .flex_1()
            .min_h_0()
            .child(widgets::card_header_actions_with(
                "扣除记录",
                summary,
                actions,
            ))
            .child(self.render_filters(cx))
            .children(self.render_hints(cx));
        if let Some(error) = &self.load_error {
            card = card.child(widgets::error_banner(error, cx));
        }
        if self.shown.is_empty() {
            // 取不到数的时候只留说明条（原因写在条上），不再叠一句"还没有扣除记录"
            if self.load_error.is_none() {
                card = card.child(
                    div()
                        .id("tax-empty")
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
                .child(self.render_reference_note(cx))
                .child(self.render_footer(cx));
        }
        card.into_any_element()
    }

    /// 筛选行：人员（可搜索的下拉，第一项"全部人员"）。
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
                        .id("tax-person")
                        .placeholder("输入姓名或工号查找")
                        .h(CONTROL_HEIGHT),
                ),
                cx,
            ))
            .into_any_element()
    }

    /// 保存后服务层返回的提示（可关的提示条，服务层给几句就画几条）：追溯、超过参考标准。没有提示就不画。
    fn render_hints(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.hints.is_empty() {
            return None;
        }
        let page = cx.entity();
        Some(
            div()
                .id("tax-banner-traceback")
                .test_support()
                .flex_shrink_0()
                .v_flex()
                .gap_2()
                .px_4()
                .pb_2()
                .children(self.hints.iter().enumerate().map(|(ix, hint)| {
                    let page = page.clone();
                    Alert::warning(
                        ElementId::from(format!("tax-banner-traceback-alert-{ix}")),
                        hint.clone(),
                    )
                    .title(HINT_TITLE)
                    .on_close(move |_, _, cx| page.update(cx, |page, cx| page.dismiss_hints(cx)))
                    .into_any_element()
                }))
                .into_any_element(),
        )
    }

    /// 没有可列的记录时卡片中间的说明：按筛选条件说清楚是"还没有人登记"还是"这个人没有"。
    fn empty_state(&self) -> AnyElement {
        let description = match self.person {
            // 只看某一个人、他还没有扣除记录：写明是谁，引导去"新增"
            Some(id) => self
                .people
                .iter()
                .find(|person| person.id == id)
                .map_or_else(
                    || "这个人还没有扣除记录。点右上角的「新增…」给他登记。".to_string(),
                    |person| {
                        format!(
                            "{}还没有扣除记录。点右上角的「新增…」给他登记。",
                            person.name
                        )
                    },
                ),
            None => "员工交来扣除信息后点「新增…」登记；扣缴端能导出的话点「导入…」。".to_string(),
        };
        widgets::empty_state(
            IconName::ReceiptText,
            "还没有扣除记录。",
            &description,
            None,
        )
    }

    /// 表格下面那行小字：参考标准在哪里维护。写死的一句，不取数。
    fn render_reference_note(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("tax-reference-note")
            .test_support()
            .px_4()
            .pt_2()
            .flex_shrink_0()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(REFERENCE_NOTE)
            .into_any_element()
    }

    /// 底部操作行：左边一句怎么操作，右边"作废…""修改…"（都要先选中一条）。
    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = self.selected_row();
        let voided = selected.is_some_and(|row| row.record.voided);
        let ready = selected.is_some() && !voided;
        // 没选中时两个按钮都禁用，停上去提示先在表里单击一条；选中的是已作废的记录时也不能再改
        let tooltip = if voided {
            "这一条已经作废，不能再修改或作废"
        } else {
            "先在表里单击一条"
        };
        div()
            .id("tax-footer")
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
                    .id("tax-hint")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(FOOTER_HINT),
            )
            .child(
                metrics::quiet_danger_button("tax-void", cx)
                    .label("作废…")
                    .disabled(!ready)
                    .when(!ready, |button| button.tooltip(tooltip))
                    .on_click(cx.listener(|this, _, window, cx| this.open_void(window, cx))),
            )
            .child(
                standard_button("tax-edit")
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
// 新增 / 修改扣除记录（对话框 `tax-form`，界面分册 2.3.1）
// ---------------------------------------------------------------------------

/// "起始（税款所属期）"一栏在出错说明里的叫法（和 `FormReader` 拼出来的一句话一致）。
const FROM_LABEL: &str = "起始月份";
/// "结束（税款所属期）"一栏在出错说明里的叫法。
const TO_LABEL: &str = "结束月份";
/// 金额一栏在出错说明里的叫法。
const AMOUNT_LABEL: &str = "每月金额";

/// 金额框下面那句固定的说明：参考标准只是录入提示。保存时超过参考标准的那句提醒由服务层返回，
/// 显示在页面的横幅里；界面不在填的时候自己去比（要比就得自己取参考标准、自己下判断，那是服务层的事）。
const AMOUNT_HINT: &str = "参考标准只用来提醒，不是上限（大病医疗据实扣除、租金分城市）。";

/// 表单里填好的一条扣除记录（还没交给服务层）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub employee: EmployeeId,
    /// 「扣除项目」字典里的编码。
    pub kind: String,
    /// 每月金额，单位"分"。
    pub amount_cents: i64,
    /// 起始的税款所属期。
    pub start_month: TaxPeriod,
    /// 结束的税款所属期；空是一直有效。
    pub end_month: Option<TaxPeriod>,
    pub note: String,
}

/// 界面自己查出来的表单问题：字段名和原因（写回表单、画在字段下面）。
pub type FieldProblems = Vec<(&'static str, String)>;

/// 新增 / 修改扣除记录的对话框内容。
///
/// 只管收集输入和显示就地提示；保存由页面去做，被拒时页面把问题写回来：按字段的问题画在字段下面，
/// 不属于某个字段的写在表单最下面。时段重不重叠、金额超没超过参考标准都由服务层判断，这里不查。
pub struct DeductionForm {
    /// 正在修改的那一条；新增时是 `None`。
    editing: Option<TaxDeduction>,
    /// 选人的下拉：新增时是档案里没作废的员工（可搜索），修改时只有这个人一项、控件只读。
    people: Entity<SelectState<SearchableNames>>,
    /// 下拉各项对应的人，顺序与下拉一致。
    options: Vec<PersonOption>,
    /// 扣除项目的下拉：字典里启用的取值（修改时加上这一条现在用的那一项）；新增时停在"请选择"。
    kind: Pick,
    amount: Entity<InputState>,
    from: Entity<MonthFieldState>,
    to: Entity<MonthFieldState>,
    note: Entity<TextareaState>,
    /// 界面自己查出来的问题。
    errors: FieldProblems,
    /// 不属于某个字段的问题，写在表单最下面。
    problem: Option<String>,
}

impl DeductionForm {
    /// `editing` 是要修改的那一条（`None` 是新增）；`people` 是新增时可选的人（修改时只要带着这个人一项）；
    /// `kinds` 是「扣除项目」字典的全部取值（编码、名称、是否启用）。
    pub fn new(
        editing: Option<&TaxDeduction>,
        people: Vec<PersonOption>,
        kinds: Vec<(String, String, bool)>,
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
        // 下拉里只放启用的取值；修改时这一条现在用的取值已经停用了也带上（标出来），不然下拉里找不到它
        let kind_options = with_current(kinds, editing.map(|record| record.kind.as_str()));
        let kind = Pick::new(
            &kind_options,
            editing.map(|record| record.kind.as_str()),
            window,
            cx,
        );
        // 新增时停在"请选择"：必填的项目不替人选一个默认值
        let kind = if editing.is_none() {
            kind.must_choose(window, cx)
        } else {
            kind
        };
        let amount = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(
                    editing.map_or_else(String::new, |record| plain_cents(record.amount_cents)),
                )
                .placeholder("例如 2000.00")
        });
        let from_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(
                    editing.map_or_else(String::new, |record| record.start_month.display()),
                )
                .placeholder("YYYY-MM")
        });
        let from = cx.new(|_| MonthFieldState::wrap(from_input.clone()));
        let to_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(
                    editing
                        .and_then(|record| record.end_month)
                        .map_or_else(String::new, |month| month.display()),
                )
                .placeholder("不填表示一直有效")
        });
        let to = cx.new(|_| MonthFieldState::wrap(to_input.clone()));
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(editing.map_or_else(String::new, |record| record.note.clone()))
                .placeholder("可以留空")
        });

        // 任何一项一改，上一次的出错提示就该消失
        cx.subscribe_in(
            &people_state,
            window,
            |this, _, _: &SelectEvent<SearchableNames>, _, cx| this.clear_problems(cx),
        )
        .detach();
        let kind_state = kind.entity().clone();
        cx.subscribe_in(
            &kind_state,
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.clear_problems(cx),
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
        // 从年历里选中一个月是程序填值，不发输入框的事件，但年月栏的实体会通知：盯着它把提示清掉
        for state in [&from, &to] {
            cx.observe_in(state, window, |this, _, _, cx| this.month_changed(cx))
                .detach();
        }

        Self {
            editing: editing.cloned(),
            people: people_state,
            options: people,
            kind,
            amount,
            from,
            to,
            note,
            errors: Vec::new(),
            problem: None,
        }
    }

    /// 是不是新增。
    pub fn is_new(&self) -> bool {
        self.editing.is_none()
    }

    /// 选中的人：修改时就是那一条所属的人；新增时看下拉选了谁，没选是 `None`。
    pub fn selected_employee(&self, cx: &App) -> Option<EmployeeId> {
        if let Some(record) = &self.editing {
            return Some(record.employee_id);
        }
        let ix = self.people.read(cx).selected_index(cx)?.row;
        self.options.get(ix).map(|person| person.id)
    }

    /// 选中的人的姓名；说不准是谁时是 `None`。
    pub fn person_name(&self, cx: &App) -> Option<&str> {
        let found = match &self.editing {
            Some(record) => self
                .options
                .iter()
                .find(|person| person.id == record.employee_id),
            None => self
                .people
                .read(cx)
                .selected_index(cx)
                .and_then(|ix| self.options.get(ix.row)),
        };
        found.map(|person| person.name.as_str())
    }

    /// 选中的扣除项目的编码；停在"请选择"上时是 `None`。
    pub fn kind_code(&self, cx: &App) -> Option<String> {
        self.kind.value(cx)
    }

    /// 读表单。有问题时按表单上的先后逐项列出（字段名、原因）：没选人、没选扣除项目、金额不是数或为负、
    /// 月份认不出、结束早于起始。金额沿用 `FormReader::cents`，认不出的文字由它报。
    pub fn read(&self, cx: &App) -> Result<Draft, FieldProblems> {
        let mut reader = FormReader::new(cx);
        let employee = self.selected_employee(cx);
        let kind = self.kind.value(cx);
        let amount = reader.cents(&self.amount, FIELD_AMOUNT, AMOUNT_LABEL);
        let from = reader.month(self.from.read(cx).input(), FIELD_START_MONTH, FROM_LABEL);
        let to = reader.month(self.to.read(cx).input(), FIELD_END_MONTH, TO_LABEL);
        let mut errors = FieldProblems::new();
        if employee.is_none() {
            errors.push((FIELD_EMPLOYEE, "请选择人员".to_string()));
        }
        if kind.is_none() {
            errors.push((FIELD_KIND, "请选择扣除项目".to_string()));
        }
        // 读的时候记下的问题按"金额、起、止"的顺序，这里按表单上的先后归到各栏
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
                None => errors.push((FIELD_AMOUNT, format!("请填写{AMOUNT_LABEL}"))),
                Some(cents) if cents < 0 => {
                    errors.push((FIELD_AMOUNT, "金额不能是负数".to_string()));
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
        // 走到这里几样都读到了（读不到的都已经记进了问题）；真有漏网的也按有问题处理，不往下走
        let (Some(employee), Some(kind), Some(amount), Some(from)) = (employee, kind, amount, from)
        else {
            return Err(errors);
        };
        Ok(Draft {
            employee,
            kind,
            amount_cents: amount,
            start_month: TaxPeriod(from),
            end_month: to.map(TaxPeriod),
            note: self.note.read(cx).value().trim().to_string(),
        })
    }

    /// 把读出来的内容拼成要交给服务层的那一条。新增的编号是 0（保存后由服务层回填）；作废标记服务层
    /// 不采信提交上来的值，这里只是把字段补齐。
    pub fn record(&self, draft: Draft) -> TaxDeduction {
        TaxDeduction {
            id: self
                .editing
                .as_ref()
                .map_or(TaxDeductionId(0), |record| record.id),
            employee_id: draft.employee,
            kind: draft.kind,
            amount_cents: draft.amount_cents,
            start_month: draft.start_month,
            end_month: draft.end_month,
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
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 服务层按字段报回的问题写回表单：认得的字段画在字段下面，其余的写在表单下面。
    /// 时段重叠就是服务层报在起始或结束月份上的（从中间伸进已有的一段记在起始上，从前面伸进去记在结束上）。
    pub fn set_issues(&mut self, issues: Issues, window: &mut Window, cx: &mut Context<Self>) {
        let mut errors = FieldProblems::new();
        let mut general = Vec::new();
        for error in issues.errors {
            match error.field {
                Some(FIELD_EMPLOYEE) => errors.push((FIELD_EMPLOYEE, error.message)),
                Some(FIELD_KIND) => errors.push((FIELD_KIND, error.message)),
                Some(FIELD_AMOUNT) => errors.push((FIELD_AMOUNT, error.message)),
                Some(FIELD_START_MONTH) => errors.push((FIELD_START_MONTH, error.message)),
                Some(FIELD_END_MONTH) => errors.push((FIELD_END_MONTH, error.message)),
                _ => general.push(error.message),
            }
        }
        self.errors = errors;
        self.problem = (!general.is_empty()).then(|| general.join(" "));
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 不属于这个表单任何一栏的拒绝（这一条已经被别人改掉、作废了……），写在表单最下面。
    pub fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.errors.clear();
        self.problem = Some(problem);
        cx.notify();
    }

    fn clear_problems(&mut self, cx: &mut Context<Self>) {
        if !self.errors.is_empty() || self.problem.is_some() {
            self.errors.clear();
            self.problem = None;
            cx.notify();
        }
    }

    /// 月份栏变了（从年历里选中、打开或关上年历）：清提示、重画。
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
        if field == FIELD_KIND {
            self.kind.focus(window, cx);
            return;
        }
        // 不认识的字段名也落到"结束"上：服务层以后加了别的检查时，不至于把光标丢掉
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

    /// 往表单里填一项（界面测试用）：`field` 是校验时用的字段名（每月金额、起始月份、结束月份），扣除项目
    /// 填 `kind`（按字典里的编码选），备注填 `note`；人员用 [`DeductionForm::select_employee`]。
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

    /// 金额输入框里的文字（界面测试用）。
    pub fn amount_text(&self, cx: &App) -> String {
        text_of(&self.amount, cx)
    }

    // --- 字段 -------------------------------------------------------------------

    fn person_field(&self) -> Field {
        let error = self.error(&[FIELD_EMPLOYEE]);
        field()
            .label("人员")
            .required(true)
            .child(
                Select::new(&self.people)
                    .id("tax-employee")
                    .placeholder("请选择")
                    .w_full()
                    .h(CONTROL_HEIGHT)
                    .disabled(self.editing.is_some()),
            )
            .when_some(error, |this, error| {
                // 画的时候才取主题色（字段构造函数手里没有 cx）
                this.description_fn(move |_, cx| {
                    widgets::problem_line(problem_id("tax-employee"), &error, cx)
                })
            })
    }

    fn amount_field(&self, cx: &App) -> Field {
        let error = self.error(&[FIELD_AMOUNT]);
        field()
            .label("每月金额（元）")
            .required(true)
            .child(text_input(&self.amount, "tax-amount", error.is_some(), cx))
            // 说明、核对提醒、出错说明画在同一个位置：字段的说明只有一个位置，这里一次画全
            .description_fn(move |_, cx| {
                div()
                    .v_flex()
                    .gap_1()
                    .child(widgets::hint_line(hint_id("tax-amount"), AMOUNT_HINT, cx))
                    .children(error.clone().map(|error| {
                        widgets::problem_line(problem_id("tax-amount"), &error, cx)
                            .into_any_element()
                    }))
            })
    }

    /// 年月栏：属于这一栏的出错说明画在下面（服务层报的时段重叠也落在起始或结束上）。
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
            None => month_field(id, label, state, required, None, cx),
        }
    }
}

impl Render for DeductionForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let foreground = cx.theme().foreground;
        let form = Form::new()
            .columns(2)
            .child(self.person_field())
            .child(pick_field(
                "tax-kind",
                "扣除项目",
                &self.kind,
                true,
                false,
                self.error(&[FIELD_KIND]).as_deref(),
            ))
            .child(self.amount_field(cx))
            .child(self.month(
                "tax-from",
                "起始（税款所属期）",
                &self.from,
                true,
                FIELD_START_MONTH,
                cx,
            ))
            .child(self.month(
                "tax-to",
                "结束（税款所属期，可不填）",
                &self.to,
                false,
                FIELD_END_MONTH,
                cx,
            ))
            .child(
                field()
                    .label("备注")
                    // 组件库的多行输入框没有自己的编号方法，套一层带编号的容器（分册 2.3.1 的 `tax-note`）
                    .child(
                        div()
                            .id("tax-note")
                            .test_support()
                            .child(Textarea::new(&self.note).h(px(76.))),
                    ),
            );
        let problem = self.problem.clone();
        let problem = problem.map(|problem| {
            widgets::problem_line("tax-form-problem", &problem, cx).into_any_element()
        });
        div()
            .id("tax-form")
            .test_support()
            .v_flex()
            .gap_3()
            .p_4()
            // 表单最上面的说明：起止月份是税款所属期，不是工资月份（二期方案 5.4 的例子）。说明行用次要色：它不是出错
            .child(
                div()
                    .id("tax-period-note")
                    .test_support()
                    .text_xs()
                    .text_color(muted)
                    .child(
                        div()
                            .h_flex()
                            .flex_wrap()
                            .items_center()
                            .child("起止月份按")
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(foreground)
                                    .child("税款所属期"),
                            )
                            .child(
                                "填，不是工资月份。员工 6 月才报 3 月起的扣除，起始月就填 3 月——系统在当前月份按累计数自动少扣，不用改以前的月份。",
                            ),
                    ),
            )
            .child(form)
            .child(div().v_flex().gap_2().children(problem))
    }
}

// ---------------------------------------------------------------------------
// 导入扣除记录的预览（对话框 `tax-import-dialog`，界面分册 2.3.3）
// ---------------------------------------------------------------------------

/// 预览里的一段："新增 N 条 · 修改 N 条 · 跳过 N 条（和已有的一样）"。
fn import_counts(preview: &SimpleImportPreview) -> String {
    format!(
        "新增 {} 条 · 修改 {} 条 · 跳过 {} 条（和已有的一样）",
        preview.to_insert, preview.to_update, preview.to_skip
    )
}

/// 预览的汇总行：先写文件名和工作表名，再写四种计数。
pub fn import_summary(preview: &SimpleImportPreview) -> String {
    format!(
        "文件 {} · 工作表「{}」：{} · 有问题 {} 条",
        preview.file_name,
        preview.sheet,
        import_counts(preview),
        preview.problems.len()
    )
}

/// 导入完成后的那一句：已导入多少。不写金额。
fn import_done(result: &SimpleImportResult) -> String {
    format!(
        "已导入：新增 {} 条、修改 {} 条、跳过 {} 条。",
        result.inserted, result.updated, result.skipped
    )
}

/// 导入底部的一个按钮：点了回到预览的 `action` 上。
fn import_button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    enabled: bool,
    loading: bool,
    preview: &Entity<ImportPreview>,
    action: fn(&mut ImportPreview, &mut Window, &mut Context<ImportPreview>),
) -> AnyElement {
    let preview = preview.clone();
    let button = standard_button(id).label(label);
    let button = if primary { button.primary() } else { button };
    button
        .disabled(!enabled)
        // 后台做的时候按钮里画一个进度圈（组件库的 loading：样子不变、但点了没有反应）
        .loading(loading)
        .on_click(move |_, window, cx| {
            preview.update(cx, |preview, cx| action(preview, window, cx));
        })
        .into_any_element()
}

/// 对话框底部的一行按钮：取消、换一个文件…、确认导入（有问题时禁用）。
fn import_footer(preview: &Entity<ImportPreview>, cx: &App) -> DialogFooter {
    let can_confirm = preview.read(cx).can_confirm();
    let busy = preview.read(cx).busy();
    DialogFooter::new()
        .child(import_button(
            "tax-import-cancel",
            "取消",
            false,
            true,
            false,
            preview,
            ImportPreview::close,
        ))
        .child(import_button(
            "tax-import-repick",
            "换一个文件…",
            false,
            !busy,
            false,
            preview,
            ImportPreview::pick_file,
        ))
        .child(import_button(
            "tax-import-confirm",
            "确认导入",
            true,
            can_confirm,
            busy,
            preview,
            ImportPreview::confirm,
        ))
}

/// 导入扣除记录的预览（一个对话框的内容）。
///
/// 读文件、把每一行对着库分类、先自动备份再写入都在服务层（`hr_app::pay::tax_import`）；这里只把服务层给的
/// 计数和问题清单摆出来，让使用者在写入之前看清"将新增几条、修改几条"，并写明写入之前程序会先自动备份。
/// 有问题的行存在时"确认导入"是灰的（服务层也会拒）。
pub struct ImportPreview {
    /// 服务层句柄：预览、写入都经它。
    service: Arc<HrService>,
    /// 数据变更登记处：写入之后碰它一下，这一页和别的页面重新取数。
    hub: Entity<DataHub>,
    /// 选定的文件。
    path: PathBuf,
    /// 这个文件对着库核对的结果；还在核对、读不出来时是 `None`。
    preview: Option<SimpleImportPreview>,
    /// 这一步的问题说明（文件读不出来、写入被服务层拒绝……）：红字留在画面里，不弹窗。
    problem: Option<String>,
    /// 正在后台读文件核对或写入：按钮先不许点。
    busy: bool,
    /// 写入的结果；有值就是做完了。
    result: Option<SimpleImportResult>,
    /// 问题表。
    table: Entity<TableState<grid::GridTable>>,
}

impl ImportPreview {
    /// 打开预览对话框并开始读文件核对，返回它的实体（打开它的页面留着这个句柄给界面测试读状态）。
    ///
    /// 带表格的对话框自己拼，不用 `support::form_dialog`（它的内容区是限高滚动的，表格在里面拿不到高度）：
    /// 内容区另起编号 `tax-import-body`、高度上限取"窗口高度 − 180px"（有问题表时才定高），底部按钮的编号也都各起各的。
    /// 根节点的编号不能叫 `tax-import`：那是个税资料页面上"导入…"按钮的编号，对话框叠在那一页上，同名就撞了。
    pub fn open(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let preview = cx.new(|cx| Self::new(service, hub, path, window, cx));
        let body = preview.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            // 内容区的高度上限：窗口高度减去标题、底部按钮和上下边距的约数。有问题表时定高，问题表才拿得到高度；
            // 一行问题都没有时（多数文件）按内容的自然高度、只限高——定高了对话框下面是一大块空白
            // （2026-12-25 真实窗口截图看到的）
            let height = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
            // 写入进行中对话框不许关（Esc、点遮罩、右上角的叉都收起）：事务做到一半把预览关了，
            // 做完之后没人把结果告诉使用者
            let writing = body.read(cx).is_writing();
            let sized = if body.read(cx).shows_table() {
                div().h(height)
            } else {
                div().max_h(height)
            };
            dialog
                .title("导入扣除记录")
                .w(WIDE_DIALOG_WIDTH)
                .keyboard(!writing)
                .overlay_closable(!writing)
                .close_button(!writing)
                .child(
                    sized
                        .id("tax-import-body")
                        .test_support()
                        .child(body.clone()),
                )
                .footer(import_footer(&body, cx))
        });
        preview.update(cx, |preview, cx| preview.preview_file(window, cx));
        preview
    }

    fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = grid::new_table(PROBLEM_COLUMNS.to_vec(), true, window, cx);
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, _, cx| {
            this.on_table_event(event, cx)
        })
        .detach();
        Self {
            service,
            hub: hub.clone(),
            path,
            preview: None,
            problem: None,
            busy: false,
            result: None,
            table,
        }
    }

    // --- 选文件、核对 -----------------------------------------------------------

    /// "换一个文件…"：系统弹出选择文件的对话框，选好之后读文件、对着库核对（都在后台）。
    /// 取消选择、或者打不开选择框时什么都不做。
    pub fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let receiver = cx.prompt_for_paths(support::pick_files(false));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let _ = this.update_in(cx, |preview, window, cx| preview.use_file(path, window, cx));
        })
        .detach();
    }

    /// 读指定的文件并核对（界面测试用，不弹选择框；换文件之后也走这里）。
    pub fn use_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.path = path;
        self.result = None;
        self.problem = None;
        self.preview_file(window, cx);
    }

    /// 在后台读文件、对着库分类（服务层的预览，不写库）。原来那一份预览先收起：文件换了，它不算数了。
    fn preview_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let service = Arc::clone(&self.service);
        let path = self.path.clone();
        self.busy = true;
        self.preview = None;
        grid::show_rows(&self.table, Vec::new(), cx);
        cx.notify();
        // 后台的事做完之前预览不能被释放：对话框要是已经关了，做完之后也没人来摆结果
        let keep = cx.entity();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.preview_deduction_import(&path) })
                .await;
            let _ = this.update_in(cx, |preview, window, cx| {
                preview.preview_done(result, window, cx)
            });
            drop(keep);
        })
        .detach();
    }

    fn preview_done(
        &mut self,
        result: Result<SimpleImportPreview, AppError>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(preview) => {
                self.show_problems(&preview, cx);
                self.preview = Some(preview);
            }
            // 文件读不出来（不是 Excel、第一行缺表头……）：原因写在画面里，换一个文件再试
            Err(error) => {
                self.preview = None;
                self.problem = Some(format!("文件读不出来：{error}"));
            }
        }
        cx.notify();
    }

    /// 把预览里有问题的行摆进表里：Excel 行号、说明（红字）。
    fn show_problems(&self, preview: &SimpleImportPreview, cx: &mut Context<Self>) {
        let rows: Vec<Vec<GridCell>> = preview
            .problems
            .iter()
            .map(|(row_no, text)| vec![GridCell::number(row_no), GridCell::Problem(text.clone())])
            .collect();
        grid::show_rows(&self.table, rows, cx);
    }

    fn on_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
        if let TableEvent::ColumnWidthsChanged(widths) = event {
            table_fit::after_column_resize(&self.table, widths, cx);
        }
    }

    // --- 写入 -------------------------------------------------------------------

    /// 写入正在进行（后台在写库）。
    fn is_writing(&self) -> bool {
        self.busy && self.preview.is_some()
    }

    /// 此刻画面里有没有问题表（渲染时的那一段判断：不在重新核对、文件里有问题的行）。
    /// 有表格时对话框的内容区要定高，表格才拿得到高度。
    fn shows_table(&self) -> bool {
        !self.busy
            && self
                .preview
                .as_ref()
                .is_some_and(|preview| !preview.problems.is_empty())
    }

    /// 停在预览、文件里没有问题的行：这才写得进去（服务层写入前还会再校验一遍）。
    pub fn can_confirm(&self) -> bool {
        !self.busy
            && self.result.is_none()
            && self
                .preview
                .as_ref()
                .is_some_and(|preview| !preview.has_errors)
    }

    /// "确认导入"：交给服务层，它先自动备份再写，任何一行出问题整批撤销。
    /// 预览本身就是确认——将新增、修改几条和"先自动备份"都在画面里写着，这里不再弹第二个确认框。
    pub fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_confirm() {
            return;
        }
        let service = Arc::clone(&self.service);
        let path = self.path.clone();
        self.busy = true;
        self.problem = None;
        cx.notify();
        // 写完之前预览不能被释放：做完要碰数据变更登记处、把结果告诉使用者
        let keep = cx.entity();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.apply_deduction_import(&path) })
                .await;
            let _ = this.update_in(cx, |preview, window, cx| {
                preview.apply_done(result, window, cx)
            });
            drop(keep);
        })
        .detach();
    }

    fn apply_done(
        &mut self,
        result: Result<SimpleImportResult, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(result) => {
                // 通知里写导入了多少条，不写金额（同一期日志的规矩）
                let text = import_done(&result);
                let written = writes_anything(result.inserted, result.updated);
                self.result = Some(result);
                // 扣除记录写进去了：碰一下登记处，个税资料页面和别的页面重新取数
                self.hub.update(cx, |hub, cx| hub.touch(cx));
                window.close_dialog(cx);
                support::success(text, window, cx);
                // 做完了也留一句已封账月份的提醒：对话框一关，预览里那一句就看不见了
                if written {
                    support::warn(IMPORT_CLOSED_MONTH_NOTE, window, cx);
                }
            }
            // 写入在一个事务里做，任何一行失败整个撤销，不会只写进去一半。多半是文件在预览之后又改过：
            // 重新核对一遍，这一回的问题行摆出来，原因写在这一步的最上面
            Err(error) => {
                self.problem = Some(format!("导入没有完成，数据没有改动：{error}"));
                self.preview_file(window, cx);
            }
        }
        cx.notify();
    }

    /// 取消、关闭：什么都不写。写入进行中不关。
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_writing() {
            return;
        }
        window.close_dialog(cx);
    }

    // --- 界面测试读状态 ---------------------------------------------------------

    /// 正在后台读文件核对或写入。
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// 选定的文件不带路径的文件名；没选时是空串。
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// 这个文件核对的结果；还在核对、读不出来时是 `None`。
    pub fn preview(&self) -> Option<&SimpleImportPreview> {
        self.preview.as_ref()
    }

    /// 写入的结果；没做完时是 `None`。
    pub fn result(&self) -> Option<&SimpleImportResult> {
        self.result.as_ref()
    }

    /// 此刻的问题说明。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 预览的汇总行：先写文件名和工作表名，再写四种计数。还没核对出来时是空串。
    pub fn summary_text(&self) -> String {
        self.preview
            .as_ref()
            .map(import_summary)
            .unwrap_or_default()
    }

    /// 关于已封账月份的提醒（[`IMPORT_CLOSED_MONTH_NOTE`]）：这次有东西要写才有；全跳过、还没核对出来时是 `None`。
    /// 只提醒、不拦——"确认导入"照常能点（总纲 5.2）。
    pub fn closed_month_note(&self) -> Option<&'static str> {
        let preview = self.preview.as_ref()?;
        writes_anything(preview.to_insert, preview.to_update).then_some(IMPORT_CLOSED_MONTH_NOTE)
    }

    /// 问题表。
    pub fn table(&self) -> &Entity<TableState<grid::GridTable>> {
        &self.table
    }

    // --- 画面 -------------------------------------------------------------------

    /// 这一步在后台做事时的那一行：进度圈加一句说明。
    fn render_busy(&self, cx: &App) -> Option<AnyElement> {
        if !self.busy {
            return None;
        }
        let text = if self.is_writing() {
            "正在写入，请稍候…"
        } else {
            "正在读取文件并核对，请稍候…"
        };
        Some(
            div()
                .id("tax-import-busy")
                .test_support()
                .flex_shrink_0()
                .h_flex()
                .items_center()
                .gap_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(Spinner::new().small())
                .child(text.to_string())
                .into_any_element(),
        )
    }
}

impl Render for ImportPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let muted = cx.theme().muted_foreground;
        let mut body = div()
            .id("tax-import-dialog")
            .test_support()
            .size_full()
            .v_flex()
            .gap_2()
            .p_4()
            .children(self.render_busy(cx))
            .children(problem_line_block(
                "tax-import-problem",
                self.problem.as_deref(),
                cx,
            ));
        if let Some(preview) = &self.preview {
            let problems = preview.problems.len();
            // "有问题"那一段有问题时是红的，没有问题时和前面的字一个颜色
            let problem_color = if problems > 0 {
                cx.theme().danger
            } else {
                cx.theme().foreground
            };
            body = body
                .child(
                    div()
                        .id("tax-import-summary")
                        .test_support()
                        .flex_shrink_0()
                        .h_flex()
                        .flex_wrap()
                        .text_sm()
                        .aria_label(import_summary(preview))
                        .child(div().min_w_0().text_color(muted).child(format!(
                            "文件 {} · 工作表「{}」：",
                            preview.file_name, preview.sheet
                        )))
                        .child(div().min_w_0().child(import_counts(preview)))
                        .child(
                            div()
                                .min_w_0()
                                .text_color(problem_color)
                                .child(format!(" · 有问题 {problems} 条")),
                        ),
                )
                .children(problem_line_block(
                    "tax-import-error-note",
                    preview.has_errors.then_some(IMPORT_ERROR_NOTE),
                    cx,
                ));
        }
        // 重新核对的时候表格先收起，上面那一行"正在读取文件并核对…"说明在做什么
        let content: Option<AnyElement> = if self.busy {
            None
        } else if let Some(preview) = &self.preview {
            if preview.problems.is_empty() {
                Some(
                    div()
                        .id("tax-import-clean")
                        .test_support()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(muted)
                        .child(IMPORT_NO_PROBLEMS)
                        .into_any_element(),
                )
            } else {
                // 表格拿剩下的高度。外面是两层登记过编号、都铺满的容器：外层 `tax-import-table` 占剩下的高度，
                // 内层 `tax-import-problems` 是问题表本身的名字。`table_fit::host` 自己的容器只有编号、没有登记，
                // 测试找不到它，所以要有这两层；除此之外不再套容器，表格才有高度
                Some(
                    div()
                        .id("tax-import-table")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("tax-import-problems")
                                .test_support()
                                .size_full()
                                .child(grid::host(&self.table, &me)),
                        )
                        .into_any_element(),
                )
            }
        } else {
            None
        };
        // 写入之前先自动备份、记日志；有东西要写时再提醒一句已封账月份的事（橙色 = 提醒，不拦）
        let closed_note = self.closed_month_note();
        body.children(content)
            .child(
                div()
                    .id("tax-import-backup-note")
                    .test_support()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(muted)
                    .child(IMPORT_BACKUP_NOTE),
            )
            .children(hint_line_block("tax-import-closed-note", closed_note, cx))
    }
}

// ---------------------------------------------------------------------------
// 期初累计数小向导（对话框 `tax-opening-wizard`，界面分册 2.3.2）
// ---------------------------------------------------------------------------

/// 向导的三步，下标就是步骤条里的序号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 选年度：纳税年度、截至哪个税款所属期。
    Pick,
    /// 核对：左边人员表、右边选中那个人的表单。
    Verify,
    /// 保存：写明将保存几人；保存后有提醒就停在这一步逐条列。
    Save,
}

impl Step {
    /// 步骤条里的序号。
    fn index(self) -> usize {
        self as usize
    }

    /// 步骤条里被点的那一项是哪一步；越界当作最后一步。
    fn from_index(index: usize) -> Self {
        match index {
            0 => Step::Pick,
            1 => Step::Verify,
            _ => Step::Save,
        }
    }
}

/// 第一步"纳税年度"一栏的字段名。
pub const FIELD_YEAR: &str = "tax_year";
/// 第一步"截至哪个税款所属期"一栏的字段名。
pub const FIELD_AS_OF: &str = "as_of_month";
/// 右边表单"累计收入"一栏的字段名。
pub const FIELD_INCOME: &str = "cumulative_income";
/// 右边表单"累计专项扣除"一栏的字段名。
pub const FIELD_SPECIAL: &str = "cumulative_special_deduction";
/// 右边表单"累计专项附加扣除和其他扣除"一栏的字段名。
pub const FIELD_EXTRA: &str = "cumulative_extra_deduction";
/// 右边表单"累计已预扣预缴税额"一栏的字段名。
pub const FIELD_TAX: &str = "cumulative_tax";
/// 右边表单"任职受雇月份数"一栏的字段名。
pub const FIELD_MONTHS: &str = "months_employed";

/// 第一步两个字段在出错说明里的叫法。
const YEAR_LABEL: &str = "纳税年度";
const AS_OF_LABEL: &str = "截至的税款所属期";
/// 右边表单五个字段在出错说明里的叫法。
const INCOME_LABEL: &str = "累计收入";
const SPECIAL_LABEL: &str = "累计专项扣除";
const EXTRA_LABEL: &str = "累计专项附加扣除和其他扣除";
const TAX_LABEL: &str = "累计已预扣预缴税额";
const MONTHS_LABEL: &str = "任职受雇月份数";

/// 纳税年度的默认值：今天所在的年份。期初累计数只在启用时用一次，多半就是今年。
pub fn default_year() -> i16 {
    hr_domain::clock::today().year()
}

/// 截至哪个税款所属期的默认值：今天的上一期（"本年度截至上一期"的累计数）。今天是 1 月时上一期在上一年度，
/// 而截至月份必须和纳税年度同一年（领域层 `check_opening` 的规矩），那就取这一年的 1 月。
///
/// 界面分册写的是"默认上一年度的 12 月"；那一个月不在今年的纳税年度里，照它填保存时会被拒，所以这里取上一期。
pub fn default_as_of() -> TaxPeriod {
    as_of_for(today_period())
}

/// 某一天默认截至哪一期：那一天的上一期；上一期不在那一年时取那年的 1 月。
/// 把日期作为参数，1 月那条分支才能不靠真实时钟去测。
fn as_of_for(today: TaxPeriod) -> TaxPeriod {
    let year = today.tax_year();
    match today.previous() {
        Some(previous) if previous.tax_year() == year => previous,
        _ => TaxPeriod::new(year, 1).unwrap_or(today),
    }
}

/// 打开向导时"截至哪个税款所属期"的默认值：这一年库里已经录过、而且各条的截至期一致，就沿用库里的那一期；
/// 库里没有（或各条的截至期不一致）时才按今天算（[`as_of_for`]）；不是今天的年度取那一年的 12 月。
///
/// 不能每次打开都按今天重算：期初累计数是"截至那一期"的累计，录过之后下个月再打开改一个错数，按今天算的默认值
/// 会往后挪一期，带出来的却是按旧截至期存的数；这时改一个人保存，服务层按"人 + 年度"整行更新，他的截至期被悄悄改晚，
/// 而数还是旧口径的——算薪时期初数只覆盖到它截至的那一期，旧截至期到新截至期之间已封账月份的收入、已预扣税额和
/// 任职月份数就不再计入他的累计（`hr_app::pay::input` 取期初数的做法）。截至期不早于本期时那个人干脆算不了。
pub fn default_as_of_for(stored: &[TaxOpening], year: i16, today: TaxPeriod) -> TaxPeriod {
    let mut as_ofs = stored.iter().map(|opening| opening.as_of_month);
    let consistent = as_ofs
        .next()
        .filter(|first| as_ofs.all(|other| other == *first));
    consistent.unwrap_or_else(|| {
        if today.tax_year() == year {
            as_of_for(today)
        } else {
            TaxPeriod::new(year, 12).unwrap_or(as_of_for(today))
        }
    })
}

/// 库里已经存着一个人的期初累计数时，右边表单四个金额里还空着的那些栏（字段名、原因）。
///
/// 截至期换了之后旧数不带出来（见 [`OpeningWizard::blank_texts`]），空着的金额框不是"这一项是 0"，而是"还没按新的截至期填"。
/// 不拦的话，只填了一项的人会带着三个 0 覆盖库里那一条，截至期也被改晚。所以库里已经有他那一条时，四个金额都得填上。
fn blank_amounts(texts: &OpeningTexts) -> FieldProblems {
    let mut missing = FieldProblems::new();
    for (text, field, label) in [
        (&texts.income, FIELD_INCOME, INCOME_LABEL),
        (&texts.special, FIELD_SPECIAL, SPECIAL_LABEL),
        (&texts.extra, FIELD_EXTRA, EXTRA_LABEL),
        (&texts.tax, FIELD_TAX, TAX_LABEL),
    ] {
        if text.trim().is_empty() {
            missing.push((
                field,
                format!("{label}要填：库里已经存着他的期初累计数，按这次的数保存时四个金额都得填（是 0 的填 0）"),
            ));
        }
    }
    missing
}

/// 右边表单五个输入框里的文字（一个人的）。空着表示还没填。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpeningTexts {
    pub income: String,
    pub special: String,
    pub extra: String,
    pub tax: String,
    pub months: String,
}

/// 库里存的一条期初累计数摆到输入框里的样子。
fn texts_of(opening: &TaxOpening) -> OpeningTexts {
    OpeningTexts {
        income: plain_cents(opening.cumulative_income_cents),
        special: plain_cents(opening.cumulative_special_deduction_cents),
        extra: plain_cents(opening.cumulative_extra_deduction_cents),
        tax: plain_cents(opening.cumulative_tax_cents),
        months: opening.months_employed.to_string(),
    }
}

/// 一栏金额的文字换成"分"：空着当 0（这一项没有累计）；不是金额时记一条问题、先当 0（记了问题就不会拿去保存）。
/// 认不出的文字用领域层的原话，和 `FormReader::cents` 一样。
fn cents_of(text: &str, field: &'static str, label: &str, errors: &mut FieldProblems) -> i64 {
    let text = text.trim();
    if text.is_empty() {
        return 0;
    }
    match hr_domain::money::parse_cents(text) {
        Ok(cents) => cents.unwrap_or(0),
        Err(error) => {
            errors.push((field, format!("{label}：{error}")));
            0
        }
    }
}

/// 纳税年度、截至期、五个数都齐了之后拼出来的一行（还没交给服务层）。年度以向导第一步填的为准，
/// 来源一律是手工录入（第 1 步没有文件导入）；编号沿用库里那一条的（有就改那一条，没有就新增）。
fn opening_of(
    employee: EmployeeId,
    year: i16,
    as_of: TaxPeriod,
    texts: &OpeningTexts,
) -> Result<TaxOpening, FieldProblems> {
    let mut errors = FieldProblems::new();
    let income = cents_of(&texts.income, FIELD_INCOME, INCOME_LABEL, &mut errors);
    let special = cents_of(&texts.special, FIELD_SPECIAL, SPECIAL_LABEL, &mut errors);
    let extra = cents_of(&texts.extra, FIELD_EXTRA, EXTRA_LABEL, &mut errors);
    let tax = cents_of(&texts.tax, FIELD_TAX, TAX_LABEL, &mut errors);
    let months_text = texts.months.trim();
    let months_employed = if months_text.is_empty() {
        errors.push((FIELD_MONTHS, format!("请填写{MONTHS_LABEL}")));
        0
    } else {
        match months_text.parse::<u32>() {
            Ok(months) => months,
            // 负数、带小数点的都走这里：月份数只能是 0 或正整数
            Err(_) => {
                errors.push((FIELD_MONTHS, format!("{MONTHS_LABEL}要填 0 或正整数")));
                0
            }
        }
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(TaxOpening {
        id: TaxOpeningId(0),
        employee_id: employee,
        tax_year: year,
        as_of_month: as_of,
        cumulative_income_cents: income,
        cumulative_special_deduction_cents: special,
        cumulative_extra_deduction_cents: extra,
        cumulative_tax_cents: tax,
        months_employed,
        source: String::new(),
        note: String::new(),
    })
}

/// 向导底部的一个按钮：点了回到向导的 `action` 上。
fn wizard_button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    enabled: bool,
    loading: bool,
    wizard: &Entity<OpeningWizard>,
    action: fn(&mut OpeningWizard, &mut Window, &mut Context<OpeningWizard>),
) -> AnyElement {
    let wizard = wizard.clone();
    let button = standard_button(id).label(label);
    let button = if primary { button.primary() } else { button };
    button
        .disabled(!enabled)
        .loading(loading)
        .on_click(move |_, window, cx| {
            wizard.update(cx, |wizard, cx| action(wizard, window, cx));
        })
        .into_any_element()
}

/// 对话框底部的一行按钮（界面分册 2.3.2）。保存进行中都是灰的；保存后有提醒时只剩"回去改""完成"。
fn wizard_footer(wizard: &Entity<OpeningWizard>, cx: &App) -> DialogFooter {
    let state = wizard.read(cx);
    let busy = state.busy();
    let showing_warnings = state.showing_warnings();
    let can_save = state.can_save();
    let step = state.step();
    let mut footer = DialogFooter::new();
    match step {
        Step::Pick => {
            footer.extend([
                wizard_button(
                    "opening-cancel",
                    "取消",
                    false,
                    true,
                    false,
                    wizard,
                    OpeningWizard::close,
                ),
                wizard_button(
                    "opening-next",
                    "下一步",
                    true,
                    !busy,
                    false,
                    wizard,
                    OpeningWizard::next,
                ),
            ]);
        }
        Step::Verify => {
            footer.extend([
                wizard_button(
                    "opening-cancel",
                    "取消",
                    false,
                    true,
                    false,
                    wizard,
                    OpeningWizard::close,
                ),
                wizard_button(
                    "opening-prev",
                    "上一步",
                    false,
                    !busy,
                    false,
                    wizard,
                    OpeningWizard::back,
                ),
                wizard_button(
                    "opening-next",
                    "下一步",
                    true,
                    !busy,
                    false,
                    wizard,
                    OpeningWizard::next,
                ),
            ]);
        }
        Step::Save if showing_warnings => {
            footer.extend([
                wizard_button(
                    "opening-fix",
                    "回去改",
                    false,
                    true,
                    false,
                    wizard,
                    OpeningWizard::fix,
                ),
                wizard_button(
                    "opening-done",
                    "完成",
                    true,
                    true,
                    false,
                    wizard,
                    OpeningWizard::done,
                ),
            ]);
        }
        Step::Save => {
            footer.extend([
                wizard_button(
                    "opening-cancel",
                    "取消",
                    false,
                    true,
                    false,
                    wizard,
                    OpeningWizard::close,
                ),
                wizard_button(
                    "opening-prev",
                    "上一步",
                    false,
                    !busy,
                    false,
                    wizard,
                    OpeningWizard::back,
                ),
                wizard_button(
                    "opening-confirm",
                    "保存",
                    true,
                    can_save,
                    busy,
                    wizard,
                    OpeningWizard::confirm,
                ),
            ]);
        }
    }
    footer
}

/// 把右边表单的五个数摆成左边人员表的行：工号、姓名、部门、任职受雇月份数、是否已录。
fn opening_grid_rows(
    drafts: &[TaxOpeningDraft],
    values: &BTreeMap<EmployeeId, TaxOpening>,
    texts: &HashMap<EmployeeId, OpeningTexts>,
    stored: &BTreeMap<EmployeeId, TaxOpening>,
) -> Vec<Vec<GridCell>> {
    drafts
        .iter()
        .map(|draft| {
            let employee = draft.employee;
            // 月份数：录好的那一行用录的数，否则是服务层估的默认值
            let months = values
                .get(&employee)
                .map_or(draft.months_employed_default, |row| row.months_employed);
            let recorded = if values.contains_key(&employee) {
                GridCell::Tag(grid::TagKind::Success, "已填".to_string())
            } else if texts.contains_key(&employee) {
                // 填了、但读不成一行（不是数……），还没点"保存并录下一人"改对：不算录过
                GridCell::Tag(grid::TagKind::Warning, "未保存".to_string())
            } else if stored.contains_key(&employee) {
                GridCell::Tag(grid::TagKind::Neutral, "已录".to_string())
            } else {
                GridCell::Empty
            };
            vec![
                GridCell::Mono(draft.employee_no.clone()),
                GridCell::text(draft.name.clone()),
                GridCell::text(draft.department.clone()),
                GridCell::number(months),
                recorded,
            ]
        })
        .collect()
}

/// 期初累计数小向导（一个对话框的内容）：选年度 → 核对 → 保存。
///
/// 默认值（每人一条、带估出来的任职受雇月份数）来自服务层的 `tax_opening_drafts`；每一行合不合法由领域层的
/// `check_opening` 在保存时判断（文字来自领域层），这里只查"是不是数"。保存后的提醒逐条带姓名显示、不拦。
pub struct OpeningWizard {
    /// 服务层句柄：取默认值、保存都经它。
    service: Arc<HrService>,
    /// 数据变更登记处：保存之后碰它一下，工资表页面和别的页面重新取数。
    hub: Entity<DataHub>,
    /// 现在停在哪一步。
    step: Step,
    /// 正在后台取默认值或保存：按钮先不许点。
    busy: bool,
    year: Entity<InputState>,
    as_of: Entity<MonthFieldState>,
    /// 第一步的就地问题。
    pick_errors: FieldProblems,
    /// 默认值是按哪一对（纳税年度、截至期）取的；进了核对那一步就有值。
    loaded_for: Option<(i16, TaxPeriod)>,
    /// 每个没作废的员工一条（服务层给的顺序）。
    drafts: Vec<TaxOpeningDraft>,
    /// 这一年库里已经有的期初累计数：录过的人带出那五个数。
    stored: BTreeMap<EmployeeId, TaxOpening>,
    /// 左边的人员表。
    table: Entity<TableState<GridTable>>,
    /// 选中的人在 `drafts` 里的下标。
    selected: Option<usize>,
    /// 每个人在右边表单里填过的文字（换人时留着，回来还在）。
    texts: HashMap<EmployeeId, OpeningTexts>,
    /// 读得成一行、将保存的那些人。
    values: BTreeMap<EmployeeId, TaxOpening>,
    /// 右边表单按字段的就地问题（点"保存并录下一人"时界面查出来的）。
    row_errors: FieldProblems,
    /// 保存被服务层拒绝时它给的话（逐条，涉及几个人就有几条），画在右边表单的最下面。
    row_problem: Vec<String>,
    /// 保存被拒时要描红的输入框（字段名）：被拒的那个人那几个明显不对的数。
    rejected: Vec<&'static str>,
    /// 最近一次保存的结果；有值就是保存过了。
    report: Option<TaxOpeningReport>,
    /// 不属于哪一步、哪一个人的问题（默认值取不出来、保存出了别的事）。
    problem: Option<String>,
    income: Entity<InputState>,
    special: Entity<InputState>,
    extra: Entity<InputState>,
    tax: Entity<InputState>,
    months: Entity<InputState>,
}

impl OpeningWizard {
    /// 打开向导，返回它的实体（打开它的页面留着这个句柄给界面测试读状态）。对话框归窗口管，关掉时这道层就撤了。
    ///
    /// 带表格的对话框自己拼，不用 `support::form_dialog`（它的内容区是限高滚动的，表格在里面拿不到高度）：
    /// 内容区另起编号 `tax-opening-body`、高度取"窗口高度 − 180px"，底部按钮的编号也都各起各的。
    /// 根节点的编号不能叫 `tax-opening`：那是个税资料页面上"期初累计数…"按钮的编号，向导叠在那一页上，同名就撞了。
    pub fn open(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let wizard = cx.new(|cx| Self::new(service, hub, window, cx));
        let body = wizard.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            // 内容区的高度：窗口高度减去标题、底部按钮和上下边距的约数。定高了，人员表才拿得到高度
            let height = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
            // 保存进行中对话框不许关（Esc、点遮罩、右上角的叉都收起）：做到一半把向导关了，做完之后没人把结果告诉使用者
            let saving = body.read(cx).is_saving();
            dialog
                .title("期初累计数")
                .w(WIDE_DIALOG_WIDTH)
                .keyboard(!saving)
                .overlay_closable(!saving)
                .close_button(!saving)
                .child(
                    div()
                        .id("tax-opening-body")
                        .test_support()
                        .h(height)
                        .child(body.clone()),
                )
                .footer(wizard_footer(&body, cx))
        });
        wizard
    }

    fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = grid::new_table(OPENING_COLUMNS.to_vec(), true, window, cx);
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, window, cx| {
            this.on_table_event(event, window, cx)
        })
        .detach();
        // 年度先按今年预填。截至期先看这一年库里录过的截至期（各条一致就沿用，见 `default_as_of_for`），没有才按今天算
        // （界面分册 2.3.2）。这一张表很小，和页面取数一样在这里直接读；读不出来就先按今天算，进核对那一步取默认值时
        // 还会读一次、那时报错，不会带着错的数据往下走
        let year = default_year();
        let stored = service.tax_openings(year).unwrap_or_default();
        let as_of_default = default_as_of_for(&stored, year, today_period());
        let year = cx.new(|cx| InputState::new(window, cx).default_value(year.to_string()));
        let as_of_input =
            cx.new(|cx| InputState::new(window, cx).default_value(as_of_default.display()));
        let as_of = cx.new(|_| MonthFieldState::wrap(as_of_input.clone()));
        let income = cx.new(|cx| InputState::new(window, cx).placeholder("0.00"));
        let special = cx.new(|cx| InputState::new(window, cx).placeholder("0.00"));
        let extra = cx.new(|cx| InputState::new(window, cx).placeholder("0.00"));
        let tax = cx.new(|cx| InputState::new(window, cx).placeholder("0.00"));
        let months = cx.new(|cx| InputState::new(window, cx).placeholder("例如 5"));

        // 第一步的两个框：内容一改就清上一次的就地提示
        for state in [&year, &as_of_input] {
            cx.subscribe_in(state, window, |this, _, event: &InputEvent, _, cx| {
                if content_changed(event) {
                    this.clear_pick_errors(cx);
                }
            })
            .detach();
        }
        // 从年历里选中一个月是程序填值，不发输入框的事件，但年月栏的实体会通知：盯着它把提示清掉
        cx.observe_in(&as_of, window, |this, _, _, cx| this.clear_pick_errors(cx))
            .detach();
        // 右边表单的五个框：某一栏一改，这一栏的就地提示和描红就清掉
        for (state, field) in [
            (&income, FIELD_INCOME),
            (&special, FIELD_SPECIAL),
            (&extra, FIELD_EXTRA),
            (&tax, FIELD_TAX),
            (&months, FIELD_MONTHS),
        ] {
            cx.subscribe_in(state, window, move |this, _, event: &InputEvent, _, cx| {
                if content_changed(event) {
                    this.row_field_changed(field, cx);
                }
            })
            .detach();
        }

        Self {
            service,
            hub: hub.clone(),
            step: Step::Pick,
            busy: false,
            year,
            as_of,
            pick_errors: Vec::new(),
            loaded_for: None,
            drafts: Vec::new(),
            stored: BTreeMap::new(),
            table,
            selected: None,
            texts: HashMap::new(),
            values: BTreeMap::new(),
            row_errors: Vec::new(),
            row_problem: Vec::new(),
            rejected: Vec::new(),
            report: None,
            problem: None,
            income,
            special,
            extra,
            tax,
            months,
        }
    }

    // --- 第一步：选年度 -----------------------------------------------------------

    /// 读第一步：纳税年度（四位数）、截至的税款所属期（年月）、两者同一年。有问题时逐项列出（字段名、原因）。
    fn read_pick(&self, cx: &App) -> Result<(i16, TaxPeriod), FieldProblems> {
        let mut reader = FormReader::new(cx);
        let year = reader.year(&self.year, FIELD_YEAR, YEAR_LABEL);
        let as_of = reader.month(self.as_of.read(cx).input(), FIELD_AS_OF, AS_OF_LABEL);
        let recorded = |field: &'static str| {
            reader
                .errors
                .iter()
                .find(|(found, _)| *found == field)
                .cloned()
        };
        let mut errors = FieldProblems::new();
        match recorded(FIELD_YEAR) {
            Some(problem) => errors.push(problem),
            None if year.is_none() => errors.push((FIELD_YEAR, format!("请填写{YEAR_LABEL}"))),
            None => {}
        }
        match recorded(FIELD_AS_OF) {
            Some(problem) => errors.push(problem),
            None if as_of.is_none() => errors.push((FIELD_AS_OF, format!("请填写{AS_OF_LABEL}"))),
            // 截至月份必须和纳税年度同一年（领域层保存时的规矩）：在第一步就说清，免得整批被拒
            None if year.is_some_and(|year| {
                as_of.is_some_and(|as_of| i32::from(as_of.year) != i32::from(year))
            }) =>
            {
                errors.push((FIELD_AS_OF, format!("{AS_OF_LABEL}要和{YEAR_LABEL}同一年")));
            }
            None => {}
        }
        match (year, as_of) {
            (Some(year), Some(as_of)) if errors.is_empty() => Ok((year, TaxPeriod(as_of))),
            _ => Err(errors),
        }
    }

    fn clear_pick_errors(&mut self, cx: &mut Context<Self>) {
        if !self.pick_errors.is_empty() {
            self.pick_errors.clear();
            cx.notify();
        } else {
            // 年历开合也会通知：提示没什么可清的，但年历的样子变了，照样重画
            cx.notify();
        }
    }

    /// 把光标送到第一个出错的输入框上（第一步的两个框）。
    fn focus_pick_problem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&(field, _)) = self.pick_errors.first() else {
            return;
        };
        let state: Entity<InputState> = if field == FIELD_YEAR {
            self.year.clone()
        } else {
            self.as_of.read(cx).input().clone()
        };
        state.update(cx, |input, cx| input.focus(window, cx));
    }

    // --- 前后翻步 ---------------------------------------------------------------

    /// "下一步"：第一步填错就留在原地（就地提示）；年度或截至期换了就重新取默认值、清掉录过的；核对那一步有人填了却读不成
    /// （不是数、库里已有他而金额没填全……）也留在原地、选中那个人并就地提示；最后一步是"保存"。
    pub fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        match self.step {
            Step::Pick => {
                let (year, as_of) = match self.read_pick(cx) {
                    Ok(found) => found,
                    Err(errors) => {
                        self.pick_errors = errors;
                        self.focus_pick_problem(window, cx);
                        cx.notify();
                        return;
                    }
                };
                self.pick_errors.clear();
                self.problem = None;
                if self.loaded_for != Some((year, as_of)) {
                    // 年度、截至期换了：录过的不算数，按新的一对重新取默认值
                    self.reset_entries();
                    self.load_drafts(year, as_of, window, cx);
                }
                self.step = Step::Verify;
            }
            Step::Verify => {
                // 离开核对那一步之前，把右边表单里填的字记下并读一遍：当前这一行读不成就停在这个人上、就地提示
                if let Err(errors) = self.stash_texts(cx) {
                    self.show_row_errors(errors, window, cx);
                    return;
                }
                // 换人时读不成的那些行，字还留着：停在排在最前的那个人上，改对了才走得下去。
                // 不查的话，这个人被悄悄从保存清单里拿掉，使用者到了保存那一步也看不到任何提示
                if let Some(ix) = self.first_unparsed_index() {
                    self.select_row(ix, window, cx);
                    if let Err(errors) = self.stash_texts(cx) {
                        self.show_row_errors(errors, window, cx);
                    }
                    return;
                }
                self.row_errors.clear();
                self.row_problem.clear();
                self.rejected.clear();
                // 上一次保存的结果不再算数：这一步重新显示"将保存几人"
                self.report = None;
                self.problem = None;
                self.step = Step::Save;
            }
            Step::Save => self.confirm(window, cx),
        }
        cx.notify();
    }

    /// "上一步"：前面的选择可能要改。
    pub fn back(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.step {
            Step::Verify => Step::Pick,
            Step::Save => Step::Verify,
            Step::Pick => return,
        };
        self.jump_to(target, cx);
    }

    /// 点步骤条回到前面已经走过的步骤；后面的步骤只能按顺序走。后台做事时不回去。
    pub fn jump_to(&mut self, step: Step, cx: &mut Context<Self>) {
        if self.busy || step.index() >= self.step.index() {
            return;
        }
        self.step = step;
        self.problem = None;
        cx.notify();
    }

    /// 清掉录过的和填过的（年度、截至期换了的时候）。
    fn reset_entries(&mut self) {
        self.drafts.clear();
        self.stored.clear();
        self.selected = None;
        self.texts.clear();
        self.values.clear();
        self.row_errors.clear();
        self.row_problem.clear();
        self.rejected.clear();
        self.report = None;
    }

    // --- 第二步：核对 -----------------------------------------------------------

    /// 在后台取默认值（`tax_opening_drafts`）和这一年库里已有的期初累计数（录过的人带出那五个数）。
    fn load_drafts(
        &mut self,
        year: i16,
        as_of: TaxPeriod,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let service = Arc::clone(&self.service);
        self.busy = true;
        self.drafts.clear();
        self.selected = None;
        self.refresh_table(cx);
        cx.notify();
        // 后台的事做完之前向导不能被释放：做完之后要有人来摆结果
        let keep = cx.entity();
        cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let drafts = service.tax_opening_drafts(year, as_of)?;
                    let stored = service.tax_openings(year)?;
                    Ok::<_, AppError>((drafts, stored))
                })
                .await;
            let _ = this.update_in(cx, |wizard, window, cx| {
                wizard.load_done(year, as_of, found, window, cx)
            });
            drop(keep);
        })
        .detach();
    }

    fn load_done(
        &mut self,
        year: i16,
        as_of: TaxPeriod,
        found: Result<(Vec<TaxOpeningDraft>, Vec<TaxOpening>), AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match found {
            Ok((drafts, stored)) => {
                self.stored = stored
                    .into_iter()
                    .map(|opening| (opening.employee_id, opening))
                    .collect();
                self.drafts = drafts;
                self.loaded_for = Some((year, as_of));
                self.refresh_table(cx);
                // 停在第一个还没录的人上（都录过了就是第一个人）
                let first = self
                    .drafts
                    .iter()
                    .position(|draft| !self.stored.contains_key(&draft.employee))
                    .or(if self.drafts.is_empty() {
                        None
                    } else {
                        Some(0)
                    });
                self.selected = first;
                if let Some(ix) = first {
                    let employee = self.drafts[ix].employee;
                    self.write_inputs(&self.starting_texts(employee), window, cx);
                }
            }
            Err(error) => {
                self.problem = Some(format!("默认值取不出来：{error}"));
            }
        }
        cx.notify();
    }

    /// 选中一个人时摆到右边表单里的文字：这个向导里填过的照留，否则是 [`Self::blank_texts`]。
    fn starting_texts(&self, employee: EmployeeId) -> OpeningTexts {
        self.texts
            .get(&employee)
            .cloned()
            .unwrap_or_else(|| self.blank_texts(employee))
    }

    /// 一个人还没填过时摆在右边表单里的文字（"一个字没动"就是和它一样）：
    /// - 库里录过、而且截至期和这次相同的，带出那五个数（口径一致，改一个数保存不会动截至期）；
    /// - 库里录过、但截至期和这次不同的，不带出：旧数是"截至另一期"的累计，带出来一保存，截至期被改晚而数还是旧口径的
    ///   （见 [`default_as_of_for`]）。只有月份数的默认值，要按这次的截至期重新填全（[`Self::parse_row`]），
    ///   提醒见 [`Self::stored_note`]；
    /// - 都没有的，只有月份数的默认值。
    fn blank_texts(&self, employee: EmployeeId) -> OpeningTexts {
        if let Some(opening) = self.stored.get(&employee)
            && self
                .loaded_for
                .is_some_and(|(_, as_of)| as_of == opening.as_of_month)
        {
            return texts_of(opening);
        }
        OpeningTexts {
            months: self
                .drafts
                .iter()
                .find(|draft| draft.employee == employee)
                .map_or_else(String::new, |draft| {
                    draft.months_employed_default.to_string()
                }),
            ..OpeningTexts::default()
        }
    }

    /// 选中的那个人库里那条的截至期和这次的不同时的话（橙色提醒，画在右边表单的最上面）。
    /// 旧数没有带出来，这里把它们写出来给人对照；库里的数不会被改动，除非他按这次的截至期重新填全。
    pub fn stored_note(&self) -> Option<String> {
        let employee = self.selected_employee()?;
        let opening = self.stored.get(&employee)?;
        let as_of = self.loaded_for?.1;
        (opening.as_of_month != as_of).then(|| {
            format!(
                "库里存的是截至 {} 的累计数（累计收入 {}、累计专项扣除 {}、累计专项附加扣除和其他扣除 {}、累计已预扣税额 {} 元，任职受雇 {} 个月），和这次的截至期 {} 不同，没有带出来。要改他的期初累计数，请按截至 {} 的累计重新填：四个金额都填上，是 0 的也填 0。不填的话这次不动他库里的数。",
                opening.as_of_month.display(),
                format_cents(opening.cumulative_income_cents),
                format_cents(opening.cumulative_special_deduction_cents),
                format_cents(opening.cumulative_extra_deduction_cents),
                format_cents(opening.cumulative_tax_cents),
                opening.months_employed,
                as_of.display(),
                as_of.display(),
            )
        })
    }

    /// 右边表单此刻的文字。
    fn read_inputs(&self, cx: &App) -> OpeningTexts {
        OpeningTexts {
            income: text_of(&self.income, cx),
            special: text_of(&self.special, cx),
            extra: text_of(&self.extra, cx),
            tax: text_of(&self.tax, cx),
            months: text_of(&self.months, cx),
        }
    }

    /// 把一个人的文字写进右边表单（程序填值，不发输入框的事件）。
    fn write_inputs(&mut self, texts: &OpeningTexts, window: &mut Window, cx: &mut Context<Self>) {
        for (state, value) in [
            (&self.income, &texts.income),
            (&self.special, &texts.special),
            (&self.extra, &texts.extra),
            (&self.tax, &texts.tax),
            (&self.months, &texts.months),
        ] {
            state.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
        }
    }

    /// 把右边表单里的字记到选中的人名下，顺手读成一行：读得成就记进将保存的清单（换人不丢录好的数），读不成就从清单里
    /// 拿掉、把读不成的那些栏交回去（字留着，回来还在）。
    ///
    /// 一个字没动的（和一开始摆进去的一样）、改了又清空的，都当没填过：那个人的默认值不该被当成录过的数保存进去
    /// （"保存并录下一人"跳到下一个人时，那个人的默认月份数就摆在表单里，人接着点"下一步"是常有的事）。
    fn stash_texts(&mut self, cx: &mut Context<Self>) -> Result<(), FieldProblems> {
        let Some(employee) = self.selected_employee() else {
            return Ok(());
        };
        let texts = self.read_inputs(cx);
        let parsed = if self.loaded_for.is_none() || texts == self.blank_texts(employee) {
            Ok(None)
        } else {
            self.parse_row(employee, &texts).map(Some)
        };
        match parsed {
            Ok(Some(row)) => {
                self.texts.insert(employee, texts);
                self.values.insert(employee, row);
                self.refresh_table(cx);
                Ok(())
            }
            Ok(None) => {
                // 当没填过：之前记下的一并撤掉（左表不再显示"未保存"，也不会拦住"下一步"）
                let changed = self.texts.remove(&employee).is_some()
                    || self.values.remove(&employee).is_some();
                if changed {
                    self.refresh_table(cx);
                }
                Ok(())
            }
            Err(errors) => {
                self.texts.insert(employee, texts);
                self.values.remove(&employee);
                self.refresh_table(cx);
                Err(errors)
            }
        }
    }

    /// 把一个人在右边表单里的文字读成将保存的一行：先看是不是数；库里已经存着他那一条时，四个金额还得都填上
    /// （[`blank_amounts`]）。编号沿用库里那一条的（有就改那一条，没有就新增）。
    fn parse_row(
        &self,
        employee: EmployeeId,
        texts: &OpeningTexts,
    ) -> Result<TaxOpening, FieldProblems> {
        let Some((year, as_of)) = self.loaded_for else {
            return Err(FieldProblems::new());
        };
        let mut row = opening_of(employee, year, as_of, texts)?;
        let missing = blank_amounts(texts);
        if self.stored.contains_key(&employee) && !missing.is_empty() {
            return Err(missing);
        }
        if let Some(stored) = self.stored.get(&employee) {
            row.id = stored.id;
        }
        Ok(row)
    }

    /// 填了字、却读不成一行的那些人里排在最前的那一个（在 `drafts` 里的下标）。
    fn first_unparsed_index(&self) -> Option<usize> {
        self.drafts.iter().position(|draft| {
            self.texts.contains_key(&draft.employee) && !self.values.contains_key(&draft.employee)
        })
    }

    /// 右边表单读不成的那些栏写到对应字段下面（红字），光标送到第一个出错的输入框。
    fn show_row_errors(
        &mut self,
        errors: FieldProblems,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_errors = errors;
        self.row_problem.clear();
        self.rejected.clear();
        self.focus_row_problem(window, cx);
        cx.notify();
    }

    /// 选中的人；一个默认值都没有时是 `None`。
    fn selected_employee(&self) -> Option<EmployeeId> {
        self.selected
            .and_then(|ix| self.drafts.get(ix))
            .map(|draft| draft.employee)
    }

    /// 选中第 `ix` 行：先把当前这个人的字记下，再把他的字摆到右边表单里。
    fn select_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.drafts.len() || self.selected == Some(ix) {
            return;
        }
        // 换人不拦读不成的行：字留着、左表标"未保存"，到点"下一步"时才拦（见 [`Self::next`]）
        let _unread = self.stash_texts(cx);
        self.selected = Some(ix);
        let employee = self.drafts[ix].employee;
        let texts = self.starting_texts(employee);
        self.write_inputs(&texts, window, cx);
        self.row_errors.clear();
        self.row_problem.clear();
        self.rejected.clear();
        self.sync_table_selection(cx);
        cx.notify();
    }

    /// 按员工编号选中一个人（服务层拒绝时报的是工号）；没有这个人时什么都不动。
    fn select_by_employee_no(
        &mut self,
        employee_no: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self
            .drafts
            .iter()
            .position(|draft| draft.employee_no == employee_no)
        {
            self.select_row(ix, window, cx);
        }
    }

    /// 让表格里的选中行和向导记着的那一个人一致。
    fn sync_table_selection(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected;
        self.table.update(cx, |table, cx| match selected {
            Some(ix) => table.set_selected_row(ix, cx),
            None => table.clear_selection(cx),
        });
    }

    /// 按现在的默认值、录过的数重画左边的人员表。
    fn refresh_table(&self, cx: &mut Context<Self>) {
        grid::show_rows(
            &self.table,
            opening_grid_rows(&self.drafts, &self.values, &self.texts, &self.stored),
            cx,
        );
    }

    fn on_table_event(&mut self, event: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // 点一行：右边换成这个人的表单
            TableEvent::SelectRow(row_ix) => self.select_row(*row_ix, window, cx),
            // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(&self.table, widths, cx);
            }
            _ => {}
        }
    }

    /// 右边表单某一栏改了：这一栏的就地提示、描红清掉。
    fn row_field_changed(&mut self, field: &'static str, cx: &mut Context<Self>) {
        let before = self.row_errors.len() + self.rejected.len();
        self.row_errors.retain(|(found, _)| *found != field);
        self.rejected.retain(|found| *found != field);
        if before != self.row_errors.len() + self.rejected.len() {
            cx.notify();
        }
    }

    /// "保存并录下一人"：右边表单读成一行就记下（只在向导里，不写库），接着跳到下一个还没录的人；
    /// 读不成（不是数、月份数不是整数、库里已有他而金额没填全……）就地提示、停在这个人上。
    /// 一个字没动的只换到下一个人、不记（见 [`Self::stash_texts`]）。
    pub fn save_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.step != Step::Verify {
            return;
        }
        if self.selected_employee().is_none() || self.loaded_for.is_none() {
            return;
        }
        if let Err(errors) = self.stash_texts(cx) {
            self.show_row_errors(errors, window, cx);
            return;
        }
        self.row_errors.clear();
        self.row_problem.clear();
        self.rejected.clear();
        // 从当前往后找（转一圈）第一个还没录的人；都录过了就留在原地
        let count = self.drafts.len();
        let current = self.selected.unwrap_or(0);
        let next = (1..count).map(|step| (current + step) % count).find(|ix| {
            self.drafts
                .get(*ix)
                .is_some_and(|draft| !self.values.contains_key(&draft.employee))
        });
        if let Some(next) = next {
            self.select_row(next, window, cx);
        }
        cx.notify();
    }

    /// 把光标送到右边表单第一个出错的输入框上。
    fn focus_row_problem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&(field, _)) = self.row_errors.first() else {
            return;
        };
        self.focus_row_field(field, window, cx);
    }

    /// 右边表单某一栏的输入框。
    fn row_input(&self, field: &'static str, _cx: &App) -> Entity<InputState> {
        match field {
            FIELD_INCOME => self.income.clone(),
            FIELD_SPECIAL => self.special.clone(),
            FIELD_EXTRA => self.extra.clone(),
            FIELD_TAX => self.tax.clone(),
            _ => self.months.clone(),
        }
    }

    fn focus_row_field(
        &mut self,
        field: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.row_input(field, cx);
        state.update(cx, |input, cx| input.focus(window, cx));
    }

    // --- 第三步：保存 -----------------------------------------------------------

    /// 保存正在进行（后台在写库）。
    fn is_saving(&self) -> bool {
        self.busy && self.step == Step::Save
    }

    /// 停在保存那一步、至少录了一个人、后台没在做事：这才保存得进去。
    pub fn can_save(&self) -> bool {
        !self.busy && self.step == Step::Save && !self.values.is_empty()
    }

    /// 此刻是不是"保存后有提醒"的样子：停在这一步、上次保存带着提醒。
    pub fn showing_warnings(&self) -> bool {
        self.step == Step::Save
            && self
                .report
                .as_ref()
                .is_some_and(|report| !report.warnings.is_empty())
    }

    /// 保存那一步的第一句：将保存哪一年、截至哪一期的期初累计数，共几人；清单里没有的人不动。不写金额。
    /// 还有没录的人时写明几个：使用者在这一步看得出谁不在清单里（填了却读不成的进不了这一步，见 [`Self::next`]）。
    pub fn confirm_text(&self) -> String {
        let (year, as_of) = self.loaded_for.unwrap_or((default_year(), default_as_of()));
        let entered = self.values.len();
        let unentered = self.unentered_count();
        if unentered == 0 {
            format!(
                "将保存 {year} 年截至 {} 的期初累计数：共 {entered} 人，清单里没有的人不动。",
                as_of.display()
            )
        } else {
            format!(
                "将保存 {year} 年截至 {} 的期初累计数：共 {entered} 人；还有 {unentered} 人没录，清单里没有的人不动。",
                as_of.display()
            )
        }
    }

    /// 没录的人数：既不在将保存的清单里、库里也没有他的期初累计数（库里有、这次没改的人不算"没录"）。
    pub fn unentered_count(&self) -> usize {
        self.drafts
            .iter()
            .filter(|draft| {
                !self.values.contains_key(&draft.employee)
                    && !self.stored.contains_key(&draft.employee)
            })
            .count()
    }

    /// "保存"：交给服务层，一次保存一年；清单里没有的人不动。保存那一步本身就是确认（写明了几人），不再弹确认框。
    pub fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_save() {
            return;
        }
        let Some(year) = self.loaded_for.map(|(year, _)| year) else {
            return;
        };
        let service = Arc::clone(&self.service);
        let rows: Vec<TaxOpening> = self.values.values().cloned().collect();
        self.busy = true;
        self.problem = None;
        cx.notify();
        // 保存完之前向导不能被释放：做完要碰数据变更登记处、把结果告诉使用者
        let keep = cx.entity();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.save_tax_openings(year, rows) })
                .await;
            let _ = this.update_in(cx, |wizard, window, cx| {
                wizard.save_done(result, window, cx)
            });
            drop(keep);
        })
        .detach();
    }

    fn save_done(
        &mut self,
        result: Result<TaxOpeningReport, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(report) => {
                let written = report.written;
                let warned = !report.warnings.is_empty();
                let Some(year) = self.loaded_for.map(|(year, _)| year) else {
                    return;
                };
                self.report = Some(report);
                // 期初累计数写进去了：碰一下登记处，工资表页面和别的页面重新取数
                self.hub.update(cx, |hub, cx| hub.touch(cx));
                // 有提醒：对话框不关、停在这一步逐条列（`render_save`），让人核对；没有提醒才关掉、弹通知
                if !warned {
                    window.close_dialog(cx);
                    support::success(
                        format!("已保存 {year} 年的期初累计数：{written} 人"),
                        window,
                        cx,
                    );
                }
            }
            // 某一行是错误（截至期不在这一年、月份数超、累计金额为负……）：整批不写。文字来自领域层。
            // 回到核对那一步，原因列在右边表单的最下面，按工号选中清单里排在最前的那个人
            Err(AppError::Issues(issues)) => {
                self.reject_rows(issues, window, cx);
            }
            Err(error) => {
                self.step = Step::Verify;
                self.row_problem = vec![format!("保存没有完成，数据没有改动：{error}")];
            }
        }
        cx.notify();
    }

    /// 保存被拒（`AppError::Issues`，每一条的 `field` 是那个人的工号）：整批不写，回到核对那一步；原因逐条列在右边表单的
    /// 最下面，按工号选中清单里排在最前的那个人（涉及几个人时都列出来），他那一行里明显不对的数描红——改好再保存时
    /// 下一个人自然轮到。
    fn reject_rows(&mut self, issues: Issues, window: &mut Window, cx: &mut Context<Self>) {
        self.step = Step::Verify;
        // 先选中人（换一个人会清掉右边表单上的提示），然后才写原因、描红
        if let Some(employee_no) = issues.errors.first().and_then(|error| error.field) {
            self.select_by_employee_no(employee_no, window, cx);
        }
        self.row_errors.clear();
        self.rejected.clear();
        self.row_problem = issues
            .errors
            .iter()
            .map(|error| error.message.clone())
            .collect();
        if let Some(employee) = self.selected_employee()
            && let Some(row) = self.values.get(&employee)
            && let Some((_, as_of)) = self.loaded_for
        {
            self.rejected = rejected_fields(row, as_of);
            if let Some(&field) = self.rejected.first() {
                self.focus_row_field(field, window, cx);
            }
        }
        cx.notify();
    }

    /// "回去改"（保存后有提醒）：回到核对那一步，选中第一条提醒里的那个人。
    pub fn fix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.showing_warnings() {
            return;
        }
        self.step = Step::Verify;
        self.row_errors.clear();
        self.row_problem.clear();
        self.rejected.clear();
        let first = self
            .report
            .as_ref()
            .and_then(|report| report.warnings.first())
            .map(|warning| warning.employee);
        if let Some(employee) = first
            && let Some(ix) = self
                .drafts
                .iter()
                .position(|draft| draft.employee == employee)
        {
            self.select_row(ix, window, cx);
        }
        cx.notify();
    }

    /// "完成"（保存后有提醒）：关对话框。数据已经保存了。
    pub fn done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.showing_warnings() {
            return;
        }
        window.close_dialog(cx);
    }

    /// 取消、关闭：什么都不写。保存进行中不关。
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving() {
            return;
        }
        window.close_dialog(cx);
    }

    // --- 界面测试读、填 ---------------------------------------------------------

    /// 现在停在哪一步。
    pub fn step(&self) -> Step {
        self.step
    }

    /// 正在后台取默认值或保存。
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// "纳税年度"输入框里的文字。
    pub fn year_text(&self, cx: &App) -> String {
        text_of(&self.year, cx)
    }

    /// "截至哪个税款所属期"输入框里的文字。
    pub fn as_of_text(&self, cx: &App) -> String {
        text_of(self.as_of.read(cx).input(), cx)
    }

    /// 往第一步的某一栏填（界面测试用）：`field` 是 [`FIELD_YEAR`] 或 [`FIELD_AS_OF`]。
    /// 程序填值不发事件，所以这里替界面清掉上一次的提示。
    pub fn fill_pick(
        &mut self,
        field: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state: Entity<InputState> = if field == FIELD_YEAR {
            self.year.clone()
        } else {
            self.as_of.read(cx).input().clone()
        };
        state.update(cx, |input, cx| {
            input.set_value(value.to_string(), window, cx)
        });
        self.clear_pick_errors(cx);
    }

    /// 第一步某一栏此刻的问题说明。
    pub fn pick_problem(&self, field: &'static str) -> Option<String> {
        self.pick_errors
            .iter()
            .find(|(found, _)| *found == field)
            .map(|(_, problem)| problem.clone())
    }

    /// 默认值的清单（服务层给的顺序）；还没取到时是空的。
    pub fn drafts(&self) -> &[TaxOpeningDraft] {
        &self.drafts
    }

    /// 选中的人在 `drafts` 里的下标；一个默认值都没有时是 `None`。
    pub fn selected_index(&self) -> Option<usize> {
        self.selected
    }

    /// 右边表单此刻的文字。
    pub fn row_texts(&self, cx: &App) -> OpeningTexts {
        self.read_inputs(cx)
    }

    /// 选中表里第 `ix` 行（界面测试用）。
    pub fn pick_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.select_row(ix, window, cx);
    }

    /// 往右边表单的某一栏填（界面测试用）：`field` 是五个字段名之一（[`FIELD_INCOME`]……[`FIELD_MONTHS`]）。
    /// 程序填值不发事件，所以这里替界面把"内容改了之后"的事走一遍：清掉这一栏的提示和描红。
    pub fn fill_row(
        &mut self,
        field: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.row_input(field, cx);
        state.update(cx, |input, cx| {
            input.set_value(value.to_string(), window, cx)
        });
        self.row_field_changed(field, cx);
        cx.notify();
    }

    /// 右边表单某一栏此刻的就地问题（界面测试用）。
    pub fn row_problem_of(&self, field: &'static str) -> Option<String> {
        self.row_errors
            .iter()
            .find(|(found, _)| *found == field)
            .map(|(_, problem)| problem.clone())
    }

    /// 读得成一行、将保存的人数。
    pub fn entered_count(&self) -> usize {
        self.values.len()
    }

    /// 将保存的行（按人）。
    pub fn entered(&self) -> Vec<TaxOpening> {
        self.values.values().cloned().collect()
    }

    /// 保存被拒时服务层给的话（逐条）。
    pub fn row_problems(&self) -> &[String] {
        &self.row_problem
    }

    /// 保存被拒时描红的输入框（字段名）。
    pub fn rejected_fields(&self) -> &[&'static str] {
        &self.rejected
    }

    /// 不属于哪一个人的问题（默认值取不出来、保存出了别的事）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 最近一次保存的结果。
    pub fn report(&self) -> Option<&TaxOpeningReport> {
        self.report.as_ref()
    }

    /// 保存后逐条显示的提醒（带姓名，文字来自服务层）。
    pub fn warnings(&self) -> &[TaxOpeningWarning] {
        self.report
            .as_ref()
            .map(|report| report.warnings.as_slice())
            .unwrap_or(&[])
    }

    /// 左边的人员表。
    pub fn table(&self) -> &Entity<TableState<grid::GridTable>> {
        &self.table
    }

    // --- 画面 -------------------------------------------------------------------

    /// 这一步在后台做事时的那一行：进度圈加一句说明。
    fn render_busy(&self, cx: &App) -> Option<AnyElement> {
        if !self.busy {
            return None;
        }
        let text = if self.is_saving() {
            "正在保存，请稍候…"
        } else {
            "正在取默认值，请稍候…"
        };
        Some(
            div()
                .id("opening-busy")
                .test_support()
                .flex_shrink_0()
                .h_flex()
                .items_center()
                .gap_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(Spinner::new().small())
                .child(text.to_string())
                .into_any_element(),
        )
    }

    /// 第一步：纳税年度、截至哪个税款所属期，加一句说明。
    fn render_pick(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let year_error = self.pick_problem(FIELD_YEAR);
        let as_of_error = self.pick_problem(FIELD_AS_OF);
        let form = Form::new()
            .columns(2)
            .child(support::text_field(
                "opening-year",
                "纳税年度",
                &self.year,
                true,
                year_error.as_deref(),
                cx,
            ))
            .child(month_field(
                "opening-as-of",
                "截至哪个税款所属期",
                &self.as_of,
                true,
                as_of_error.as_deref(),
                cx,
            ));
        div()
            .id("opening-pick-step")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .gap_3()
            .child(
                div()
                    .id("opening-pick-note")
                    .test_support()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(muted)
                    .child(OPENING_PICK_NOTE),
            )
            .child(div().max_w(px(560.)).flex_shrink_0().child(form))
            .into_any_element()
    }

    /// 第二步：左边人员表，右边选中那个人的表单。
    fn render_verify(&self, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity();
        let muted = cx.theme().muted_foreground;
        let who = self.selected.and_then(|ix| self.drafts.get(ix));
        let heading = who.map_or_else(
            || "请选择一个人".to_string(),
            |draft| {
                format!(
                    "{}（{}）· {}",
                    draft.name, draft.employee_no, draft.department
                )
            },
        );
        let form = Form::new()
            .columns(1)
            .child(self.row_field("opening-income", "累计收入（元）", FIELD_INCOME, cx))
            .child(self.row_field(
                "opening-special",
                "累计专项扣除（三险一金个人部分，元）",
                FIELD_SPECIAL,
                cx,
            ))
            .child(self.row_field(
                "opening-extra",
                "累计专项附加扣除和其他扣除（元）",
                FIELD_EXTRA,
                cx,
            ))
            .child(self.row_field("opening-tax", "累计已预扣预缴税额（元）", FIELD_TAX, cx))
            .child(self.row_field("opening-months", "任职受雇月份数", FIELD_MONTHS, cx));
        let row_problem = self.row_problem.clone();
        // 库里那条的截至期和这次的不同：旧数没有带出来，提醒里写明库里的数；要改就得按这次的截至期重填全
        let stored_note = self
            .stored_note()
            .map(|note| widgets::hint_line("opening-stored-note", &note, cx).into_any_element());
        let row_form = div()
            .flex_shrink_0()
            .v_flex()
            .gap_3()
            .child(
                div()
                    .id("opening-row-person")
                    .test_support()
                    .text_sm()
                    .font_semibold()
                    .child(heading),
            )
            .children(stored_note)
            .child(
                div()
                    .id("opening-row-form")
                    .test_support()
                    .v_flex()
                    .gap_3()
                    .child(form),
            )
            // 保存被拒时服务层的话，逐条红字列在表单的最下面（每条带着"某（工号）："）
            .children(row_problem.iter().enumerate().map(|(ix, line)| {
                widgets::problem_line(
                    ElementId::from(format!("opening-row-problem-{ix}")),
                    line,
                    cx,
                )
                .into_any_element()
            }));
        // "保存并录下一人"固定在右边这一栏的右下角（规范"保存在右下"），不跟着表单滚动：表单一长
        // （挂了提醒、列了被拒的原因）按钮也不会被挤出可见范围、点不到
        let save_row = div().h_flex().justify_end().flex_shrink_0().child(
            standard_button("opening-save-row")
                .primary()
                .label("保存并录下一人")
                .disabled(self.busy || who.is_none())
                .on_click(cx.listener(|this, _, window, cx| this.save_row(window, cx))),
        );
        // 左表右表单：表格一侧撑满剩下的宽度，表单一侧定宽、内容多了在它自己里头滚动
        div()
            .id("opening-verify-step")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .gap_2()
            .child(
                div()
                    .id("opening-verify-note")
                    .test_support()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(muted)
                    .child(OPENING_VERIFY_NOTE),
            )
            .child(
                div()
                    .id("opening-split")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .h_flex()
                    .items_stretch()
                    .gap_3()
                    // 左边：人员表。外面是两层登记过编号、都铺满的容器（`table_fit::host` 自己的容器只有编号、
                    // 没有登记，测试找不到它）；横向容器里表格一侧要自己撑满高度，否则缩成表头那么高
                    .child(
                        div()
                            .id("opening-table")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                div()
                                    .id("opening-people")
                                    .test_support()
                                    .size_full()
                                    .child(grid::host(&self.table, &me)),
                            ),
                    )
                    // 右边：选中那个人的表单在上（内容多了在它自己里头滚动），"保存并录下一人"固定在下面。
                    // 登记测试用的编号放在外面定高的容器上，滚动条容器套在里面；滚动容器里的内容禁止收缩，免得字段被压扁
                    .child(
                        div()
                            .id("opening-form-pane")
                            .test_support()
                            .w(OPENING_FORM_WIDTH)
                            .flex_shrink_0()
                            .h_full()
                            .min_h_0()
                            .v_flex()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .child(div().h_full().child(row_form).overflow_y_scrollbar()),
                            )
                            .child(save_row),
                    ),
            )
            .into_any_element()
    }

    /// 右边表单的一栏：这一栏有就地问题时说明画在下面；只是因为保存被拒时只描红（原因列在表单最下面）。
    fn row_field(
        &self,
        id: &'static str,
        label: &'static str,
        key: &'static str,
        cx: &App,
    ) -> Field {
        let problem = self.row_problem_of(key);
        let rejected = self.rejected.contains(&key);
        field()
            .label(label)
            .required(true)
            .child(text_input(
                &self.row_input(key, cx),
                id,
                problem.is_some() || rejected,
                cx,
            ))
            .when_some(problem, |this, problem| {
                // 画的时候才取主题色（字段构造函数手里没有 cx）
                this.description_fn(move |_, cx| {
                    widgets::problem_line(problem_id(id), &problem, cx)
                })
            })
    }

    /// 第三步：将保存几人；保存后有提醒时逐条列（橙色、带姓名），提醒多了一屏放不下就在这一步里滚动。
    fn render_save(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let text = self.confirm_text();
        let warnings = self.warnings().to_vec();
        let mut body = div().flex_shrink_0().v_flex().gap_2().child(
            div()
                .id("opening-confirm-text")
                .test_support()
                .text_sm()
                .aria_label(text.clone())
                .child(text),
        );
        if warnings.is_empty() {
            body = body.child(
                div()
                    .id("opening-log-note")
                    .test_support()
                    .text_sm()
                    .text_color(muted)
                    .child("保存结果记进操作日志。"),
            );
        } else {
            // 提醒逐条带姓名；句子长（按参考的个税参数算的那条后面还带着一句说明），文字占满宽度、自己折行
            body = body.child(
                div()
                    .id("opening-warning-title")
                    .test_support()
                    .text_sm()
                    .text_color(muted)
                    .child("已保存。下面这些人的期初累计数请核对："),
            );
            body = body.children(warnings.iter().enumerate().map(|(ix, warning)| {
                widgets::hint_line(
                    ElementId::from(format!("opening-warning-{ix}")),
                    &warning.message,
                    cx,
                )
                .into_any_element()
            }));
        }
        body = body.children(problem_line_block(
            "opening-save-problem",
            self.problem.as_deref(),
            cx,
        ));
        // 提醒可能有几十条：登记测试用的编号放在外面铺满的容器上，滚动条容器套在里面；里面的内容禁止收缩
        div()
            .id("opening-save-step")
            .test_support()
            .flex_1()
            .min_h_0()
            .child(div().size_full().child(body).overflow_y_scrollbar())
            .into_any_element()
    }

    fn render_step(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.step {
            Step::Pick => self.render_pick(cx),
            Step::Verify => self.render_verify(cx),
            Step::Save => self.render_save(cx),
        }
    }
}

/// 保存被拒时，按被拒那个人那一行里明显不对的数决定描红哪几个框：哪一项累计金额是负数就红哪一项，
///任职受雇月份数超过截至月份当年过的月份数就红月份数。只是照着数描红，判断本身在领域层；
/// 对不上任何一种（以后领域层加了别的检查）就五个框一起红，免得漏掉。
fn rejected_fields(row: &TaxOpening, as_of: TaxPeriod) -> Vec<&'static str> {
    let mut fields = Vec::new();
    for (cents, field) in [
        (row.cumulative_income_cents, FIELD_INCOME),
        (row.cumulative_special_deduction_cents, FIELD_SPECIAL),
        (row.cumulative_extra_deduction_cents, FIELD_EXTRA),
        (row.cumulative_tax_cents, FIELD_TAX),
    ] {
        if cents < 0 {
            fields.push(field);
        }
    }
    let months_of_year = u64::try_from(i32::from(as_of.0.month)).unwrap_or(0);
    if u64::from(row.months_employed) > months_of_year {
        fields.push(FIELD_MONTHS);
    }
    if fields.is_empty() {
        fields.extend([
            FIELD_INCOME,
            FIELD_SPECIAL,
            FIELD_EXTRA,
            FIELD_TAX,
            FIELD_MONTHS,
        ]);
    }
    fields
}

impl Render for OpeningWizard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        // 步骤条可以点回走过的步骤；后台做事时不让人回去
        let stepper = Stepper::new("opening-steps")
            .selected_index(self.step.index())
            .items(
                OPENING_STEPS
                    .iter()
                    .map(|title| StepperItem::new().child(*title)),
            )
            .disabled(self.busy)
            .on_click(move |step, _, cx| {
                let _ = me.update(cx, |wizard, cx| wizard.jump_to(Step::from_index(*step), cx));
            });
        div()
            .id("tax-opening-wizard")
            .test_support()
            .size_full()
            .v_flex()
            .gap_3()
            .p_4()
            .child(div().flex_shrink_0().child(stepper))
            .children(self.render_busy(cx))
            .children(problem_line_block(
                "opening-problem",
                self.problem.as_deref(),
                cx,
            ))
            .child(self.render_step(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hr_app::pay::tax_data::TRACEBACK_HINT;

    fn record(start: &str, end: Option<&str>, voided: bool) -> TaxDeduction {
        TaxDeduction {
            id: TaxDeductionId(0),
            employee_id: EmployeeId(1),
            kind: "other".to_string(),
            amount_cents: 0,
            start_month: TaxPeriod::parse(start).expect("测试税款所属期有效"),
            end_month: end.map(|end| TaxPeriod::parse(end).expect("测试税款所属期有效")),
            note: String::new(),
            voided,
        }
    }

    fn period(text: &str) -> TaxPeriod {
        TaxPeriod::parse(text).expect("测试税款所属期有效")
    }

    /// 分类只看今天所在的税款所属期落在不落在这一条的起止里；作废的最优先。
    #[test]
    fn a_record_is_classified_by_todays_tax_period() {
        let today = period("2026-06");
        assert_eq!(
            state_of(&record("2026-03", None, false), today),
            RecordState::Current
        );
        assert_eq!(
            state_of(&record("2026-06", Some("2026-06"), false), today),
            RecordState::Current
        );
        assert_eq!(
            state_of(&record("2026-07", None, false), today),
            RecordState::Upcoming
        );
        assert_eq!(
            state_of(&record("2026-01", Some("2026-05"), false), today),
            RecordState::Expired
        );
        assert_eq!(
            state_of(&record("2026-01", Some("2026-05"), true), today),
            RecordState::Voided
        );
    }

    /// 日期段的三种说法；不带金额。
    #[test]
    fn a_range_is_described_three_ways() {
        assert_eq!(
            range_text(&record("2026-03", Some("2026-12"), false)),
            "2026-03 至 2026-12"
        );
        assert_eq!(
            range_text(&record("2026-03", Some("2026-03"), false)),
            "2026-03"
        );
        assert_eq!(
            range_text(&record("2026-03", None, false)),
            "2026-03 起一直有效"
        );
    }

    /// 导入的已封账月份提醒里原样带着服务层手工保存后给的那句：两处说法不会各走各的。
    #[test]
    fn the_import_closed_month_note_keeps_the_service_hint() {
        assert!(
            IMPORT_CLOSED_MONTH_NOTE.contains(TRACEBACK_HINT),
            "{IMPORT_CLOSED_MONTH_NOTE}"
        );
    }

    /// 预览的汇总行先写文件名和工作表名，再写四种计数；"有问题"数的是问题清单的条数。
    #[test]
    fn the_import_summary_names_the_file_the_sheet_and_the_four_counts() {
        let preview = SimpleImportPreview {
            file_name: "扣除记录.xlsx".to_string(),
            sheet: "扣除记录".to_string(),
            rows: 6,
            to_insert: 3,
            to_update: 2,
            to_skip: 1,
            problems: vec![(7, "工号没有填".to_string())],
            has_errors: true,
        };
        assert_eq!(
            import_summary(&preview),
            "文件 扣除记录.xlsx · 工作表「扣除记录」：新增 3 条 · 修改 2 条 · 跳过 1 条（和已有的一样） · 有问题 1 条"
        );
    }

    /// 截至期的默认值和纳税年度的默认值同一年（领域层要求截至月份在纳税年度里）。
    #[test]
    fn the_default_as_of_shares_the_default_year() {
        assert_eq!(default_as_of().tax_year(), default_year());
    }

    /// 平时取上一期；今天是 1 月时上一期是上一年度的 12 月，和纳税年度不同一年，改取这一年的 1 月
    /// （不这样，一进向导就带着一个保存时必被拒的默认值）。
    #[test]
    fn the_default_as_of_in_january_stays_in_the_same_year() {
        assert_eq!(as_of_for(period("2027-12")), period("2027-11"));
        assert_eq!(as_of_for(period("2027-02")), period("2027-01"));
        assert_eq!(as_of_for(period("2027-01")), period("2027-01"));
    }

    /// 一条编造的期初累计数（员工编号 1），截至期由参数给。
    fn opening(as_of: &str) -> TaxOpening {
        TaxOpening {
            id: TaxOpeningId(7),
            employee_id: EmployeeId(1),
            tax_year: as_of[..4].parse().expect("年度是四位数"),
            as_of_month: period(as_of),
            cumulative_income_cents: 1_000_000,
            cumulative_special_deduction_cents: 0,
            cumulative_extra_deduction_cents: 0,
            cumulative_tax_cents: 0,
            months_employed: 1,
            source: String::new(),
            note: String::new(),
        }
    }

    /// 这一年库里录过、各条的截至期一致：默认值沿用库里的那一期，不跟着今天的日期往后挪
    /// （挪了，带出来的却是旧口径的数，一保存截至期被改晚）。
    #[test]
    fn the_default_cut_off_reuses_the_one_stored_for_the_year() {
        let today = period("2027-08");
        assert_eq!(
            default_as_of_for(&[], 2027, today),
            period("2027-07"),
            "库里没有：今天的上一期"
        );
        let stored = vec![opening("2027-03"), opening("2027-03")];
        assert_eq!(
            default_as_of_for(&stored, 2027, today),
            period("2027-03"),
            "库里一致：沿用"
        );
        // 各条的截至期不一致：说不出沿用哪一期，照旧按今天算
        let mixed = vec![opening("2027-03"), opening("2027-05")];
        assert_eq!(default_as_of_for(&mixed, 2027, today), period("2027-07"));
        // 不是今天的年度：取那一年的 12 月
        assert_eq!(default_as_of_for(&[], 2026, today), period("2026-12"));
    }

    /// 库里已经存着一条时，四个金额哪一栏空着就报哪一栏；都填了（哪怕是 0）就不报。
    #[test]
    fn a_stored_row_needs_all_four_amounts() {
        let typed = OpeningTexts {
            income: "100.00".to_string(),
            ..OpeningTexts::default()
        };
        let missing = blank_amounts(&typed);
        assert_eq!(
            missing.iter().map(|(field, _)| *field).collect::<Vec<_>>(),
            vec![FIELD_SPECIAL, FIELD_EXTRA, FIELD_TAX]
        );
        assert!(missing[0].1.contains("要填"), "{}", missing[0].1);
        let full = OpeningTexts {
            income: "100.00".to_string(),
            special: "0.00".to_string(),
            extra: " 0 ".to_string(),
            tax: "0".to_string(),
            months: "3".to_string(),
        };
        assert!(blank_amounts(&full).is_empty());
    }

    /// 被拒时描红的框：负数红那一项，月份数超了红月份数；对不上任何一种就五个一起红。
    #[test]
    fn rejected_fields_follow_the_obviously_wrong_numbers() {
        let mut row = opening_of(
            EmployeeId(1),
            2027,
            period("2027-05"),
            &OpeningTexts {
                months: "5".to_string(),
                ..OpeningTexts::default()
            },
        )
        .expect("读得成一行");
        assert_eq!(
            rejected_fields(&row, period("2027-05")),
            vec![
                FIELD_INCOME,
                FIELD_SPECIAL,
                FIELD_EXTRA,
                FIELD_TAX,
                FIELD_MONTHS
            ],
            "看不出是哪一项：五个一起红"
        );
        row.cumulative_tax_cents = -100;
        assert_eq!(rejected_fields(&row, period("2027-05")), vec![FIELD_TAX]);
        row.months_employed = 9;
        assert_eq!(
            rejected_fields(&row, period("2027-05")),
            vec![FIELD_TAX, FIELD_MONTHS]
        );
    }

    /// 右边表单的文字读成一行：空着的金额当 0；不是金额、月份数不是整数各记一条问题。
    #[test]
    fn opening_texts_are_parsed_with_problems_in_place() {
        let row = opening_of(
            EmployeeId(1),
            2027,
            period("2027-05"),
            &OpeningTexts {
                income: "52,800.00".to_string(),
                months: "5".to_string(),
                ..OpeningTexts::default()
            },
        )
        .expect("读得成一行");
        assert_eq!(row.cumulative_income_cents, 5_280_000);
        assert_eq!(row.cumulative_tax_cents, 0, "空着当 0");
        assert_eq!(row.months_employed, 5);
        let errors = opening_of(
            EmployeeId(1),
            2027,
            period("2027-05"),
            &OpeningTexts {
                income: "abc".to_string(),
                months: "-1".to_string(),
                ..OpeningTexts::default()
            },
        )
        .expect_err("读不成一行");
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].0, FIELD_INCOME);
        assert_eq!(errors[1].0, FIELD_MONTHS);
    }
}
