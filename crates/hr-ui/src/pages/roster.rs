//! 四张花名册页：在职、离职、内退、未正式入职。四页是同一个页面配不同的名册类型。
//!
//! 选截止日 → 选列 → 预览 → 导出 Excel（设计方案 5.6 节、8.3 节）。每一行由服务层按截止日
//! 算好（`HrService::roster`），这里只摆出来。预览里敏感列一律是掩码；导出完整值要单独勾选、
//! 二次确认，并记进操作日志（服务层记）。选过的列和拖出来的列宽存成这张名册的"我的视图"，
//! 下次打开还是这样。
//!
//! 画面在 [`view`] 子模块里，选列对话框在 [`columns_form`]。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::{App, AppContext, Context, Entity, Window};

use hr_app::{AppError, HrService, Roster, RosterKind, RosterView};
use hr_domain::civil::Date;
use hr_domain::roster::{RosterCell, RosterColumn};
use hr_domain::{clock, dates};

use crate::grid::{self, Align, GridCell, GridColumn, GridTable};
use crate::pages::DetailTab;
use crate::support::{
    self, Bridge, DataHub, DateFieldState, FormReader, Go, Navigator, form_dialog,
};
use crate::table_fit;

mod columns_form;
mod view;
use columns_form::ColumnsForm;

/// 右对齐的列：序号、年龄、月数和金额。
fn align_of(key: &str) -> Align {
    if matches!(
        key,
        "seq"
            | "age"
            | "months_to_retirement"
            | "severance_amount"
            | "allowance_before_tax"
            | "allowance_after_tax"
    ) {
        Align::Right
    } else {
        Align::Left
    }
}

/// 一列的默认基准宽度（"我的视图"里没记宽度时用）：长文字的列放宽，其余按表头的说明估。
/// `label` 是这一列在界面上的说明（两层表头的会写全）。
fn default_width(column: &RosterColumn, label: &str) -> f32 {
    match column.key {
        "remark" | "address" | "contact" | "severance_note" | "full_time_school"
        | "in_service_school" | "assessments" | "reason" | "titles" | "certificates" => 200.,
        "name" => 96.,
        "department" | "position" | "unit" => 120.,
        "id_number" => 180.,
        "seq" => 64.,
        _ => {
            let chars = label.chars().count() as f32;
            (chars * 14. + 28.).clamp(76., 190.)
        }
    }
}

/// "我的视图"里记的列对应到名册全部列里的下标；没保存过视图时是全部列。
fn resolve(view: &RosterView, columns: &[RosterColumn]) -> Vec<usize> {
    if view.columns.is_empty() {
        return (0..columns.len()).collect();
    }
    view.columns
        .iter()
        .filter_map(|key| columns.iter().position(|column| column.key == key))
        .collect()
}

/// 名册的一格摆进表格。
fn cell_of(value: &RosterCell) -> GridCell {
    match value {
        RosterCell::Text(text) => GridCell::text(text.clone()),
        RosterCell::Integer(_) | RosterCell::Cents(_) => GridCell::number(value.display()),
    }
}

/// 导出对话框一开始所在的文件夹：当前用户的"文档"文件夹，没有就用数据目录。
fn export_dir(service: &HrService) -> PathBuf {
    let documents = std::env::var_os("USERPROFILE")
        .map(|home| PathBuf::from(home).join("Documents"))
        .filter(|dir| dir.is_dir());
    documents.unwrap_or_else(|| service.data_dir().to_path_buf())
}

/// 一张名册对应的页面。
pub(crate) fn page_of(kind: RosterKind) -> crate::nav::Page {
    match kind {
        RosterKind::Active => crate::nav::Page::RosterActive,
        RosterKind::Left => crate::nav::Page::RosterLeft,
        RosterKind::EarlyRetired => crate::nav::Page::RosterEarlyRetired,
        RosterKind::NotJoined => crate::nav::Page::RosterNotJoined,
    }
}

/// 名册页。四张名册各建一个，只是 `kind` 不同。
pub struct RosterPage {
    kind: RosterKind,
    service: Arc<HrService>,
    nav: Navigator,
    /// 截止日：能直接输入，也能点日历按钮选。
    cutoff: Entity<DateFieldState>,
    /// 导出时把相邻的同部门单元格合并成一格。
    merge_departments: bool,
    /// 导出敏感列的完整值。
    reveal_sensitive: bool,
    /// 现在的"我的视图"。
    view: RosterView,
    /// 名册的全部列。
    columns: Vec<RosterColumn>,
    /// 显示的列在 `columns` 里的下标，按显示顺序。
    shown: Vec<usize>,
    roster: Option<Roster>,
    table: Entity<TableState<GridTable>>,
    /// 打开中的选列对话框。
    open_columns: Option<Entity<ColumnsForm>>,
    /// 正在后台导出。
    busy: bool,
    /// 最近一次导出到的文件。
    exported: Option<PathBuf>,
    /// 截止日写错之类的问题，留在筛选区里。
    problem: Option<String>,
    load_error: Option<String>,
}

impl RosterPage {
    pub fn new(
        kind: RosterKind,
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = service.roster_view(kind).ok().flatten().unwrap_or_default();
        let columns = service.roster_columns(kind).unwrap_or_default();
        let shown = resolve(&view, &columns);
        let cutoff_input = cx
            .new(|cx| InputState::new(window, cx).default_value(dates::format_day(clock::today())));
        let cutoff = cx.new(|_| DateFieldState::wrap(cutoff_input));
        let cutoff_input = cutoff.read(cx).input().clone();
        cx.subscribe_in(
            &cutoff_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                // 在截止日框里按回车等于点"应用"
                if let InputEvent::PressEnter { .. } = event {
                    this.apply_cutoff(window, cx);
                }
            },
        )
        .detach();
        // 别的页面改了员工档案，或者"我的视图"页把这张名册的视图恢复了默认
        cx.observe_in(hub, window, |this, _, window, cx| {
            this.external_change(window, cx)
        })
        .detach();
        let table = grid::new_table(Vec::new(), true, window, cx);
        let mut page = Self {
            kind,
            service,
            nav: Navigator::default(),
            cutoff,
            merge_departments: false,
            reveal_sensitive: false,
            view,
            columns,
            shown,
            roster: None,
            table,
            open_columns: None,
            busy: false,
            exported: None,
            problem: None,
            load_error: None,
        };
        page.rebuild_table(window, cx);
        page.reload(window, cx);
        page
    }

    /// 外壳建好之后登记跳转通道：点一行到这个人的档案。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    /// 按现在的显示列重建表格。列数或顺序会变，每次重建比改现有表格省事；
    /// 旧表格的订阅随旧表格一起丢掉。
    fn rebuild_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let columns: Vec<GridColumn> = self
            .shown
            .iter()
            .map(|&ix| {
                let column = &self.columns[ix];
                let label = support::roster_label(&self.columns, ix);
                let base = self
                    .view
                    .widths
                    .get(column.key)
                    .map_or_else(|| default_width(column, &label), |width| *width as f32);
                GridColumn::titled(column.key, label, base, align_of(column.key))
            })
            .collect();
        let table = grid::new_table(columns, true, window, cx);
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, window, cx| {
            this.on_table_event(event, window, cx);
        })
        .detach();
        self.table = table;
        self.show_rows(cx);
    }

    /// 把名册的行摆进表格。
    fn show_rows(&self, cx: &mut App) {
        let rows: Vec<Vec<GridCell>> = self
            .roster
            .as_ref()
            .map(|roster| {
                roster
                    .rows
                    .iter()
                    .map(|row| {
                        self.shown
                            .iter()
                            .map(|&ix| row.get(ix).map(cell_of).unwrap_or(GridCell::Empty))
                            .collect()
                    })
                    .collect()
            })
            .unwrap_or_default();
        grid::show_rows(&self.table, rows, cx);
    }

    fn on_table_event(&mut self, event: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TableEvent::SelectRow(row_ix) => self.open(*row_ix, window, cx),
            // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(&self.table, widths, cx);
                self.remember_widths(window, cx);
            }
            _ => {}
        }
    }

    /// 把各列现在的基准宽度存进"我的视图"；存不成时说明原因。
    fn remember_widths(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bases = self.table.read(cx).delegate().base_widths();
        for (&ix, base) in self.shown.iter().zip(bases) {
            if let Some(column) = self.columns.get(ix) {
                self.view
                    .widths
                    .insert(column.key.to_string(), f64::from(base));
            }
        }
        if let Err(error) = self.service.save_roster_view(self.kind, &self.view) {
            support::failure(format!("列宽没有记住：{error}"), window, cx);
        }
    }

    // --- 取数与筛选 -----------------------------------------------------------

    /// 数据变了（别的页面改了员工档案，或者视图在别处被恢复默认）：视图跟着存下来的走，
    /// 再重新取名册。
    fn external_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Ok(Some(saved)) = self.service.roster_view(self.kind)
            && saved != self.view
        {
            self.view = saved;
            self.shown = resolve(&self.view, &self.columns);
            self.rebuild_table(window, cx);
        }
        self.reload(window, cx);
    }

    /// 按截止日重新取名册。
    pub fn reload(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.load_error = None;
        let cutoff = match self.cutoff_date(cx) {
            Ok(cutoff) => cutoff,
            Err(problem) => {
                // 日期写错时保留上一次的名册，只在筛选区里提示
                self.problem = Some(problem);
                cx.notify();
                return;
            }
        };
        match self.service.roster(self.kind, cutoff, false) {
            Ok(roster) => {
                self.problem = None;
                self.columns = roster.columns.clone();
                self.roster = Some(roster);
                self.show_rows(cx);
            }
            Err(error) => self.load_error = Some(error.to_string()),
        }
        cx.notify();
    }

    /// 截止日输入框里的日期；写错时给出问题说明。留空按今天。
    fn cutoff_date(&self, cx: &App) -> Result<Date, String> {
        let mut reader = FormReader::new(cx);
        let date = reader.day(self.cutoff.read(cx).input(), "cutoff", "截止日");
        match reader.errors.into_iter().next() {
            Some((_, problem)) => Err(problem),
            None => Ok(date.unwrap_or_else(clock::today)),
        }
    }

    /// 改截止日输入框里的文字（界面测试用）；要再"应用"才重新取名册。
    pub fn set_cutoff(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.cutoff.read(cx).input().clone();
        input.update(cx, |input, cx| input.set_value(text, window, cx));
    }

    /// 点"应用"：按输入框里的截止日重新取名册。
    pub fn apply_cutoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload(window, cx);
    }

    /// 导出时是否合并同部门的单元格。
    pub fn set_merge_departments(&mut self, merge: bool, cx: &mut Context<Self>) {
        self.merge_departments = merge;
        cx.notify();
    }

    /// 导出时是否写敏感列的完整值。
    pub fn set_reveal_sensitive(&mut self, reveal: bool, cx: &mut Context<Self>) {
        self.reveal_sensitive = reveal;
        cx.notify();
    }

    // --- 选列与"我的视图" -------------------------------------------------------

    /// 打开选列对话框（卡片右上角）。
    pub fn open_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown: Vec<String> = self
            .shown
            .iter()
            .map(|&ix| self.columns[ix].key.to_string())
            .collect();
        let form = cx.new(|_| ColumnsForm::new(&self.columns, &shown));
        let page = cx.entity();
        self.open_columns = Some(form.clone());
        form_dialog(
            "选择要显示的列",
            view::COLUMNS_DIALOG_WIDTH,
            &form,
            ("roster-columns-save", "保存为我的视图", false),
            move |window, cx| {
                page.update(cx, |page, cx| page.save_columns(window, cx));
            },
            window,
            cx,
        );
    }

    /// 选列对话框里点确认：按勾上的列保存"我的视图"，关掉对话框，重画表格。
    fn save_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.open_columns else {
            return;
        };
        let mut view = self.view.clone();
        view.columns = form.read(cx).shown_keys();
        if let Err(error) = self.service.save_roster_view(self.kind, &view) {
            // 没存上就留在对话框里，使用者还能再试
            support::failure(format!("视图没有保存：{error}"), window, cx);
            return;
        }
        self.open_columns = None;
        window.close_dialog(cx);
        self.view = view;
        self.shown = resolve(&self.view, &self.columns);
        self.rebuild_table(window, cx);
        cx.notify();
    }

    /// 恢复成全部列、默认宽度："我的视图"页的"恢复默认"用。
    pub fn reset_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = RosterView::default();
        if let Err(error) = self.service.save_roster_view(self.kind, &view) {
            support::failure(format!("视图没有保存：{error}"), window, cx);
            return;
        }
        self.view = view;
        self.shown = resolve(&self.view, &self.columns);
        self.rebuild_table(window, cx);
        cx.notify();
    }

    // --- 导出 -------------------------------------------------------------------

    /// 点"导出 Excel"：先列清这次导出什么（敏感信息是否完整值），确认后再选保存位置。
    pub fn ask_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.roster.is_none() {
            return;
        }
        let page = cx.entity();
        support::confirm(
            "导出 Excel",
            self.export_lines(),
            if self.reveal_sensitive {
                "导出完整值"
            } else {
                "选择保存位置"
            },
            self.reveal_sensitive,
            move |window, cx| {
                page.update(cx, |page, cx| page.pick_export_path(window, cx));
            },
            window,
            cx,
        );
    }

    /// 这次导出的内容，一条一行。
    fn export_lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "{}，共 {} 人、{} 列。",
            self.title(),
            self.people_count(),
            self.shown.len()
        )];
        if self.reveal_sensitive {
            lines.push(
                "身份证号、地址、补偿金额等敏感信息导出完整值。文件请妥善保管；这次导出会记进操作日志。"
                    .to_string(),
            );
        } else {
            lines.push("身份证号、地址、补偿金额等敏感信息按掩码导出。".to_string());
        }
        if self.merge_departments {
            lines.push("相邻的同部门单元格合并成一格，和原表格一样（不便于筛选）。".to_string());
        }
        lines
    }

    /// 系统弹出"另存为"对话框，选好位置后在后台写文件；取消时什么都不做。
    fn pick_export_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .cutoff_date(cx)
            .map_err(AppError::message)
            .and_then(|_| {
                self.file_name()
                    .ok_or_else(|| AppError::message("还没有名册可以导出"))
            })
            .map(|name| (export_dir(&self.service), format!("{name}.xlsx")));
        let (dir, name) = match target {
            Ok(target) => target,
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        let receiver = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let _ = this.update_in(cx, |page, window, cx| page.export_to(path, window, cx));
        })
        .detach();
    }

    /// 导出的文件名（不含扩展名），服务层按"公司简称 + 名册名称 + 日期"的规则生成。
    fn file_name(&self) -> Option<String> {
        self.roster.as_ref().map(|roster| roster.file_name.clone())
    }

    /// 导出到指定的文件（界面测试直接调，不弹"另存为"）。写文件放在后台线程。
    pub fn export_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let cutoff = match self.cutoff_date(cx) {
            Ok(cutoff) => cutoff,
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
                return;
            }
        };
        let service = Arc::clone(&self.service);
        let (kind, reveal, merge) = (self.kind, self.reveal_sensitive, self.merge_departments);
        let columns = self.shown.clone();
        let target = path.clone();
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        service.export_roster(kind, cutoff, path, reveal, merge, &columns)
                    })
                    .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.export_done(result, target, window, cx)
            });
        })
        .detach();
    }

    fn export_done(
        &mut self,
        result: Result<Roster, AppError>,
        target: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(roster) => {
                self.exported = Some(target.clone());
                support::success(
                    format!("已导出 {} 人到 {}", roster.rows.len(), target.display()),
                    window,
                    cx,
                );
            }
            Err(error) => support::failure(format!("导出没有完成：{error}"), window, cx),
        }
        cx.notify();
    }

    // --- 界面测试读状态 ---------------------------------------------------------

    /// 点表里第 `row_ix` 行：到这个人的档案。
    pub fn open(&mut self, row_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self
            .roster
            .as_ref()
            .and_then(|roster| roster.people.get(row_ix))
        {
            self.nav.go(Go::Employee(*id, DetailTab::Basic), window, cx);
        }
    }

    /// 名册标题（服务层按截止日生成）；还没取到名册时是名册的名称。
    pub fn title(&self) -> String {
        self.roster
            .as_ref()
            .map(|roster| roster.title.clone())
            .unwrap_or_else(|| self.kind.name().to_string())
    }

    /// 名册里的人数。
    pub fn people_count(&self) -> usize {
        self.roster
            .as_ref()
            .map(|roster| roster.rows.len())
            .unwrap_or_default()
    }

    /// 预览表第 `row_ix` 行、表头为 `header` 的那一格的文字（界面测试用）；没有时是 `None`。
    pub fn cell(&self, row_ix: usize, header: &str) -> Option<String> {
        let ix = self
            .shown
            .iter()
            .copied()
            .find(|ix| self.columns[*ix].header == header)?;
        let value = self.roster.as_ref()?.rows.get(row_ix)?.get(ix)?;
        Some(value.display())
    }

    /// 现在显示的列的说明，按显示顺序。
    pub fn shown_headers(&self) -> Vec<String> {
        self.shown
            .iter()
            .map(|&ix| support::roster_label(&self.columns, ix))
            .collect()
    }

    /// 现在的"我的视图"里记下的列；没保存过时是空的。
    pub fn view_columns(&self) -> Vec<String> {
        self.view.columns.clone()
    }

    /// 截止日输入框里的文字。
    pub fn cutoff_text(&self, cx: &App) -> String {
        self.cutoff
            .read(cx)
            .input()
            .read(cx)
            .value()
            .trim()
            .to_string()
    }

    /// 此刻的问题说明（例如截止日写错）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 取数失败的原因。
    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    /// 最近一次导出到的文件。
    pub fn exported(&self) -> Option<&Path> {
        self.exported.as_deref()
    }

    /// 是否正在后台导出。
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// 导出时是否写敏感列的完整值。
    pub fn reveal_sensitive(&self) -> bool {
        self.reveal_sensitive
    }

    /// 打开中的选列对话框（界面测试用）。
    pub fn columns_form(&self) -> Option<&Entity<ColumnsForm>> {
        self.open_columns.as_ref()
    }
}
