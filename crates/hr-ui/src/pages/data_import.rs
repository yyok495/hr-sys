//! 数据导入页：把现有的花名册（Excel 文件）导进系统的五步向导（设计方案 8.1 节）。
//!
//! 选文件 → 字段对应 → 标准化说明 → 校验与预览 → 确认写入。读文件、认列、标准化、校验、写入
//! 都在服务层（`hr_app` 的 `import` 模块），这一页只负责收集使用者的选择、把每一步的结果摆出来，
//! 并在写入之前二次确认。文件是使用者自己的花名册：只在本机读取，内容不进日志。
//!
//! 画面在 [`view`] 子模块里。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::{App, Context, Entity, Window};

use hr_app::{
    AppError, HrService, ImportPlan, ImportPreview, ImportResult, OnExisting, PreviewRow,
    RosterKind, RowAction, ScannedSheet, ScannedWorkbook, SheetPlan,
};
use hr_domain::roster::RosterColumn;

use crate::grid::{self, GridCell, GridColumn, GridTable, TagKind};
use crate::support::{self, Bridge, Choice, DataHub, Go, Navigator};

mod view;

/// 向导的五步，下标就是步号。
pub const STEPS: [&str; 5] = ["选文件", "字段对应", "标准化说明", "校验与预览", "确认写入"];

/// 下拉里"不导入""（未填）"这一项的编码。
const NONE: &str = "";

/// 校验结果表的列。
const PREVIEW_COLUMNS: [GridColumn; 6] = [
    GridColumn::new("sheet", "工作表", 96.),
    GridColumn::right("row", "行号", 56.),
    GridColumn::new("name", "姓名", 84.),
    GridColumn::new("employee_no", "工号", 100.),
    GridColumn::new("action", "处理", 72.),
    GridColumn::new("issues", "错误与提醒", 300.),
];

/// "身份证号已经在库里的人怎么办"的三个选项。
const EXISTING_OPTIONS: [(&str, &str); 3] = [
    ("reject", "报错，留给我决定"),
    ("update", "更新已有档案（表里空着的项保留原值）"),
    ("skip", "跳过这一行，不动已有档案"),
];

/// 有错误的行、又没勾"自动新增"时的一句提醒：空库里还没有部门、职务时，最常见的错误就是这个。
const ADD_MISSING_HINT: &str =
    "如果是因为部门、职务、职级、取值库里还没有，勾上「自动新增」就会重新校验。";

/// 校验的错误和提醒里会用到、却不是名册某一列的字段在画面上的名称。
const IMPORT_ONLY_LABELS: [(&str, &str); 1] = [("contract", "合同")];

/// 第一步列出来的一个工作表：它对应哪张名册，文件里的每一列对应名册的哪一列。
pub struct SheetChoice {
    scanned: ScannedSheet,
    /// 对应哪张名册；选"不导入"时读出来是空串。
    kind: Choice,
    /// 选定名册之后做出来的安排（第二步可以调整）；没选名册时是 `None`。
    plan: Option<SheetPlan>,
    /// 名册的列，第二步下拉的选项。
    columns: Vec<RosterColumn>,
    /// 每个文件列一个下拉：不导入，或者名册的某一列。
    mappings: Vec<Choice>,
}

impl SheetChoice {
    fn new(scanned: ScannedSheet, window: &mut Window, cx: &mut App) -> Self {
        // 系统按标题、工作表名和表头猜过一次，猜出的名册先选上，由使用者确认
        let selected = scanned.suggested.map(|kind| kind.code()).unwrap_or(NONE);
        Self {
            kind: Choice::new(&kind_options(), Some(selected), window, cx),
            scanned,
            plan: None,
            columns: Vec::new(),
            mappings: Vec::new(),
        }
    }

    /// 选中的名册；选"不导入"时是 `None`。
    fn kind(&self, cx: &App) -> Option<RosterKind> {
        RosterKind::from_code(self.kind.code(cx).as_deref()?)
    }

    /// 按选中的名册做出默认的字段对应（先按上次保存的模板，再按表头文字）。
    fn plan(
        &mut self,
        service: &HrService,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), AppError> {
        let kind = self
            .kind(cx)
            .ok_or_else(|| AppError::message("这张工作表没有选对应的名册"))?;
        let plan = service.plan_sheet(kind, &self.scanned)?;
        let columns = service.roster_columns(kind)?;
        let options = column_options(&columns);
        let mappings = plan
            .columns
            .iter()
            .map(|key| Choice::new(&options, key.as_deref(), window, cx))
            .collect();
        self.plan = Some(plan);
        self.columns = columns;
        self.mappings = mappings;
        Ok(())
    }

    /// 第二步各列下拉里的选择写回安排里。
    fn sync(&mut self, cx: &App) {
        let keys: Vec<Option<String>> = self
            .mappings
            .iter()
            .map(|choice| choice.code(cx).filter(|code| code != NONE))
            .collect();
        if let Some(plan) = self.plan.as_mut() {
            plan.columns = keys;
        }
    }
}

/// 名册类型的下拉选项：第一项"不导入"，后面是四张名册。
fn kind_options() -> Vec<(String, String)> {
    std::iter::once((NONE.to_string(), "不导入".to_string()))
        .chain(
            RosterKind::ALL
                .into_iter()
                .map(|kind| (kind.code().to_string(), kind.name().to_string())),
        )
        .collect()
}

/// 某张名册的列作为下拉选项：第一项"（不导入）"。
///
/// 名册里有两列表头文字相同（在职名册的两列"毕业院校和专业"），光看文字分不出是哪一列，
/// 所以说明文字要能区分开（[`support::roster_label`]）。
fn column_options(columns: &[RosterColumn]) -> Vec<(String, String)> {
    std::iter::once((NONE.to_string(), "（不导入）".to_string()))
        .chain(
            columns
                .iter()
                .enumerate()
                .map(|(ix, column)| (column.key.to_string(), support::roster_label(columns, ix))),
        )
        .collect()
}

/// 校验结果表里"错误与提醒"一格：错误红字，提醒次要色，都写明是哪一项、为什么。
/// `label` 把校验里用的字段名换成画面上的名称（见 [`DataImportPage::field_label`]）。
fn issue_cell<'a>(row: &'a PreviewRow, label: &dyn Fn(&'a str) -> &'a str) -> GridCell {
    let mut parts: Vec<String> = row
        .errors
        .iter()
        .map(|(field, reason)| format!("{}：{reason}", label(field)))
        .collect();
    parts.extend(
        row.warnings
            .iter()
            .map(|(field, reason)| format!("提醒 · {}：{reason}", label(field))),
    );
    if parts.is_empty() {
        GridCell::Empty
    } else if row.errors.is_empty() {
        GridCell::Muted(parts.join("；"))
    } else {
        GridCell::Problem(parts.join("；"))
    }
}

/// 校验结果表里"处理"一格的标签：有错误的行不看将怎么处理，直接标成有错误。
fn action_cell(row: &PreviewRow) -> GridCell {
    if !row.errors.is_empty() {
        return GridCell::Tag(TagKind::Danger, "有错误".to_string());
    }
    let kind = match row.action {
        RowAction::Insert => TagKind::Success,
        RowAction::Update => TagKind::Info,
        RowAction::Skip => TagKind::Neutral,
    };
    GridCell::Tag(kind, row.action.label().to_string())
}

/// 校验结果表的一行。`label` 是字段名到画面名称的换算。
fn preview_cells<'a>(row: &'a PreviewRow, label: &dyn Fn(&'a str) -> &'a str) -> Vec<GridCell> {
    vec![
        GridCell::text(row.sheet.clone()),
        GridCell::number(row.row_no),
        GridCell::text(row.name.clone()),
        GridCell::Mono(row.employee_no.clone()),
        action_cell(row),
        // 转换结果太长，不占表格的宽度，放在右边选中行的说明栏里
        issue_cell(row, label),
    ]
}

/// 数据导入页。
pub struct DataImportPage {
    service: Arc<HrService>,
    hub: Entity<DataHub>,
    nav: Navigator,
    /// 现在停在第几步（[`STEPS`] 的下标）。
    step: usize,
    path: Option<PathBuf>,
    /// 不带路径的文件名，画面上显示用。
    file_name: String,
    sheets: Vec<SheetChoice>,
    /// 库里没有的单位、部门、职务、职级和取值自动新增。
    add_missing: bool,
    /// 身份证号已经在库里的人怎么办。
    existing: Choice,
    preview: Option<ImportPreview>,
    /// 校验结果表只列有错误或提醒的行。
    only_problems: bool,
    /// 第四步"自动新增"的整份清单是否展开。默认收起、只显示按类别的数量：全列出来要占半屏，
    /// 下面的校验结果表就只剩两三行高（使用者 2026-12-19 指出）。
    show_new_items: bool,
    /// 校验结果表里选中的行在 [`DataImportPage::shown`] 里的下标。
    selected: Option<usize>,
    /// 校验结果表此刻显示的行在预览结果里的下标。
    shown: Vec<usize>,
    result: Option<ImportResult>,
    /// 正在后台读文件、校验或写入：按钮先不许点。
    busy: bool,
    /// 校验进行当中校验选项又改了：等这一次做完，按新的选项再校验一次。
    recheck: bool,
    /// 这一步的问题说明（例如有两列对应到了同一项），红字留在页面里而不是弹窗。
    problem: Option<String>,
    table: Entity<TableState<GridTable>>,
}

impl DataImportPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = grid::new_table(PREVIEW_COLUMNS.to_vec(), true, window, cx);
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, _, cx| {
            this.on_table_event(event, cx);
        })
        .detach();
        let options: Vec<(String, String)> = EXISTING_OPTIONS
            .iter()
            .map(|(code, name)| (code.to_string(), name.to_string()))
            .collect();
        let existing = Choice::new(&options, Some("reject"), window, cx);
        // 下拉里换了"已经在库里的人怎么办"，上一次的校验结果就不算数了。不订阅的话，之后写入
        // 按的是新的选项，和使用者看过的预览不是一回事
        cx.subscribe_in(
            existing.entity(),
            window,
            |this, _, _: &SelectEvent<Vec<String>>, window, cx| this.option_changed(window, cx),
        )
        .detach();
        Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
            step: 0,
            path: None,
            file_name: String::new(),
            sheets: Vec::new(),
            add_missing: false,
            existing,
            preview: None,
            only_problems: false,
            show_new_items: false,
            selected: None,
            shown: Vec::new(),
            result: None,
            busy: false,
            recheck: false,
            problem: None,
            table,
        }
    }

    /// 外壳建好之后登记跳转通道：导入完成后"查看操作日志"经过它。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    fn on_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        match event {
            TableEvent::SelectRow(row_ix) => {
                self.selected = Some(*row_ix);
                cx.notify();
            }
            // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
            TableEvent::ColumnWidthsChanged(widths) => {
                crate::table_fit::after_column_resize(&self.table, widths, cx);
            }
            _ => {}
        }
    }

    // --- 第一步：选文件 ---------------------------------------------------------

    /// "打印空白入职表…"：把可打印的《员工入职信息表》另存到使用者的文件夹。
    ///
    /// 表格按"方便识别"的版式生成（一位一格的身份证号、勾选框），打印手填后拍照，
    /// 走"照片识别登记"。
    pub fn save_onboarding_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.service.data_dir().to_path_buf();
        let receiver = cx.prompt_for_new_path(&dir, Some("员工入职信息表.xlsx"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let _ =
                this.update_in(
                    cx,
                    |_, window, cx| match hr_app::onboarding::write_onboarding_form(&path) {
                        Ok(saved) => crate::support::success(
                            format!("已生成 {}，用 Excel / WPS 打开即可打印", saved.display()),
                            window,
                            cx,
                        ),
                        Err(error) => crate::support::failure(error.to_string(), window, cx),
                    },
                );
        })
        .detach();
    }

    /// 生成空白入职表到指定位置（界面测试用，不弹"另存为"）。
    pub fn save_onboarding_form_to(&self, path: PathBuf) -> Result<PathBuf, AppError> {
        hr_app::onboarding::write_onboarding_form(&path)
    }

    /// "选择文件…"：系统弹出选择文件的对话框，选好后在后台读文件。
    pub fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(crate::support::pick_files(false));
        cx.spawn_in(window, async move |this, cx| {
            // 取消选择、或者打不开选择框时什么都不做
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let _ = this.update_in(cx, |page, window, cx| page.use_file(path, window, cx));
        })
        .detach();
    }

    /// 读指定的文件（界面测试用，不弹选择框）。
    pub fn use_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let scan_path = path.clone();
        // 读文件放在后台线程：几百人的表格也要读上一会儿，不卡界面
        self.busy = true;
        self.problem = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { HrService::scan_workbook(&scan_path) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.file_loaded(path, result, window, cx)
            });
        })
        .detach();
    }

    /// 校验结果里有错误、使用者改完文件之后：重新读同一个文件，已做好的对应关系留着。
    pub fn reload_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.path.clone() {
            self.use_file(path, window, cx);
        }
    }

    fn file_loaded(
        &mut self,
        path: PathBuf,
        result: Result<ScannedWorkbook, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(workbook) => {
                // 前面的选择可能跟着文件变了，校验结果不再算数
                self.preview = None;
                self.selected = None;
                self.merge_workbook(workbook, window, cx);
                self.path = Some(path);
                if let Err(error) = self.plan_all(window, cx) {
                    self.problem = Some(error.to_string());
                }
                self.show_rows(cx);
                // 停在校验这一步时是"改完文件重新读"：读完接着重新校验，省得再点一次
                if self.step == 3 && self.problem.is_none() {
                    self.check(window, cx);
                }
            }
            Err(error) => {
                // 文件读不出来时保留原来的状态：第一次选文件就失败的话还停在没选文件的样子
                self.problem = Some(format!("文件读不出来：{error}"));
            }
        }
        cx.notify();
    }

    /// 把读出来的工作表摆进第一步：名字和表头都没变的表保留已经做好的对应，其余按新表处理。
    fn merge_workbook(
        &mut self,
        workbook: ScannedWorkbook,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_name = workbook.file_name;
        let mut old = std::mem::take(&mut self.sheets);
        self.sheets = Vec::new();
        for scanned in workbook.sheets {
            let kept = old.iter().position(|sheet| {
                sheet.scanned.name == scanned.name && sheet.scanned.header == scanned.header
            });
            match kept {
                Some(ix) => {
                    let mut sheet = old.remove(ix);
                    sheet.scanned = scanned;
                    self.sheets.push(sheet);
                }
                None => self.sheets.push(SheetChoice::new(scanned, window, cx)),
            }
        }
        if self.sheets.is_empty() {
            self.problem = Some("这个文件里没有工作表".to_string());
        }
    }

    /// 第一步下拉里现在选中的名册；选"不导入"时是 `None`（界面测试用）。
    pub fn sheet_kind(&self, sheet_ix: usize, cx: &App) -> Option<RosterKind> {
        self.sheets.get(sheet_ix)?.kind(cx)
    }

    /// 第一步改某张表对应的名册（界面测试用）：`kind` 为 `None` 表示不导入。
    pub fn set_sheet_kind(
        &mut self,
        sheet_ix: usize,
        kind: Option<RosterKind>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(sheet) = self.sheets.get(sheet_ix) {
            sheet
                .kind
                .select(kind.map_or(NONE, |kind| kind.code()), window, cx);
        }
    }

    /// 给每张选了名册的表做出字段对应。名册没换的表保留使用者调整过的对应。
    fn plan_all(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<(), AppError> {
        for sheet in &mut self.sheets {
            let kind = sheet.kind(cx);
            let unchanged = sheet
                .plan
                .as_ref()
                .is_some_and(|plan| Some(plan.kind) == kind);
            match kind {
                Some(_) if unchanged => {}
                Some(_) => sheet.plan(&self.service, window, cx)?,
                None => sheet.plan = None,
            }
        }
        Ok(())
    }

    /// 第一步点"下一步"之前：至少要有一张表选了名册。
    fn confirm_sheets(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Err(error) = self.plan_all(window, cx) {
            self.problem = Some(error.to_string());
            cx.notify();
            return false;
        }
        if self.sheets.iter().all(|sheet| sheet.plan.is_none()) {
            self.problem = Some("请至少给一个工作表选对应的名册，其余的选「不导入」".to_string());
            cx.notify();
            return false;
        }
        true
    }

    // --- 第二步：字段对应 -------------------------------------------------------

    /// 第二步某个工作表里文件表头的文字，顺序和文件的列一致（界面测试用）。
    /// 不导入的表没有做字段对应，是空的。
    pub fn headers(&self, sheet_ix: usize) -> Vec<String> {
        self.sheets
            .get(sheet_ix)
            .and_then(|sheet| sheet.plan.as_ref())
            .map(|plan| plan.header.clone())
            .unwrap_or_default()
    }

    /// 第二步某个文件列现在对应的说明（下拉里选中项的文字）；界面测试用。
    pub fn mapping_name(&self, sheet_ix: usize, col_ix: usize, cx: &App) -> Option<String> {
        let sheet = self.sheets.get(sheet_ix)?;
        sheet.mappings.get(col_ix)?.name(cx).into()
    }

    /// 第二步把某个文件列对应到名册的某一列（界面测试用）；`key` 为 `None` 表示不导入这一列。
    pub fn set_mapping(
        &mut self,
        sheet_ix: usize,
        col_ix: usize,
        key: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let choice = self
            .sheets
            .get_mut(sheet_ix)
            .and_then(|sheet| sheet.mappings.get_mut(col_ix));
        if let Some(choice) = choice {
            choice.select(key.unwrap_or(NONE), window, cx);
        }
    }

    /// 第二步点"下一步"之前：同一张表里不能有两列对应到名册的同一列，"姓名"必须对上。
    fn confirm_mappings(&mut self, cx: &mut Context<Self>) -> bool {
        for sheet in &mut self.sheets {
            sheet.sync(cx);
            let Some(plan) = sheet.plan.as_ref() else {
                continue;
            };
            let header_of = |key: &str| -> String {
                sheet
                    .columns
                    .iter()
                    .find(|column| column.key == key)
                    .map_or_else(|| key.to_string(), |column| column.header.clone())
            };
            let mut used: Vec<&str> = Vec::new();
            for key in plan.columns.iter().flatten() {
                if used.contains(&key.as_str()) {
                    self.problem = Some(format!(
                        "工作表「{}」里有两列都对应到「{}」，请把其中一列改成「（不导入）」。",
                        plan.sheet,
                        header_of(key)
                    ));
                    cx.notify();
                    return false;
                }
                used.push(key);
            }
            if !used.contains(&"name") {
                self.problem = Some(format!(
                    "工作表「{}」还没有把「姓名」对上，请把文件里的姓名列对应到名册的「姓名」。",
                    plan.sheet
                ));
                cx.notify();
                return false;
            }
        }
        true
    }

    /// "记住这次的对应"：每张要导入的表的对应关系存成模板，下次导入先按它来。
    pub fn save_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for sheet in &mut self.sheets {
            sheet.sync(cx);
        }
        let saved = self
            .sheets
            .iter()
            .filter_map(|sheet| sheet.plan.as_ref())
            .try_for_each(|plan| self.service.save_import_template(plan));
        match saved {
            Ok(()) => support::success(
                "已记住这次的对应。下次导入同一种名册时先按它来。",
                window,
                cx,
            ),
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    // --- 第四步：校验与预览 -----------------------------------------------------

    /// 是否自动新增库里没有的档案和取值（界面测试用）。
    pub fn set_add_missing(
        &mut self,
        add_missing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_missing = add_missing;
        self.option_changed(window, cx);
    }

    /// 身份证号已经在库里的人怎么办（界面测试用）。
    pub fn set_on_existing(
        &mut self,
        on_existing: OnExisting,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let code = match on_existing {
            OnExisting::Reject => "reject",
            OnExisting::Update => "update",
            OnExisting::Skip => "skip",
        };
        self.existing.select(code, window, cx);
        // 在代码里改选中项不发下拉的事件，所以这里自己走一遍
        self.option_changed(window, cx);
    }

    /// 校验结果表只列有错误或提醒的行（界面测试用）。
    pub fn set_only_problems(&mut self, only_problems: bool, cx: &mut Context<Self>) {
        self.only_problems = only_problems;
        self.selected = None;
        self.show_rows(cx);
        cx.notify();
    }

    /// 两个校验选项改了。已经校验过的话马上按新的选项重新校验：留在屏幕上的旧结果和选项对不上，
    /// 之后写入又是按当时的选项，不是按看过的预览。校验进行当中改的，做完再按新选项来一遍
    /// （见 [`DataImportPage::recheck`]）；还没校验过就不用管。
    fn option_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            self.recheck = true;
        } else if self.preview.is_some() {
            self.check(window, cx);
        }
    }

    fn on_existing(&self, cx: &App) -> OnExisting {
        match self.existing.code(cx).as_deref() {
            Some("update") => OnExisting::Update,
            Some("skip") => OnExisting::Skip,
            _ => OnExisting::Reject,
        }
    }

    /// 这次的导入安排：文件、要导入的表和它们的字段对应、两个校验选项。
    fn plan(&self, cx: &App) -> Option<ImportPlan> {
        let path = self.path.clone()?;
        let sheets: Vec<SheetPlan> = self
            .sheets
            .iter()
            .filter_map(|sheet| sheet.plan.clone())
            .collect();
        (!sheets.is_empty()).then(|| ImportPlan {
            path,
            sheets,
            add_missing: self.add_missing,
            on_existing: self.on_existing(cx),
        })
    }

    /// "开始校验"：标准化并逐行检查。不写库；读文件放在后台线程。
    pub fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 上一次还在算时不重复开始（按钮这时候也是灰的；改了选项的情况见 recheck）
        if self.busy {
            return;
        }
        // 下拉里的选择先写回安排，再按安排去校验
        for sheet in &mut self.sheets {
            sheet.sync(cx);
        }
        let Some(plan) = self.plan(cx) else {
            return;
        };
        let service = Arc::clone(&self.service);
        self.busy = true;
        self.problem = None;
        self.preview = None;
        self.selected = None;
        self.show_rows(cx);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.import_preview(&plan) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| page.preview_done(result, window, cx));
        })
        .detach();
    }

    fn preview_done(
        &mut self,
        result: Result<ImportPreview, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        if self.recheck {
            // 算的这一会儿选项改过：这一份结果不摆出来，直接按新选项再来一遍
            self.recheck = false;
            self.problem = None;
            self.check(window, cx);
            if !self.busy {
                cx.notify();
            }
            return;
        }
        match result {
            Ok(preview) => {
                let errors = preview.error_rows;
                self.show_new_items = false;
                self.preview = Some(preview);
                self.show_rows(cx);
                if errors > 0 {
                    self.problem = Some(format!(
                        "有 {errors} 行有错误，不能导入。改正文件后点「改完文件后重新读」，或者回到前面的步骤调整对应关系。{}",
                        self.add_missing_hint().unwrap_or_default()
                    ));
                }
            }
            Err(error) => self.problem = Some(format!("校验没有完成：{error}")),
        }
        cx.notify();
    }

    /// 校验结果表显示哪些行：全部，或者只有错误或提醒的行。
    fn show_rows(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = &self.preview else {
            self.shown.clear();
            grid::show_rows(&self.table, Vec::new(), cx);
            return;
        };
        let mut shown = Vec::new();
        let mut rows = Vec::new();
        for (ix, row) in preview.rows.iter().enumerate() {
            if self.only_problems && row.errors.is_empty() && row.warnings.is_empty() {
                continue;
            }
            shown.push(ix);
            let sheet = row.sheet.as_str();
            rows.push(preview_cells(row, &|field| self.field_label(sheet, field)));
        }
        self.shown = shown;
        grid::show_rows(&self.table, rows, cx);
    }

    /// 校验的错误和提醒里的字段在画面上的名称：先是名册里这一列的表头（使用者自己文件里的叫法，
    /// 各家名册的叫法不一样），不是名册的列时用档案字段的名称。以前直接写校验里的字段名
    /// （"department：…"），不搞开发的人看不懂是哪一项。
    fn field_label<'a>(&'a self, sheet: &'a str, field: &'a str) -> &'a str {
        let header = self
            .sheets
            .iter()
            .find(|choice| choice.scanned.name == sheet)
            .and_then(|choice| choice.columns.iter().find(|column| column.key == field))
            .map(|column| column.header.as_str());
        header
            .or(IMPORT_ONLY_LABELS
                .iter()
                .find(|(key, _)| *key == field)
                .map(|(_, label)| *label))
            .unwrap_or_else(|| hr_domain::employee::field_label(field))
    }

    // --- 第五步：确认写入 -------------------------------------------------------

    /// "开始导入"：先二次确认，逐条写明影响范围，并说明写入之前会自动备份。
    /// 预览里还有错误时什么都不做（正常情况下走不到这一步，这里再拦一次）。
    pub fn ask_apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let checked = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.error_rows == 0);
        if self.busy || !checked {
            return;
        }
        let page = cx.entity();
        support::confirm(
            "确认导入",
            self.impact_lines(),
            "确认导入",
            true,
            move |window, cx| page.update(cx, |page, cx| page.apply(window, cx)),
            window,
            cx,
        );
    }

    /// 影响范围，一条一行：将新增、更新、跳过多少，自动新增哪些档案和取值，先备份到哪里。
    fn impact_lines(&self) -> Vec<String> {
        let Some(preview) = &self.preview else {
            return Vec::new();
        };
        let mut lines = vec![
            // 第一条是最要紧的话：对话框把它放在最上面，配警示图标、加粗
            "导入写入之后不能一键撤销：要回到导入之前，只能用写入前自动做的那份备份恢复。"
                .to_string(),
            format!(
                "将新增 {} 人、更新 {} 人、跳过 {} 行。",
                preview.will_insert, preview.will_update, preview.will_skip
            ),
            "写入之前程序会自动把现在的数据备份一份，导入出了问题可以用它恢复。".to_string(),
            "每一行的原始值会一并保存，日后可以回查当时导进来的是什么。".to_string(),
        ];
        if !preview.new_items.is_empty() {
            lines.push(format!(
                "库里没有、这次自动新增的档案和取值（{} 项）：{}",
                preview.new_items.len(),
                preview.new_items.join("、")
            ));
        }
        lines
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.plan(cx) else {
            return;
        };
        let service = Arc::clone(&self.service);
        self.busy = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.import_apply(&plan) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| page.apply_done(result, window, cx));
        })
        .detach();
    }

    fn apply_done(
        &mut self,
        result: Result<ImportResult, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(result) => {
                self.result = Some(result);
                self.preview = None;
                self.selected = None;
                self.show_rows(cx);
                // 员工、组织、字典都多了内容，其余页面重新取数
                self.hub.update(cx, |hub, cx| hub.touch(cx));
                support::success("导入完成", window, cx);
            }
            // 写入在一个事务里做，任何一行失败整个撤销，不会只写进去一半
            Err(error) => self.problem = Some(format!("导入没有完成，数据没有改动：{error}")),
        }
        cx.notify();
    }

    /// 导入完成之后"再导入一个文件"：回到第一步，清掉这次的文件和结果。
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.step = 0;
        self.path = None;
        self.file_name = String::new();
        self.sheets.clear();
        self.preview = None;
        self.show_new_items = false;
        self.selected = None;
        self.result = None;
        self.recheck = false;
        self.problem = None;
        self.show_rows(cx);
        cx.notify();
    }

    /// 导入完成之后"查看操作日志"。
    pub fn go_audit_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.nav
            .go(Go::Page(crate::nav::Page::AuditLog), window, cx);
    }

    // --- 前后翻页 ---------------------------------------------------------------

    /// 这一步能不能往下走。
    fn can_next(&self) -> bool {
        if self.busy {
            return false;
        }
        match self.step {
            0 => self.path.is_some() && !self.sheets.is_empty(),
            1 | 2 => true,
            3 => self
                .preview
                .as_ref()
                .is_some_and(|preview| preview.error_rows == 0),
            _ => false,
        }
    }

    /// "下一步"：前两步先检查，不合要求就留在原地并说明原因。
    pub fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_next() {
            return;
        }
        if self.step == 0 && !self.confirm_sheets(window, cx) {
            return;
        }
        if self.step == 1 && !self.confirm_mappings(cx) {
            return;
        }
        self.step += 1;
        self.problem = None;
        cx.notify();
    }

    /// "上一步"：前面的选择可能要改，校验结果随之作废。
    pub fn back(&mut self, cx: &mut Context<Self>) {
        if self.step == 0 {
            return;
        }
        self.step -= 1;
        self.problem = None;
        if self.step <= 2 {
            self.preview = None;
            self.selected = None;
            self.show_rows(cx);
        }
        cx.notify();
    }

    /// 点步骤条回到前面已经走过的步骤；后面的步骤只能按顺序走。
    pub fn jump_to(&mut self, step: usize, cx: &mut Context<Self>) {
        if step >= self.step || self.busy {
            return;
        }
        self.step = step;
        self.problem = None;
        self.preview = None;
        self.selected = None;
        self.show_rows(cx);
        cx.notify();
    }

    // --- 界面测试读状态 ---------------------------------------------------------

    /// 现在停在第几步（[`STEPS`] 的下标）。
    pub fn step_no(&self) -> usize {
        self.step
    }

    /// 此刻显示在页面里的问题说明。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 是否正在后台读文件、校验或写入。
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// 第一步列出的工作表名。
    pub fn sheet_names(&self) -> Vec<String> {
        self.sheets
            .iter()
            .map(|sheet| sheet.scanned.name.clone())
            .collect()
    }

    /// 校验汇总：将新增、更新、跳过的人数和有错误的行数；还没校验时是 `None`。
    pub fn preview_counts(&self) -> Option<(usize, usize, usize, usize)> {
        let preview = self.preview.as_ref()?;
        Some((
            preview.will_insert,
            preview.will_update,
            preview.will_skip,
            preview.error_rows,
        ))
    }

    /// 校验结果里"库里没有、这次自动新增"的档案和取值。
    pub fn new_items(&self) -> Vec<String> {
        self.preview
            .as_ref()
            .map(|preview| preview.new_items.clone())
            .unwrap_or_default()
    }

    /// "自动新增"的项按类别的数量，例如 `("部门", 3)`（界面测试用）。
    pub fn new_item_counts(&self) -> Vec<(String, usize)> {
        self.preview
            .as_ref()
            .map(|preview| preview.new_item_counts.clone())
            .unwrap_or_default()
    }

    /// "自动新增"的整份清单此刻是否展开（界面测试用）。
    pub fn shows_new_items(&self) -> bool {
        self.show_new_items
    }

    /// 展开 / 收起"自动新增"的整份清单。
    pub fn toggle_new_items(&mut self, cx: &mut Context<Self>) {
        self.show_new_items = !self.show_new_items;
        cx.notify();
    }

    /// 有错误的行、又没勾"自动新增"时的一句提醒（界面测试用）：空库里最常见的错误就是这个。
    pub fn add_missing_hint(&self) -> Option<&'static str> {
        (self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.error_rows > 0)
            && !self.add_missing)
            .then_some(ADD_MISSING_HINT)
    }

    /// "身份证号已经在库里的人怎么办"那个下拉（界面测试用）：从它的选择事件出发，验证改了选项
    /// 会重新校验。
    pub fn existing_control(&self) -> &Entity<SelectState<Vec<String>>> {
        self.existing.entity()
    }

    /// 校验结果表此刻显示的行数。
    pub fn shown_rows(&self) -> usize {
        self.shown.len()
    }

    /// 校验结果表里选中的那一行的完整说明：标题一行，后面是每条错误、每条提醒和转换结果。
    pub fn selected_detail(&self) -> Option<Vec<String>> {
        let row = self.selected_row()?;
        let mut lines = vec![format!(
            "工作表「{}」第 {} 行 · {}",
            row.sheet, row.row_no, row.name
        )];
        lines.extend(row.errors.iter().map(|(field, reason)| {
            format!("错误 · {}：{reason}", self.field_label(&row.sheet, field))
        }));
        lines.extend(row.warnings.iter().map(|(field, reason)| {
            format!("提醒 · {}：{reason}", self.field_label(&row.sheet, field))
        }));
        lines.push(format!("转换结果：{}", row.outline));
        Some(lines)
    }

    fn selected_row(&self) -> Option<&PreviewRow> {
        let ix = *self.shown.get(self.selected?)?;
        self.preview.as_ref()?.rows.get(ix)
    }

    /// 导入结果：新增、更新、跳过的人数；还没导入时是 `None`。
    pub fn result_counts(&self) -> Option<(usize, usize, usize)> {
        self.result
            .as_ref()
            .map(|result| (result.inserted, result.updated, result.skipped))
    }

    /// 导入前自动备份的位置；还没导入时是 `None`。
    pub fn result_backup(&self) -> Option<String> {
        self.result
            .as_ref()
            .map(|result| result.backup.display().to_string())
    }

    /// 能不能点"下一步"（界面测试用）。
    pub fn can_advance(&self) -> bool {
        self.can_next()
    }
}
