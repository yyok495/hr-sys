//! 缴费基数页（二期第 2 步"社保"组，工作包 S7）：每人每个险种一段带起止月份的缴费基数。
//!
//! 一张表列出全部各段（按工号，同一个人的挨在一起；已作废的灰掉，勾上"含作废"才列出来），可以按部门、
//! 险种、姓名或工号筛选；选中一段后可以修改、作废（作废要原因）；右上角"新增…""批量调整…"。
//! 每行带"上年度月平均应发"参考值（上一年度已封账工资月份应发合计 ÷ 有数的月数）——它只是参考，
//! 采不采用由使用者定；没有已封账月份的人算不出这一栏，显示"—"。
//!
//! 本文件只有状态、取数和调服务层；版面和新增 / 修改对话框在 [`view`]，批量调整向导在 [`wizard`]。
//! 新旧段怎样衔接（批量调整时旧段自动截止到新段前一月）、各段不重叠、金额不能为负，都由服务层决定
//! （`hr_app::pay::social`）：界面原样显示服务层的话，自己只查"哪一栏空着、认不出"。
//! 基数的写用例不针对某个工资月份，不受封账拦截（已封账月份存的数不变，二期方案 5.6）。
//!
//! 注意：`connect_shell` 是外壳建好之后给这一页分发跳转通道的入口（`Pages::connect_shell` 只在启动时调用
//! 一次，调用处在 `pages/mod.rs`，不归这一包改）。通道借给批量调整向导：做完之后"去操作日志看记录"走它。

pub mod view;
pub mod wizard;

use std::sync::Arc;

use gpui_kit::component::IndexPath;
use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::{App, AppContext, Context, Entity, Window, px};

use hr_app::pay::view::{SocialBaseRow, SocialFilter};
use hr_app::{AppError, DepartmentId, EmployeeFilter, HrService, ItemStatus};
use hr_domain::pay_model::{SocialBaseId, SocialKind};

use crate::grid::{self, GridTable};
use crate::support::{self, Bridge, Choice, DataHub, Navigator, ReasonForm};
use crate::table_fit;

use self::view::{COLUMNS, PersonOption, person_option};

/// 新增 / 修改对话框的宽度（对齐薪酬标准页的表单宽度）。
const FORM_WIDTH: gpui_kit::Pixels = px(720.);
/// 作废确认框的宽度：同一期的原因对话框。
const VOID_WIDTH: gpui_kit::Pixels = px(560.);
/// 部门下拉的宽度。
const DEPARTMENT_WIDTH: gpui_kit::Pixels = px(200.);
/// 险种下拉的宽度。
const KIND_WIDTH: gpui_kit::Pixels = px(148.);
/// 姓名 / 工号关键字输入框的宽度。
const KEYWORD_WIDTH: gpui_kit::Pixels = px(220.);

/// 部门下拉的第一项。
const ALL_DEPARTMENTS: &str = "全部部门";
/// 险种下拉里"全部"一项用的编码：空串（和六个险种存库的文字都不同）。
const ALL_KINDS: &str = "";

/// 页头下面那句说明。参考值的口径和"截断前的登记值"都写在这里：列表里算不出参考值的行显示"—"，
/// 原因在这句说明和修改对话框里都能看到。
pub(crate) const SUBTITLE: &str = "每人每个险种一段带起止月份的缴费基数；这里登记的是截断上下限之前的值，实际缴的时候低于下限按下限、高于上限按上限。「上年度月平均应发」是参考值（上一年度已封账工资月份的应发合计 ÷ 有数的月数），采不采用由你定；上一年度还没有已封账工资月份的人算不出这一栏，显示“—”。";

/// 缴费基数页面。
pub struct SocialBasePage {
    /// 服务层句柄：取数、调服务都经它。
    service: Arc<HrService>,
    /// 数据变更登记处；别的页面改了数据时靠它重新取数。
    hub: Entity<DataHub>,
    /// 跳转出口：批量调整向导做完之后"去操作日志看记录"经它把请求交给外壳。
    nav: Navigator,
    /// 外壳登记的跳转通道（[`Self::connect_shell`]）：打开批量调整向导时交给它。
    /// `Navigator` 的通道不外借，这里另留一份。
    bridge: Option<Bridge>,
    table: Entity<TableState<GridTable>>,
    /// 部门下拉：第一项"全部部门"，之后是启用的部门。
    department_pick: Entity<SelectState<Vec<String>>>,
    /// 部门下拉各项对应的部门编号，顺序与下拉一致（第 0 项"全部部门"没有编号）。
    departments: Vec<(DepartmentId, String)>,
    /// 险种下拉：全部 / 六个险种。
    kind: Choice,
    /// 姓名或工号的关键字（在取回的行里再筛一遍，不区分大小写）。
    keyword: Entity<InputState>,
    /// 把已作废的记录也列出来（作废的记录要能查到、能核对，红线 2：不物理删除）。
    show_voided: bool,
    /// 此刻有没有任何筛选条件在起作用（关键字、部门、险种、"含作废"任一）；空状态的文案按它区分
    /// "还没有人登记"和"筛选条件下没有"。
    filter_active: bool,
    /// 全部的段（含已作废的），已排好序。
    rows: Vec<SocialBaseRow>,
    /// 此刻显示在表里的那些，下标同表格的行。
    shown: Vec<SocialBaseRow>,
    /// 选中的一段的编号；这一段得显示在表里才算选中。
    selected: Option<SocialBaseId>,
    /// 取数失败的原因。
    load_error: Option<String>,
    /// 此刻打开着的新增 / 修改对话框；界面测试往里填、读就地提示。
    open_form: Option<Entity<view::BaseForm>>,
    /// 此刻打开着的作废确认框，和它要作废的那一段。
    open_void: Option<Entity<ReasonForm>>,
    void_target: Option<SocialBaseRow>,
    /// 此刻打开着的批量调整向导；没点过"批量调整…"时是 `None`。
    open_wizard: Option<Entity<wizard::BaseBatchWizard>>,
}

impl SocialBasePage {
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
        let department_pick = cx.new(|cx| {
            SelectState::new(
                vec![ALL_DEPARTMENTS.to_string()],
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        cx.subscribe_in(
            &department_pick,
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.refetch(cx),
        )
        .detach();
        let kind = Choice::new(&kind_options(), Some(ALL_KINDS), window, cx);
        cx.subscribe_in(
            kind.entity(),
            window,
            |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.refetch(cx),
        )
        .detach();
        let keyword = cx.new(|cx| InputState::new(window, cx).placeholder("输入姓名或工号筛选"));
        cx.subscribe_in(&keyword, window, |this, _, event: &InputEvent, _, cx| {
            // 只认内容改动（见 support::content_changed）：光标移进、移出不用重筛
            if support::content_changed(event) {
                this.show(cx);
            }
        })
        .detach();
        // 数据变了（这一页改了、批量调整写入了、别的页面改了档案）：重新取数
        let observed = hub.clone();
        cx.observe_in(&observed, window, |this, _, window, cx| {
            this.load_departments(window, cx);
            this.refetch(cx);
        })
        .detach();

        let mut page = Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
            bridge: None,
            table,
            department_pick,
            departments: Vec::new(),
            kind,
            keyword,
            show_voided: false,
            filter_active: false,
            rows: Vec::new(),
            shown: Vec::new(),
            selected: None,
            load_error: None,
            open_form: None,
            open_void: None,
            void_target: None,
            open_wizard: None,
        };
        page.load_departments(window, cx);
        page.refetch(cx);
        page
    }

    /// 外壳建好之后登记跳转通道。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge.clone());
        // 批量调整向导走的是同一条通道：`Navigator` 的通道不外借，这里另留一份给它
        self.bridge = Some(bridge);
    }

    /// 部门下拉的选项：启用的部门（停用的部门名下不再有人在册，筛选里不给）。
    /// 下拉整批换过之后原来的选中项会丢，按现在的筛选重新停回去（不发下拉的事件）。
    fn load_departments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected_before = self.department_filter(cx);
        match self.service.departments() {
            Ok(list) => {
                self.departments = list
                    .iter()
                    .filter(|item| item.status == ItemStatus::Active)
                    .map(|item| (item.id, item.name.clone()))
                    .collect();
            }
            Err(error) => self.load_error = Some(error.to_string()),
        }
        let names: Vec<String> = std::iter::once(ALL_DEPARTMENTS.to_string())
            .chain(self.departments.iter().map(|(_, name)| name.clone()))
            .collect();
        let selected = selected_before
            .and_then(|id| self.departments.iter().position(|(found, _)| *found == id))
            .map_or(0, |ix| ix + 1);
        self.department_pick.update(cx, |select, cx| {
            select.set_items(names, window, cx);
            select.set_selected_index(Some(IndexPath::new(selected)), window, cx);
        });
    }

    /// 按界面上的控件拼服务层的筛选条件（部门、险种、是否含作废；关键字在界面筛）。
    fn filter(&self, cx: &App) -> SocialFilter {
        SocialFilter {
            departments: self.department_filter(cx).into_iter().collect(),
            kind: self.kind_filter(cx),
            status: None,
            include_voided: self.show_voided,
        }
    }

    /// 部门下拉此刻选中的部门编号；"全部部门"（或没选）时是 `None`。
    fn department_filter(&self, cx: &App) -> Option<DepartmentId> {
        self.department_pick
            .read(cx)
            .selected_index(cx)
            .and_then(|ix| ix.row.checked_sub(1))
            .and_then(|ix| self.departments.get(ix))
            .map(|(id, _)| *id)
    }

    /// 只看这个险种；"全部"时是 `None`。
    fn kind_filter(&self, cx: &App) -> Option<SocialKind> {
        self.kind
            .code(cx)
            .and_then(|code| SocialKind::from_text(&code))
    }

    /// 重新取基数清单（部门、险种的筛选变了之后调；部门下拉的选项不动）。
    fn refetch(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter(cx);
        let mut load_error = None;
        match self.service.social_bases(filter) {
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
        let keyword = self.keyword.read(cx).value().trim().to_lowercase();
        self.filter_active = !keyword.is_empty()
            || self.show_voided
            || self.department_filter(cx).is_some()
            || self.kind_filter(cx).is_some();
        self.shown = self
            .rows
            .iter()
            .filter(|row| {
                keyword.is_empty()
                    || row.employee_no.to_lowercase().contains(&keyword)
                    || row.name.to_lowercase().contains(&keyword)
            })
            .cloned()
            .collect();
        self.selected = self
            .selected
            .filter(|id| self.shown.iter().any(|row| row.base.id == *id));
        grid::show_rows(&self.table, view::grid_rows(&self.shown), cx);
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

    fn on_table_event(&mut self, event: &TableEvent, _window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // 点一行：记下选中的那一段（修改、作废跟着它走）
            TableEvent::SelectRow(row_ix) => {
                self.selected = self.shown.get(*row_ix).map(|row| row.base.id);
                cx.notify();
            }
            TableEvent::ClearSelection => self.selected = None,
            // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(&self.table, widths, cx);
            }
            _ => {}
        }
    }

    /// 本页改了数据：碰一下登记处让别的页面重新取数，自己马上重新取一次。
    fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.load_departments(window, cx);
        self.refetch(cx);
    }

    /// 打开对话框：标题、确认按钮的文字由调用处给，点确认时回到这一页保存。
    fn open_form(
        &mut self,
        form: Entity<view::BaseForm>,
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

    /// 档案里没作废的人（新增对话框和批量调整向导里的"人员"）。取失败时弹一条出错通知并返回空。
    fn people_on_duty(&self, window: &mut Window, cx: &mut App) -> Vec<PersonOption> {
        match self.service.employees(&EmployeeFilter::default()) {
            Ok(list) => list
                .iter()
                .map(|row| person_option(row.id, &row.name, &row.employee_no, &row.department))
                .collect(),
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                Vec::new()
            }
        }
    }

    /// 打开"新增缴费基数"的对话框。人员一栏停在"请选择"。
    pub fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let people = self.people_on_duty(window, cx);
        let service = Arc::clone(&self.service);
        let form = cx.new(|cx| view::BaseForm::new(None, people, service, window, cx));
        self.open_form(form, "新增缴费基数", ("sb-save", "保存"), window, cx);
    }

    /// 打开"修改缴费基数"的对话框：要先选中一段；已作废的段不能再改。
    pub fn open_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.base.voided {
            return;
        }
        let person = PersonOption {
            id: row.base.employee_id,
            name: row.name.clone(),
            employee_no: row.employee_no.clone(),
            department: row.department.clone(),
            label: format!("{}（{}）· {}", row.name, row.employee_no, row.department),
        };
        let service = Arc::clone(&self.service);
        let form =
            cx.new(|cx| view::BaseForm::new(Some(&row.base), vec![person], service, window, cx));
        self.open_form(form, "修改缴费基数", ("sb-save", "保存修改"), window, cx);
    }

    /// 点了对话框里的"保存"：界面先查一遍，有问题就地显示、对话框不关；再交给服务层，被拒时把服务层的话
    /// 写回表单。成功后关对话框、重新取数、弹通知。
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
        let from = draft.start.display();
        let mut base = form.read(cx).base(draft);
        match self.service.save_social_base(&mut base) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_form = None;
                self.after_change(window, cx);
                // 接着选中刚保存的那一段（被筛选条件筛掉时就不选）
                self.selected = Some(base.id);
                self.show(cx);
                let done = if is_new {
                    format!("已保存 {name}自 {from} 起的缴费基数")
                } else {
                    format!("已保存 {name}自 {from} 起缴费基数的修改")
                };
                support::success(done, window, cx);
            }
            // 服务层按字段报回的问题：写回表单
            Err(AppError::Issues(issues)) => {
                form.update(cx, |form, cx| form.set_issues(issues, window, cx));
            }
            Err(AppError::Domain(error)) => {
                // 同人同险种的两段时间重叠：服务层不针对表单上的某一栏，说明写在表单下面、月份栏描红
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
        if row.base.voided {
            return;
        }
        let impact = vec![
            "作废后这一段不再生效；已封账月份按它算过的工资不变，要更正请在之后的月份做补发或补扣。".to_string(),
            view::segment_line(&row),
            "作废不删数据：勾上「含作废」还能查到这一行。".to_string(),
            "这次作废（含原因）会记进操作日志。".to_string(),
        ];
        let form = cx.new(|cx| support::ReasonForm::new(impact, "例如：基数录错了", window, cx));
        let page = cx.weak_entity();
        support::form_dialog(
            "作废缴费基数",
            VOID_WIDTH,
            &form,
            ("sb-void-confirm", "确认作废", true),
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
        match self.service.void_social_base(target.base.id, &reason) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_void = None;
                self.void_target = None;
                self.after_change(window, cx);
                support::success(
                    format!(
                        "已作废 {}自 {} 起的缴费基数",
                        target.name,
                        target.base.start_month.display()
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

    /// "批量调整…"：打开向导。向导在 [`wizard`]，按钮的编号是 `sb-batch`。
    ///
    /// 外壳没登记跳转通道时不打开向导（只有单独构造这一页才会这样）：向导做完之后"去操作日志看记录"
    /// 要走那条通道，没有它那一步会没有反应。这时弹一句说明，让人用"新增…"逐个登记。
    fn open_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bridge) = self.bridge.clone() else {
            support::warn(
                "批量调整暂时打不开：这一页还没有连上跳转通道。请用「新增…」逐个登记，或者重新打开程序再试。",
                window,
                cx,
            );
            return;
        };
        // 在册的人（批量调整只调在册的；已作废档案名下的历史几段在列表里还能查）
        let people = self.people_on_duty(window, cx);
        let departments: Vec<String> = self
            .departments
            .iter()
            .map(|(_, name)| name.clone())
            .collect();
        let wizard = wizard::BaseBatchWizard::open(
            Arc::clone(&self.service),
            &self.hub,
            people,
            departments,
            Some(bridge),
            window,
            cx,
        );
        self.open_wizard = Some(wizard);
    }

    // --- 界面测试读状态 -----------------------------------------------------------

    /// 页头下面那句说明。
    pub fn subtitle(&self) -> &'static str {
        SUBTITLE
    }

    /// 卡片标题后面的汇总。
    pub fn summary_text(&self) -> String {
        let people: std::collections::HashSet<_> =
            self.rows.iter().map(|row| row.base.employee_id).collect();
        format!("共 {} 段 · {} 人", self.rows.len(), people.len())
    }

    /// 全部的段（含已作废的），已排好序。
    pub fn rows(&self) -> &[SocialBaseRow] {
        &self.rows
    }

    /// 此刻显示在表里的那些，下标同表格的行。
    pub fn shown(&self) -> &[SocialBaseRow] {
        &self.shown
    }

    /// 选中的那一段；没选、或者选中的被筛掉了是 `None`。
    pub fn selected_row(&self) -> Option<&SocialBaseRow> {
        self.selected_row_index().map(|ix| &self.shown[ix])
    }

    /// 选中的那一段在表里的第几行。
    pub fn selected_row_index(&self) -> Option<usize> {
        self.selected
            .and_then(|id| self.shown.iter().position(|row| row.base.id == id))
    }

    /// 某一段在表里的第几行；不在表里是 `None`。
    pub fn row_of(&self, id: SocialBaseId) -> Option<usize> {
        self.shown.iter().position(|row| row.base.id == id)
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
    pub fn form(&self) -> Option<&Entity<view::BaseForm>> {
        self.open_form.as_ref()
    }

    /// 此刻打开着的作废确认框。
    pub fn void_form(&self) -> Option<&Entity<ReasonForm>> {
        self.open_void.as_ref()
    }

    /// 此刻打开着的批量调整向导。
    pub fn batch_wizard(&self) -> Option<&Entity<wizard::BaseBatchWizard>> {
        self.open_wizard.as_ref()
    }

    // --- 界面测试用的筛选入口 -------------------------------------------------------

    /// 只看某个部门（按部门编号；`None` 是全部）。下拉跟着停过去（不发下拉的事件），然后重新取数。
    pub fn filter_department(
        &mut self,
        department: Option<DepartmentId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ix = department
            .and_then(|id| self.departments.iter().position(|(found, _)| *found == id))
            .map_or(0, |ix| ix + 1);
        self.department_pick.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::new(ix)), window, cx)
        });
        self.refetch(cx);
    }

    /// 只看某个险种；`None` 是全部。
    pub fn filter_kind(
        &mut self,
        kind: Option<SocialKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.kind
            .select(kind.map_or(ALL_KINDS, |k| k.as_str()), window, cx);
        self.refetch(cx);
    }

    /// 只看姓名或工号里带这个关键字的行（程序里改关键字不发输入框的事件，这里替界面刷一遍）。
    pub fn filter_keyword(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.keyword.update(cx, |input, cx| {
            input.set_value(text.to_string(), window, cx)
        });
        self.show(cx);
    }

    /// 勾 / 取消"含作废"。勾上之后重新取数（作废的行服务层默认不给）。
    pub fn filter_voided(&mut self, checked: bool, cx: &mut Context<Self>) {
        self.show_voided = checked;
        self.refetch(cx);
    }
}

/// 险种下拉里的项：编码和名称。
fn kind_options() -> Vec<(String, String)> {
    let mut options = vec![(ALL_KINDS.to_string(), "全部险种".to_string())];
    options.extend(
        SocialKind::ALL
            .iter()
            .map(|kind| (kind.as_str().to_string(), kind.label().to_string())),
    );
    options
}
