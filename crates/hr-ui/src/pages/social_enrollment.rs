//! 参保信息页（二期第 2 步"社保"组，工作包 S6）。
//!
//! 每人每个险种一段参保信息（本单位缴 / 其他单位缴 / 不缴 + 起止月份），页面顶部有一块
//! **欠款余额**（谁还有社保欠款没还清、点开看构成、登记手工收回、作废手工行；整个块可以收起，
//! 记进界面设置），右上角"新增…""批量登记…"。窗口矮的时候整页可以滚动（[`view`]）。启用自动计算之后，没登记参保的人算不出对应的代扣——这里的登记
//! 就是算薪的输入；基数在「缴费基数」页，比例和上下限在「缴费参数」页。
//!
//! 本文件只有状态、取数和调服务层；版面在 [`view`]，两个对话框的内容在 [`form`]，
//! 批量登记向导在 [`batch`]。段重叠、月份倒置、跳过谁这些校验和判定都由服务层决定
//! （`hr_app::pay::social`），界面原样显示服务层的话。
//!
//! 注意：`connect_shell` 是外壳建好之后给这一页分发跳转通道的入口（`pages/mod.rs` 在启动时调用）；
//! 本页目前没有要跳转的地方，通道留着（欠款块以后要带人跳"一次性发放与补差"时用）。

pub mod batch;
pub mod form;
pub mod view;

use std::sync::Arc;

use gpui_kit::component::IndexPath;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::{AppContext, Context, Entity, Window, px};

use hr_app::pay::view::{ArrearsEntryRow, ArrearsRow, SocialEnrollmentRow, SocialFilter};
use hr_app::{AppError, EmployeeFilter, EmployeeId, HrService};
use hr_domain::model::DepartmentId;
use hr_domain::pay_model::{EnrollStatus, SocialArrearsId, SocialEnrollmentId, SocialKind};

use crate::grid::{self, GridTable};
use crate::support::{
    self, Bridge, Choice, DataHub, Navigator, ReasonForm, SearchableNames, searchable_select,
};
use crate::table_fit;

use batch::EnrollBatchWizard;
use form::{EnrollmentForm, PersonOption, RecoverForm, person_option};

use self::view::COLUMNS;

/// 服务层"参保信息"按字段报问题时的字段名（表单上的人员一栏），界面据此把提示画到字段下面。
pub use hr_app::pay::social::FIELD_EMPLOYEE;
/// 服务层按字段报问题时的字段名：截止月份一栏。
pub use hr_app::pay::social::FIELD_END_MONTH;
/// 起始月份一栏的字段名（服务层对这一栏没有专门常量：空着、认不出的月份在界面就拦下了）。
pub const FIELD_START_MONTH: &str = "start_month";

/// 新增 / 修改对话框的宽度（照薪酬标准页的新增对话框）。
const FORM_WIDTH: gpui_kit::Pixels = px(720.);
/// 作废确认框的宽度。
const VOID_WIDTH: gpui_kit::Pixels = px(560.);
/// 人员下拉（筛选行）的宽度（同一期状态变动页的选人下拉）。
pub const PERSON_WIDTH: gpui_kit::Pixels = px(400.);
/// 姓名或工号搜索框的宽度。
const SEARCH_WIDTH: gpui_kit::Pixels = px(200.);
/// 欠款块行列表的最高高度：再多就滚动，不把下面的参保登记表挤没。
const ARREARS_MAX_HEIGHT: gpui_kit::Pixels = px(240.);
/// 欠款余额块收起过没有（"1" = 收起），存在界面设置里：小窗口下这一块占掉的地方比表格还多，
/// 收起之后下次打开还是收起的（使用者 2026-12-26 同意）。
const ARREARS_FOLDED_SETTING: &str = "ui.social_enrollment.arrears_folded";

/// 人员下拉的第一项。
const ALL_PEOPLE_DEPARTMENTS: &str = "全部部门";
/// 险种、参保状态下拉里"全部"一项用的编码：空串（和各状态存库的文字都不同）。
const ALL_CODES: &str = "";

/// 页头下面那句说明。
const SUBTITLE: &str = "每人每个险种由谁缴（本单位缴 / 其他单位缴 / 不缴）和起止月份；启用自动计算之后，没登记参保的人算不出对应的代扣。基数在「缴费基数」页登记，比例和上下限在「缴费参数」页维护。";

/// 参保信息页。
pub struct SocialEnrollmentPage {
    /// 服务层句柄：取数、调服务都经它。
    service: Arc<HrService>,
    /// 数据变更登记处；别的页面改了数据时靠它重新取数。
    hub: Entity<DataHub>,
    /// 跳转出口（目前没有要跳转的地方，通道照别的页面留着）。
    nav: Navigator,
    /// 参保登记的列表。
    table: Entity<TableState<GridTable>>,
    /// 部门下拉（可搜索）：第一项"全部部门"，之后是启用的部门。
    department_pick: Entity<SelectState<SearchableNames>>,
    /// 部门的编号和名称，顺序与下拉里"全部部门"之后一致。
    departments: Vec<(DepartmentId, String)>,
    /// 险种下拉：全部 / 六个险种。
    kind: Choice,
    /// 参保状态下拉：全部 / 三种状态。
    status: Choice,
    /// 姓名或工号的搜索框。
    search: Entity<InputState>,
    /// 只看这个部门；`None` 是全部部门。
    department: Option<DepartmentId>,
    /// 只看这个险种；`None` 是不限。
    kind_filter: Option<SocialKind>,
    /// 只看这个参保状态；`None` 是不限。
    status_filter: Option<EnrollStatus>,
    /// 搜索框里的关键字（姓名或工号）。
    search_text: String,
    /// 勾上"显示已作废"：列表里连已作废的段一起列出。
    show_voided: bool,
    /// 全部的段（含已作废的，作废的默认不显示），服务层给的顺序。
    rows: Vec<SocialEnrollmentRow>,
    /// 此刻显示在表里的那些，下标同表格的行。
    shown: Vec<SocialEnrollmentRow>,
    /// 选中的一段的编号；这一段得显示在表里才算选中。
    selected: Option<SocialEnrollmentId>,
    /// 取数失败的原因。
    load_error: Option<String>,
    /// 欠款余额（页面顶部那张卡片），按工号排列。
    arrears: Vec<ArrearsRow>,
    /// 欠款清单取数失败的原因。
    arrears_error: Option<String>,
    /// 展开了构成的人。
    arrears_open: Option<EmployeeId>,
    /// 整个欠款余额块是不是收起的（只留标题那一行）；记在界面设置 [`ARREARS_FOLDED_SETTING`] 里。
    arrears_folded: bool,
    /// 此刻打开着的新增 / 修改对话框。
    open_form: Option<Entity<EnrollmentForm>>,
    /// 此刻打开着的作废确认框，和它要作废的那一段。
    open_void: Option<Entity<ReasonForm>>,
    void_target: Option<SocialEnrollmentRow>,
    /// 此刻打开着的"登记收回"对话框，和它对应的人。
    open_recover: Option<Entity<RecoverForm>>,
    recover_target: Option<ArrearsRow>,
    /// 此刻打开着的欠款作废确认框，和它要作废的那一笔（人的显示名、台账行编号）。
    open_arrears_void: Option<Entity<ReasonForm>>,
    arrears_void_target: Option<(String, SocialArrearsId)>,
    /// 此刻打开着的批量登记向导；没点过"批量登记…"时是 `None`。
    open_batch: Option<Entity<EnrollBatchWizard>>,
}

/// 险种下拉里的选项：全部 + 六个险种。
fn kind_filter_options() -> Vec<(String, String)> {
    let mut options = vec![(ALL_CODES.to_string(), "全部".to_string())];
    options.extend(
        SocialKind::ALL
            .iter()
            .map(|kind| (kind.as_str().to_string(), kind.label().to_string())),
    );
    options
}

/// 参保状态下拉里的选项：全部 + 三种状态。
fn status_filter_options() -> Vec<(String, String)> {
    let mut options = vec![(ALL_CODES.to_string(), "全部".to_string())];
    options.extend(
        EnrollStatus::ALL
            .iter()
            .map(|status| (status.as_str().to_string(), status.label().to_string())),
    );
    options
}

/// 确认框里指明作废的是哪一段："某某（工号）自 2027-01 起至 2027-12 的那一段（养老保险）。"
fn segment_line(row: &SocialEnrollmentRow) -> String {
    let enrollment = &row.enrollment;
    let period = enrollment.end_month.map_or_else(
        || format!("自 {} 起一直有效", enrollment.start_month.display()),
        |end| {
            format!(
                "自 {} 起至 {}",
                enrollment.start_month.display(),
                end.display()
            )
        },
    );
    format!(
        "{}（{}）{period}的那一段（{}）。",
        row.name,
        row.employee_no,
        enrollment.kind.label()
    )
}

impl SocialEnrollmentPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = grid::new_table(COLUMNS.to_vec(), true, window, cx);
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, _, cx| {
            this.on_table_event(event, cx)
        })
        .detach();
        let department_pick = cx.new(|cx| {
            searchable_select(
                vec![ALL_PEOPLE_DEPARTMENTS.to_string()],
                Some(0),
                window,
                cx,
            )
        });
        cx.subscribe_in(
            &department_pick,
            window,
            |this, _, _: &SelectEvent<SearchableNames>, _, cx| {
                this.on_department_chosen(cx);
            },
        )
        .detach();
        let kind = Choice::new(&kind_filter_options(), Some(ALL_CODES), window, cx);
        cx.subscribe_in(
            kind.entity(),
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.on_kind_chosen(cx),
        )
        .detach();
        let status = Choice::new(&status_filter_options(), Some(ALL_CODES), window, cx);
        cx.subscribe_in(
            status.entity(),
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.on_status_chosen(cx),
        )
        .detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("姓名或工号，回车应用"));
        cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| {
            if support::content_changed(event) {
                this.search_text = this.search.read(cx).value().trim().to_string();
                this.show(cx);
            }
        })
        .detach();
        // 数据变了（这一页改了、批量登记写了、别的页面改了档案）：重新取数
        let observed = hub.clone();
        cx.observe_in(&observed, window, |this, _, window, cx| {
            this.reload(window, cx)
        })
        .detach();

        // 欠款余额块上次是不是收起的（界面设置；读不到就当没收起）
        let arrears_folded = service
            .setting(ARREARS_FOLDED_SETTING)
            .ok()
            .flatten()
            .is_some_and(|text| text.trim() == "1");
        let mut page = Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
            table,
            department_pick,
            departments: Vec::new(),
            kind,
            status,
            search,
            department: None,
            kind_filter: None,
            status_filter: None,
            search_text: String::new(),
            show_voided: false,
            rows: Vec::new(),
            shown: Vec::new(),
            selected: None,
            load_error: None,
            arrears: Vec::new(),
            arrears_error: None,
            arrears_open: None,
            arrears_folded,
            open_form: None,
            open_void: None,
            void_target: None,
            open_recover: None,
            recover_target: None,
            open_arrears_void: None,
            arrears_void_target: None,
            open_batch: None,
        };
        page.reload(window, cx);
        page
    }

    /// 外壳建好之后登记跳转通道。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    /// 重新取数：部门下拉的选项、全部各段（含已作废的）、欠款余额；再按筛选条件摆进表里。
    fn reload(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let mut load_error = None;
        match self.service.departments() {
            Ok(list) => {
                self.departments = list
                    .iter()
                    .filter(|item| item.status == hr_app::ItemStatus::Active)
                    .map(|item| (item.id, item.name.clone()))
                    .collect();
            }
            Err(error) => load_error = Some(error.to_string()),
        }
        // 部门下拉跟着部门的清单重建；原来选的部门这次不在了就回到"全部部门"
        // （不发下拉的事件：筛选值在下面直接记）
        let selected_ix = self
            .department
            .and_then(|id| self.departments.iter().position(|(found, _)| *found == id))
            .map_or(0, |ix| ix + 1);
        if self.department.is_some() && selected_ix == 0 {
            self.department = None;
        }
        let names: Vec<String> = std::iter::once(ALL_PEOPLE_DEPARTMENTS.to_string())
            .chain(self.departments.iter().map(|(_, name)| name.clone()))
            .collect();
        let department_pick = self.department_pick.clone();
        department_pick.update(cx, |select, cx| {
            select.set_items(SearchableNames::new(names), _window, cx);
            select.set_selected_index(Some(IndexPath::new(selected_ix)), _window, cx);
        });
        match self.service.enrollments(SocialFilter {
            include_voided: true,
            ..SocialFilter::new()
        }) {
            Ok(rows) => self.rows = rows,
            Err(error) => load_error = Some(error.to_string()),
        }
        match self.service.arrears_list() {
            Ok(rows) => self.arrears = rows,
            Err(error) => self.arrears_error = Some(error.to_string()),
        }
        self.load_error = load_error;
        // 展开的人这次没有欠款了就收起
        if self
            .arrears_open
            .is_some_and(|id| !self.arrears.iter().any(|row| row.employee == id))
        {
            self.arrears_open = None;
        }
        self.show(cx);
    }

    /// 按筛选条件把行摆进表里；选中的那一段还在表里就接着选中，被筛掉就不算选中了。
    fn show(&mut self, cx: &mut Context<Self>) {
        let department = self.department_name();
        let kind = self.kind_filter;
        let status = self.status_filter;
        let keyword = self.search_text.to_lowercase();
        self.shown = self
            .rows
            .iter()
            .filter(|row| {
                (self.show_voided || !row.enrollment.voided)
                    && department.is_none_or(|name| row.department == name)
                    && kind.is_none_or(|kind| row.enrollment.kind == kind)
                    && status.is_none_or(|status| row.enrollment.status == status)
                    && (keyword.is_empty()
                        || row.employee_no.to_lowercase().contains(&keyword)
                        || row.name.to_lowercase().contains(&keyword))
            })
            .cloned()
            .collect();
        self.selected = self
            .selected
            .filter(|id| self.shown.iter().any(|row| row.enrollment.id == *id));
        grid::show_rows(&self.table, view::grid_rows(&self.shown), cx);
        self.sync_table_selection(cx);
        cx.notify();
    }

    /// 现在选中的部门的名称（内存筛按名称比，同员工列表的 `EmployeeFilter::department`）。
    fn department_name(&self) -> Option<&str> {
        self.department.and_then(|id| {
            self.departments
                .iter()
                .find(|(found, _)| *found == id)
                .map(|(_, name)| name.as_str())
        })
    }

    /// 让表格里的选中行和页面记着的那一段一致。
    fn sync_table_selection(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected_row_index();
        self.table.update(cx, |table, cx| match selected {
            Some(ix) => table.set_selected_row(ix, cx),
            None => table.clear_selection(cx),
        });
    }

    fn on_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        match event {
            // 点一行：记下选中的那一段（修改、作废跟着它走）
            TableEvent::SelectRow(row_ix) => {
                self.selected = self.shown.get(*row_ix).map(|row| row.enrollment.id);
            }
            TableEvent::ClearSelection => self.selected = None,
            // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(&self.table, widths, cx);
            }
            _ => {}
        }
    }

    fn on_department_chosen(&mut self, cx: &mut Context<Self>) {
        self.department = self
            .department_pick
            .read(cx)
            .selected_index(cx)
            .and_then(|ix| ix.row.checked_sub(1))
            .and_then(|ix| self.departments.get(ix))
            .map(|(id, _)| *id);
        self.show(cx);
    }

    fn on_kind_chosen(&mut self, cx: &mut Context<Self>) {
        self.kind_filter = self
            .kind
            .code(cx)
            .filter(|code| !code.is_empty())
            .and_then(|code| SocialKind::from_text(&code));
        self.show(cx);
    }

    fn on_status_chosen(&mut self, cx: &mut Context<Self>) {
        self.status_filter = self
            .status
            .code(cx)
            .filter(|code| !code.is_empty())
            .and_then(|code| EnrollStatus::from_text(&code));
        self.show(cx);
    }

    /// 勾选或取消"显示已作废"（界面上是列表底部的那一个勾选框；界面测试也用它）。
    pub fn set_show_voided(&mut self, checked: bool, cx: &mut Context<Self>) {
        self.show_voided = checked;
        self.show(cx);
    }

    /// 程序里填筛选的关键字（界面测试用；不发输入框的事件，这里自己把筛选走一遍）。
    pub fn fill_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |input, cx| {
            input.set_value(text.to_string(), window, cx)
        });
        self.search_text = text.trim().to_string();
        self.show(cx);
    }

    /// 程序里选险种筛选（界面测试用；`Choice::select` 不发下拉的事件，这里自己把筛选走一遍）。
    pub fn set_kind_filter(
        &mut self,
        kind: Option<SocialKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.kind
            .select(kind.map_or(ALL_CODES, |kind| kind.as_str()), window, cx);
        self.kind_filter = kind;
        self.show(cx);
    }

    /// 本页改了数据：碰一下登记处让别的页面重新取数，自己马上重新取一次。
    fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.reload(window, cx);
    }

    // --- 新增 / 修改 ---------------------------------------------------------------

    /// 打开对话框：标题、确认按钮的文字由调用处给，点确认时回到这一页保存。
    fn open_form(
        &mut self,
        form: Entity<EnrollmentForm>,
        title: &'static str,
        confirm_text: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.weak_entity();
        support::form_dialog(
            title,
            FORM_WIDTH,
            &form,
            ("se-save", confirm_text, false),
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

    /// 打开"新增参保信息"的对话框。人员一栏停在"请选择"。
    pub fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 能登记的只有没作废的员工（服务层也这么查）
        let people: Vec<PersonOption> = match self.service.employees(&EmployeeFilter::default()) {
            Ok(list) => list
                .iter()
                .filter(|row| !row.voided)
                .map(|row| person_option(row.id, &row.name, &row.employee_no, &row.department))
                .collect(),
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        let form = cx.new(|cx| EnrollmentForm::new(None, people, window, cx));
        self.open_form(form, "新增参保信息", "保存", window, cx);
    }

    /// 打开"修改参保信息"的对话框：要先选中一段；已作废的段不能再改。
    pub fn open_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.enrollment.voided {
            return;
        }
        let person = person_option(
            row.enrollment.employee_id,
            &row.name,
            &row.employee_no,
            &row.department,
        );
        let form =
            cx.new(|cx| EnrollmentForm::new(Some(&row.enrollment), vec![person], window, cx));
        self.open_form(form, "修改参保信息", "保存修改", window, cx);
    }

    /// 点了对话框里的"保存"：界面先查一遍，有问题就地显示、对话框不关；再交给服务层，
    /// 被拒时把服务层的话写回表单。成功后关对话框、重新取数、弹通知。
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
        let name = form
            .read(cx)
            .selected_name(cx)
            .unwrap_or("这个人")
            .to_string();
        let kind = form.read(cx).kind_label(cx);
        let from = draft.start_month.display();
        let mut enrollment = form.read(cx).enrollment(draft);
        match self.service.save_enrollment(&mut enrollment) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_form = None;
                self.after_change(window, cx);
                // 接着选中刚保存的那一段（被筛选条件筛掉时就不选）
                self.selected = Some(enrollment.id);
                self.show(cx);
                let done = if is_new {
                    format!("已登记 {name}自 {from} 起的{kind}参保")
                } else {
                    format!("已保存 {name}自 {from} 起{kind}参保的修改")
                };
                support::success(done, window, cx);
            }
            // 服务层按字段报回的问题：写回表单
            Err(AppError::Issues(issues)) => {
                form.update(cx, |form, cx| form.set_issues(issues, window, cx));
            }
            Err(AppError::Domain(error)) => {
                // 和这个人别的段时间上重叠：服务层不针对表单上的某一栏，说明写在表单下面、日期栏描红
                let message = error.to_string();
                form.update(cx, |form, cx| form.set_conflict(message, window, cx));
            }
            Err(error) => {
                let message = error.to_string();
                form.update(cx, |form, cx| form.set_problem(message, cx));
            }
        }
        cx.notify();
    }

    // --- 作废 ----------------------------------------------------------------------

    /// "作废…"：要原因，确认键是实心红；确认框里列出作废的是哪一段、影响什么。要先选中一段。
    pub fn open_void(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.enrollment.voided {
            return;
        }
        let impact = vec![
            format!(
                "作废后，{}（{}）的这个险种从 {} 起不再按「{}」计算；参保状态是「本单位缴」的人，在登记新的参保信息之前，之后月份的工资表里对应的代扣格会算不出来。",
                row.name,
                row.employee_no,
                row.enrollment.start_month.display(),
                row.enrollment.status.label(),
            ),
            segment_line(&row),
            "已封账月份的工资不变。登记错了可以重新登记一段新的参保信息。".to_string(),
            "这次作废（含原因）会记进操作日志。".to_string(),
        ];
        let form = cx.new(|cx| support::ReasonForm::new(impact, "例如：登记错了", window, cx));
        let page = cx.weak_entity();
        support::form_dialog(
            "作废参保信息",
            VOID_WIDTH,
            &form,
            ("se-void-confirm", "确认作废", true),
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
        match self.service.void_enrollment(target.enrollment.id, &reason) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_void = None;
                self.void_target = None;
                self.after_change(window, cx);
                support::success(
                    format!(
                        "已作废 {}自 {} 起的{}参保",
                        target.name,
                        target.enrollment.start_month.display(),
                        target.enrollment.kind.label()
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

    // --- 欠款余额块 ----------------------------------------------------------------

    /// 展开 / 收起一个人的欠款构成。
    pub fn toggle_arrears(&mut self, employee: EmployeeId, cx: &mut Context<Self>) {
        self.arrears_open = if self.arrears_open == Some(employee) {
            None
        } else {
            Some(employee)
        };
        cx.notify();
    }

    /// 收起 / 展开整个欠款余额块（标题行右端的按钮）。收起过这件事记进界面设置，下次打开沿用；
    /// 只是版面上的收起，欠款数据、每个人的构成展开状态都不动。
    pub fn toggle_arrears_block(&mut self, cx: &mut Context<Self>) {
        self.arrears_folded = !self.arrears_folded;
        let value = if self.arrears_folded { "1" } else { "0" };
        // 存不下（库只读之类的）也不挡这一次的收起：下次打开再从设置读
        let _unused = self.service.set_setting(ARREARS_FOLDED_SETTING, value);
        cx.notify();
    }

    /// "登记收回…"：打开对话框（登记在哪个月——编辑中的月份下拉、金额、原因）。
    /// 没有编辑中的工资月份时打不开，弹一句说明。
    pub fn open_recover(&mut self, row: &ArrearsRow, window: &mut Window, cx: &mut Context<Self>) {
        let open_months: Vec<hr_domain::dates::YearMonth> = match self.service.pay_periods() {
            Ok(periods) => periods
                .iter()
                .filter(|period| period.status == hr_domain::pay_model::PeriodStatus::Open)
                .map(|period| period.month.0)
                .collect(),
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        if open_months.is_empty() {
            support::warn(
                "现在没有编辑中的工资月份，收回没法登记；请先在「工资」里建下一个月份。",
                window,
                cx,
            );
            return;
        }
        let form = cx.new(|cx| RecoverForm::new(&open_months, row.balance_cents, window, cx));
        let page = cx.weak_entity();
        let employee = row.employee;
        support::form_dialog(
            "登记收回社保欠款",
            form::RECOVER_WIDTH,
            &form,
            ("se-recover-save", "登记收回", false),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.confirm_recover(employee, window, cx));
                }
            },
            window,
            cx,
        );
        self.open_recover = Some(form);
        self.recover_target = Some(row.clone());
        cx.notify();
    }

    /// 点了"登记收回"对话框里的确认：读表单、交服务层。被拒时把服务层的话写回表单。
    fn confirm_recover(
        &mut self,
        employee: EmployeeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.open_recover.clone() else {
            return;
        };
        let draft = match form.read(cx).read(cx) {
            Ok(draft) => draft,
            Err(problem) => {
                form.update(cx, |form, cx| form.set_problem(problem, cx));
                return;
            }
        };
        let name = self
            .recover_target
            .as_ref()
            .map(|row| row.name.clone())
            .unwrap_or_else(|| "这个人".to_string());
        match self.service.record_manual_recover(
            employee,
            hr_domain::pay_model::PayMonth(draft.month),
            draft.amount_cents,
            &draft.reason,
        ) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_recover = None;
                self.recover_target = None;
                self.after_change(window, cx);
                support::success(format!("已登记 {name}收回社保欠款一笔"), window, cx);
            }
            Err(error) => {
                let message = error.to_string();
                form.update(cx, |form, cx| form.set_problem(message, cx));
            }
        }
        cx.notify();
    }

    /// "作废"构成里的一笔手工记录：要原因。程序自动记的行没有这个入口（见 view 的说明文字）。
    pub fn open_arrears_void(
        &mut self,
        person: String,
        record: SocialArrearsId,
        entry: &ArrearsEntryRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let flow = if entry.amount_cents < 0 {
            "这笔收回（本人交回来的一笔）"
        } else {
            "这笔手工登记的欠款"
        };
        let impact = vec![
            format!(
                "作废{flow}之后，它就不再算进这个人的未还余额（收回的不算收回、登记的不算欠款）。",
            ),
            format!(
                "{}、{} 月的一笔（{}）。",
                entry.source_label,
                entry.month.display(),
                entry.reason
            ),
            "记录只是打上作废标记，不删除；作废（含原因）会记进操作日志。".to_string(),
        ];
        let form = cx.new(|cx| support::ReasonForm::calm(impact, "例如：登记错了", window, cx));
        let page = cx.weak_entity();
        support::form_dialog(
            "作废欠款记录",
            VOID_WIDTH,
            &form,
            ("se-arrears-void-confirm", "确认作废", true),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.confirm_arrears_void(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_arrears_void = Some(form);
        self.arrears_void_target = Some((person, record));
        cx.notify();
    }

    fn confirm_arrears_void(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_arrears_void.clone() else {
            return;
        };
        let Some((person, record)) = self.arrears_void_target.clone() else {
            return;
        };
        let reason = form.read(cx).reason(cx);
        if reason.is_empty() {
            form.update(cx, |form, cx| {
                form.set_problem("请填写作废的原因，原因会记进操作日志".to_string(), cx)
            });
            return;
        }
        match self.service.void_arrears(record, &reason) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_arrears_void = None;
                self.arrears_void_target = None;
                self.after_change(window, cx);
                support::success(format!("已作废 {person}的一笔社保欠款"), window, cx);
            }
            Err(error) => {
                let message = error.to_string();
                form.update(cx, |form, cx| form.set_problem(message, cx));
            }
        }
        cx.notify();
    }

    // --- 批量登记 ------------------------------------------------------------------

    /// "批量登记…"：打开向导（`batch`）。向导写完碰登记处，这一页会自己重新取数。
    pub fn open_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wizard = EnrollBatchWizard::open(Arc::clone(&self.service), &self.hub, window, cx);
        self.open_batch = Some(wizard);
        cx.notify();
    }

    // --- 界面测试读状态 -----------------------------------------------------------

    /// 页头下面那句说明。
    pub fn subtitle(&self) -> &'static str {
        SUBTITLE
    }

    /// 全部的段（含已作废的）。
    pub fn rows(&self) -> &[SocialEnrollmentRow] {
        &self.rows
    }

    /// 此刻显示在表里的那些，下标同表格的行。
    pub fn shown(&self) -> &[SocialEnrollmentRow] {
        &self.shown
    }

    /// 选中的那一段；没选、或者选中的被筛掉了是 `None`。
    pub fn selected_row(&self) -> Option<&SocialEnrollmentRow> {
        self.selected_row_index().map(|ix| &self.shown[ix])
    }

    /// 选中的那一段在表里的第几行。
    pub fn selected_row_index(&self) -> Option<usize> {
        self.selected
            .and_then(|id| self.shown.iter().position(|row| row.enrollment.id == id))
    }

    /// 欠款余额的行（页面顶部那张卡片）。
    pub fn arrears(&self) -> &[ArrearsRow] {
        &self.arrears
    }

    /// 欠款清单取数失败的原因。
    pub fn arrears_error(&self) -> Option<&str> {
        self.arrears_error.as_deref()
    }

    /// 展开了构成的人。
    pub fn arrears_open_employee(&self) -> Option<EmployeeId> {
        self.arrears_open
    }

    /// 整个欠款余额块是不是收起的。
    pub fn arrears_block_folded(&self) -> bool {
        self.arrears_folded
    }

    /// 此刻打开着的新增 / 修改对话框。
    pub fn form(&self) -> Option<&Entity<EnrollmentForm>> {
        self.open_form.as_ref()
    }

    /// 此刻打开着的作废确认框。
    pub fn void_form(&self) -> Option<&Entity<ReasonForm>> {
        self.open_void.as_ref()
    }

    /// 此刻打开着的"登记收回"对话框。
    pub fn recover_form(&self) -> Option<&Entity<RecoverForm>> {
        self.open_recover.as_ref()
    }

    /// 此刻打开着的欠款作废确认框。
    pub fn arrears_void_form(&self) -> Option<&Entity<ReasonForm>> {
        self.open_arrears_void.as_ref()
    }

    /// 此刻打开着的批量登记向导。
    pub fn batch_wizard(&self) -> Option<&Entity<EnrollBatchWizard>> {
        self.open_batch.as_ref()
    }

    /// 取数失败的原因。
    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    /// 只看哪个部门；`None` 是全部部门。
    pub fn department_filter(&self) -> Option<DepartmentId> {
        self.department
    }

    /// 勾了"显示已作废"没有。
    pub fn showing_voided(&self) -> bool {
        self.show_voided
    }
}

/// 一笔构成流水能不能从界面上作废：手工登记的（含手工收回的负数行）能；程序自动记的、
/// 从工资补扣的收回不能（自动的随当月重算重写，补扣的作废走"一次性发放与补差"）。
pub fn entry_voidable(entry: &ArrearsEntryRow) -> bool {
    entry.record.is_some() && entry.source_label != view::AUTO_SOURCE_LABEL
}
