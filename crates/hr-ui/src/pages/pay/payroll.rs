//! 工资表页面：选工资月份、看按列的工资表、编辑手工项、封账与导出。
//!
//! WP21 做的是骨架与月份操作：页头、月份切换、表格（合计行在表格下面）、空状态、新建月份、名单
//! （重新取、手工加入和移出）、"本月计发"的开关、"计算""导出"。WP23 在 [`editing`] 里接上手工列的就地编辑、
//! 粘贴与导入的预览、撤销 / 重做（组件的 `Commit` / `Paste` / `Undo` / `Redo` 事件由它处理）。WP24 在
//! [`close_dialogs`] 里接上封账确认、更正实际发放日期、复算核对（封账前的检查、封账、复算都放在后台做）。
//! WP25 接上税额核对（对话框在 [`super::tax_check`]，本文件里是打开它、录入、导入、按扣缴端的数改 R、恢复系统数
//! 这几段调服务层的事）。WP26 接上一次性发放与补差（对话框在 [`super::adjustment`]，本文件里是打开清单、
//! 登记 / 修改、作废这几段）。接力的包在这个文件和 [`view`]、[`dialogs`] 里往下加：WP38 工资条按钮。
//!
//! 本文件只有状态、取数和调服务层；版面在 [`view`]，对话框的内容在 [`dialogs`]、[`editing`] 和 [`close_dialogs`]。
//! 界面不算任何一个数：金额用 `hr_domain::money::format_cents` 摆出来，合计、名单、提醒都来自服务层的 `PayrollView`。
//!
//! 注意：`nav` 与 `connect_shell` 是外壳建好时分发跳转通道的唯一入口（`Pages::connect_shell` 只在启动时
//! 调用一次），接力改写本文件时保留这两个成员。

pub mod close_dialogs;
pub mod dialogs;
pub mod editing;
pub mod social_override;
pub mod view;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::SelectEvent;
use gpui_kit::{App, AppContext, Context, Entity, SharedString, Window, px};

use hr_app::pay::slips::PaySlipExport;
use hr_app::pay::tax_check::AgentTaxSource;
use hr_app::pay::view::{
    AdjustmentRow, CalcReport, CloseReport, PayLineView, PayPeriodView, PayWarningView,
    PayrollExport, PayrollView, PeriodDefaults, ReplayReport, SocialDetailExport, TaxCheckRow,
    TaxCheckView, WarningKind,
};
use hr_app::{AppError, EmployeeFilter, EmployeeId, HrService};
use hr_domain::model::codes;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    JoinSource, PayFormula, PayItem, PayItemKind, PayMonth, PayPeriodId, PaySource, PeriodStatus,
    TaxPeriod,
};

use crate::editable_grid::{EditableGrid, GridColumn, GridEvent};
use crate::nav::Page;
use crate::support::{self, Bridge, Choice, DataHub, Go, MonthFieldState, Navigator};

use self::close_dialogs::{
    CloseFacts, CloseForm, PAY_DATE_OUTSIDE_TAX_PERIOD, PayDateForm, ReplayForm, closed_notice,
    paydate_corrected_notice, paydate_impact, replay_matched_notice,
};
use self::dialogs::{
    AddMemberForm, ExportForm, MembersForm, NegativeForm, OffForm, PayColumnsForm, PeriodForm,
    decode_column_keys, encode_column_keys,
};
use self::editing::{EditHistory, PastePreviewForm};
use self::social_override::{
    SocialCell, SocialExportForm, SocialOverrideForm, open_social_export_dialog,
    open_social_override_dialog,
};
use self::view::{
    Banner, BannerAction, BannerKind, GRID_PREFIX, amount_text, cell_painter, column_choices,
    export_lines, grid_columns, grid_rows, month_title, totals,
};

use super::adjustment::{
    AdjustForm, AdjustListForm, AdjustmentDraft, OriginMonth, changed_notice,
    open_adjust_form_dialog, open_adjust_list_dialog, origin_months, registered_notice,
    void_impact,
};
use super::tax_check::{
    AgentTaxForm, AgentTaxImportForm, TaxCheckData, TaxCheckForm, TaxNotice, apply_impact,
    notice_text, open_agent_tax_dialog, open_agent_tax_import_dialog, open_tax_check_dialog,
    restore_impact,
};

/// 工资表页面。
pub struct PayrollPage {
    /// 服务层句柄：取数、调服务都经它。
    service: Arc<HrService>,
    /// 数据变更登记处；别的页面改了工资数据时靠它重新取数。
    hub: Entity<DataHub>,
    /// 跳转出口：横幅的"去工资规则"等经它把请求交给外壳。
    nav: Navigator,
    /// 可编辑表格组件：手工列的格在这里就地编辑（[`editing`]），其余的格只读。
    grid: Entity<EditableGrid>,
    /// 建表格时用的列；列变了表格要重建（组件的列在建表时定死）。
    grid_columns: Vec<GridColumn>,
    /// 月份栏。
    month: Entity<MonthFieldState>,
    /// 部门下拉："全部"加这个月名单里出现的部门。
    department_pick: Choice,
    /// 选中的部门名称；"全部"是 `None`。
    department: Option<String>,
    /// 全部工资月份（含已作废的），新的在前。
    periods: Vec<PayPeriodView>,
    /// 正在看哪个月（可以是还没建的）。
    displayed: Option<PayMonth>,
    /// 这个月的工资表；还没建、或取数失败时是 `None`。
    view: Option<PayrollView>,
    /// 编辑中的月份的税额核对（横幅和"只看有提醒的行"要用）；别的状态、或取不到时是 `None`。
    tax: Option<TaxCheckView>,
    /// "新建月份"的预填值（空状态的按钮文字、对话框的初值）。
    defaults: Option<PeriodDefaults>,
    /// 预填值取不到的原因（发薪日的两个参数只设了一个）。
    defaults_error: Option<String>,
    /// 表格里现在显示的行（名单经过部门、"只看有提醒的行"筛选之后），下标同表格的行。
    lines: Vec<PayLineView>,
    /// 只看有提醒的行。
    only_flagged: bool,
    /// 存下来的"显示哪些列、先后如何"（界面设置 `ui.payroll.columns`）；没存过时是 `None`，全部显示。
    shown: Option<Vec<String>>,
    /// 正在后台计算。
    calculating: bool,
    /// 点「计算」时服务层报的全月性的错（横幅的位置显示，带着"去工资规则"）。
    calc_error: Option<String>,
    /// 正在后台写导出的文件。
    exporting: bool,
    /// 最近一次导出到的文件。
    exported: Option<PathBuf>,
    /// 最近一次导出工资条的结果（几个人、哪些自己加的项目不在工资条上）；界面测试读它核对提示的内容。
    slips_exported: Option<PaySlipExport>,
    /// 这个月的工资表取数失败的原因。
    view_error: Option<String>,
    /// 工资月份的清单取数失败的原因。
    periods_error: Option<String>,

    // --- 就地编辑（[`editing`]） ---
    /// 每个月的撤销 / 重做栈：只记从这个页面上经服务层写进去的手工项。切到别的月份，按钮跟着那个月的栈走。
    histories: BTreeMap<PayMonth, EditHistory>,
    /// 切月份时正在编辑的那一格还没裁定：记下要切去的月份，写入之后接着切（界面分册 2.1.4）。
    pending_month: Option<PayMonth>,
    /// 组件上一回被拦下时留下的原因，底部说明行画它。组件清掉它（使用者改了文字、换了一格）时这里跟着变，
    /// 所以另外存一份、盯着组件（[`Self::rebuild_grid`]）。
    shown_problem: Option<String>,
    /// 正在后台读导入的文件。
    importing: bool,
    /// 后台读的是哪一个月的导入预览。读文件放在后台，那一会儿使用者可能切走了月份：预览是按发起时的月份算的，
    /// 回来时不能算到后来看着的月份头上（[`Self::import_previewed`]）。
    import_month: Option<PayMonth>,

    // --- 封账、更正发放日期、复算（[`close_dialogs`]） ---
    /// 正在做封账前检查的那一个确认框（打开确认框、点"重新核对"）：检查要把整月干跑一遍计算，放在后台做。
    /// 记的是确认框而不是一个是非标记：使用者关掉它、马上再开一个，前一个的结果回来时不能把后一个的"正在核对"清掉。
    checking_close: Option<Entity<CloseForm>>,
    /// 封账本身在后台做（点了"确认封账"）：一人一行写快照。
    closing: bool,
    /// 复算在后台做（已封账的月份，"复算核对…"）。
    replaying: bool,
    /// 更正实际发放日期的对话框的编号：归期会变时 `support::confirm` 的确认框叠在它上面，确认之后要按编号关它
    /// （那时 `window.close_dialog` 关掉的是最上面那一层）。
    paydate_dialog: Option<DialogId>,

    // --- 税额核对（[`super::tax_check`]） ---
    /// 正在读导入的文件，或者正在后台写入、恢复：这几个按钮都禁用，免得做两遍。
    importing_agent_tax: bool,
    /// 后台读的是哪一个月的导入预览（同 [`Self::import_month`] 的道理：读文件的那一会儿使用者可能关掉对话框、切走了月份）。
    agent_import_month: Option<PayMonth>,

    // --- 社保公积金（二期第 2 步 S9） ---
    /// 社保自动计算启用没有（五个预置项目是不是已经带公式）；取不到时是 `None`（不提示）。
    /// 没启用的库六项代扣照旧手工录入，页顶给一条"去启用"的指引。
    social_auto_enabled: Option<bool>,
    /// 这个会话里被收起的横幅（可收起的横幅点了关闭按钮就不再画；重新取数不清掉）。
    dismissed_banners: BTreeSet<&'static str>,
    /// 提醒是不是展开了。两条以上的提醒先收成一行"提醒 N 条，点开看"，点了"展开"才逐条画
    /// （只管这个会话；使用者 2026-12-26 同意，为了让 1366 × 768 下的表格多露几行）。
    notices_expanded: bool,
    /// 打开着的"改为手工数"对话框（选中一格社保计算格之后从工具条开）。
    open_social_override: Option<Entity<SocialOverrideForm>>,
    /// "恢复系统数"的确认框（带原因输入，照"移出名单"的流程）。
    open_social_restore: Option<Entity<support::ReasonForm>>,
    /// 打开着的"导出社保缴费明细"确认框。
    open_social_export: Option<Entity<SocialExportForm>>,
    /// 最近一次导出社保缴费明细的结果（写完才有；界面测试读它核对提示的内容）。
    social_exported: Option<SocialDetailExport>,
    /// 最近一次导出社保缴费明细完成时弹的那句提示（界面测试读；通知条本身读不到文字）。
    social_export_notice: Option<String>,

    // --- 此刻打开着的对话框（界面测试往里填、读就地提示） ---
    open_period: Option<Entity<PeriodForm>>,
    open_off: Option<Entity<OffForm>>,
    open_members: Option<Entity<MembersForm>>,
    open_add: Option<Entity<AddMemberForm>>,
    /// "移出名单"的确认框。
    open_remove: Option<Entity<support::ReasonForm>>,
    open_columns: Option<Entity<PayColumnsForm>>,
    open_export: Option<Entity<ExportForm>>,
    /// "作废这个月份"的确认框。
    open_void: Option<Entity<support::ReasonForm>>,
    open_negative: Option<Entity<NegativeForm>>,
    /// 粘贴 / 导入的预览。
    open_preview: Option<Entity<PastePreviewForm>>,
    /// 封账确认框。
    open_close: Option<Entity<CloseForm>>,
    /// "更正实际发放日期"的对话框。
    open_paydate: Option<Entity<PayDateForm>>,
    /// 复算核对的结果（有不一致时才弹）。
    open_replay: Option<Entity<ReplayForm>>,
    /// 税额核对的核对表（编辑中的月份和已封账的月份都能开）。
    open_tax_check: Option<Entity<TaxCheckForm>>,
    /// 手工录入扣缴端税额（叠在核对表上面）。
    open_agent_tax: Option<Entity<AgentTaxForm>>,
    /// 扣缴端税额导入的预览（叠在核对表上面）。
    open_agent_import: Option<Entity<AgentTaxImportForm>>,

    // --- 一次性发放与补差（[`super::adjustment`]） ---
    /// 正在后台登记 / 修改一笔补差（整批登记是一个事务，人多时要一会儿）：确认键禁用并画转圈。
    saving_adjustment: bool,
    /// 打开着的"一次性发放与补差"清单。
    open_adjust_list: Option<Entity<AdjustListForm>>,
    /// 登记 / 修改一笔的表单（叠在清单上面）。
    open_adjust_form: Option<Entity<AdjustForm>>,
    /// "作废这笔补差"的确认框。
    open_adjust_void: Option<Entity<support::ReasonForm>>,
}

// ---------------------------------------------------------------------------
// 建立、取数
// ---------------------------------------------------------------------------

impl PayrollPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let month_input = cx.new(|cx| InputState::new(window, cx).placeholder("YYYY-MM"));
        let month = cx.new(|_| MonthFieldState::wrap(month_input.clone()));
        let department_pick = Choice::new(&[], None, window, cx);
        // 先建一张没有列的表，取到数据后按列重建
        let grid = cx.new(|cx| EditableGrid::new(Vec::new(), GRID_PREFIX, window, cx));
        // 存过的"显示哪些列、先后如何"（界面设置，随备份保存）；存坏了就当没存过
        let shown = service
            .setting(dialogs::COLUMNS_SETTING)
            .ok()
            .flatten()
            .and_then(|text| decode_column_keys(Some(&text)));
        // "去启用"指引条收起过没有（界面设置）
        let dismissed_banners = dismissed_banners_of(&service);
        let mut page = Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
            grid,
            grid_columns: Vec::new(),
            month,
            department_pick,
            department: None,
            periods: Vec::new(),
            displayed: None,
            view: None,
            tax: None,
            defaults: None,
            defaults_error: None,
            lines: Vec::new(),
            only_flagged: false,
            shown,
            calculating: false,
            calc_error: None,
            exporting: false,
            exported: None,
            slips_exported: None,
            view_error: None,
            periods_error: None,
            histories: BTreeMap::new(),
            pending_month: None,
            shown_problem: None,
            importing: false,
            import_month: None,
            checking_close: None,
            closing: false,
            replaying: false,
            paydate_dialog: None,
            open_period: None,
            open_off: None,
            open_members: None,
            open_add: None,
            open_remove: None,
            open_columns: None,
            open_export: None,
            open_void: None,
            open_negative: None,
            open_preview: None,
            open_close: None,
            open_paydate: None,
            open_replay: None,
            importing_agent_tax: false,
            agent_import_month: None,
            social_auto_enabled: None,
            dismissed_banners,
            notices_expanded: false,
            open_social_override: None,
            open_social_restore: None,
            open_social_export: None,
            social_exported: None,
            social_export_notice: None,
            open_tax_check: None,
            open_agent_tax: None,
            open_agent_import: None,
            saving_adjustment: false,
            open_adjust_list: None,
            open_adjust_form: None,
            open_adjust_void: None,
        };
        page.listen(window, cx);
        // 数据变了（别的页面改了薪酬标准、扣除记录、参数……）：重新取数
        let observed = hub.clone();
        cx.observe_in(&observed, window, |this, _, window, cx| {
            this.reload(window, cx)
        })
        .detach();
        page.reload(window, cx);
        page
    }

    /// 外壳建好之后登记跳转通道。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    /// 订阅月份栏、部门下拉：使用者改了它们，页面跟着换月份、换显示的行。
    fn listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 在月份栏里打完字按回车
        let month_input = self.month.read(cx).input().clone();
        cx.subscribe_in(
            &month_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.month_entered(window, cx);
                }
            },
        )
        .detach();
        // 年历里选中一个月：年历只改输入框的文字、不发输入框的事件（程序填值不发事件），所以盯着年月栏自己
        let month = self.month.clone();
        cx.observe_in(&month, window, |this, _, window, cx| {
            this.month_picked(window, cx)
        })
        .detach();
        let department = self.department_pick.entity().clone();
        cx.subscribe_in(
            &department,
            window,
            |this, _, _: &SelectEvent<Vec<String>>, window, cx| this.department_changed(window, cx),
        )
        .detach();
    }

    /// 重新取数：月份清单、这个月的工资表、税额核对、"新建月份"的预填值。第一次打开页面、
    /// 别的页面改了数据、本页改了数据之后都走这里。
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.periods_error = None;
        match self.service.pay_periods() {
            Ok(periods) => self.periods = periods,
            Err(error) => self.periods_error = Some(error.to_string()),
        }
        // 社保自动计算启用没有：页顶的"去启用"指引按它画。取不到（不该发生）就不提示
        self.social_auto_enabled = self
            .service
            .social_auto_status()
            .ok()
            .map(|status| status.enabled);
        self.load_defaults();
        // 第一次打开：停在最新的一个没作废的月份（都作废了就停在最新的那个；一个月都没有时看的是本月）
        if self.displayed.is_none() {
            self.displayed = Some(default_month(&self.periods));
        }
        let Some(month) = self.displayed else {
            return;
        };
        self.load_month(month, window, cx);
        // 核对表开着的时候（本页后台的计算刚做完、别的页面改了数据）它也换成最新的数
        self.refresh_open_tax_check(month, cx);
        // 补差的清单开着的时候也是
        self.refresh_open_adjust_list(cx);
    }

    fn load_defaults(&mut self) {
        match self.service.next_period_defaults() {
            Ok(defaults) => {
                self.defaults = Some(defaults);
                self.defaults_error = None;
            }
            Err(error) => {
                self.defaults = None;
                self.defaults_error = Some(error.to_string());
            }
        }
    }

    /// 取某个月的工资表；取不到时看它建没建过：没建过是空状态，建过才是取数失败。
    fn load_month(&mut self, month: PayMonth, window: &mut Window, cx: &mut Context<Self>) {
        self.displayed = Some(month);
        self.view_error = None;
        self.sync_month_field(window, cx);
        let exists = self.period_exists(month);
        match self.service.payroll(month) {
            Ok(view) => {
                // 税额核对只为横幅和"只看有提醒的行"取；取不到就先不提示那一条
                self.tax = if view.period.status == PeriodStatus::Open {
                    self.service.tax_check(month).ok()
                } else {
                    None
                };
                self.view = Some(view);
            }
            Err(error) => {
                self.view = None;
                self.tax = None;
                if exists {
                    self.view_error = Some(error.to_string());
                }
            }
        }
        self.rebuild_department_pick(window, cx);
        self.push_rows(window, cx);
        cx.notify();
    }

    /// 部门下拉的选项：这个月名单里出现过的部门，按第一次出现的先后；选中的部门这个月没有了就退回"全部"。
    fn rebuild_department_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut names: Vec<String> = Vec::new();
        if let Some(view) = &self.view {
            for line in &view.lines {
                if !line.department.is_empty() && !names.contains(&line.department) {
                    names.push(line.department.clone());
                }
            }
        }
        let mut options: Vec<(String, String)> = vec![(String::new(), "全部".to_string())];
        options.extend(names.into_iter().map(|name| (name.clone(), name)));
        let selected = self.department.clone();
        self.department_pick
            .replace(&options, selected.as_deref(), window, cx);
        self.department = self
            .department_pick
            .code(cx)
            .filter(|code| !code.is_empty());
    }

    /// 把现在的行交给表格：列变了先重建表格；合计行、整表是否只读一起交。
    fn push_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let columns = self
            .view
            .as_ref()
            .map(|view| grid_columns(&view.items, self.shown.as_deref()));
        let Some(columns) = columns else {
            self.lines.clear();
            self.grid.update(cx, |grid, cx| {
                grid.set_rows(Vec::new(), cx);
                grid.set_totals(None, cx);
            });
            return;
        };
        if columns != self.grid_columns {
            self.rebuild_grid(columns, window, cx);
        }
        self.lines = self.filtered_lines();
        let Some(view) = &self.view else {
            return;
        };
        let columns = self.grid_columns.clone();
        let (rows, decorations) = grid_rows(view, &self.lines, &columns);
        let cells = totals(view, &columns);
        let locked = view.period.status != PeriodStatus::Open;
        // 回调按值拿着每一行的记号和"整表是否锁定"，所以行一换就重新交一份
        let painter = cell_painter(&cx.weak_entity(), decorations, locked, &columns);
        let was_locked = self.grid.read(cx).is_read_only();
        self.grid.update(cx, |grid, cx| {
            grid.set_painter(Some(painter), cx);
            grid.set_rows(rows, cx);
            grid.set_totals(cells, cx);
        });
        if locked != was_locked {
            self.grid
                .update(cx, |grid, cx| grid.set_read_only(locked, window, cx));
        }
    }

    /// 按新的列重建表格（组件的列在建表时定死，改列只能重建），并订阅它的事件。绘制回调在交行时一起交
    /// （[`Self::push_rows`]）。编辑、粘贴、撤销、重做的事件在 [`editing`] 里处理。
    fn rebuild_grid(
        &mut self,
        columns: Vec<GridColumn>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.grid_columns = columns;
        self.grid =
            cx.new(|cx| EditableGrid::new(self.grid_columns.clone(), GRID_PREFIX, window, cx));
        let grid = self.grid.clone();
        cx.subscribe_in(&grid, window, |this, _, event: &GridEvent, window, cx| {
            this.on_grid_event(event, window, cx)
        })
        .detach();
        // 底部说明行画的是组件记着的"上一回被拦下的原因"。使用者改了文字、换了一格，组件自己把原因清掉，
        // 页面不知道就还画着旧的那句；所以盯着组件，原因变了（变了才）让页面重画
        cx.observe(&grid, |this, grid, cx| {
            let problem = grid.read(cx).problem();
            if problem != this.shown_problem {
                this.shown_problem = problem;
                cx.notify();
            }
        })
        .detach();
    }

    /// 月份栏的文字跟着正在看的月份走（程序填值不发事件，不会绕回来再切一次月份）。
    fn sync_month_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(month) = self.displayed else {
            return;
        };
        let text = month.display();
        let input = self.month.read(cx).input().clone();
        input.update(cx, |input, cx| input.set_value(text, window, cx));
    }

    /// 经过部门、"只看有提醒的行"筛选之后的行。
    fn filtered_lines(&self) -> Vec<PayLineView> {
        let Some(view) = &self.view else {
            return Vec::new();
        };
        view.lines
            .iter()
            .filter(|line| {
                let in_department = self
                    .department
                    .as_deref()
                    .is_none_or(|department| line.department == department);
                in_department && (!self.only_flagged || self.is_flagged(view, line))
            })
            .cloned()
            .collect()
    }

    /// 这个人带不带提醒：算不出来的、有警告的（实发为负、同一月两段在职）、税额核对里还有没处理差异的。
    fn is_flagged(&self, view: &PayrollView, line: &PayLineView) -> bool {
        view.problems
            .iter()
            .any(|problem| problem.employee == line.employee_id)
            || view
                .warnings
                .iter()
                .any(|warning| warning.employee == line.employee_id)
            || self.tax.as_ref().is_some_and(|tax| {
                tax.rows.iter().any(|row| {
                    row.employee_id == line.employee_id
                        && row.diff_cents.is_some_and(|diff| diff != 0)
                })
            })
    }

    /// 可编辑表格组件发来的事件（界面分册 2.1.4）。校验和写入都在服务层，处理在 [`editing`]：
    /// 一格确认了走 `commit_cell`，粘贴走 `preview_paste`，不在编辑时按 Ctrl+Z / Ctrl+Y 走撤销、重做。
    fn on_grid_event(&mut self, event: &GridEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            GridEvent::Notice(text) => support::warn(text.clone(), window, cx),
            // 组件一批只交一格（单格的确认）；整块粘贴走 `Paste`，不经过这里
            GridEvent::Commit(changes) => {
                if let [change] = changes.as_slice() {
                    self.commit_cell(change, window, cx);
                }
            }
            GridEvent::Paste { plan, .. } => self.preview_paste(plan, window, cx),
            GridEvent::Undo => self.undo(window, cx),
            GridEvent::Redo => self.redo(window, cx),
            // 当前格变了：粘贴的落点由组件自己记着，页面不用管
            GridEvent::Move(_) => {}
        }
        cx.notify();
    }
}

/// 打开页面时停在哪个月：最新的一个没作废的月份，都作废了就是最新的那个。
fn default_month(periods: &[PayPeriodView]) -> PayMonth {
    periods
        .iter()
        .find(|period| period.status != PeriodStatus::Voided)
        .or_else(|| periods.first())
        .map(|period| period.month)
        .unwrap_or_else(|| PayMonth::of(hr_domain::clock::today()))
}

/// 月份栏里的文字认不认得出年月（年月栏的写法：`2027-01`，也认 `2027年1月`）。
fn parse_month(text: &str) -> Option<PayMonth> {
    hr_domain::dates::YearMonth::parse(text).map(PayMonth)
}

// ---------------------------------------------------------------------------
// 月份切换
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// 在月份栏里按了回车：认得出的月份就切过去；认不出提示一句，月份栏退回正在看的那个月。
    fn month_entered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.month_text(cx);
        match parse_month(&text) {
            Some(month) => {
                if self.displayed != Some(month) {
                    self.show_month(month, window, cx);
                }
            }
            None => {
                self.sync_month_field(window, cx);
                if !text.is_empty() {
                    support::warn("月份要写成 2027-01 这样的年月", window, cx);
                }
            }
        }
    }

    /// 年月栏自己有了动静（年历打开、关上、翻年、选中一个月）：文字是一个别的月份就切过去。
    /// 正在打着字的半截（认不出、或者还是原来那个月）不动它。
    fn month_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.month_text(cx);
        if let Some(month) = parse_month(&text)
            && self.displayed != Some(month)
        {
            self.show_month(month, window, cx);
        }
    }

    /// 切到某个月：取数、重画。还没建的月份显示空状态。
    ///
    /// 正在编辑、文字还没确认的那一格先交出来裁定（[`Self::edit_blocks_leaving`]，界面分册 2.1.4）：
    /// 内容合法就先写入再切，有问题就拦住、留在本月。
    pub fn show_month(&mut self, month: PayMonth, window: &mut Window, cx: &mut Context<Self>) {
        if self.displayed != Some(month) && self.edit_blocks_leaving(month, window, cx) {
            return;
        }
        self.exported = None;
        self.calc_error = None;
        self.load_month(month, window, cx);
        cx.notify();
    }

    /// "上个月 / 下个月"按已有的月份跳，不按日历。
    pub(crate) fn step_month(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(month) = self.neighbour(forward) {
            self.show_month(month, window, cx);
        }
    }

    pub(crate) fn can_step(&self, forward: bool) -> bool {
        self.neighbour(forward).is_some()
    }

    /// 已有的月份里，紧挨着正在看的那个月的前一个（更新的）或后一个（更早的）。
    /// 正在看的是还没建的月份时：往新的走是比它大的最小的那个，往旧的走是比它小的最大的那个。
    fn neighbour(&self, forward: bool) -> Option<PayMonth> {
        let displayed = self.displayed?;
        let months = self.periods.iter().map(|period| period.month);
        match self
            .periods
            .iter()
            .position(|period| period.month == displayed)
        {
            // 清单新的在前
            Some(ix) => self
                .periods
                .get(if forward { ix.checked_sub(1)? } else { ix + 1 })
                .map(|period| period.month),
            None if forward => months.filter(|month| *month > displayed).min(),
            None => months.filter(|month| *month < displayed).max(),
        }
    }

    /// 看的是不是最后一个月（含已作废的）：这时标题行才有"新建下个月"。
    pub(crate) fn is_last_month(&self) -> bool {
        self.displayed.is_some_and(|month| {
            self.periods
                .first()
                .is_some_and(|period| period.month == month)
        })
    }

    pub(crate) fn period_exists(&self, month: PayMonth) -> bool {
        self.periods.iter().any(|period| period.month == month)
    }

    /// 正在看的月份还没建、又不早于最后一个已有的月份（中间空着的不能补建，服务层的规矩）：
    /// 这时空状态里才有"新建"按钮。
    pub(crate) fn can_create_displayed(&self) -> bool {
        let Some(month) = self.displayed else {
            return false;
        };
        !self.period_exists(month)
            && self
                .periods
                .first()
                .is_none_or(|latest| month > latest.month)
    }

    /// 空状态里引导按钮的文字（"新建 2027 年 2 月工资表"，月份是服务层预填的下一个月份）；
    /// 不画按钮时是 `None`——这个月份不能补建，或者预填值取不到。界面测试读它核对按钮上的月份。
    pub fn create_offer(&self) -> Option<String> {
        if !self.can_create_displayed() || self.defaults_error.is_some() {
            return None;
        }
        let defaults = self.defaults.as_ref()?;
        Some(format!("新建 {}工资表", month_title(defaults.month)))
    }

    /// 部门下拉选了别的项：重新筛行。
    fn department_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.department = self
            .department_pick
            .code(cx)
            .filter(|code| !code.is_empty());
        self.push_rows(window, cx);
        cx.notify();
    }

    /// 勾上或去掉"只看有提醒的行"。
    pub(crate) fn set_only_flagged(
        &mut self,
        only_flagged: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.only_flagged = only_flagged;
        self.push_rows(window, cx);
        cx.notify();
    }
}

// ---------------------------------------------------------------------------
// 横幅
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// 工具行下面的横幅，从上到下（界面分册 2.1.3）。文字在这里拼好，界面测试读得到。
    /// 两条以上时画面上先只画一行"提醒 N 条，点开看"（[`Self::notice_summary`]），点了"展开"才逐条画；
    /// 这里返回的始终是全部各条。
    ///
    /// 接力的包在这里加按钮：实发为负的"去处理"（`payroll-negative-open`）、税额核对的"去核对"
    /// （`payroll-tax-check-open`，打开 [`Self::open_tax_check`]）、"去工资规则"。
    pub(crate) fn banners(&self) -> Vec<Banner> {
        let mut banners = Vec::new();
        // "新建月份"的入口露在外面的时候（空状态、或看着最后一个月）才提示预填值取不到
        let creating = self.view.is_none() || self.is_last_month();
        if creating && let Some(error) = &self.defaults_error {
            banners.push(Banner {
                id: "payroll-banner-defaults-error",
                kind: BannerKind::Error,
                text: error.clone(),
                action: Some((
                    ("payroll-defaults-go-rules", "去工资规则"),
                    BannerAction::GoRules,
                )),
                dismissible: false,
            });
        }
        if let Some(error) = &self.calc_error {
            banners.push(Banner {
                id: "payroll-banner-calc-error",
                kind: BannerKind::Error,
                text: error.clone(),
                action: Some((("payroll-go-rules", "去工资规则"), BannerAction::GoRules)),
                dismissible: false,
            });
        }
        let Some(view) = &self.view else {
            return banners;
        };
        // 已封账、已作废的月份不画这些横幅
        if view.period.status != PeriodStatus::Open {
            return banners;
        }
        // 没启用社保自动计算的库：六项代扣还是手工录入。低调的一条，收起过一次就不再出现（记进界面设置；S9）
        if self.social_auto_enabled == Some(false) {
            banners.push(Banner {
                id: SOCIAL_DISABLED_BANNER,
                kind: BannerKind::Info,
                text: "六项代扣现在是手工录入；要按缴费基数和比例自动算，请到「社保 → 缴费参数」页启用。"
                    .to_string(),
                action: Some((
                    ("payroll-social-enable-go", "去启用"),
                    BannerAction::GoSocialParams,
                )),
                dismissible: true,
            });
        }
        if view.needs_recalc {
            banners.push(Banner {
                id: "payroll-banner-recalc",
                kind: BannerKind::Warning,
                text: "薪酬标准、扣除记录或参数改过了，表里的结果不是最新的。点「计算」重算。"
                    .to_string(),
                action: None,
                dismissible: false,
            });
        }
        if !view.problems.is_empty() {
            // 一句说清"有几个人、去哪里改"；文字压在一行以内（1366 × 768 下约 66 个汉字），两条常态横幅都占一行，
            // 表格才不至于再矮掉一行
            banners.push(Banner {
                id: "payroll-banner-problems",
                kind: BannerKind::Error,
                text: format!(
                    "有 {} 人算不出来（如没有现行有效的薪酬标准），金额是空的。到「薪酬标准」补上，或到「名单…」重新取名单，再点「计算」。",
                    view.problems.len()
                ),
                action: None,
                dismissible: false,
            });
        }
        let negative = view
            .warnings
            .iter()
            .filter(|warning| {
                warning.kind == hr_app::pay::view::WarningKind::NegativeNet
                    && warning.negative_note.is_empty()
            })
            .count();
        if negative > 0 {
            banners.push(Banner {
                id: "payroll-banner-negative",
                kind: BannerKind::Warning,
                text: format!("有 {negative} 行实发为负还没写处理说明，处理之前不能封账。"),
                action: Some((
                    ("payroll-negative-open", "去处理"),
                    BannerAction::OpenNegative,
                )),
                dismissible: false,
            });
        }
        // 已自动记欠款的行（社保个人部分工资不够扣）：另一种提醒——不拦封账、不用填处理说明（S9）。
        // 它不在上面"要填处理说明"的横幅里：那一条只数 `NegativeNet` 的行
        let charged = view
            .warnings
            .iter()
            .filter(|warning| warning.kind == hr_app::pay::view::WarningKind::ArrearsCharged)
            .count();
        if charged > 0 {
            banners.push(Banner {
                id: "payroll-banner-arrears-charged",
                kind: BannerKind::Warning,
                text: format!(
                    "有 {charged} 人实发为负是社保个人部分工资不够扣造成的，差额已自动记为他们的社保欠款\
                     （单位垫付中），以后月份的工资会自动补扣；这一行不用填处理说明，可以直接封账。"
                ),
                action: None,
                dismissible: true,
            });
        }
        // 本月自动补扣了欠款的人：钱从实发里扣了，金额在补差清单里看（提醒文字不带金额）
        let recovered = view
            .warnings
            .iter()
            .filter(|warning| warning.kind == hr_app::pay::view::WarningKind::ArrearsRecovered)
            .count();
        if recovered > 0 {
            banners.push(Banner {
                id: "payroll-banner-arrears-recovered",
                kind: BannerKind::Warning,
                text: format!(
                    "本月已按欠款余额自动补扣 {recovered} 人，金额见「一次性发放与补差」清单，实发里已经扣掉。"
                ),
                action: None,
                dismissible: true,
            });
        }
        // 本月后面还有同一税款所属期的月份：扣缴端的税额录在后一笔上，本月本来就不录
        let later: Vec<PayMonth> = view
            .shared_tax_periods
            .iter()
            .copied()
            .filter(|month| *month > view.period.month)
            .collect();
        // 本月后面没有同一税款所属期的月份时才有这一条。写什么、哪种颜色在 `tax_check::notice_text` 里按服务层的行
        // 数出来：每一行都对得上才是成功色的"一致"，只录了一部分人写"还有几人没有录入"；这个月没有计发的人时不画
        let notice = if later.is_empty() {
            self.tax
                .as_ref()
                .and_then(|tax| notice_text(tax, &self.uncomputable()))
        } else {
            None
        };
        if let Some((kind, text)) = notice {
            banners.push(Banner {
                id: "payroll-banner-tax-check",
                kind: match kind {
                    TaxNotice::Info => BannerKind::Info,
                    TaxNotice::Warning => BannerKind::Warning,
                    TaxNotice::Success => BannerKind::Success,
                },
                text,
                action: Some((
                    ("payroll-tax-check-open", "去核对"),
                    BannerAction::OpenTaxCheck,
                )),
                dismissible: false,
            });
        } else if !later.is_empty() {
            let months: Vec<String> = later.iter().map(|month| month.display()).collect();
            banners.push(Banner {
                id: "payroll-banner-tax-check",
                kind: BannerKind::Info,
                text: format!(
                    "扣缴端的税额录在后一笔 {} 月上，本月不用录。",
                    months.join("、")
                ),
                // 本月不录，但核对表照样能看（只看自己的数）
                action: Some((
                    ("payroll-tax-check-open", "去核对"),
                    BannerAction::OpenTaxCheck,
                )),
                dismissible: false,
            });
        }
        if !view.shared_tax_periods.is_empty() {
            let others: Vec<String> = view
                .shared_tax_periods
                .iter()
                .map(|month| month.display())
                .collect();
            let mut text = format!(
                "税款所属期 {} 里还有别的编辑中的月份（{}）：这几份工资表合并计税，减除费用只计一次；",
                view.period.tax_period.display(),
                others.join("、")
            );
            // 后面还有同期的月份时，"录在后一笔上"只写在上面那一条里（两条同时出现时不重复）
            if later.is_empty() {
                text.push_str("本月是这一期的最后一笔，扣缴端的税额录在本月上。");
            }
            banners.push(Banner {
                id: "payroll-banner-shared-period",
                kind: BannerKind::Info,
                text,
                action: None,
                dismissible: false,
            });
        }
        // 被收起的横幅不再画（收起只管这个会话：切月份、重取数都不恢复）
        banners.retain(|banner| !self.dismissed_banners.contains(banner.id));
        banners
    }

    /// 本页改了数据：碰一下登记处让别的页面重新取数，自己马上重新取一次（观察者到时还会再取一次，
    /// 多取一次不要紧，胜过让刚改完的页面停在旧数上）。
    fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.reload(window, cx);
    }

    /// 现在能改的月份：正在看的是编辑中的月份时是它，否则 `None`。
    fn open_month(&self) -> Option<PayMonth> {
        self.view
            .as_ref()
            .filter(|view| view.period.status == PeriodStatus::Open)
            .map(|view| view.period.month)
    }
}

// ---------------------------------------------------------------------------
// 新建月份、作废月份
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// 打开"新建工资月份"的对话框（空状态的引导按钮、标题行的"新建下个月…"）。
    /// 预填值取不到时对话框不开：原因和"去工资规则"放在横幅的位置（界面分册 5.1）。
    pub(crate) fn open_new_period(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_defaults();
        if self.defaults_error.is_some() {
            cx.notify();
            return;
        }
        let Some(defaults) = self.defaults.clone() else {
            return;
        };
        // 月份只在库里一个月份都没有时能改（启用月不一定是当月）；之后都是接在最后一个月后面的那一个
        let month_editable = self.periods.is_empty();
        let last_month = self.periods.first().map(|period| period.month);
        let form = cx.new(|cx| PeriodForm::new(defaults, month_editable, last_month, window, cx));
        let page = cx.weak_entity();
        support::form_dialog(
            "新建工资月份",
            px(560.),
            &form,
            ("period-create", "新建", false),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.confirm_new_period(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_period = Some(form);
        cx.notify();
    }

    fn confirm_new_period(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_period.clone() else {
            return;
        };
        // 界面自己先查一遍（哪一项空着、认不出来），问题写到字段下面
        let (month, pay_date, tax_period) = match form.read(cx).read(cx) {
            Ok(values) => values,
            Err(errors) => {
                form.update(cx, |form, cx| form.set_errors(errors, window, cx));
                return;
            }
        };
        match self
            .service
            .create_period(month, pay_date, Some(tax_period))
        {
            Ok(_) => {
                window.close_dialog(cx);
                self.open_period = None;
                self.calc_error = None;
                self.displayed = Some(month);
                self.after_change(window, cx);
                let period = self.view.as_ref().map(|view| &view.period);
                support::success(
                    format!(
                        "已新建 {}工资表：名单 {} 人，计划 {} 发放，税款所属期 {}",
                        month_title(month),
                        period.map_or(0, |period| period.member_count),
                        pay_date,
                        tax_period.display()
                    ),
                    window,
                    cx,
                );
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
        cx.notify();
    }

    /// "作废这个月份…"：要原因，确认键是实心红；只有编辑中的月份有。
    pub(crate) fn open_void(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &self.view else {
            return;
        };
        if view.period.status != PeriodStatus::Open {
            return;
        }
        let month = view.period.month;
        let impact = vec![
            "作废后同一个月不能再建；这个月的名单、手工项、补差记录都留着不删除，只是不能再改、不能计算、不能导出。".to_string(),
            format!(
                "{}工资表，名单 {} 人，手工项 {} 格。",
                month_title(month),
                view.period.member_count,
                manual_cells(view)
            ),
            "已封账的月份不能作废。".to_string(),
            "这次作废（含原因）会记进操作日志。".to_string(),
        ];
        let form =
            cx.new(|cx| support::ReasonForm::new(impact, "例如：建重复了、建错了月份", window, cx));
        let page = cx.weak_entity();
        support::form_dialog(
            "作废这个月份",
            px(560.),
            &form,
            ("void-confirm", "确认作废", true),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.confirm_void(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_void = Some(form);
        cx.notify();
    }

    fn confirm_void(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_void.clone() else {
            return;
        };
        let Some(month) = self.open_month() else {
            return;
        };
        let reason = form.read(cx).reason(cx);
        if reason.is_empty() {
            form.update(cx, |form, cx| {
                form.set_problem("请填写作废的原因，原因会记进操作日志".to_string(), cx)
            });
            return;
        }
        match self.service.void_period(month, &reason) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_void = None;
                self.calc_error = None;
                self.reload(window, cx);
                support::success(format!("已作废 {}工资表", month_title(month)), window, cx);
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
        cx.notify();
    }
}

/// 这个月手工项里有数的格数（只是数数：作废前列影响范围用）。
fn manual_cells(view: &PayrollView) -> usize {
    view.lines
        .iter()
        .map(|line| {
            view.items
                .iter()
                .filter(|item| item.source == PaySource::Manual && item_has_value(line, item))
                .count()
        })
        .sum()
}

fn item_has_value(line: &PayLineView, item: &PayItem) -> bool {
    if item.kind == PayItemKind::Text {
        line.texts
            .get(&item.code)
            .is_some_and(|text| !text.is_empty())
    } else {
        line.amounts.get(&item.code).copied().flatten().is_some()
    }
}

// ---------------------------------------------------------------------------
// 计算、导出
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// "计算"：重算整月。人数多时要一会儿，放在后台线程，期间按钮禁用。
    pub(crate) fn calculate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(month) = self.open_month() else {
            return;
        };
        if self.calculating {
            return;
        }
        let service = Arc::clone(&self.service);
        self.calculating = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.calculate_payroll(month) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| page.calculated(result, window, cx));
        })
        .detach();
    }

    fn calculated(
        &mut self,
        result: Result<CalcReport, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.calculating = false;
        match result {
            Ok(report) => {
                self.calc_error = None;
                self.reload(window, cx);
                let month = self
                    .displayed
                    .map_or_else(|| "这个月".to_string(), month_title);
                let mut text = format!("已计算 {month}工资表：计发 {} 人", report.included);
                if report.problems > 0 {
                    text.push_str(&format!("，{} 人算不出来", report.problems));
                }
                if report.warnings > 0 {
                    text.push_str(&format!("，{} 行有提醒", report.warnings));
                }
                if report.problems > 0 || report.warnings > 0 {
                    support::warn(text, window, cx);
                } else {
                    support::success(text, window, cx);
                }
            }
            Err(error) => {
                // 全月性的错（还没设置某个必需的参数）：服务层这时什么都不写。原因写在横幅的位置，
                // 带着"去工资规则"（界面分册 2.1.3），不弹通知
                self.calc_error = Some(error.to_string());
            }
        }
        cx.notify();
    }

    /// "导出 Excel…"：先让使用者看这次导出什么、选不选身份证号的完整值。
    pub(crate) fn open_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        let Some(view) = &self.view else {
            return;
        };
        let page = cx.weak_entity();
        let lines = export_lines(view);
        let form = cx.new(|_| ExportForm::new(page, lines));
        dialogs::open_export_dialog(&form, window, cx);
        self.open_export = Some(form);
        cx.notify();
    }

    /// 导出对话框里点了"选择保存位置"：问服务层要建议的文件名，弹系统的"另存为"；选到路径后关掉对话框、
    /// 在后台写文件。取消"另存为"时对话框留着，什么都不导。
    pub(crate) fn choose_export_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(month) = self.displayed else {
            return;
        };
        let Some(form) = self.open_export.clone() else {
            return;
        };
        let reveal = form.read(cx).reveal();
        // 建议文件名在"另存为"之前拿到；取不到（月份已经作废……）写在对话框里
        let name = match self.service.export_file_names(month) {
            Ok(names) => format!("{}.xlsx", names.payroll),
            Err(error) => {
                form.update(cx, |form, cx| form.set_problem(error.to_string(), cx));
                return;
            }
        };
        let dir = support::export_dir(&self.service);
        let receiver = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            // 没选到路径（点了取消）：什么都不做
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let _ = this.update_in(cx, |page, window, cx| {
                page.open_export = None;
                window.close_dialog(cx);
                page.export_to(path, reveal, window, cx);
            });
        })
        .detach();
    }

    /// 关掉导出的对话框（"取消"）。
    pub(crate) fn close_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        self.open_export = None;
        cx.notify();
    }

    /// 导出到指定的文件（界面测试直接调，不弹"另存为"）。写文件放在后台线程。
    pub fn export_to(
        &mut self,
        path: PathBuf,
        reveal_sensitive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(month) = self.displayed else {
            return;
        };
        if self.exporting {
            return;
        }
        let service = Arc::clone(&self.service);
        self.exporting = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.export_payroll(month, path, reveal_sensitive) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| page.export_done(result, window, cx));
        })
        .detach();
    }

    fn export_done(
        &mut self,
        result: Result<PayrollExport, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.exporting = false;
        match result {
            Ok(export) => {
                self.exported = Some(export.path.clone());
                let month = self
                    .displayed
                    .map_or_else(|| "这个月".to_string(), month_title);
                support::success(
                    format!(
                        "已导出 {month}工资表：在岗 {} 人、内退（待岗）{} 人",
                        export.on_duty, export.monthly
                    ),
                    window,
                    cx,
                );
            }
            Err(error) => support::failure(format!("导出没有完成：{error}"), window, cx),
        }
        cx.notify();
    }

    /// "工资条…"（WP38）：问服务层要建议的文件名，弹系统的"另存为"，选到路径后在后台写文件。工资条发给每个人自己，
    /// 不放身份证号和银行卡号，没有要选的地方，所以不像工资表导出那样先开确认框；取消"另存为"什么都不做。
    pub(crate) fn open_payslips(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        let Some(month) = self.displayed else {
            return;
        };
        // 建议文件名在"另存为"之前拿到；取不到时直接提示
        let name = match self.service.export_file_names(month) {
            Ok(names) => format!("{}.xlsx", names.pay_slips),
            Err(error) => {
                support::failure(format!("导出没有完成：{error}"), window, cx);
                return;
            }
        };
        let dir = support::export_dir(&self.service);
        let receiver = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            // 没选到路径（点了取消）：什么都不做
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let _ = this.update_in(cx, |page, window, cx| {
                page.export_payslips_to(path, window, cx);
            });
        })
        .detach();
    }

    /// 把工资条写到指定的文件（界面测试直接调，不弹"另存为"）。写文件放在后台线程，和工资表导出共用"正在导出"的状态。
    pub fn export_payslips_to(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(month) = self.displayed else {
            return;
        };
        if self.exporting {
            return;
        }
        let service = Arc::clone(&self.service);
        self.exporting = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.export_pay_slips(month, path) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.payslips_done(result, window, cx)
            });
        })
        .detach();
    }

    /// 工资条写完了：提示几个人；这个月用到了自己加的工资项目时换成提醒——它们不在工资条上（版式只定了预置项目
    /// 排在哪一栏，`hr_app::pay::slips` 的说明）。
    fn payslips_done(
        &mut self,
        result: Result<PaySlipExport, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.exporting = false;
        match result {
            Ok(exported) => {
                self.exported = None;
                let month = self
                    .displayed
                    .map_or_else(|| "这个月".to_string(), month_title);
                let mut text = format!("已导出 {month}工资条：{} 人", exported.people);
                if exported.unlisted.is_empty() {
                    support::success(text, window, cx);
                } else {
                    text.push_str(&format!(
                        "。本月用到了自己加的工资项目「{}」，它们不在工资条上",
                        exported.unlisted.join("」「")
                    ));
                    support::warn(text, window, cx);
                }
                self.slips_exported = Some(exported);
            }
            Err(error) => support::failure(format!("导出没有完成：{error}"), window, cx),
        }
        cx.notify();
    }

    /// "社保明细…"（二期第 2 步 S9）：先让使用者看这次导出什么、选不选身份证号的完整值。
    /// 流程照工资表导出；编辑中、已封账的月份都能导（服务层导的是参保、基数和参数，不读工资表存的格）。
    pub(crate) fn open_social_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        let Some(view) = &self.view else {
            return;
        };
        let lines = vec![
            format!(
                "把 {} 的社保缴费明细导出成 Excel：每人每个险种一行，含缴费基数、单位部分、个人部分和大病固定加项。",
                month_title(view.period.month)
            ),
            "身份证号默认按掩码导出。".to_string(),
        ];
        let page = cx.weak_entity();
        let form = cx.new(|_| SocialExportForm::new(page.clone(), lines));
        open_social_export_dialog(&form, window, cx);
        self.open_social_export = Some(form);
        cx.notify();
    }

    /// 导出确认框里点了"选择保存位置"：问服务层要建议的文件名，弹系统的"另存为"；选到路径后关掉对话框、
    /// 在后台写文件。取消"另存为"时什么都不导（流程照工资表导出）。
    pub(crate) fn choose_social_export_path(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(month) = self.displayed else {
            return;
        };
        let Some(form) = self.open_social_export.clone() else {
            return;
        };
        let reveal = form.read(cx).reveal();
        let name = match self.service.export_file_names(month) {
            Ok(names) => format!("{}.xlsx", names.social_detail),
            Err(error) => {
                form.update(cx, |form, cx| form.set_problem(error.to_string(), cx));
                return;
            }
        };
        let dir = support::export_dir(&self.service);
        let receiver = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            // 没选到路径（点了取消）：什么都不做
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let _ = this.update_in(cx, |page, window, cx| {
                page.open_social_export = None;
                window.close_dialog(cx);
                page.export_social_detail_to(path, reveal, window, cx);
            });
        })
        .detach();
    }

    /// 关掉导出的确认框（"取消"）。
    pub(crate) fn close_social_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        self.open_social_export = None;
        cx.notify();
    }

    /// 把社保缴费明细写到指定的文件（界面测试直接调，不弹"另存为"）。写文件放在后台线程，
    /// 和工资表导出共用"正在导出"的状态。
    pub fn export_social_detail_to(
        &mut self,
        path: PathBuf,
        reveal_sensitive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(month) = self.displayed else {
            return;
        };
        if self.exporting {
            return;
        }
        let service = Arc::clone(&self.service);
        self.exporting = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.export_social_detail(month, path, reveal_sensitive) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.social_export_done(result, window, cx)
            });
        })
        .detach();
    }

    /// 社保缴费明细写完了：完成提示带人数和行数；0 人 0 行（这个月没有参保记录、参数没设置齐）
    /// 不是错误，换成一句提醒。
    fn social_export_done(
        &mut self,
        result: Result<SocialDetailExport, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.exporting = false;
        match result {
            Ok(export) => {
                let month = self
                    .displayed
                    .map_or_else(|| "这个月".to_string(), month_title);
                let notice = if export.employees == 0 {
                    format!("{month}：这个月没有参保记录或参数还没设置齐，导出的明细是空的。")
                } else {
                    format!(
                        "已导出 {month}社保缴费明细：{} 人、{} 行",
                        export.employees, export.rows
                    )
                };
                if export.employees == 0 {
                    support::warn(notice.clone(), window, cx);
                } else {
                    support::success(notice.clone(), window, cx);
                }
                self.social_export_notice = Some(notice);
                self.social_exported = Some(export);
            }
            Err(error) => support::failure(format!("导出没有完成：{error}"), window, cx),
        }
        cx.notify();
    }
}

// ---------------------------------------------------------------------------
// 封账、更正实际发放日期、复算核对（[`close_dialogs`]）
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// 现在能更正发放日期、能复算的月份：正在看的是已封账的月份时是它，否则 `None`。
    fn closed_month(&self) -> Option<PayMonth> {
        self.view
            .as_ref()
            .filter(|view| view.period.status == PeriodStatus::Closed)
            .map(|view| view.period.month)
    }

    /// "封账…"：打开确认框，封账前的检查放在后台做（它要把整月干跑一遍计算；做完之前对话框里只有一行
    /// "正在核对…"，确认键禁用）。只有编辑中的月份有。
    pub(crate) fn open_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self
            .view
            .as_ref()
            .filter(|view| view.period.status == PeriodStatus::Open)
        else {
            return;
        };
        if self.closing {
            return;
        }
        // 确认框里"事实"一块要的东西现在取好：人数、合计、变化和拦住的原因等核对做完由服务层给
        let facts = CloseFacts {
            month: view.period.month,
            tax_period: view.period.tax_period,
            planned_pay_date: view.period.planned_pay_date,
            calculated_at: view.period.calculated_at.clone(),
            operator: self.service.operator().to_string(),
            not_included: view
                .lines
                .iter()
                .filter(|line| !line.included)
                .map(|line| (line.name.clone(), line.off_reason.clone()))
                .collect(),
        };
        let title: SharedString = format!("封账 {}", self.title()).into();
        let page = cx.weak_entity();
        let form = cx.new(|cx| CloseForm::new(page, facts, window, cx));
        close_dialogs::open_close_dialog(&form, &cx.weak_entity(), title, window, cx);
        self.open_close = Some(form.clone());
        self.start_close_check(form, window, cx);
    }

    /// 把封账前的检查放到后台做。
    fn start_close_check(
        &mut self,
        form: Entity<CloseForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let month = form.read(cx).month();
        self.checking_close = Some(form.clone());
        form.update(cx, |form, cx| form.checking(cx));
        let service = Arc::clone(&self.service);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.close_check(month) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.close_checked(form, result, window, cx)
            });
        })
        .detach();
    }

    /// 封账前的检查做完了：确认框还开着才摆上去（使用者已经关掉它，结果就不要了）。
    fn close_checked(
        &mut self,
        form: Entity<CloseForm>,
        result: Result<hr_app::pay::view::CloseCheck, AppError>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.checking_close.as_ref() == Some(&form) {
            self.checking_close = None;
        }
        if self.open_close.as_ref() == Some(&form) {
            form.update(cx, |form, cx| match result {
                Ok(check) => form.set_check(check, cx),
                Err(error) => form.set_failed(error.to_string(), cx),
            });
        }
        cx.notify();
    }

    /// 确认框里的"重新核对"：到别处改过东西回来，把封账前的检查再做一遍。已经填的日期和说明留着。
    pub(crate) fn recheck_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_close.clone() else {
            return;
        };
        if self.closing || self.checking_close.is_some() {
            return;
        }
        self.start_close_check(form, window, cx);
    }

    /// 确认框里的"确认封账"：界面自己先查一遍（日期必填；有人没录扣缴端税额时说明必填），然后调 `close_period`。
    /// 服务层会再查一遍拦住的原因（和封账前的检查是同一段代码）：有就添进确认框、对话框不关；成了就关对话框，
    /// 页面变成已封账的只读样子。
    pub fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_close.clone() else {
            return;
        };
        let Some(month) = self.open_month() else {
            return;
        };
        if form.read(cx).is_busy() {
            return;
        }
        let (pay_date, note) = match form.read(cx).validate(cx) {
            Ok(values) => values,
            Err(errors) => {
                form.update(cx, |form, cx| form.set_errors(errors, window, cx));
                return;
            }
        };
        self.closing = true;
        form.update(cx, |form, cx| form.start_closing(cx));
        let service = Arc::clone(&self.service);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.close_period(month, pay_date, &note) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.close_finished(form, result, window, cx)
            });
        })
        .detach();
    }

    /// 封账的结果回来了。确认框可能已经不在了（封账在后台做的那一会儿被 Esc 关掉）：这时什么都不关，
    /// 只做页面该做的事；确认框还开着，成了才关它。
    fn close_finished(
        &mut self,
        form: Entity<CloseForm>,
        result: Result<CloseReport, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.closing = false;
        let open_form = self.open_close.clone().filter(|open| *open == form);
        match result {
            Ok(report) => {
                if open_form.is_some() {
                    self.open_close = None;
                    window.close_dialog(cx);
                }
                self.calc_error = None;
                self.after_change(window, cx);
                support::success(closed_notice(&report), window, cx);
                if !report.tax_period_matches_pay_date {
                    support::warn(PAY_DATE_OUTSIDE_TAX_PERIOD, window, cx);
                }
            }
            // 服务层又查了一遍、有拦住的原因：什么都不写。添进确认框，对话框不关
            Err(AppError::Issues(issues)) => {
                let texts: Vec<String> = issues
                    .errors
                    .into_iter()
                    .map(|error| error.message)
                    .collect();
                match open_form {
                    Some(form) => form.update(cx, |form, cx| {
                        form.stop_closing(cx);
                        form.add_blockers(texts, cx);
                    }),
                    None => {
                        support::failure(texts.first().cloned().unwrap_or_default(), window, cx)
                    }
                }
            }
            Err(error) => {
                let text = error.to_string();
                match open_form {
                    Some(form) => form.update(cx, |form, cx| {
                        form.stop_closing(cx);
                        form.set_problem(text, cx);
                    }),
                    None => support::failure(format!("封账没有完成：{text}"), window, cx),
                }
            }
        }
        cx.notify();
    }

    /// 确认框里的"取消"。
    pub(crate) fn close_close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            // 封账正在后台做：等它做完（按钮本来也是禁用的，这里是第二道）
            return;
        }
        self.open_close = None;
        window.close_dialog(cx);
        cx.notify();
    }

    /// 确认框被 Esc、点遮罩或右上角的关闭按钮关掉了（组件库的 `on_close`）：对话框已经不在了，
    /// 这里只把页面记着的那一份清掉，不再关一次。
    pub(crate) fn close_dialog_dismissed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.open_close = None;
        cx.notify();
    }

    /// "去封 ×× 月"：关掉确认框，页面切到那个月份（同工具行的月份栏切过去），封账按钮就在标题行上。
    pub(crate) fn go_close_first(
        &mut self,
        month: PayMonth,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing {
            return;
        }
        self.open_close = None;
        window.close_dialog(cx);
        self.show_month(month, window, cx);
    }

    /// "更正实际发放日期…"：已封账的月份才有（编辑中的月份不改计划发放日期，更没有实际发放日期可改）。
    pub(crate) fn open_paydate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self
            .view
            .as_ref()
            .filter(|view| view.period.status == PeriodStatus::Closed)
        else {
            return;
        };
        let title: SharedString = format!("更正实际发放日期：{}", self.title()).into();
        let form = cx.new(|cx| PayDateForm::new(&view.period, window, cx));
        let dialog =
            close_dialogs::open_paydate_dialog(&form, &cx.weak_entity(), title, window, cx);
        self.open_paydate = Some(form);
        self.paydate_dialog = Some(dialog);
        cx.notify();
    }

    /// "更正实际发放日期"里的"取消"。
    pub(crate) fn cancel_pay_date(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_paydate_dialog();
        window.close_dialog(cx);
        cx.notify();
    }

    /// 对话框被 Esc、点遮罩或右上角的关闭按钮关掉了（组件库的 `on_close`）：只清页面记着的那一份。
    pub(crate) fn paydate_dialog_dismissed(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.forget_paydate_dialog();
        cx.notify();
    }

    /// 页面不再记着"更正实际发放日期"的对话框（对话框本身由调用方去关，或者已经关了）。
    fn forget_paydate_dialog(&mut self) {
        self.open_paydate = None;
        self.paydate_dialog = None;
    }

    /// 对话框里的"确认更正"：界面先查日期；归期会变时先过一道确认（第一条是警示、确认键实心红），不变就直接更正。
    pub fn confirm_pay_date(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_paydate.clone() else {
            return;
        };
        if self.closed_month().is_none() {
            return;
        }
        let actual = match form.read(cx).read(cx) {
            Ok(actual) => actual,
            Err(errors) => {
                form.update(cx, |form, cx| form.set_errors(errors, window, cx));
                return;
            }
        };
        let before = form.read(cx).tax_period();
        let after = TaxPeriod::of(actual);
        if after == before {
            self.correct_pay_date(window, cx);
            return;
        }
        let page = cx.weak_entity();
        support::confirm(
            format!(
                "更正 {}工资表的实际发放日期",
                month_title(form.read(cx).month())
            ),
            paydate_impact(before, after),
            "确认更正",
            true,
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.correct_pay_date(window, cx));
                }
            },
            window,
            cx,
        );
    }

    /// 调服务层更正实际发放日期：写成之后关对话框、重新取数（页头的说明行多了"实际 ×× 发放"）。
    /// 不重算、不改任何金额。税款所属期变了时服务层带回来一句说明影响的话，用提醒通知弹出来。
    pub fn correct_pay_date(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_paydate.clone() else {
            return;
        };
        let Some(month) = self.closed_month() else {
            return;
        };
        let Some(actual) = form.read(cx).actual_day(cx) else {
            return;
        };
        match self.service.correct_pay_date(month, actual) {
            Ok(report) => {
                // 上面可能还叠着确认框（它自己会关）：按编号关这一个，`window.close_dialog` 关掉的是最上面那一层
                self.open_paydate = None;
                let dialog = self.paydate_dialog.take();
                match dialog {
                    Some(dialog) => window.close_dialog_by_id(dialog, cx),
                    None => window.close_dialog(cx),
                }
                self.after_change(window, cx);
                if report.note.is_empty() {
                    support::success(paydate_corrected_notice(report.month, actual), window, cx);
                } else {
                    support::warn(report.note, window, cx);
                }
            }
            Err(error) => {
                let text = error.to_string();
                form.update(cx, |form, cx| form.set_problem(text, cx));
            }
        }
        cx.notify();
    }

    /// "复算核对…"：拿快照复算一遍，放在后台做（按钮禁用并画 Spinner）。全部一致弹成功通知，有不一致弹结果对话框。
    /// 已封账的月份才有。
    pub(crate) fn replay_period(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(month) = self.closed_month() else {
            return;
        };
        if self.replaying {
            return;
        }
        let service = Arc::clone(&self.service);
        self.replaying = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.replay_period(month) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| page.replayed(result, window, cx));
        })
        .detach();
    }

    /// 复算的结果回来了（界面测试也直接调它，喂一份结果）：全部一致弹成功通知；有不一致弹结果对话框；
    /// 取不到快照这类错误弹出原因。
    pub fn replayed(
        &mut self,
        result: Result<ReplayReport, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replaying = false;
        match result {
            Ok(report) if report.matched == report.rows => {
                support::success(replay_matched_notice(&report), window, cx);
            }
            Ok(report) => {
                let title: SharedString = format!("复算核对：{}", self.title()).into();
                let form = cx.new(|cx| ReplayForm::new(report, window, cx));
                close_dialogs::open_replay_dialog(&form, &cx.weak_entity(), title, window, cx);
                self.open_replay = Some(form);
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
        cx.notify();
    }

    /// 结果对话框的"关闭"。
    pub(crate) fn close_replay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_replay = None;
        window.close_dialog(cx);
        cx.notify();
    }

    /// 结果对话框被 Esc、点遮罩或右上角的关闭按钮关掉了（组件库的 `on_close`）：只清页面记着的那一份。
    pub(crate) fn replay_dialog_dismissed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.open_replay = None;
        cx.notify();
    }
}

// ---------------------------------------------------------------------------
// 税额核对（对话框在 [`super::tax_check`]，界面分册 5.5）
// ---------------------------------------------------------------------------

/// 读导入文件的那一会儿核对表被关掉、或者月份换了：预览是按原来的月份算的，不弹。提醒一句，回到那个月份再导入一次。
const AGENT_IMPORT_CHANGED_NOTICE: &str = "读文件的那一会儿月份换了，或者核对表关掉了：这份预览没有打开。请回到那个月份、打开税额核对再导入一次。";

/// 逐人把「代扣个人所得税」恢复成系统计算的数（界面分册 5.5）。返回恢复了几人；中途被拒时带上已经恢复的人数和原因
/// （已恢复的不回退——每一次恢复都记了日志，原因写明是谁）。
fn restore_system_tax(
    service: &HrService,
    month: PayMonth,
    employees: &[EmployeeId],
) -> Result<usize, (usize, AppError)> {
    let mut restored = 0;
    for employee in employees {
        service
            .clear_override(month, *employee, pay_item::INCOME_TAX)
            .map_err(|error| (restored, error))?;
        restored += 1;
    }
    Ok(restored)
}

impl PayrollPage {
    /// "税额核对…"（标题行）或横幅上的"去核对"：打开核对表。编辑中的月份能录入、导入、按扣缴端的数改 R、恢复系统数；
    /// 已封账的月份只读查看；已作废的月份没有入口。数据取不到时不开对话框，弹出原因。
    pub(super) fn open_tax_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &self.view else {
            return;
        };
        if view.period.status == PeriodStatus::Voided || self.open_tax_check.is_some() {
            return;
        }
        let month = view.period.month;
        let editable = view.period.status == PeriodStatus::Open;
        let tax = match self.service.tax_check(month) {
            Ok(tax) => tax,
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        let title: SharedString = format!("税额核对 —— {}", self.title()).into();
        // 核对数据、算不出来的人、同期的几个月份打成一份交给对话框（`TaxCheckData::new`）
        let data = TaxCheckData::new(view, tax);
        // 对话框内容里的按钮要找的是页面，不是它自己：先取好页面的弱引用再建视图
        let page = cx.weak_entity();
        let form = cx.new(|cx| TaxCheckForm::new(page, data, editable, window, cx));
        open_tax_check_dialog(&form, &cx.weak_entity(), title, window, cx);
        self.open_tax_check = Some(form);
        cx.notify();
    }

    /// 这个月算不出来的人（服务层的 `problems`）：核对表里他们录了扣缴端数也没有系统数可比，状态写"算不出来"。
    fn uncomputable(&self) -> BTreeSet<EmployeeId> {
        self.view.as_ref().map_or_else(BTreeSet::new, |view| {
            view.problems
                .iter()
                .map(|problem| problem.employee)
                .collect()
        })
    }

    /// 核对表里写完了什么之后（录入、导入、按扣缴端的数改 R、恢复）：碰登记处让别的页面重新取数，自己重新取一次
    /// （横幅上的差异数、"只看有提醒的行"跟着变，开着的核对表由 [`Self::reload`] 顺带换成最新的数），再把开着的
    /// 手工录入的人名单换成最新的（谁录过了变了）。
    fn tax_check_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.after_change(window, cx);
        let Some(check) = self.open_tax_check.clone() else {
            return;
        };
        let Some(entry) = self.open_agent_tax.as_ref() else {
            return;
        };
        let rows: Vec<TaxCheckRow> = check.read(cx).view().rows.clone();
        entry.update(cx, |entry, _| entry.set_people(&rows));
    }

    /// 开着的核对表换成这个月最新的数（页面重新取数之后调）。它不是这个月份的（看着的月份换了）就不动；
    /// 取不到时把原因写在核对表里。
    fn refresh_open_tax_check(&mut self, month: PayMonth, cx: &mut Context<Self>) {
        let Some(form) = self.open_tax_check.clone() else {
            return;
        };
        if form.read(cx).view().month != month {
            return;
        }
        let uncomputable = self.uncomputable();
        match self.service.tax_check(month) {
            Ok(view) => form.update(cx, |form, cx| form.set_view(view, uncomputable, cx)),
            Err(error) => {
                let text = error.to_string();
                form.update(cx, |form, cx| form.set_failure(text, cx));
            }
        }
    }

    /// 服务层拒绝时的话写在核对表里（对话框不关）；核对表已经不在了就弹通知。
    fn tax_check_refused(&mut self, error: AppError, window: &mut Window, cx: &mut Context<Self>) {
        let text = match &error {
            AppError::Issues(issues) => issues
                .errors
                .iter()
                .map(|issue| issue.message.as_str())
                .collect::<Vec<_>>()
                .join("；"),
            _ => error.to_string(),
        };
        match self.open_tax_check.clone() {
            Some(form) => form.update(cx, |form, cx| form.set_problem(text, cx)),
            None => support::failure(text, window, cx),
        }
    }

    /// 读文件、写入、恢复放在后台做的那一会儿：核对表的录入类按钮禁用。
    fn set_agent_tax_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        self.importing_agent_tax = busy;
        if let Some(form) = self.open_tax_check.clone() {
            form.update(cx, |form, cx| form.set_importing(busy, cx));
        }
        cx.notify();
    }

    /// 核对表的"关闭"。
    pub(super) fn close_tax_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tax_check = None;
        window.close_dialog(cx);
        cx.notify();
    }

    /// 核对表被 Esc、点遮罩或右上角的关闭按钮关掉了（组件库的 `on_close`）：对话框已经不在了，
    /// 这里只把页面记着的那一份清掉，不再关一次。
    pub(super) fn tax_check_dismissed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.open_tax_check = None;
        cx.notify();
    }

    /// 核对表的"手工录入…"：叠着打开录入的小对话框，人员默认停在核对表里头一个勾上的人上。
    /// 本月不是这一期的最后一笔时不做（按钮本来就禁用，这里是第二道）。
    pub(super) fn open_agent_tax_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(check) = self.open_tax_check.clone() else {
            return;
        };
        if self.open_month().is_none() || self.open_agent_tax.is_some() {
            return;
        }
        let (people, start, can_enter) = {
            let form = check.read(cx);
            (
                form.people().to_vec(),
                form.first_ticked(),
                form.can_enter(),
            )
        };
        if !can_enter {
            return;
        }
        let form = cx.new(|cx| AgentTaxForm::new(&people, start, window, cx));
        open_agent_tax_dialog(&form, &cx.weak_entity(), window, cx);
        self.open_agent_tax = Some(form);
        cx.notify();
    }

    /// 录入对话框的"取消"。
    pub(super) fn close_agent_tax_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_agent_tax = None;
        window.close_dialog(cx);
        cx.notify();
    }

    /// 录入对话框被 Esc、点遮罩或右上角的关闭按钮关掉了：只清页面记着的那一份。
    pub(super) fn agent_tax_entry_dismissed(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_agent_tax = None;
        cx.notify();
    }

    /// 录入对话框的"保存并录下一人"（金额框里按回车也是它）。
    pub(super) fn save_agent_tax_and_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_agent_tax(false, window, cx);
    }

    /// 录入对话框的"保存"（保存后关掉）。
    pub(super) fn save_agent_tax_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_agent_tax(true, window, cx);
    }

    /// 录入一个人的扣缴端税额：界面自己先查一遍（选没选人、金额认不认得、是不是负数），问题写到字段下面；
    /// 再调 `set_agent_tax`。成了就换成最新的数，接着跳到下一个还没录的人（`close_after` 为假），或者关掉对话框
    /// （为真）；都录完了也关掉。服务层拒绝时它给的每句话按字段写回（每句自带"某（工号）"）。
    pub fn save_agent_tax(
        &mut self,
        close_after: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.open_agent_tax.clone() else {
            return;
        };
        let Some(month) = self.open_month() else {
            return;
        };
        let (employee, cents) = match form.read(cx).read(cx) {
            Ok(values) => values,
            Err(errors) => {
                form.update(cx, |form, cx| form.set_errors(errors, window, cx));
                return;
            }
        };
        let name = form
            .read(cx)
            .name_of(employee)
            .unwrap_or("这个人")
            .to_string();
        match self
            .service
            .set_agent_tax(month, &[(employee, cents)], AgentTaxSource::Typed)
        {
            Ok(_) => {
                self.tax_check_changed(window, cx);
                support::success(format!("已录入{name}的扣缴端税额"), window, cx);
                if close_after {
                    self.close_agent_tax_entry(window, cx);
                } else {
                    // 换成最新的数之后才算得出"下一个还没录的人"
                    let advanced = form.update(cx, |form, cx| form.advance(window, cx));
                    if !advanced {
                        self.close_agent_tax_entry(window, cx);
                        support::success("这个月计发的人的扣缴端税额都录过了", window, cx);
                    }
                }
            }
            Err(AppError::Issues(issues)) => {
                form.update(cx, |form, cx| form.set_issues(issues.errors, window, cx))
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
        cx.notify();
    }

    /// 核对表的"按扣缴端的数改 R…"：先过一道确认（第一条是警示、确认键实心红），列明改哪些人。
    /// 改的是勾上的人里有差异的那些；一个都没有时不做（按钮本来就禁用，这里是第二道）。
    pub(super) fn ask_apply_agent_tax(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_tax_check.clone() else {
            return;
        };
        let rows = form.read(cx).applicable();
        let employees: Vec<EmployeeId> = rows.iter().map(|row| row.employee_id).collect();
        let names: Vec<String> = rows.iter().map(|row| row.name.clone()).collect();
        if employees.is_empty() {
            return;
        }
        let page = cx.weak_entity();
        support::confirm(
            "按扣缴端的数改 R",
            apply_impact(&names),
            "确认修改",
            true,
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.apply_agent_tax(&employees, window, cx));
                }
            },
            window,
            cx,
        );
    }

    /// 确认之后：调 `apply_agent_tax`。成了就把核对表换成最新的数（工资表里对应的格出现铅笔记号、横幅上的差异数
    /// 跟着变），勾选清掉；服务层拒绝（确认之后有什么变了……）时话写在核对表里。
    pub fn apply_agent_tax(
        &mut self,
        employees: &[EmployeeId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(month) = self.open_month() else {
            return;
        };
        if employees.is_empty() {
            return;
        }
        match self.service.apply_agent_tax(month, employees) {
            Ok(count) => {
                if let Some(form) = self.open_tax_check.clone() {
                    form.update(cx, |form, cx| form.clear_ticks(cx));
                }
                self.tax_check_changed(window, cx);
                support::success(
                    format!("已按扣缴端的数修改 {count} 人的代扣个人所得税"),
                    window,
                    cx,
                );
            }
            Err(error) => self.tax_check_refused(error, window, cx),
        }
        cx.notify();
    }

    /// 核对表的"恢复系统数"：先过一道确认（不用红色：这一步是把改过的格改回系统算的数）。恢复的是勾上的人里
    /// 按扣缴端的数改过的那些。
    pub(super) fn ask_restore_system_tax(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_tax_check.clone() else {
            return;
        };
        let rows = form.read(cx).restorable();
        let employees: Vec<EmployeeId> = rows.iter().map(|row| row.employee_id).collect();
        let names: Vec<String> = rows.iter().map(|row| row.name.clone()).collect();
        if employees.is_empty() {
            return;
        }
        let page = cx.weak_entity();
        support::confirm(
            "恢复系统计算的数",
            restore_impact(&names),
            "确认恢复",
            false,
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| {
                        page.restore_system_tax(&employees, window, cx)
                    });
                }
            },
            window,
            cx,
        );
    }

    /// 确认之后：逐人 `clear_override`，放在后台做（每个人都触发一次整月重算，人多时要一会儿）。
    pub fn restore_system_tax(
        &mut self,
        employees: &[EmployeeId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(month) = self.open_month() else {
            return;
        };
        if employees.is_empty() || self.importing_agent_tax {
            return;
        }
        let service = Arc::clone(&self.service);
        let employees: Vec<EmployeeId> = employees.to_vec();
        self.set_agent_tax_busy(true, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { restore_system_tax(&service, month, &employees) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.system_tax_restored(result, window, cx)
            });
        })
        .detach();
    }

    /// 恢复的结果回来了：成了就换成最新的数、勾选清掉；中途被拒时已经恢复的那几个照样算数，原因写在核对表里。
    pub fn system_tax_restored(
        &mut self,
        result: Result<usize, (usize, AppError)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_agent_tax_busy(false, cx);
        match result {
            Ok(count) => {
                if let Some(form) = self.open_tax_check.clone() {
                    form.update(cx, |form, cx| form.clear_ticks(cx));
                }
                self.tax_check_changed(window, cx);
                support::success(
                    format!("已把 {count} 人的个人所得税恢复成系统计算的数"),
                    window,
                    cx,
                );
            }
            Err((restored, error)) => {
                if restored > 0 {
                    self.tax_check_changed(window, cx);
                }
                self.tax_check_refused(error, window, cx);
            }
        }
        cx.notify();
    }

    /// 核对表的"从文件导入…"：系统的"打开"对话框，选一个扣缴端税额文件，在后台读它、取预览。
    pub(super) fn pick_agent_tax_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.agent_tax_can_enter(cx) {
            return;
        }
        let receiver = cx.prompt_for_paths(support::pick_files(false));
        cx.spawn_in(window, async move |this, cx| {
            // 取消选择、或者打不开选择框时什么都不做
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let _ = this.update_in(cx, |page, window, cx| {
                page.import_agent_tax_from(path, window, cx)
            });
        })
        .detach();
    }

    /// 现在能不能读导入的文件：编辑中的月份、本月是这一期的最后一笔、没有别的事正在后台做。
    fn agent_tax_can_enter(&self, cx: &App) -> bool {
        self.open_month().is_some()
            && self
                .open_tax_check
                .as_ref()
                .is_some_and(|form| form.read(cx).can_enter())
    }

    /// 读指定的文件取导入的预览（界面测试直接调，不弹选择框）。读文件放在后台线程。
    pub fn import_agent_tax_from(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(month) = self.open_month() else {
            return;
        };
        if !self.agent_tax_can_enter(cx) {
            return;
        }
        let service = Arc::clone(&self.service);
        let scan_path = path.clone();
        self.agent_import_month = Some(month);
        self.set_agent_tax_busy(true, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.preview_agent_tax_import(month, &scan_path) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.agent_tax_previewed(path, result, window, cx)
            });
        })
        .detach();
    }

    /// 导入的预览取回来了（界面测试也直接调它，喂一份结果）：核对表还开着、还是那个月份时弹出预览对话框；
    /// 读文件的那一会儿核对表关掉了或者月份换了就不弹；读不了文件这类错弹通知。
    pub fn agent_tax_previewed(
        &mut self,
        path: PathBuf,
        result: Result<hr_app::pay::view::AgentTaxImportPreview, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_agent_tax_busy(false, cx);
        let imported_for = self.agent_import_month.take();
        match result {
            Ok(preview) => {
                let still_there = self.open_month().is_some()
                    && self.open_tax_check.is_some()
                    && imported_for.is_none_or(|month| self.open_month() == Some(month));
                if !still_there {
                    support::warn(AGENT_IMPORT_CHANGED_NOTICE, window, cx);
                    return;
                }
                let Some(month) = self.open_month() else {
                    return;
                };
                let form = cx.new(|cx| AgentTaxImportForm::new(month, path, &preview, window, cx));
                open_agent_tax_import_dialog(&form, &cx.weak_entity(), window, cx);
                self.open_agent_import = Some(form);
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
        cx.notify();
    }

    /// 预览里点了"确认导入"：服务层再读一遍文件、先自动备份、只写入"可写入"的行，放在后台做。
    /// 有错误的行时按钮本来就禁用，这里是第二道。
    pub(super) fn confirm_agent_tax_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_agent_import.clone() else {
            return;
        };
        let Some((month, path)) = form.read(cx).pending() else {
            return;
        };
        if !form.read(cx).can_confirm() {
            return;
        }
        let service = Arc::clone(&self.service);
        let pending = form.clone();
        form.update(cx, |form, cx| form.start_applying(cx));
        self.set_agent_tax_busy(true, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.apply_agent_tax_import(month, &path) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.agent_tax_import_finished(pending, result, window, cx)
            });
        })
        .detach();
    }

    /// 导入的结果回来了（界面测试也直接调它，喂一份结果）。预览对话框可能已经被关掉：这时什么都不关，
    /// 只做页面该做的事。成了关掉预览、换成最新的数；被拒时原因写在预览里，对话框不关。
    pub fn agent_tax_import_finished(
        &mut self,
        form: Entity<AgentTaxImportForm>,
        result: Result<usize, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_agent_tax_busy(false, cx);
        let skipped = form.read(cx).skipped_people();
        let still_open = self.open_agent_import.as_ref() == Some(&form);
        match result {
            Ok(written) => {
                if still_open {
                    self.open_agent_import = None;
                    window.close_dialog(cx);
                }
                if let Some(check) = self.open_tax_check.clone() {
                    check.update(cx, |form, cx| form.clear_ticks(cx));
                }
                self.tax_check_changed(window, cx);
                support::success(
                    format!("已导入 {written} 人的扣缴端税额，跳过 {skipped} 人"),
                    window,
                    cx,
                );
            }
            Err(error) => {
                let text = error.to_string();
                match self.open_agent_import.clone() {
                    Some(open) if open == form => open.update(cx, |form, cx| {
                        form.stop_applying(cx);
                        form.set_problem(text, cx);
                    }),
                    None => support::failure(format!("导入没有完成：{text}"), window, cx),
                    Some(_) => {}
                }
            }
        }
        cx.notify();
    }

    /// 关掉导入的预览（"取消"）：什么都不写。
    pub(super) fn close_agent_tax_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_agent_import = None;
        window.close_dialog(cx);
        cx.notify();
    }

    /// 预览被 Esc、点遮罩或右上角的关闭按钮关掉了：只清页面记着的那一份。
    pub(super) fn agent_tax_import_dismissed(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_agent_import = None;
        cx.notify();
    }

    /// 核对表里的"去个税资料"：先把叠着的对话框都关掉，再切到个税资料页（补录扣除等输入）。
    pub(super) fn go_tax_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_all_dialogs(cx);
        self.open_agent_tax = None;
        self.open_agent_import = None;
        self.open_tax_check = None;
        self.nav.go(Go::Page(Page::TaxData), window, cx);
        cx.notify();
    }
}

// ---------------------------------------------------------------------------
// "本月计发"的开关
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// 表格"本月计发"一列的开关被点了。开着的人关掉要选原因（弹小框，确认之前库里不变）；
    /// 关着的人打开不弹框，直接恢复计发。
    fn toggle_included(
        &mut self,
        row: usize,
        checked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(month) = self.open_month() else {
            return;
        };
        let Some(line) = self.lines.get(row).cloned() else {
            return;
        };
        if checked == line.included {
            return;
        }
        if checked {
            match self
                .service
                .set_included(month, line.employee_id, true, "", "")
            {
                Ok(()) => {
                    self.after_change(window, cx);
                    support::success(format!("已恢复{}本月的计发", line.name), window, cx);
                }
                Err(error) => support::failure(error.to_string(), window, cx),
            }
            return;
        }
        let reasons = match self.service.dict_options(codes::dict::PAY_OFF_REASON) {
            Ok(reasons) => reasons,
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        if reasons.is_empty() {
            support::failure(
                "字典「不计发原因」里没有启用的取值，请先到数据字典里加上，再关掉计发。",
                window,
                cx,
            );
            return;
        }
        let form = cx.new(|cx| {
            OffForm::new(
                month,
                line.employee_id,
                line.name.clone(),
                reasons,
                window,
                cx,
            )
        });
        let page = cx.weak_entity();
        support::form_dialog(
            "本月不计发",
            px(560.),
            &form,
            ("off-confirm", "确认不计发", false),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.confirm_off(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_off = Some(form);
        cx.notify();
    }

    fn confirm_off(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_off.clone() else {
            return;
        };
        let reason = form.read(cx).reason(cx);
        let Some(reason) = reason else {
            form.update(cx, |form, cx| {
                form.set_reason_problem("请选择不计发的原因", window, cx)
            });
            return;
        };
        let (month, employee) = form.read(cx).target();
        let name = form.read(cx).name().to_string();
        let note = form.read(cx).note(cx);
        let reason_name = form.read(cx).pick().name(cx);
        match self
            .service
            .set_included(month, employee, false, &reason, &note)
        {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_off = None;
                self.after_change(window, cx);
                support::success(format!("{name}本月不计发（{reason_name}）"), window, cx);
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
        cx.notify();
    }
}

// ---------------------------------------------------------------------------
// 名单：重新取、手工加入、移出
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// "名单…"：打开"名单与核对"（名单和在职名册的差异、重新取名单、手工加入的人）。
    pub(crate) fn open_members(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(month) = self.open_month() else {
            return;
        };
        let page = cx.weak_entity();
        let form = cx.new(|cx| MembersForm::new(page.clone(), month, true, window, cx));
        dialogs::open_members_dialog(&form, &page, window, cx);
        self.open_members = Some(form);
        self.refresh_members_form(window, cx);
        cx.notify();
    }

    /// 关掉"名单与核对"（底部的"关闭"）。
    pub(crate) fn close_members(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        self.open_members = None;
        cx.notify();
    }

    /// 把差异和"手工加入的人"重新取一遍，填进开着的对话框。
    fn refresh_members_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_members.clone() else {
            return;
        };
        let Some(view) = &self.view else {
            return;
        };
        let diff = support::attempt(
            self.service.member_diff(view.period.month),
            None,
            window,
            cx,
        );
        let manual: Vec<PayLineView> = view
            .lines
            .iter()
            .filter(|line| line.joined_by == JoinSource::Manual)
            .cloned()
            .collect();
        form.update(cx, |form, cx| {
            form.set_diff(diff, cx);
            form.set_manual(manual, cx);
        });
    }

    /// "重新取名单"：按档案现在的状态和日期重算这个月的名单，已关掉的计发开关保留。随时可以再取，不弹确认。
    pub(crate) fn refresh_members(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(month) = self.open_month() else {
            return;
        };
        match self.service.refresh_members(month) {
            Ok(report) => {
                let text = format!(
                    "重新取名单：新增 {} 人、移出 {} 人，已关掉的开关保留",
                    report.added.len(),
                    report.removed.len()
                );
                self.after_change(window, cx);
                self.refresh_members_form(window, cx);
                if let Some(form) = self.open_members.clone() {
                    form.update(cx, |form, cx| form.set_refresh(report, cx));
                }
                support::success(text, window, cx);
            }
            Err(error) => {
                let text = error.to_string();
                match self.open_members.clone() {
                    Some(form) => form.update(cx, |form, cx| form.set_problem(text, cx)),
                    None => support::failure(text, window, cx),
                }
            }
        }
        cx.notify();
    }

    /// "加入人员…"：一个可搜索的下拉，选项是档案里不在本月名单里的人。
    pub(crate) fn open_add_member(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &self.view else {
            return;
        };
        let month = view.period.month;
        let listed: Vec<EmployeeId> = view.lines.iter().map(|line| line.employee_id).collect();
        let candidates = match self.service.employees(&EmployeeFilter::default()) {
            Ok(rows) => rows
                .into_iter()
                .filter(|row| !listed.contains(&row.id))
                .collect::<Vec<_>>(),
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        let page = cx.weak_entity();
        let form = cx.new(|cx| AddMemberForm::new(page.clone(), month, &candidates, window, cx));
        let weak = page.clone();
        support::form_dialog(
            "加入人员",
            px(560.),
            &form,
            ("members-add-confirm", "加入", false),
            move |window, cx| {
                if let Some(page) = weak.upgrade() {
                    page.update(cx, |page, cx| page.confirm_add_member(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_add = Some(form);
        cx.notify();
    }

    fn confirm_add_member(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_add.clone() else {
            return;
        };
        let Some(employee) = form.read(cx).selected(cx) else {
            form.update(cx, |form, cx| {
                form.set_problem("请选择要加入的人".to_string(), false, cx)
            });
            return;
        };
        let month = form.read(cx).month();
        match self.service.add_member(month, employee) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_add = None;
                self.after_change(window, cx);
                self.refresh_members_form(window, cx);
                let name = self
                    .view
                    .as_ref()
                    .and_then(|view| view.lines.iter().find(|line| line.employee_id == employee))
                    .map_or_else(|| "这个人".to_string(), |line| line.name.clone());
                support::success(
                    format!(
                        "已把{name}加入 {} 年 {} 月的名单",
                        month.0.year, month.0.month
                    ),
                    window,
                    cx,
                );
            }
            Err(error) => {
                let text = error.to_string();
                // 按状态不进工资表、又没有薪酬标准的：下面多一个"去薪酬标准"（服务层的那句话原文）
                let needs_standard = text == NEEDS_STANDARD;
                form.update(cx, |form, cx| form.set_problem(text, needs_standard, cx));
            }
        }
        cx.notify();
    }

    /// "移出名单…"：只对"手工加入的人"小表里选中的行开放。要原因，确认键是实心红。
    pub(crate) fn ask_remove_member(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(members) = self.open_members.clone() else {
            return;
        };
        let Some(line) = members.read(cx).selected().cloned() else {
            return;
        };
        // 小表只列手工加入的人；按规则进名单的行不能从这里移出
        if line.joined_by != JoinSource::Manual {
            return;
        }
        let month = members.read(cx).month();
        let impact = vec![
            format!(
                "移出后{}不在 {} 年 {} 月的名单里，这个月不计算、不导出。",
                line.name, month.0.year, month.0.month
            ),
            "不改档案里的状态；以后要发再用「加入人员」加回来。".to_string(),
            "之后的「重新取名单」不会把他带回来（规则里以后有了他才会重新激活）。".to_string(),
            "他这个月已经录了的手工项留着不删。".to_string(),
            "这次移出（含原因）会记进操作日志。".to_string(),
        ];
        let form =
            cx.new(|cx| support::ReasonForm::new(impact, "例如：这个人不该手工加入", window, cx));
        let page = cx.weak_entity();
        support::form_dialog(
            "移出名单",
            px(560.),
            &form,
            ("members-remove-confirm", "确认移出", true),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.confirm_remove_member(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_remove = Some(form);
        cx.notify();
    }

    fn confirm_remove_member(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reason_form) = self.open_remove.clone() else {
            return;
        };
        let Some(members) = self.open_members.clone() else {
            return;
        };
        let Some(line) = members.read(cx).selected().cloned() else {
            return;
        };
        let month = members.read(cx).month();
        let reason = reason_form.read(cx).reason(cx);
        if reason.is_empty() {
            reason_form.update(cx, |form, cx| {
                form.set_problem("请填写移出的原因，原因会记进操作日志".to_string(), cx)
            });
            return;
        }
        match self.service.remove_member(month, line.employee_id, &reason) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_remove = None;
                self.after_change(window, cx);
                self.refresh_members_form(window, cx);
                support::success(
                    format!(
                        "已把{}移出 {} 年 {} 月的名单",
                        line.name, month.0.year, month.0.month
                    ),
                    window,
                    cx,
                );
            }
            Err(error) => {
                // 服务层拒绝：确认框收掉，原因写在"移出名单"按钮下面（界面分册 2.1.6）
                let text = error.to_string();
                window.close_dialog(cx);
                self.open_remove = None;
                members.update(cx, |form, cx| form.set_remove_problem(text, cx));
            }
        }
        cx.notify();
    }

    /// "加入人员"被拒、又确实要发：去薪酬标准给这个人登记。先把叠着的对话框都关掉。
    pub(crate) fn leave_for_salary_standards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let employee = self
            .open_add
            .as_ref()
            .and_then(|form| form.read(cx).selected(cx));
        window.close_all_dialogs(cx);
        self.open_add = None;
        self.open_members = None;
        match employee {
            Some(employee) => self.nav.go(Go::SalaryStandard(employee), window, cx),
            None => self.nav.go(Go::Page(Page::SalaryStandards), window, cx),
        }
        cx.notify();
    }
}

/// 服务层拒绝"加入人员"时的那一种：这个人按状态不进工资表、又没有薪酬标准（`add_member` 的话原文）。
/// 界面靠这句话认出要在下拉框下面多放一个"去薪酬标准"。
const NEEDS_STANDARD: &str =
    "这个人按状态不进工资表，也没有现行有效的薪酬标准；确实要发请先到薪酬标准里登记";

// ---------------------------------------------------------------------------
// 选择列、实发为负、跳转
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// "选择列…"：勾上哪些列、先后如何。确定后记进界面设置，随备份保存。
    pub(crate) fn open_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &self.view else {
            return;
        };
        let choices = column_choices(&view.items);
        let shown = self.shown.clone();
        let form = cx.new(|_| PayColumnsForm::new(choices, shown.as_deref()));
        let page = cx.weak_entity();
        support::form_dialog(
            "选择列",
            px(720.),
            &form,
            ("payroll-columns-save", "确定", false),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.save_columns(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_columns = Some(form);
        cx.notify();
    }

    fn save_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_columns.clone() else {
            return;
        };
        let keys = form.read(cx).shown_keys();
        match self
            .service
            .set_setting(dialogs::COLUMNS_SETTING, &encode_column_keys(&keys))
        {
            Ok(()) => {
                self.shown = Some(keys);
                window.close_dialog(cx);
                self.open_columns = None;
                self.push_rows(window, cx);
                support::success("已记住显示的列", window, cx);
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
        cx.notify();
    }

    /// 横幅上的"去处理"：打开实发为负的处理说明。
    pub(crate) fn open_negative(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &self.view else {
            return;
        };
        let month = view.period.month;
        let rows = negative_rows(view);
        if rows.is_empty() {
            return;
        }
        let page = cx.weak_entity();
        let form = cx.new(|cx| NegativeForm::new(page.clone(), month, rows, window, cx));
        dialogs::open_negative_dialog(&form, &page, window, cx);
        self.open_negative = Some(form);
        cx.notify();
    }

    /// 关掉"实发为负的处理说明"（底部的"关闭"）。
    pub(crate) fn close_negative(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        self.open_negative = None;
        cx.notify();
    }

    /// 保存某一行的处理说明。说明空着就地提示；存上之后对话框开着，换成最新的行。
    pub(crate) fn save_negative_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_negative.clone() else {
            return;
        };
        let Some((month, employee, note)) = form.read(cx).target(cx) else {
            return;
        };
        if note.is_empty() {
            form.update(cx, |form, cx| {
                form.set_problem("请写明是怎么处理的，说明会记进操作日志", window, cx)
            });
            return;
        }
        match self.service.set_negative_note(month, employee, &note) {
            Ok(()) => {
                self.reload(window, cx);
                let rows = self.view.as_ref().map(negative_rows).unwrap_or_default();
                form.update(cx, |form, cx| form.set_rows(rows, window, cx));
                support::success("已保存处理说明", window, cx);
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
        cx.notify();
    }

    /// 横幅上的"去工资规则"。
    pub(crate) fn go_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.nav.go(Go::Page(Page::PayRules), window, cx);
    }

    /// 没启用自动计算的指引条上的"去启用"：切到"社保 → 缴费参数"页。
    pub(crate) fn go_social_params(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.nav.go(Go::Page(Page::SocialParams), window, cx);
    }

    /// 收起一条可收起的横幅（提示条上的关闭按钮）。这个会话里不再画它；
    /// 没启用自动计算的"去启用"指引条另外记进界面设置（[`SOCIAL_HINT_SETTING`]），以后打开也不再出现，
    /// 直到使用者启用了自动计算——1366 × 768 下工资表只露出三行数据，一条每次启动都回来的提示太占地方
    /// （2026-12-26 合并 S9 时改）。
    pub(crate) fn dismiss_banner(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if !self.dismissed_banners.insert(id) {
            return;
        }
        if id == SOCIAL_DISABLED_BANNER {
            let _unused = self.service.set_setting(SOCIAL_HINT_SETTING, "1");
        }
        cx.notify();
    }

    /// 展开 / 收起提醒（收成一行的那条横幅右端的按钮）。只管这个会话：重新打开页面又从收起开始。
    pub(crate) fn toggle_notices(&mut self, cx: &mut Context<Self>) {
        self.notices_expanded = !self.notices_expanded;
        cx.notify();
    }

    /// 界面测试用：把提醒展开（等于点了一下"展开"；已经展开的就不动）。
    pub fn expand_notices(&mut self, cx: &mut Context<Self>) {
        if !self.notices_expanded {
            self.toggle_notices(cx);
        }
    }

    /// 提醒此刻是不是展开的。提醒不到两条时它们本来就逐条画、没有收起的那一行，这个值不起作用。
    pub fn notices_expanded(&self) -> bool {
        self.notices_expanded
    }

    /// 收成一行的那条横幅：颜色跟着最要紧的一条提醒，文字只说有几条（展开之后那一句换成"收起"）。
    /// 各条的正文、按钮都还在各自的横幅上，展开才画。
    fn notice_summary(&self, banners: &[Banner]) -> Banner {
        let kind = banners
            .iter()
            .map(|banner| banner.kind)
            .max_by_key(|kind| kind.severity())
            .unwrap_or(BannerKind::Info);
        let errors = banners
            .iter()
            .filter(|banner| banner.kind == BannerKind::Error)
            .count();
        let text = if self.notices_expanded {
            format!("提醒 {} 条。", banners.len())
        } else if errors > 0 {
            format!(
                "提醒 {} 条，其中 {errors} 条是错误，点开看。",
                banners.len()
            )
        } else {
            format!("提醒 {} 条，点开看。", banners.len())
        };
        Banner {
            id: NOTICES_BANNER,
            kind,
            text,
            action: Some((
                (
                    "payroll-notices-toggle",
                    if self.notices_expanded {
                        "收起"
                    } else {
                        "展开"
                    },
                ),
                BannerAction::ToggleNotices,
            )),
            dismissible: false,
        }
    }
}

/// 提醒收成一行时那条横幅的编号（展开之后它留在最上面，按钮换成"收起"）。
pub(crate) const NOTICES_BANNER: &str = "payroll-notices";

/// 没启用自动计算的指引条的编号。
pub(crate) const SOCIAL_DISABLED_BANNER: &str = "payroll-banner-social-disabled";
/// 指引条收起过没有（"1" = 收起过），存在界面设置里。
const SOCIAL_HINT_SETTING: &str = "ui.payroll.social_hint_dismissed";

/// 开页面时先看界面设置：指引条收起过就不再画。
fn dismissed_banners_of(service: &HrService) -> BTreeSet<&'static str> {
    let dismissed = service
        .setting(SOCIAL_HINT_SETTING)
        .ok()
        .flatten()
        .is_some_and(|text| text.trim() == "1");
    let mut set = BTreeSet::new();
    if dismissed {
        set.insert(SOCIAL_DISABLED_BANNER);
    }
    set
}

// ---------------------------------------------------------------------------
// 社保计算格的覆盖与恢复（二期第 2 步 S9；对话框在 [`social_override`]）
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// 表格里选中的格对应的社保计算项（K / M / O / 大病 / P 的公式项）：工具条的"改为手工数…"
    /// 按它出现。编辑中的月份、本月计发的人才算数；没有选中格、选中的不是社保计算列时是 `None`。
    pub(crate) fn selected_social_cell(&self, cx: &App) -> Option<SocialCell> {
        let view = self.view.as_ref()?;
        if view.period.status != PeriodStatus::Open {
            return None;
        }
        let (row, col) = self.grid.read(cx).selected_cell(cx)?;
        let line = self.lines.get(row)?;
        // 不计发的人没有可改的计算项（服务层也拦）
        if !line.included {
            return None;
        }
        let column = self.grid_columns.get(col)?;
        let item = view.items.iter().find(|item| item.code == column.key)?;
        // 当时的来源是"公式"、公式槽是五个社保槽之一：没启用的库里它们还是手工项，直接在表里改
        if item.source != PaySource::Formula {
            return None;
        }
        if !item
            .formula
            .is_some_and(|formula| PayFormula::SOCIAL_SLOTS.contains(&formula))
        {
            return None;
        }
        let overridden = line.overrides.iter().any(|code| code == &item.code);
        Some(SocialCell {
            month: view.period.month,
            employee: line.employee_id,
            employee_no: line.employee_no.clone(),
            name: line.name.clone(),
            item_code: item.code.clone(),
            item_label: item.name.clone(),
            system_cents: line.system.get(&item.code).copied().flatten(),
            current_cents: line.amounts.get(&item.code).copied().flatten(),
            overridden,
        })
    }

    /// 工具条的"改为手工数…"：打开覆盖对话框（哪个人、哪一项、系统数，加手工数和原因）。
    pub fn open_social_override(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cell) = self.selected_social_cell(cx) else {
            return;
        };
        if self.open_social_override.is_some() {
            return;
        }
        let page = cx.weak_entity();
        let form = cx.new(|cx| SocialOverrideForm::new(cell, window, cx));
        open_social_override_dialog(&form, &page, window, cx);
        self.open_social_override = Some(form);
        cx.notify();
    }

    /// 覆盖对话框的"保存"：界面先查必填（手工数、原因），再调 `override_social`。
    /// 成了关掉对话框、重新取数（那一格出现"改过"的记号）；服务层拒绝时话留在对话框里。
    pub fn save_social_override(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_social_override.clone() else {
            return;
        };
        let Some(month) = self.open_month() else {
            return;
        };
        let Some((_month, employee, item_code)) = form.read(cx).target() else {
            return;
        };
        let Some((cents, reason)) = form.update(cx, |form, cx| form.validate(cx)) else {
            return;
        };
        let (name, label) = form.read(cx).labels();
        match self
            .service
            .override_social(month, employee, &item_code, Some(cents), &reason)
        {
            Ok(_) => {
                window.close_dialog(cx);
                self.open_social_override = None;
                self.after_change(window, cx);
                support::success(format!("已把{name}的「{label}」改为手工数"), window, cx);
            }
            Err(error) => {
                let text = error.to_string();
                form.update(cx, |form, cx| form.set_problem(text, cx));
            }
        }
        cx.notify();
    }

    /// 工具条的"恢复系统数…"：先过一道确认（不用红色：这一步是把改过的格改回系统算的数），
    /// 原因必填（服务层 `override_social` 收 `None` 时也要原因、记日志）。
    pub fn open_social_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cell) = self.selected_social_cell(cx) else {
            return;
        };
        if self.open_social_restore.is_some() {
            return;
        }
        let impact = vec![
            format!(
                "把 {}（{}）的「{}」恢复成系统算的数{}。",
                cell.name,
                cell.employee_no,
                cell.item_label,
                cell.system_cents.map_or_else(
                    || "（这个人当前算不出来，恢复之后这一格是空的）".to_string(),
                    |cents| format!("（系统数 {}）", amount_text(Some(cents)))
                )
            ),
            "生效的数、社保合计、个税和实发都按系统数重算。".to_string(),
            "这次恢复（含原因）会记进操作日志。".to_string(),
        ];
        let form = cx.new(|cx| {
            support::ReasonForm::calm(impact, "例如：改错了，要回到系统算的数", window, cx)
        });
        let page = cx.weak_entity();
        support::form_dialog(
            "恢复系统数",
            px(560.),
            &form,
            ("social-restore-confirm", "恢复系统数", false),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.confirm_social_restore(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_social_restore = Some(form);
        cx.notify();
    }

    /// "恢复系统数"的确认：原因空着就地提示；恢复调 `override_social(.., None, 原因)`，
    /// 成了关掉对话框、重新取数（那一格的"改过"记号消失）。
    pub fn confirm_social_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reason_form) = self.open_social_restore.clone() else {
            return;
        };
        let Some(cell) = self.selected_social_cell(cx) else {
            return;
        };
        let reason = reason_form.read(cx).reason(cx);
        if reason.is_empty() {
            reason_form.update(cx, |form, cx| {
                form.set_problem("请填写原因，原因会记进操作日志".to_string(), cx)
            });
            return;
        }
        match self.service.override_social(
            cell.month,
            cell.employee,
            &cell.item_code,
            None,
            &reason,
        ) {
            Ok(_) => {
                window.close_dialog(cx);
                self.open_social_restore = None;
                self.after_change(window, cx);
                support::success(
                    format!(
                        "已把{}（{}）的「{}」恢复成系统算的数",
                        cell.name, cell.employee_no, cell.item_label
                    ),
                    window,
                    cx,
                );
            }
            Err(error) => {
                let text = error.to_string();
                reason_form.update(cx, |form, cx| form.set_problem(text, cx));
            }
        }
        cx.notify();
    }
}

/// 这个月实发为负的行（`PayrollView.warnings` 里那一种），原样排。
fn negative_rows(view: &PayrollView) -> Vec<PayWarningView> {
    view.warnings
        .iter()
        .filter(|warning| warning.kind == WarningKind::NegativeNet)
        .cloned()
        .collect()
}

// ---------------------------------------------------------------------------
// 一次性发放与补差（对话框在 [`super::adjustment`]，界面分册 5.3）
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// 工具行的"一次性发放…"：打开这个月的清单（编辑中的月份才有入口）。清单开着的时候不再开一个。
    pub(crate) fn open_adjust_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(month) = self.open_month() else {
            return;
        };
        if self.open_adjust_list.is_some() {
            return;
        }
        let page = cx.weak_entity();
        let form = cx.new(|cx| AdjustListForm::new(page.clone(), month, window, cx));
        open_adjust_list_dialog(&form, &page, window, cx);
        self.open_adjust_list = Some(form);
        self.refresh_open_adjust_list(cx);
        cx.notify();
    }

    /// 可以关联的月份：全部工资月份对着服务层给的"月份 ↔ 编号"翻出来（"原月份"存的是编号）。
    /// 月份清单现取、不用页面上存着的那一份：存着的那份要等页面重新取数才更新，别的途径新建的月份在这里也要认得。
    fn adjustment_origins(&self) -> Result<Vec<OriginMonth>, AppError> {
        let ids = self.service.pay_period_ids()?;
        let periods = self.service.pay_periods()?;
        Ok(origin_months(&periods, &ids))
    }

    /// 记录关联的是哪个月（通知、确认框里写"关联某月"用）；翻不出来是 `None`。
    fn origin_month_of(&self, origin_period_id: Option<PayPeriodId>) -> Option<PayMonth> {
        self.adjustment_origins()
            .unwrap_or_default()
            .into_iter()
            .find(|origin| Some(origin.id) == origin_period_id)
            .map(|origin| origin.month)
    }

    /// 开着的清单换成这个月最新的数（打开时、登记 / 修改 / 作废之后、页面重新取数之后调）。取不到时把原因写在清单里。
    fn refresh_open_adjust_list(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.open_adjust_list.clone() else {
            return;
        };
        let loaded = self
            .service
            .adjustments(form.read(cx).month())
            .and_then(|rows| self.adjustment_origins().map(|origins| (rows, origins)));
        match loaded {
            Ok((rows, origins)) => form.update(cx, |form, cx| form.set_rows(rows, &origins, cx)),
            Err(error) => form.update(cx, |form, cx| form.set_failure(error.to_string(), cx)),
        }
    }

    /// 清单的"关闭"。
    pub(crate) fn close_adjust_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        self.open_adjust_list = None;
        cx.notify();
    }

    /// 清单被 Esc、点遮罩或右上角的关闭按钮关掉了（组件库的 `on_close`）：对话框已经不在了，
    /// 这里只把页面记着的那一份清掉，不再关一次。
    pub(crate) fn adjust_list_dismissed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.open_adjust_list = None;
        cx.notify();
    }

    /// 清单的"新增…"：叠着打开空白的登记表单。不管清单里选中了哪一笔（作废之后那一行仍是选中的）——
    /// 带原值打开的是"修改…"（[`Self::open_adjust_form`]）。
    pub(crate) fn open_new_adjust_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_adjust_form(None, window, cx);
    }

    /// 清单的"修改…"：选中一笔之后打开同一个表单，各项带原值，人员锁定成那一笔的人。
    /// 没选中、或者选中的是作废过的，什么都不做（按钮本来就灰着，这里是第二道）。
    pub(crate) fn open_adjust_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editing = self
            .open_adjust_list
            .as_ref()
            .and_then(|list| list.read(cx).selected().cloned());
        match editing {
            Some(row) if !row.record.voided => self.show_adjust_form(Some(&row), window, cx),
            _ => {}
        }
    }

    /// 打开登记 / 修改的表单（叠在清单上面）；`editing` 给了就是修改这一笔。表单已经开着的时候不再开一个。
    fn show_adjust_form(
        &mut self,
        editing: Option<&AdjustmentRow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(list) = self.open_adjust_list.clone() else {
            return;
        };
        let Some(view) = &self.view else {
            return;
        };
        if self.open_adjust_form.is_some() {
            return;
        }
        let origins = match self.adjustment_origins() {
            Ok(origins) => origins,
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        let month = list.read(cx).month();
        let page = cx.weak_entity();
        let form = cx.new(|cx| {
            AdjustForm::new(
                page.clone(),
                month,
                &view.lines,
                &origins,
                editing,
                window,
                cx,
            )
        });
        open_adjust_form_dialog(&form, &page, window, cx);
        self.open_adjust_form = Some(form);
        cx.notify();
    }

    /// 表单的"取消"。
    pub(crate) fn close_adjust_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        self.open_adjust_form = None;
        cx.notify();
    }

    /// 表单被 Esc、点遮罩或右上角的关闭按钮关掉了：只把页面记着的那一份清掉。
    pub(crate) fn adjust_form_dismissed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.open_adjust_form = None;
        cx.notify();
    }

    /// 表单的"登记"：先在界面上查必填（问题写回表单、光标跳到第一个出错的字段），再放后台写。
    /// 新增走整批的 `save_adjustments`（只选一个人也是它），修改走 `save_adjustment`；登记的那一会儿确认键禁用并画转圈。
    pub(crate) fn save_adjustment_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_adjust_form.clone() else {
            return;
        };
        if self.saving_adjustment {
            return;
        }
        let Some(month) = self.open_month() else {
            return;
        };
        let draft = match form.read(cx).read(cx) {
            Ok(draft) => draft,
            Err(errors) => {
                form.update(cx, |form, cx| form.set_errors(errors, window, cx));
                return;
            }
        };
        let origin = self.origin_month_of(draft.template.origin_period_id);
        let service = Arc::clone(&self.service);
        let editing = form.read(cx).editing().cloned();
        let saved = draft.clone();
        self.saving_adjustment = true;
        form.update(cx, |form, cx| form.set_saving(true, cx));
        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    match &editing {
                        // 修改：所属月份和人沿用记录上的，只换内容
                        Some(editing) => {
                            let mut record = editing.record.clone();
                            draft.apply_to(&mut record);
                            service.save_adjustment(&mut record).map(|()| 1usize)
                        }
                        None => service.save_adjustments(month, &draft.template, &draft.employees),
                    }
                })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.adjustment_saved(saved, origin, outcome, window, cx)
            });
        })
        .detach();
        cx.notify();
    }

    /// 后台登记的结果回来了：成了关掉两个对话框、重新取数（表格跟着换）、通知；被拒时话写回表单
    /// （整批被拒的人标在人员下面并从选中里去掉），对话框留着。登记的那一会儿表单被关掉了（按了 Esc）就只通知。
    fn adjustment_saved(
        &mut self,
        draft: AdjustmentDraft,
        origin: Option<PayMonth>,
        outcome: Result<usize, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saving_adjustment = false;
        if let Some(form) = self.open_adjust_form.clone() {
            form.update(cx, |form, cx| form.set_saving(false, cx));
        }
        let template = &draft.template;
        match outcome {
            Ok(count) => {
                // 表单在上面一层：它还在，先关它
                if self.open_adjust_form.is_some() {
                    window.close_dialog(cx);
                    self.open_adjust_form = None;
                }
                if self.open_adjust_list.is_some() {
                    window.close_dialog(cx);
                    self.open_adjust_list = None;
                }
                self.after_change(window, cx);
                let notice = match &draft.editing {
                    Some(editing) => changed_notice(
                        &editing.name,
                        template.kind,
                        template.tax_method,
                        template.category,
                        origin,
                    ),
                    None => {
                        // 只登记一个人时通知里写他的名字
                        let name = if count == 1 {
                            draft.employees.first().copied().and_then(|employee| {
                                self.view.as_ref().and_then(|view| {
                                    view.lines
                                        .iter()
                                        .find(|line| line.employee_id == employee)
                                        .map(|line| line.name.clone())
                                })
                            })
                        } else {
                            None
                        };
                        registered_notice(
                            count,
                            name.as_deref(),
                            template.kind,
                            template.tax_method,
                            template.category,
                            origin,
                        )
                    }
                };
                support::success(notice, window, cx);
            }
            Err(AppError::Issues(issues)) => {
                let text = join_issues(&issues.errors);
                match self.open_adjust_form.clone() {
                    Some(form) => {
                        form.update(cx, |form, cx| form.set_issues(issues.errors, window, cx))
                    }
                    None => support::failure(text, window, cx),
                }
            }
            Err(error) => {
                let text = error.to_string();
                match self.open_adjust_form.clone() {
                    Some(form) => form.update(cx, |form, cx| form.set_problem(text, cx)),
                    None => support::failure(text, window, cx),
                }
            }
        }
        cx.notify();
    }

    /// 清单的"作废…"：要原因，确认键是实心红。影响范围三条见 [`void_impact`]。
    /// 系统生成的"补扣欠款"（`auto`）不能在这里作废——它随每次重算对账、不再需要的会被重算
    /// 作废掉；按钮本来就灰着，这里是第二道（二期第 2 步 S9）。
    pub(crate) fn ask_void_adjustment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.open_adjust_list.clone() else {
            return;
        };
        let Some(row) = list.read(cx).selected().cloned() else {
            return;
        };
        // 作废过的不能再作废（按钮本来就灰着，这里是第二道）
        if row.record.voided {
            return;
        }
        if row.auto {
            return;
        }
        let origin = self.origin_month_of(row.record.origin_period_id);
        let form = cx.new(|cx| {
            support::ReasonForm::new(
                void_impact(&row.name, row.record.kind, origin),
                "例如：登记错了",
                window,
                cx,
            )
        });
        let page = cx.weak_entity();
        support::form_dialog(
            "作废这笔补差",
            px(560.),
            &form,
            ("adjust-void-confirm", "确认作废", true),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.confirm_void_adjustment(window, cx));
                }
            },
            window,
            cx,
        );
        self.open_adjust_void = Some(form);
        cx.notify();
    }

    /// 确认作废：原因空着就地提示；作废之后关掉确认框、重新取数（这一笔在清单里变成"已作废"，表格跟着重算的数换）。
    fn confirm_void_adjustment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reason_form) = self.open_adjust_void.clone() else {
            return;
        };
        let Some(list) = self.open_adjust_list.clone() else {
            return;
        };
        let Some(row) = list.read(cx).selected().cloned() else {
            return;
        };
        let reason = reason_form.read(cx).reason(cx);
        if reason.is_empty() {
            reason_form.update(cx, |form, cx| {
                form.set_problem("请填写作废的原因，原因会记进操作日志".to_string(), cx)
            });
            return;
        }
        match self.service.void_adjustment(row.record.id, &reason) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_adjust_void = None;
                self.after_change(window, cx);
                support::success(
                    format!("已作废{}的{}", row.name, row.record.kind.label()),
                    window,
                    cx,
                );
            }
            Err(error) => {
                // 服务层拒绝：确认框收掉，原因写在清单里
                let text = error.to_string();
                window.close_dialog(cx);
                self.open_adjust_void = None;
                list.update(cx, |form, cx| form.set_problem(text, cx));
            }
        }
        cx.notify();
    }
}

/// 几条校验问题拼成一句通知（表单已经不在了、没法逐栏写回的时候用）。
fn join_issues(errors: &[hr_domain::DomainError]) -> String {
    errors
        .iter()
        .map(|error| error.message.as_str())
        .collect::<Vec<_>>()
        .join("；")
}

// ---------------------------------------------------------------------------
// 界面测试读状态
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// 正在看哪个月（还没建的月份也算）。
    pub fn displayed_month(&self) -> Option<PayMonth> {
        self.displayed
    }

    /// 此刻工具行下面每一条横幅的编号和文字，从上到下（界面测试读它核对提示）。
    pub fn banner_texts(&self) -> Vec<(&'static str, String)> {
        self.banners()
            .iter()
            .map(|banner| (banner.id, banner.text.clone()))
            .collect()
    }

    /// 收成一行时那一行的文字（"提醒 N 条，点开看。"，展开之后是"提醒 N 条。"）；
    /// 提醒不到两条、没有这一行时是 `None`（界面测试读它核对）。
    pub fn notice_summary_text(&self) -> Option<String> {
        let banners = self.banners();
        (banners.len() >= 2).then(|| self.notice_summary(&banners).text)
    }

    /// 没启用自动计算的指引条是不是已经收起过（这个会话里，或者以前收起过、记在界面设置里）。
    pub fn guide_banner_dismissed(&self) -> bool {
        self.dismissed_banners.contains(SOCIAL_DISABLED_BANNER)
    }

    /// 表格组件（量高度、读格子用）。
    pub fn grid(&self) -> &Entity<EditableGrid> {
        &self.grid
    }

    /// 这个月的工资表数据；还没建时是 `None`。
    pub fn view(&self) -> Option<&PayrollView> {
        self.view.as_ref()
    }

    /// 表格里现在显示的行（经过部门、"只看有提醒的行"筛选之后），下标同表格的行。
    pub fn lines(&self) -> &[PayLineView] {
        &self.lines
    }

    /// 某个人现在显示在第几行（按姓名找）；不在显示的行里是 `None`。
    pub fn row_of(&self, name: &str) -> Option<usize> {
        self.lines.iter().position(|line| line.name == name)
    }

    /// 月份栏里的文字。
    pub fn month_text(&self, cx: &App) -> String {
        self.month
            .read(cx)
            .input()
            .read(cx)
            .value()
            .trim()
            .to_string()
    }

    /// 现在表格的列（项目编码）的清单，按先后；固定四列在前。
    pub fn column_keys(&self) -> Vec<String> {
        self.grid_columns
            .iter()
            .map(|column| column.key.clone())
            .collect()
    }

    /// 选中的部门名称；"全部"是 `None`。
    pub fn department(&self) -> Option<&str> {
        self.department.as_deref()
    }

    /// 按名称选中部门（界面测试用）；没有这个部门时下拉停在"全部"。
    pub fn set_department(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.department_pick.select(name, window, cx);
        self.department_changed(window, cx);
    }

    /// 是否勾着"只看有提醒的行"。
    pub fn only_flagged(&self) -> bool {
        self.only_flagged
    }

    /// 这个月的工资表取数失败的原因；月份清单取不到时是那一条。
    pub fn load_error(&self) -> Option<&str> {
        self.view_error.as_deref().or(self.periods_error.as_deref())
    }

    /// 点「计算」时服务层报的全月性的错（现在还挂在横幅上的那一条）。
    pub fn calc_error(&self) -> Option<&str> {
        self.calc_error.as_deref()
    }

    /// "新建月份"的预填值取不到的原因。
    pub fn defaults_error(&self) -> Option<&str> {
        self.defaults_error.as_deref()
    }

    /// 最近一次导出到的文件。
    pub fn exported(&self) -> Option<&Path> {
        self.exported.as_deref()
    }

    /// 最近一次导出工资条的结果（写完才有）。
    pub fn slips_exported(&self) -> Option<&PaySlipExport> {
        self.slips_exported.as_ref()
    }

    /// 正在后台计算、导出、做封账前的检查、封账或复算；读扣缴端税额的导入文件、写入它、恢复系统数，以及
    /// 登记 / 修改一笔补差的那一会儿也算。
    pub fn busy(&self) -> bool {
        self.calculating
            || self.exporting
            || self.checking_close.is_some()
            || self.closing
            || self.replaying
            || self.importing_agent_tax
            || self.saving_adjustment
    }

    /// 打开着的"新建工资月份"对话框。
    pub fn period_form(&self) -> Option<&Entity<PeriodForm>> {
        self.open_period.as_ref()
    }

    /// 打开着的"本月不计发"对话框。
    pub fn off_form(&self) -> Option<&Entity<OffForm>> {
        self.open_off.as_ref()
    }

    /// 打开着的"名单与核对"对话框。
    pub fn members_form(&self) -> Option<&Entity<MembersForm>> {
        self.open_members.as_ref()
    }

    /// 打开着的"加入人员"对话框。
    pub fn add_form(&self) -> Option<&Entity<AddMemberForm>> {
        self.open_add.as_ref()
    }

    /// 打开着的"移出名单"确认框。
    pub fn remove_form(&self) -> Option<&Entity<support::ReasonForm>> {
        self.open_remove.as_ref()
    }

    /// 打开着的"选择列"对话框。
    pub fn columns_form(&self) -> Option<&Entity<PayColumnsForm>> {
        self.open_columns.as_ref()
    }

    /// 打开着的导出对话框。
    pub fn export_form(&self) -> Option<&Entity<ExportForm>> {
        self.open_export.as_ref()
    }

    /// 打开着的"作废这个月份"确认框。
    pub fn void_form(&self) -> Option<&Entity<support::ReasonForm>> {
        self.open_void.as_ref()
    }

    /// 打开着的"实发为负的处理说明"对话框。
    pub fn negative_form(&self) -> Option<&Entity<NegativeForm>> {
        self.open_negative.as_ref()
    }

    /// 打开着的封账确认框。
    pub fn close_form(&self) -> Option<&Entity<CloseForm>> {
        self.open_close.as_ref()
    }

    /// 打开着的"更正实际发放日期"对话框。
    pub fn paydate_form(&self) -> Option<&Entity<PayDateForm>> {
        self.open_paydate.as_ref()
    }

    /// 打开着的复算核对结果对话框（有不一致时才弹）。
    pub fn replay_form(&self) -> Option<&Entity<ReplayForm>> {
        self.open_replay.as_ref()
    }

    /// 正在后台复算。
    pub fn replaying(&self) -> bool {
        self.replaying
    }

    /// 打开着的税额核对（核对表）。
    pub fn tax_check_form(&self) -> Option<&Entity<TaxCheckForm>> {
        self.open_tax_check.as_ref()
    }

    /// 打开着的"手工录入扣缴端税额"（叠在核对表上面）。
    pub fn agent_tax_form(&self) -> Option<&Entity<AgentTaxForm>> {
        self.open_agent_tax.as_ref()
    }

    /// 打开着的扣缴端税额导入的预览（叠在核对表上面）。
    pub fn agent_tax_import_form(&self) -> Option<&Entity<AgentTaxImportForm>> {
        self.open_agent_import.as_ref()
    }

    /// 正在后台读扣缴端税额的导入文件、写入它，或者恢复系统数。
    pub fn importing_agent_tax(&self) -> bool {
        self.importing_agent_tax
    }

    /// 打开着的"一次性发放与补差"清单。
    pub fn adjust_list_form(&self) -> Option<&Entity<AdjustListForm>> {
        self.open_adjust_list.as_ref()
    }

    /// 打开着的登记 / 修改一笔补差的表单（叠在清单上面）。
    pub fn adjust_form(&self) -> Option<&Entity<AdjustForm>> {
        self.open_adjust_form.as_ref()
    }

    /// 打开着的"作废这笔补差"确认框。
    pub fn adjust_void_form(&self) -> Option<&Entity<support::ReasonForm>> {
        self.open_adjust_void.as_ref()
    }

    /// 正在后台登记 / 修改一笔补差。
    pub fn saving_adjustment(&self) -> bool {
        self.saving_adjustment
    }

    /// 打开着的"改为手工数"对话框（二期第 2 步 S9；界面测试读它填数、读就地提示）。
    pub fn social_override_form(&self) -> Option<&Entity<SocialOverrideForm>> {
        self.open_social_override.as_ref()
    }

    /// 打开着的"恢复系统数"确认框（界面测试读它填原因）。
    pub fn social_restore_form(&self) -> Option<&Entity<support::ReasonForm>> {
        self.open_social_restore.as_ref()
    }

    /// 打开着的"导出社保缴费明细"确认框。
    pub fn social_export_form(&self) -> Option<&Entity<SocialExportForm>> {
        self.open_social_export.as_ref()
    }

    /// 最近一次导出社保缴费明细的结果（写完才有）。
    pub fn social_exported(&self) -> Option<&SocialDetailExport> {
        self.social_exported.as_ref()
    }

    /// 最近一次导出社保缴费明细完成时弹的那句提示（通知条本身读不到文字，界面测试读它）。
    pub fn social_export_notice(&self) -> Option<&str> {
        self.social_export_notice.as_deref()
    }
}
