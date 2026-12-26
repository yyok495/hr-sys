//! 薪酬标准页面：每人每段起止月份的工资发法（年薪制、固定月金额）及其金额。
//!
//! 一张表列出全部各段（按人，现行的在前、历史的在后，已作废的灰掉），可以按人、按发法筛选；选中一段后可以
//! 修改、作废（作废要原因）；右上角"新增…""批量导入…"。从别的页面带着人来
//! （[`crate::support::Go::SalaryStandard`]）时只列这个人、选中他现行的那一段。
//!
//! 本文件只有状态、取数和调服务层；版面和对话框的内容在 [`view`]。新旧两段怎样衔接、各段不重叠、日期段落在
//! 已封账月份时的提示，都由服务层决定（`hr_app::pay::standards`）：界面原样显示服务层的话，自己只查
//! "哪一栏空着、认不出"。薪酬标准的写用例不针对某个工资月份，不受封账拦截（已封账月份存的金额不变）。
//!
//! 注意：`connect_shell` 是外壳建好之后给这一页分发跳转通道的入口（`Pages::connect_shell` 只在启动时调用
//! 一次，调用处在 `pages/mod.rs`，不归这一包改）；`nav` 现在只在这里登记，批量导入向导用的是这里收到的
//! 同一条通道的另一份（`bridge`）。接力改本文件时两个都保留。

pub mod view;

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::component::IndexPath;
use gpui_kit::component::WindowExt;
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::{App, AppContext, Context, Entity, Window, px};

use hr_app::pay::view::SalaryStandardRow;
use hr_app::{AppError, EmployeeFilter, EmployeeId, HrService};
use hr_domain::pay_model::{PayMethod, SalaryStandard, SalaryStandardId};

use crate::grid::{self, GridTable};
use crate::support::{
    self, Bridge, Choice, DataHub, Navigator, ReasonForm, SearchableNames, searchable_select,
};
use crate::table_fit;

use self::view::{
    COLUMNS, PersonOption, SegmentState, StandardForm, person_option, state_of, summary,
    summary_text,
};

/// 新增 / 修改对话框的宽度（界面分册 2.2.1）。
const FORM_WIDTH: gpui_kit::Pixels = px(720.);
/// 作废确认框的宽度：同一期的原因对话框。
const VOID_WIDTH: gpui_kit::Pixels = px(560.);
/// 人员下拉的宽度（同一期状态变动页的选人下拉）。
const PEOPLE_WIDTH: gpui_kit::Pixels = px(400.);
/// 发法下拉的宽度。
const METHOD_WIDTH: gpui_kit::Pixels = px(148.);

/// 人员下拉的第一项。
const ALL_PEOPLE: &str = "全部人员";
/// 发法下拉里"全部"一项用的编码：空串（和两种发法存库的文字都不同）。
const ALL_METHODS: &str = "";

/// 页头下面那句说明。
const SUBTITLE: &str = "每人自某月起按哪一种发法、金额多少；一个人可以有多段，新的一段接在后面时，原来的一段自动截止到上个月。";

/// 薪酬标准页面。
pub struct SalaryStandardsPage {
    /// 服务层句柄：取数、调服务都经它。
    service: Arc<HrService>,
    /// 数据变更登记处；别的页面改了数据时靠它重新取数。
    hub: Entity<DataHub>,
    /// 跳转出口：批量导入向导完成后的"去操作日志"等经它把请求交给外壳。
    nav: Navigator,
    table: Entity<TableState<GridTable>>,
    /// 人员下拉（可搜索）：第一项"全部人员"，之后是档案里的人。
    person_pick: Entity<SelectState<SearchableNames>>,
    /// 发法下拉：全部 / 年薪制 / 固定月金额。
    method: Choice,
    /// 档案里的人（含已作废的），顺序同人员下拉里"全部人员"之后的各项。
    people: Vec<PersonOption>,
    /// 只看这个人的各段；`None` 是全部人员。
    person: Option<EmployeeId>,
    /// 只看这种发法；`None` 是不限。
    method_filter: Option<PayMethod>,
    /// 全部的段（含已作废的），已排好序。
    rows: Vec<SalaryStandardRow>,
    /// 此刻显示在表里的那些，下标同表格的行。
    shown: Vec<SalaryStandardRow>,
    /// 选中的一段的编号；这一段得显示在表里才算选中。
    selected: Option<SalaryStandardId>,
    /// 保存后服务层返回的追溯提示（可关）；只提示、不拦。
    traceback: Vec<String>,
    /// 取数失败的原因。
    load_error: Option<String>,
    /// 此刻打开着的新增 / 修改对话框；界面测试往里填、读就地提示。
    open_form: Option<Entity<StandardForm>>,
    /// 此刻打开着的作废确认框，和它要作废的那一段。
    open_void: Option<Entity<ReasonForm>>,
    void_target: Option<SalaryStandardRow>,
    /// 最近一次从别的页面跳过来要选的人。
    picked: Option<EmployeeId>,
    /// 外壳登记的跳转通道（[`Self::connect_shell`]）：打开批量导入向导时交给它，向导做完之后"去操作日志看记录"
    /// 要走这条通道。没登记时是 `None`。
    bridge: Option<Bridge>,
    /// 此刻打开着的批量导入向导；没点过"批量导入…"时是 `None`。
    open_import: Option<Entity<super::standards_import::StandardsImportWizard>>,
}

/// 发法下拉里的三项：编码和名称。
fn method_options() -> Vec<(String, String)> {
    vec![
        (ALL_METHODS.to_string(), "全部".to_string()),
        (PayMethod::Annual.as_str().to_string(), "年薪制".to_string()),
        (
            PayMethod::Monthly.as_str().to_string(),
            "固定月金额".to_string(),
        ),
    ]
}

/// 确认框里指明作废的是哪一段："某某（工号）自 2027-01 起至 2027-12 的那一段（年薪制）。"不写金额。
fn segment_line(row: &SalaryStandardRow) -> String {
    let standard = &row.standard;
    let period = standard.effective_to.map_or_else(
        || format!("自 {} 起一直有效", standard.effective_from.display()),
        |effective_to| {
            format!(
                "自 {} 起至 {}",
                standard.effective_from.display(),
                effective_to.display()
            )
        },
    );
    format!(
        "{}（{}）{period}的那一段（{}）。",
        row.name,
        row.employee_no,
        standard.method.label()
    )
}

impl SalaryStandardsPage {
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
        let method = Choice::new(&method_options(), Some(ALL_METHODS), window, cx);
        cx.subscribe_in(
            method.entity(),
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.on_method_chosen(cx),
        )
        .detach();
        // 数据变了（这一页改了、批量导入写了、别的页面改了档案）：重新取数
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
            method,
            people: Vec::new(),
            person: None,
            method_filter: None,
            rows: Vec::new(),
            shown: Vec::new(),
            selected: None,
            traceback: Vec::new(),
            load_error: None,
            open_form: None,
            open_void: None,
            void_target: None,
            picked: None,
            bridge: None,
            open_import: None,
        };
        page.reload(window, cx);
        page
    }

    /// 外壳建好之后登记跳转通道。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge.clone());
        // 批量导入向导走的是同一条通道：`Navigator` 的通道不外借，这里另留一份给它
        self.bridge = Some(bridge);
    }

    /// 选中从别的页面跳过来的人（员工档案、工资表点"去薪酬标准"时外壳调到这里）：只列这个人的各段，
    /// 表里选中他现行的那一段。
    pub fn pick(&mut self, id: EmployeeId, window: &mut Window, cx: &mut Context<Self>) {
        self.picked = Some(id);
        self.filter_person(Some(id), window, cx);
        // 现行的一段优先；没有现行的是他最新的那一段；一段都没有就不选
        let today = view::today();
        let target = self
            .shown
            .iter()
            .find(|row| state_of(&row.standard, today) == SegmentState::Current)
            .or_else(|| self.shown.iter().find(|row| !row.standard.voided));
        self.selected = target.map(|row| row.standard.id);
        self.sync_table_selection(cx);
        cx.notify();
    }

    /// 最近一次从别的页面跳过来要选的人（界面测试用）。
    pub fn picked(&self) -> Option<EmployeeId> {
        self.picked
    }

    /// 重新取数：人员下拉的选项、全部各段；再按筛选条件摆进表里。
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut load_error = None;
        // 人员下拉列全部档案（含已作废的：他们的历史几段还要能单独看）。新增对话框里的人员另取，不含作废的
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
        match self.service.salary_standards(None) {
            Ok(mut rows) => {
                view::sort_rows(&mut rows);
                self.rows = rows;
            }
            Err(error) => load_error = Some(error.to_string()),
        }
        self.load_error = load_error;
        self.show(cx);
    }

    /// 按筛选条件把行摆进表里；选中的那一段还在表里就接着选中，被筛掉就不算选中了。
    fn show(&mut self, cx: &mut Context<Self>) {
        let person = self.person;
        let method = self.method_filter;
        self.shown = self
            .rows
            .iter()
            .filter(|row| {
                person.is_none_or(|id| row.standard.employee_id == id)
                    && method.is_none_or(|method| row.standard.method == method)
            })
            .cloned()
            .collect();
        self.selected = self
            .selected
            .filter(|id| self.shown.iter().any(|row| row.standard.id == *id));
        grid::show_rows(&self.table, view::grid_rows(&self.shown, view::today()), cx);
        self.sync_table_selection(cx);
        cx.notify();
    }

    /// 让表格里的选中行和页面记着的那一段一致。设选中行时表格会再回报一次选中，那一次只是把同一个编号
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
            // 点一行：记下选中的那一段（修改、作废跟着它走）
            TableEvent::SelectRow(row_ix) => {
                self.selected = self.shown.get(*row_ix).map(|row| row.standard.id);
            }
            TableEvent::ClearSelection => self.selected = None,
            // 双击一行：只看这个人的各段（走的就是人员下拉那个筛选）
            TableEvent::DoubleClickedRow(row_ix) => {
                if let Some(row) = self.shown.get(*row_ix) {
                    let id = row.standard.employee_id;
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

    fn on_method_chosen(&mut self, cx: &mut Context<Self>) {
        self.method_filter = self
            .method
            .code(cx)
            .filter(|code| !code.is_empty())
            .and_then(|code| PayMethod::from_text(&code));
        self.show(cx);
    }

    /// 只看某个人的各段；`None` 是全部人员。人员下拉跟着停到那一项上（不发下拉的事件）。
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

    /// 只看某种发法；`None` 是不限。
    pub fn filter_method(
        &mut self,
        method: Option<PayMethod>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.method.select(
            method.map_or(ALL_METHODS, |method| method.as_str()),
            window,
            cx,
        );
        self.method_filter = method;
        self.show(cx);
    }

    /// 本页改了数据：碰一下登记处让别的页面重新取数，自己马上重新取一次。
    fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.reload(window, cx);
    }

    /// 每个人没作废的各段，按生效月份排列（新增对话框里写"原来的一段自动截止到 ×× 月"的说明用）。
    fn history(&self) -> HashMap<EmployeeId, Vec<SalaryStandard>> {
        let mut history: HashMap<EmployeeId, Vec<SalaryStandard>> = HashMap::new();
        for row in &self.rows {
            if !row.standard.voided {
                history
                    .entry(row.standard.employee_id)
                    .or_default()
                    .push(row.standard.clone());
            }
        }
        for segments in history.values_mut() {
            segments.sort_by_key(|segment| segment.effective_from);
        }
        history
    }

    /// 打开对话框：标题、确认按钮的文字由调用处给，点确认时回到这一页保存。
    fn open_form(
        &mut self,
        form: Entity<StandardForm>,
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

    /// 打开"新增薪酬标准"的对话框。人员一栏停在"请选择"（界面分册 2.2.1）。
    pub fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 能登记的只有没作废的员工（服务层也这么查）
        let people: Vec<PersonOption> = match self.service.employees(&EmployeeFilter::default()) {
            Ok(list) => list
                .iter()
                .filter(|row| !row.voided)
                .map(|row| {
                    person_option(row.id, &row.name, &row.employee_no, &row.department, false)
                })
                .collect(),
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        let history = self.history();
        let form = cx.new(|cx| StandardForm::new(None, people, history, window, cx));
        self.open_form(form, "新增薪酬标准", ("std-save", "保存"), window, cx);
    }

    /// 打开"修改薪酬标准"的对话框：要先选中一段；已作废的段不能再改。
    pub fn open_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.standard.voided {
            return;
        }
        let person = person_option(
            row.standard.employee_id,
            &row.name,
            &row.employee_no,
            &row.department,
            false,
        );
        let form = cx.new(|cx| {
            StandardForm::new(
                Some(&row.standard),
                vec![person],
                HashMap::new(),
                window,
                cx,
            )
        });
        self.open_form(form, "修改薪酬标准", ("std-save", "保存修改"), window, cx);
    }

    /// 点了对话框里的"保存"：界面先查一遍，有问题就地显示、对话框不关；再交给服务层，被拒时把服务层的话
    /// 写回表单。成功后关对话框、重新取数、弹通知；服务层返回的追溯提示写进横幅并弹一条提醒。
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
        let mut standard = form.read(cx).standard(draft);
        let from = standard.effective_from.display();
        match self.service.save_salary_standard(&mut standard) {
            Ok(hints) => {
                window.close_dialog(cx);
                self.open_form = None;
                self.traceback = hints;
                self.after_change(window, cx);
                // 接着选中刚保存的那一段（被筛选条件筛掉时就不选）
                self.selected = Some(standard.id);
                self.show(cx);
                let done = if is_new {
                    format!("已保存 {name}自 {from} 起的薪酬标准")
                } else {
                    format!("已保存 {name}自 {from} 起薪酬标准的修改")
                };
                support::success(done, window, cx);
                // 追溯提示：横幅里逐条显示，再弹一条提醒通知。只提示、不拦
                for hint in &self.traceback {
                    support::warn(hint.clone(), window, cx);
                }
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

    /// "作废…"：要原因，确认键是实心红；确认框里列出作废的是哪一段、影响什么。要先选中一段。
    pub fn open_void(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.standard.voided {
            return;
        }
        let impact = vec![
            "作废后这一段不再生效，它原来的那段时间就没有薪酬标准了；如果它是最后的一段、前一段又正好截止在它的上一个月，前一段会恢复成一直有效。".to_string(),
            segment_line(&row),
            "已封账月份的工资不变。".to_string(),
            "这次作废（含原因）会记进操作日志。".to_string(),
        ];
        let form = cx.new(|cx| support::ReasonForm::new(impact, "例如：登记错了", window, cx));
        let page = cx.weak_entity();
        support::form_dialog(
            "作废薪酬标准",
            VOID_WIDTH,
            &form,
            ("std-void-confirm", "确认作废", true),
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
        match self
            .service
            .void_salary_standard(target.standard.id, &reason)
        {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_void = None;
                self.void_target = None;
                self.after_change(window, cx);
                support::success(
                    format!(
                        "已作废 {}自 {} 起的薪酬标准",
                        target.name,
                        target.standard.effective_from.display()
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

    /// 关掉追溯提示的横幅。
    pub fn dismiss_traceback(&mut self, cx: &mut Context<Self>) {
        self.traceback.clear();
        cx.notify();
    }

    /// "批量导入…"：打开导入向导（界面分册 2.5）。向导在 [`super::standards_import`]，按钮的编号是 `std-import`。
    ///
    /// 外壳没登记跳转通道时不打开向导（只有单独构造这一页才会这样）：向导做完之后"去操作日志看记录"要走那条通道，
    /// 没有它那一步会没有反应。这时弹一句说明，让人改用"新增…"。
    fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bridge) = self.bridge.clone() else {
            support::warn(
                "批量导入暂时打不开：这一页还没有连上跳转通道。请用「新增…」逐个登记，或者重新打开程序再试。",
                window,
                cx,
            );
            return;
        };
        let wizard = super::standards_import::StandardsImportWizard::open(
            Arc::clone(&self.service),
            &self.hub,
            Some(bridge),
            window,
            cx,
        );
        self.open_import = Some(wizard);
    }

    // --- 界面测试读状态 -----------------------------------------------------------

    /// 此刻打开着的批量导入向导；没点过"批量导入…"、或者通道没接上没打开时是 `None`。
    pub fn import_wizard(&self) -> Option<&Entity<super::standards_import::StandardsImportWizard>> {
        self.open_import.as_ref()
    }

    /// 页头下面那句说明。
    pub fn subtitle(&self) -> &'static str {
        SUBTITLE
    }

    /// 卡片标题后面的汇总。
    pub fn summary_text(&self) -> String {
        summary_text(&summary(&self.rows, view::today()))
    }

    /// 全部的段（含已作废的），已排好序。
    pub fn rows(&self) -> &[SalaryStandardRow] {
        &self.rows
    }

    /// 此刻显示在表里的那些，下标同表格的行。
    pub fn shown(&self) -> &[SalaryStandardRow] {
        &self.shown
    }

    /// 选中的那一段；没选、或者选中的被筛掉了是 `None`。
    pub fn selected_row(&self) -> Option<&SalaryStandardRow> {
        self.selected_row_index().map(|ix| &self.shown[ix])
    }

    /// 选中的那一段在表里的第几行。
    pub fn selected_row_index(&self) -> Option<usize> {
        self.selected
            .and_then(|id| self.shown.iter().position(|row| row.standard.id == id))
    }

    /// 某一段在表里的第几行；不在表里是 `None`。
    pub fn row_of(&self, id: SalaryStandardId) -> Option<usize> {
        self.shown.iter().position(|row| row.standard.id == id)
    }

    /// 表里第 `ix` 行的段在今天属于哪一类（现行 / 未生效 / 历史 / 已作废）。
    pub fn row_state(&self, ix: usize) -> Option<SegmentState> {
        self.shown
            .get(ix)
            .map(|row| state_of(&row.standard, view::today()))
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

    /// 只看哪种发法；`None` 是不限。
    pub fn method_filter(&self) -> Option<PayMethod> {
        self.method_filter
    }

    /// 保存后服务层返回的追溯提示。
    pub fn traceback(&self) -> &[String] {
        &self.traceback
    }

    /// 取数失败的原因。
    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    /// 列表的表格。
    pub fn table(&self) -> &Entity<TableState<GridTable>> {
        &self.table
    }

    /// 此刻打开着的新增 / 修改对话框。
    pub fn form(&self) -> Option<&Entity<StandardForm>> {
        self.open_form.as_ref()
    }

    /// 此刻打开着的作废确认框。
    pub fn void_form(&self) -> Option<&Entity<ReasonForm>> {
        self.open_void.as_ref()
    }
}
