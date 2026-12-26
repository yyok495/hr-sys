//! 工资表的可编辑接入（WP23）：手工列的就地编辑、从 Excel 粘贴的预览、从文件导入的预览、撤销 / 重做，
//! 依赖 `crate::editable_grid` 的可编辑表格组件。
//!
//! 数据进工资表的三条路最后都走服务层的 `set_entries`（总纲 3.7、界面分册 2.1.4）：
//! - **改一格**：组件交来一格，先 `preview_entries` 校验，没问题就写入（`EntrySource::Single`）；有问题就留在
//!   编辑状态、编辑框描红，原因画在底部说明行（`payroll-cell-problem`），不弹窗；
//! - **粘贴**（Ctrl+V 或"粘贴"按钮）和**从文件导入**：先弹同一个预览对话框（[`PastePreviewForm`]），确认后才写入
//!   （`Pasted` / `Imported`）；预览里有问题的格时确认键是灰的（有错整批不写，总纲 WP11）。
//!
//! 这里不计算任何一个数：预览里的新旧值、取整标记、问题原因都来自服务层的 `EntryEditPreview`；这里做的
//! 是把组件的"第几行第几列"翻成服务层要的"谁、哪一项、原文"，把预览摆给人看，数数（几个人、几项），拼句子。
//!
//! 撤销 / 重做是界面自己的事（总纲 3.7）：每个月各记一个栈，每写进去一批就记下它和这些格原来的值；撤销是
//! 再提交一批"改回原值"（同样经 `set_entries`，有校验和日志），重做是把那一批再提交一次。服务层的
//! `EntrySource` 只有单格、粘贴、导入三种，撤销、重做沿用它所属那一批的来源记日志（这一条写在交付说明里）。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, ElementId, Entity, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, Stateful, Styled, TestSupportExt, WeakEntity,
    Window, div, px,
};

use hr_app::AppError;
use hr_app::pay::view::{
    EntryChange, EntryEditPreview, EntryEditReport, EntrySource, PayrollView, PreviewCell,
};
use hr_domain::money::format_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{PayMonth, PeriodStatus};

use crate::editable_grid::{GridChange, GridKind, PastePlan};
use crate::grid;
use crate::metrics::{HEADER_ROW_HEIGHT, ROW_HEIGHT, standard_button};
use crate::support;
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};
use crate::widgets;

use super::PayrollPage;
use super::view::plain_cents;

/// 对话框的标题栏、底部按钮和上下边距合起来大约占这么多像素；自己拼的对话框，内容区的高度从窗口高度里扣
/// （和 `support::form_dialog`、`dialogs.rs` 里的是同一个约数，那两处是各自模块私有的常量）。
const DIALOG_CHROME_HEIGHT: f32 = 180.;
/// 预览对话框的宽和内容区的高度（界面分册 5.9：宽 920，内容区高 440）。
const PREVIEW_WIDTH: Pixels = px(920.);
const PREVIEW_BODY_HEIGHT: Pixels = px(440.);
/// 每个月的撤销栈最多记这么多批：页面一直开着、一直改的话内存不至于只增不减。
const HISTORY_LIMIT: usize = 100;
/// 被取整的格旁边的那一句（橙色是提醒；出错的格旁边那句原因由服务层给，这一句是界面写死的）。
const ROUNDED_NOTE: &str = "已按这一项的取整方式取整";
/// 导入的文件里有「代扣医疗」那一列（合并数）时的提醒（界面分册 5.10；服务分册 4.9 的那两处约定）。
const MERGED_MEDICAL_HINT: &str = "文件里的「代扣医疗」是合并数（含大病医疗）：只写进「代扣医疗基本险」，\
     「大病医疗（固定金额）」那一项保持原来的数。";
/// 切月份时正在编辑的那一格有问题、拦下来时的提醒（界面分册 2.1.4：不弹对话框，弹一条通知）。
const UNSAVED_NOTICE: &str = "这一格的内容还没保存（有问题）：改正它，或按 Esc 放弃";
/// 月份已经不是编辑中的了（真走到这里多半是刚被封账）。
const CLOSED_NOTICE: &str = "这个月份已经封账或作废，不能再改";
/// 表格的行和页面的名单对不上了（刚换了名单、编辑框还挂着）：按 Esc 放弃这一格。
const GONE_NOTICE: &str = "这一格不在名单里了，请按 Esc 放弃修改";
/// 读导入文件的那一会儿切走了月份：预览是按原来的月份算的，不弹（[`PayrollPage::import_previewed`]）。
const IMPORT_MONTH_CHANGED_NOTICE: &str =
    "读文件的那一会儿月份换了：这份预览是按原来的月份算的，没有打开。请回到那个月份再导入一次。";
/// 剪贴板里的东西全都落不进可编辑的格。
const NOTHING_TO_PASTE_NOTICE: &str =
    "剪贴板里的内容都落在只读的格子上，或者越出了表格的右边和底下，没有可以写入的格";

// ---------------------------------------------------------------------------
// 撤销 / 重做的栈
// ---------------------------------------------------------------------------

/// 写进服务层的一批改动，和这些格原来的值。
#[derive(Debug, Clone)]
pub(super) struct EditBatch {
    /// 改动从哪来；撤销、重做时原样交给服务层记日志。
    source: EntrySource,
    /// 写进去的那一份（预览校验之后去重过的 `changes`）；重做时再提交它。
    forward: Vec<EntryChange>,
    /// 这些格原来的值；撤销时提交它。
    prior: Vec<EntryChange>,
}

/// 一个工资月份的撤销 / 重做栈。
#[derive(Debug, Default)]
pub(super) struct EditHistory {
    undo: Vec<EditBatch>,
    redo: Vec<EditBatch>,
}

impl EditHistory {
    /// 记下一批写进去的改动；重做栈清空（改了新的，原来撤销的就不能再重做）。
    fn record(&mut self, batch: EditBatch) {
        self.undo.push(batch);
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// 撤销栈里有几批。
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// 重做栈里有几批。
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }
}

// ---------------------------------------------------------------------------
// 纯函数：翻成服务层的改动、拼句子
// ---------------------------------------------------------------------------

/// 一批改动写进去之前这些格的值（服务层预览里给的旧值），摆成可以再提交的一批：撤销时提交它。
/// 文字项还原成旧文（没有旧文就是清空），金额项还原成旧值（没有旧值就是清空）。
fn prior_of(preview: &EntryEditPreview) -> Vec<EntryChange> {
    preview
        .changes
        .iter()
        .map(|change| {
            let cell = preview.cells.iter().find(|cell| {
                cell.employee == change.employee && cell.item_code == change.item_code
            });
            let (amount_text, text) = if change.text.is_some() {
                (
                    None,
                    Some(
                        cell.and_then(|cell| cell.old_text.clone())
                            .unwrap_or_default(),
                    ),
                )
            } else {
                (
                    Some(
                        cell.and_then(|cell| cell.old_cents)
                            .map_or_else(String::new, plain_cents),
                    ),
                    None,
                )
            };
            EntryChange {
                employee: change.employee,
                item_code: change.item_code.clone(),
                amount_text,
                text,
            }
        })
        .collect()
}

/// 底部说明行里的那句出错说明："考勤扣款（某，工号）：不是金额，请写成 1234.56 这样的数字"。
/// 项目名、人、原因都取 `PreviewCell`（服务层翻好的），界面只拼括号和冒号（界面分册 2.1.2）。
fn problem_text(cell: &PreviewCell) -> String {
    format!(
        "{}（{}，{}）：{}",
        cell.item_label,
        cell.name,
        cell.employee_no,
        cell.problem.as_deref().unwrap_or_default()
    )
}

/// 预览里的第一处问题（没有问题时是 `None`）。
fn first_problem(preview: &EntryEditPreview) -> Option<String> {
    preview
        .cells
        .iter()
        .find(|cell| cell.problem.is_some())
        .map(problem_text)
}

/// 这一份预览从哪来。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Origin {
    /// 从 Excel 粘贴：跳过了几格、从哪一格起铺开（"某某（工号）的「考勤扣款」"，页面拼好交进来）。
    Pasted { skipped: usize, from: String },
    /// 从文件导入：文件的名称。
    Imported { file_name: String },
}

impl Origin {
    /// 写入时告诉服务层的来源（只用来记日志）。
    fn source(&self) -> EntrySource {
        match self {
            Origin::Pasted { .. } => EntrySource::Pasted,
            Origin::Imported { .. } => EntrySource::Imported,
        }
    }

    fn is_imported(&self) -> bool {
        matches!(self, Origin::Imported { .. })
    }
}

/// 预览上面的三句话：汇总行、有错时的那一行红字、导入的文件里有「代扣医疗」合并列时的提醒
/// （界面分册 5.9、5.10）。只是数数（几格、几个人、几项）和拼句子，新旧值和原因都在表里由服务层给。
fn describe(
    origin: &Origin,
    preview: &EntryEditPreview,
) -> (String, Option<String>, Option<String>) {
    let written: Vec<&PreviewCell> = preview
        .cells
        .iter()
        .filter(|cell| cell.problem.is_none())
        .collect();
    let items: HashSet<&str> = written.iter().map(|cell| cell.item_code.as_str()).collect();
    // 写成"人、项"而不是"人 × 项"：两个数不是相乘的关系（2 个人一共改了 3 项，不是 6 格），乘号会让人算错
    let count = format!(
        "将写入 {} 格（{} 人、{} 项）",
        written.len(),
        preview.employees,
        items.len()
    );
    let rounded = if preview.rounded_cells > 0 {
        format!("；被取整 {} 格", preview.rounded_cells)
    } else {
        String::new()
    };
    let summary = match origin {
        Origin::Pasted { skipped, from } => {
            let skipped = if *skipped > 0 {
                format!("；跳过 {skipped} 格（只读列或越界）")
            } else {
                String::new()
            };
            format!("{count}，从{from}起铺开{skipped}{rounded}。")
        }
        Origin::Imported { file_name } => format!(
            "从文件「{file_name}」导入：{count}{rounded}。只取手工列，按姓名认人，读的是文件的第一张工作表。"
        ),
    };
    let error_line = (preview.error_cells > 0)
        .then(|| format!("有 {} 格有问题，这一块不会写入。", preview.error_cells));
    let hint = (origin.is_imported()
        && preview
            .cells
            .iter()
            .any(|cell| cell.item_code == pay_item::SOCIAL_MEDICAL))
    .then(|| MERGED_MEDICAL_HINT.to_string());
    (summary, error_line, hint)
}

/// 路径里文件的名称；取不到（路径以 `..` 结尾这类）就把整条路径写出来。
fn file_name_of(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

// ---------------------------------------------------------------------------
// 预览表
// ---------------------------------------------------------------------------

/// 预览表里"说明"一栏的那句话是哪一种（决定颜色：红 = 错误，橙 = 提醒）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    /// 没有说明。
    None,
    /// 这一格有问题（服务层给的原因）。
    Problem,
    /// 这一格按项目的取整方式取整过。
    Rounded,
}

/// 预览表里的一行：服务层给的一格，摆成文字（界面分册 5.9 的表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewRow {
    /// 工号。
    pub employee_no: String,
    /// 姓名。
    pub name: String,
    /// 工资项目现在的名称。
    pub item_label: String,
    /// 原来的值：金额按千分位摆出来，文字项是旧文；没有是空串（表里画成"—"）。
    pub old: String,
    /// 新的值；没有是空串。
    pub new: String,
    /// 说明：问题的原因，或者取整的那一句；都没有是空串。
    pub note: String,
    /// 说明是哪一种（决定颜色）。
    pub note_kind: NoteKind,
    /// 这一行有没有问题（"新的值"用红字）。
    pub problem: bool,
}

/// 服务层的一格摆成预览表的一行。
fn row_of(cell: &PreviewCell) -> PreviewRow {
    // 文字项带新旧文字；金额项带新旧金额。被拒在"是不是文字项"之前的格（不在名单里……）两样都没有
    let text_item = cell.new_text.is_some() || cell.old_text.is_some();
    let (old, new) = if text_item {
        (
            cell.old_text.clone().unwrap_or_default(),
            cell.new_text.clone().unwrap_or_default(),
        )
    } else {
        (
            cell.old_cents.map_or_else(String::new, format_cents),
            cell.new_cents.map_or_else(String::new, format_cents),
        )
    };
    let (note, note_kind) = match (&cell.problem, cell.rounded) {
        (Some(problem), _) => (problem.clone(), NoteKind::Problem),
        (None, true) => (ROUNDED_NOTE.to_string(), NoteKind::Rounded),
        (None, false) => (String::new(), NoteKind::None),
    };
    PreviewRow {
        employee_no: cell.employee_no.clone(),
        name: cell.name.clone(),
        item_label: cell.item_label.clone(),
        old,
        new,
        note,
        note_kind,
        problem: cell.problem.is_some(),
    }
}

/// 预览表的列（界面分册 5.9）。基准宽度加起来 850，比 920 宽的对话框的内容区窄：各列按比例铺满，
/// 不出横向滚动条（"名单与核对"那张表把宽度写死、加起来比表格宽，底下多出一条横向滚动条，这里不照搬）。
const PREVIEW_COLUMNS: [grid::GridColumn; 6] = [
    grid::GridColumn::new("employee_no", "工号", 88.),
    grid::GridColumn::new("name", "姓名", 76.),
    grid::GridColumn::new("item", "项目", 150.),
    grid::GridColumn::right("old", "原来的值", 120.),
    grid::GridColumn::right("new", "新的值", 120.),
    grid::GridColumn::new("note", "说明", 296.),
];

/// 预览表：自己的委托，列宽跟着表格的实际宽度伸缩（同一期 `table_fit` 的做法，写法同实发为负的那张表）。
struct PreviewTable {
    rows: Vec<PreviewRow>,
    widths: ColumnWidths,
}

impl PreviewTable {
    fn new() -> Self {
        Self {
            rows: Vec::new(),
            widths: ColumnWidths::new(PREVIEW_COLUMNS.iter().map(|column| px(column.base))),
        }
    }
}

impl FitsColumns for PreviewTable {
    fn column_widths(&mut self) -> &mut ColumnWidths {
        &mut self.widths
    }
}

impl TableDelegate for PreviewTable {
    fn columns_count(&self, _: &App) -> usize {
        PREVIEW_COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = &PREVIEW_COLUMNS[col_ix];
        Column::new(column.key, column.title.as_ref())
            .resizable(true)
            .movable(false)
            .width(self.widths.get(col_ix))
            .min_width(px(MIN_COLUMN_WIDTH))
            .when(column.align == grid::Align::Right, |column| {
                column.text_right()
            })
    }

    // 斑马纹只画在数据行上（组件库的 stripe 会在最后一行下面接着画空的斑马行）
    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        grid::zebra_row(row_ix, cx)
    }

    // 各列铺满表格之后，末尾不再留组件库默认的空隙
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        table_fit::trailing_column()
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let key = PREVIEW_COLUMNS[col_ix].key;
        let text = match key {
            "employee_no" => row.employee_no.clone(),
            "name" => row.name.clone(),
            "item" => row.item_label.clone(),
            "old" => row.old.clone(),
            "new" => row.new.clone(),
            _ => row.note.clone(),
        };
        let color = match (key, row.note_kind) {
            // 问题的原因红字；取整的那一句橙色。有问题的行里"新的值"也是红字，一眼看得出是哪一格
            ("note", NoteKind::Problem) => theme.danger,
            ("note", NoteKind::Rounded) => theme.warning,
            ("new", _) if row.problem => theme.danger,
            _ => theme.foreground,
        };
        // 没有值显示"—"（次要色）；说明一栏空着就是空着
        let dash = text.is_empty() && key != "note";
        div()
            // 两列值右对齐、列宽固定：文字项的新值（备注）长了会伸到隔壁一列去（2026-12-25 真实窗口里"导入的备注…"
            // 压在"原来的值"的"—"上），单行收尾加省略号
            .when(matches!(key, "old" | "new"), |cell| {
                cell.w_full().min_w_0().whitespace_nowrap().text_ellipsis()
            })
            .child(if dash { "—".to_string() } else { text })
            .when(dash, |cell| cell.text_color(theme.muted_foreground))
            .when(!dash, |cell| cell.text_color(color))
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 预览对话框的内容
// ---------------------------------------------------------------------------

/// 当场画好的一行红字说明。`problem_line` 放进 `when_some` 的闭包里会被判成借用了闭包的参数
/// （`AGENTS.md 第 10 节`），所以先画好、交出去的是画好的元素（写法同 `dialogs.rs` 的 `form_problem`）。
fn red_line(id: &'static str, text: &str, cx: &App) -> AnyElement {
    widgets::problem_line(id, text, cx).into_any_element()
}

/// 当场画好的一行橙色提醒（理由同 [`red_line`]）。
fn orange_line(id: &'static str, text: &str, cx: &App) -> AnyElement {
    widgets::hint_line(id, text, cx).into_any_element()
}

/// 对话框里摆什么：一份预览（有错的格也在里面，逐格标出来），或者整份被拒的说明。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Content {
    Ready(Box<EntryEditPreview>),
    /// 整批被拒（导入的文件里有认不出人的行……）：原因逐条，没有可以确认的改动。
    Refused(Vec<String>),
}

/// 预览表（组件库的表格状态）。
type PreviewTableState = TableState<PreviewTable>;

/// 粘贴 / 导入的预览对话框的内容（界面分册 5.9、5.10）：汇总行、预览表、（服务层拒绝确认时）一句说明。
/// 按钮、标题在对话框上（[`open_preview_dialog`]）；点按钮的事交给页面（[`to_page`]）。
pub struct PastePreviewForm {
    month: PayMonth,
    origin: Origin,
    content: Content,
    /// 汇总行、有错时的那一行红字、合并医疗那一列的提醒：打开时拼好（[`describe`]）。
    summary: String,
    error_line: Option<String>,
    hint: Option<String>,
    table: Entity<PreviewTableState>,
    /// 全部的行（服务层给的那一格一行）。
    rows: Vec<PreviewRow>,
    /// 勾了"只看有问题的格"时表里只画有问题的行。
    only_problems: bool,
    /// 点"确认写入"时服务层拒绝的话。
    problem: Option<String>,
}

impl PastePreviewForm {
    fn new(
        month: PayMonth,
        origin: Origin,
        preview: EntryEditPreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rows: Vec<PreviewRow> = preview.cells.iter().map(row_of).collect();
        let (summary, error_line, hint) = describe(&origin, &preview);
        let mut form = Self {
            month,
            origin,
            content: Content::Ready(Box::new(preview)),
            summary,
            error_line,
            hint,
            table: new_table(window, cx),
            rows,
            only_problems: false,
            problem: None,
        };
        form.push_rows(cx);
        form
    }

    /// 整份被拒的导入：没有表，只有逐条的原因和"关闭"。
    fn refused(
        month: PayMonth,
        file_name: String,
        refusals: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            month,
            origin: Origin::Imported { file_name },
            content: Content::Refused(refusals),
            summary: "这份文件不能导入，什么都没有写入。先按下面的说明改好文件，再导入一次。"
                .to_string(),
            error_line: None,
            hint: None,
            table: new_table(window, cx),
            rows: Vec::new(),
            only_problems: false,
            problem: None,
        }
    }

    /// 把该画的行交给表格。
    fn push_rows(&mut self, cx: &mut Context<Self>) {
        let rows: Vec<PreviewRow> = self
            .rows
            .iter()
            .filter(|row| !self.only_problems || row.problem)
            .cloned()
            .collect();
        self.table.update(cx, |table, cx| {
            table.delegate_mut().rows = rows;
            table.refresh(cx);
        });
    }

    /// 对话框的标题。
    fn title(&self) -> &'static str {
        match (&self.origin, &self.content) {
            (Origin::Imported { .. }, Content::Refused(_)) => "从文件导入：没有通过",
            (Origin::Imported { .. }, _) => "从文件导入：预览",
            (Origin::Pasted { .. }, _) => "从 Excel 粘贴：预览",
        }
    }

    /// 是不是整份被拒的导入（对话框里只有"关闭"）。
    fn is_refused(&self) -> bool {
        matches!(self.content, Content::Refused(_))
    }

    /// 汇总行（界面测试读）。
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// 有错的格的那一行红字；没有错是 `None`。
    pub fn error_line(&self) -> Option<&str> {
        self.error_line.as_deref()
    }

    /// 合并医疗那一列的提醒；没有是 `None`。
    pub fn hint(&self) -> Option<&str> {
        self.hint.as_deref()
    }

    /// 整份被拒时的原因，逐条；没有被拒是空的。
    pub fn refusals(&self) -> &[String] {
        match &self.content {
            Content::Refused(lines) => lines,
            Content::Ready(_) => &[],
        }
    }

    /// 这一份预览里将有问题的格数。
    pub fn error_cells(&self) -> usize {
        match &self.content {
            Content::Ready(preview) => preview.error_cells,
            Content::Refused(_) => 0,
        }
    }

    /// 是不是只画有问题的格。
    pub fn only_problems(&self) -> bool {
        self.only_problems
    }

    /// 勾上或去掉"只看有问题的格"（界面测试也用它）。
    pub fn set_only_problems(&mut self, only_problems: bool, cx: &mut Context<Self>) {
        self.only_problems = only_problems;
        self.push_rows(cx);
        cx.notify();
    }

    /// 表里现在画的行（界面测试读）。
    pub fn shown_rows(&self, cx: &App) -> Vec<PreviewRow> {
        self.table.read(cx).delegate().rows.clone()
    }

    /// 点"确认写入"时服务层拒绝的话。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 服务层拒绝时的那句话，画在表的下面。
    fn set_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// 等着确认的那一份：哪个月、来源、服务层的预览（`changes` 原样交回 `set_entries`）。被拒的导入没有。
    fn pending(&self) -> Option<(PayMonth, EntrySource, EntryEditPreview)> {
        match &self.content {
            Content::Ready(preview) => {
                Some((self.month, self.origin.source(), (**preview).clone()))
            }
            Content::Refused(_) => None,
        }
    }
}

/// 建预览表的组件状态：可选行、不可选格、不排序（同实发为负的那张表）。
fn new_table(window: &mut Window, cx: &mut Context<PastePreviewForm>) -> Entity<PreviewTableState> {
    cx.new(|cx| {
        TableState::new(PreviewTable::new(), window, cx)
            .row_selectable(true)
            .cell_selectable(false)
            .col_selectable(false)
            .sortable(false)
    })
}

impl Render for PastePreviewForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let summary = self.summary.clone();
        let error_line = self
            .error_line
            .clone()
            .map(|line| red_line("paste-errors", &line, cx));
        let hint = self
            .hint
            .clone()
            .map(|line| orange_line("paste-merged-medical", &line, cx));
        let refusals: Vec<AnyElement> = self
            .refusals()
            .iter()
            .enumerate()
            .map(|(ix, line)| {
                div()
                    .flex_shrink_0()
                    .child(widgets::problem_line(
                        ElementId::from(("paste-refusal", ix)),
                        line,
                        cx,
                    ))
                    .into_any_element()
            })
            .collect();
        let problem = self
            .problem
            .clone()
            .map(|line| red_line("paste-form-problem", &line, cx));
        let only_problems =
            cx.listener(|this, checked: &bool, _, cx| this.set_only_problems(*checked, cx));
        // 整份被拒的导入：原因一条一行、上不封顶（认不出人的行一行一条，「代扣医疗」双算也是一行一条），而对话框的
        // 内容区是定高的。所以逐条原因放进带滚动条的滚动容器（普通的 overflow_y_scroll 不画滚动条，使用者看不出
        // 能滚）：登记测试用的编号放在外面这层拿剩余高度的容器上（组件库的包装器不登记编号、还会接管编号），里面
        // 的清单按内容的自然高度生长，每一条禁止收缩——不这样的话十几条以后的原因被对话框裁掉、够不着
        // （`AGENTS.md` 第 10 节"对话框里的表单要限高滚动""滚动容器里的子元素禁止收缩"）。
        let refusal_list = div().v_flex().gap_1().children(refusals);
        div()
            .id("paste-form")
            .test_support()
            .size_full()
            .v_flex()
            .gap_2()
            .p_4()
            .child(
                div()
                    .id("paste-summary")
                    .test_support()
                    .flex_shrink_0()
                    .text_sm()
                    .child(summary),
            )
            .when_some(error_line, |body, line| {
                body.child(div().flex_shrink_0().child(line))
            })
            .when_some(hint, |body, line| {
                body.child(div().flex_shrink_0().child(line))
            })
            .when(self.is_refused(), |body| {
                body.child(
                    div()
                        .id("paste-refusals")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .child(refusal_list.overflow_y_scrollbar()),
                )
            })
            .when(!self.is_refused(), |body| {
                body.child(
                    div().flex_shrink_0().child(
                        Checkbox::new("paste-only-problems")
                            .label("只看有问题的格")
                            .checked(self.only_problems)
                            .on_click(only_problems),
                    ),
                )
                // 表格拿剩下的高度；外面不再套别的容器，它才有高度。编号用分册里这张表的名字（`paste-preview`），
                // 同"名单与核对"的 `members-diff`：界面测试限定范围找表格根节点时用它（`window.within("paste-preview")
                // .find("table")`）
                .child(
                    div()
                        .id("paste-preview")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .child(
                            table_fit::host(&self.table, &me).child(
                                // `table_fit::host` 只给外面那一层容器（高度、列宽跟着伸缩），表格本身要自己
                                // 接上去（一期 `grid::host` 的做法）；少了这一句对话框里就没有表
                                DataTable::new(&self.table)
                                    .bordered(false)
                                    .with_size(ROW_HEIGHT)
                                    .header_row_height(HEADER_ROW_HEIGHT),
                            ),
                        ),
                )
            })
            .when_some(problem, |body, line| {
                body.child(div().flex_shrink_0().child(line))
            })
    }
}

/// 把对话框里按钮的点击交给页面去做（服务层只有页面拿着；写法同 `dialogs::to_page`）。
fn to_page(
    page: &WeakEntity<PayrollPage>,
    action: fn(&mut PayrollPage, &mut Window, &mut Context<PayrollPage>),
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let page = page.clone();
    move |_, window, cx| {
        if let Some(page) = page.upgrade() {
            page.update(cx, |page, cx| action(page, window, cx));
        }
    }
}

/// 打开预览的对话框：自己拼（内容区定高，表格才有高度），右下角"取消"和"确认写入"（有问题的格时禁用）；
/// 整份被拒的导入只有"关闭"。内容区的编号另起（`paste-form-body`），不用 `form_dialog` 的 `dialog-body`。
///
/// Esc、点遮罩、右上角的关闭按钮也会关掉它：组件库这时会调 `on_close`，页面据此记下"预览已经不在了"。
fn open_preview_dialog(
    form: &Entity<PastePreviewForm>,
    page: &WeakEntity<PayrollPage>,
    window: &mut Window,
    cx: &mut App,
) {
    let body = form.clone();
    let page = page.clone();
    let title = form.read(cx).title();
    let refused = form.read(cx).is_refused();
    let confirm_disabled = form.read(cx).error_cells() > 0;
    let dismissed = page.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        // 内容区高 440，但不超过"窗口高度减去对话框的标题、底部按钮和边距"
        let available = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
        let height = if available < PREVIEW_BODY_HEIGHT {
            available
        } else {
            PREVIEW_BODY_HEIGHT
        };
        let footer = if refused {
            DialogFooter::new().child(
                standard_button("dialog-close")
                    .label("关闭")
                    .on_click(to_page(&page, PayrollPage::close_preview)),
            )
        } else {
            DialogFooter::new()
                .child(
                    standard_button("paste-cancel")
                        .label("取消")
                        .on_click(to_page(&page, PayrollPage::close_preview)),
                )
                // 有错整批不写：有问题的格时确认按钮不能点
                .child(
                    standard_button("paste-confirm")
                        .label("确认写入")
                        .primary()
                        .disabled(confirm_disabled)
                        .on_click(to_page(&page, PayrollPage::confirm_preview)),
                )
        };
        dialog
            .title(title)
            .w(PREVIEW_WIDTH)
            .child(
                div()
                    .id("paste-form-body")
                    .test_support()
                    // 带表格的预览要定高（表格在限高的容器里拿不到高度）；整份被拒的只有几行原因，按内容的自然高度
                    // 收起来、只限高：2026-12-25 真实窗口里只有一行原因的"没有通过"也占着 440px，下面空着一大块
                    .when(refused, |area| area.max_h(height))
                    .when(!refused, |area| area.h(height))
                    .child(body.clone()),
            )
            .footer(footer)
            .on_close({
                // 外层闭包每次绘制都会跑，这里每次克隆一份
                let dismissed = dismissed.clone();
                move |_, window, cx| {
                    if let Some(page) = dismissed.upgrade() {
                        page.update(cx, |page, cx| page.preview_dismissed(window, cx));
                    }
                }
            })
    });
}

// ---------------------------------------------------------------------------
// 页面上：组件的事件、预览、撤销 / 重做
// ---------------------------------------------------------------------------

impl PayrollPage {
    /// 组件交来的一格（回车、Tab、点到别处、被滚出视野、切月份之前）：先校验，没问题就写入，再告诉组件裁定。
    ///
    /// 写入之后用服务层带回的新数据重画（应发、个税、实发跟着变），然后在同一个更新里紧接着裁定：
    /// 组件要先拿到新数据再跳到下一格（`EditableGrid::commit_accepted` 的约定）。
    pub(super) fn commit_cell(
        &mut self,
        change: &GridChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 切月份之前要求提交的那一次：裁定之后再切（拦下了就留在本月）
        let leaving_for = self.pending_month.take();
        let Some(month) = self.open_month() else {
            self.reject_cell(CLOSED_NOTICE.to_string(), leaving_for, window, cx);
            return;
        };
        let Some(entry) = self.entry_of(change) else {
            self.reject_cell(GONE_NOTICE.to_string(), leaving_for, window, cx);
            return;
        };
        let preview = match self.service.preview_entries(month, &[entry]) {
            Ok(preview) if preview.error_cells == 0 => preview,
            Ok(preview) => {
                let text = first_problem(&preview).unwrap_or_else(|| GONE_NOTICE.to_string());
                self.reject_cell(text, leaving_for, window, cx);
                return;
            }
            Err(error) => {
                let text = error.to_string();
                self.reject_cell(text, leaving_for, window, cx);
                return;
            }
        };
        let batch = EditBatch {
            source: EntrySource::Single,
            forward: preview.changes.clone(),
            prior: prior_of(&preview),
        };
        match self
            .service
            .set_entries(month, &preview.changes, EntrySource::Single)
        {
            Ok(report) => {
                self.adopted(report.view, window, cx);
                self.record(month, batch);
                self.grid
                    .update(cx, |grid, cx| grid.commit_accepted(window, cx));
                if report.rounded_cells > 0 {
                    support::warn(ROUNDED_NOTICE, window, cx);
                }
                if let Some(target) = leaving_for {
                    self.show_month(target, window, cx);
                }
            }
            Err(error) => {
                let text = error.to_string();
                self.reject_cell(text, leaving_for, window, cx);
            }
        }
    }

    /// 服务层拦下了这一格：告诉组件（留在编辑状态、编辑框描红）；是为了切月份才提交的，提醒一句、留在本月。
    fn reject_cell(
        &mut self,
        problem: String,
        leaving_for: Option<PayMonth>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.grid
            .update(cx, |grid, cx| grid.commit_rejected(problem, cx));
        if leaving_for.is_some() {
            support::warn(UNSAVED_NOTICE, window, cx);
        }
        cx.notify();
    }

    /// 把 (行, 列, 原文) 翻成服务层的一格改动：行是表格现在显示的行（名单经过筛选），列是工资项目；
    /// 文字项交给 `text`，金额项交给 `amount_text`（怎么理解它由服务层做）。不是手工列、本月不计发的人是 `None`。
    fn entry_of(&self, change: &GridChange) -> Option<EntryChange> {
        let line = self.lines.get(change.row)?;
        let column = self.grid_columns.get(change.col)?;
        if !column.editable || !line.included {
            return None;
        }
        let (amount_text, text) = if column.kind == GridKind::Text {
            (None, Some(change.text.clone()))
        } else {
            (Some(change.text.clone()), None)
        };
        Some(EntryChange {
            employee: line.employee_id,
            item_code: column.key.clone(),
            amount_text,
            text,
        })
    }

    /// 写进去一批之后：用服务层带回的新数据重画。不碰数据变更登记处、不重新取数：那会让组件换行集，
    /// 把紧接着跳进去的下一格的编辑框收掉（`EditableGrid::set_rows` 的规矩）。税额核对顺手取一次，
    /// 改了手工项、系统数变了，横幅上的"还有几处差异"要跟着对。
    fn adopted(&mut self, view: PayrollView, window: &mut Window, cx: &mut Context<Self>) {
        let month = view.period.month;
        self.tax = if view.period.status == PeriodStatus::Open {
            self.service.tax_check(month).ok()
        } else {
            None
        };
        self.view = Some(view);
        self.push_rows(window, cx);
    }

    fn record(&mut self, month: PayMonth, batch: EditBatch) {
        self.histories.entry(month).or_default().record(batch);
    }

    /// 组件发来的粘贴落点：翻成服务层的改动，取预览，弹预览对话框。组件这里什么都不写。
    pub(super) fn preview_paste(
        &mut self,
        plan: &PastePlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(month) = self.open_month() else {
            return;
        };
        if plan.cells.is_empty() {
            support::warn(NOTHING_TO_PASTE_NOTICE, window, cx);
            return;
        }
        let changes: Option<Vec<EntryChange>> = plan
            .cells
            .iter()
            .map(|change| self.entry_of(change))
            .collect();
        let Some(changes) = changes else {
            support::warn(GONE_NOTICE, window, cx);
            return;
        };
        let from = self.anchor_label(plan.anchor);
        match self.service.preview_entries(month, &changes) {
            Ok(preview) => self.open_preview(
                Origin::Pasted {
                    skipped: plan.skipped,
                    from,
                },
                preview,
                window,
                cx,
            ),
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    /// 铺开的起点那一格是谁的哪一项："某某（工号）的「考勤扣款」"；取不到就只说"选中的格"。
    fn anchor_label(&self, anchor: (usize, usize)) -> String {
        let (Some(line), Some(column)) =
            (self.lines.get(anchor.0), self.grid_columns.get(anchor.1))
        else {
            return "选中的格".to_string();
        };
        format!(
            "{}（{}）的「{}」",
            line.name, line.employee_no, column.title
        )
    }

    fn open_preview(
        &mut self,
        origin: Origin,
        preview: EntryEditPreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(month) = self.open_month() else {
            return;
        };
        let form = cx.new(|cx| PastePreviewForm::new(month, origin, preview, window, cx));
        open_preview_dialog(&form, &cx.weak_entity(), window, cx);
        self.open_preview = Some(form);
        cx.notify();
    }

    fn open_refused(
        &mut self,
        file_name: String,
        refusals: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(month) = self.open_month() else {
            return;
        };
        let form = cx.new(|cx| PastePreviewForm::refused(month, file_name, refusals, window, cx));
        open_preview_dialog(&form, &cx.weak_entity(), window, cx);
        self.open_preview = Some(form);
        cx.notify();
    }

    /// 撤销 / 重做的主体：把那一批的"改回原值"（或者原来写进去的那一份）再经服务层提交一次。
    fn replay(
        &mut self,
        month: PayMonth,
        batch: EditBatch,
        undoing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changes = if undoing {
            &batch.prior
        } else {
            &batch.forward
        };
        let count = changes.len();
        let (verb, done) = if undoing {
            ("撤销", format!("已撤销：{count} 格改回原值"))
        } else {
            ("重做", format!("已重做：{count} 格"))
        };
        match self.service.set_entries(month, changes, batch.source) {
            Ok(_) => {
                self.after_change(window, cx);
                let history = self.histories.entry(month).or_default();
                if undoing {
                    history.redo.push(batch);
                } else {
                    history.undo.push(batch);
                }
                support::success(done, window, cx);
                // 点按钮撤销的，光标在按钮上：交回表格，接着按 Ctrl+Z 才接得到
                self.grid
                    .update(cx, |grid, cx| grid.focus_table(window, cx));
            }
            Err(error) => {
                // 撤不下去（这个人本月不计发了……）：这一批留在原来的栈里，原因告诉使用者
                let history = self.histories.entry(month).or_default();
                if undoing {
                    history.undo.push(batch);
                } else {
                    history.redo.push(batch);
                }
                support::failure(format!("{verb}没有做成：{error}"), window, cx);
            }
        }
        cx.notify();
    }
}

/// 改一格之后被取整的通知（界面分册 5.9 的做法：取整要让人知道）。
const ROUNDED_NOTICE: &str = "这一格按项目的取整方式取整了";

/// 写完一批（粘贴、导入）的通知：有被取整的格时是提醒（界面分册 5.9），否则是成功通知。不写金额。
fn notices_after(report: &EntryEditReport, window: &mut Window, cx: &mut App) {
    if report.rounded_cells > 0 {
        support::warn(
            format!(
                "已写入 {} 格，其中 {} 格按取整方式取整了",
                report.written, report.rounded_cells
            ),
            window,
            cx,
        );
    } else {
        support::success(format!("已写入 {} 格", report.written), window, cx);
    }
}

// 这一段是页面对外的入口：工具行、底部说明行上的按钮调的，以及界面测试、自动截图要用的。
impl PayrollPage {
    /// 工具行的"粘贴"：读系统剪贴板，和在表格里按 Ctrl+V 等价（给不记得快捷键的人）。
    /// 组件读剪贴板、算落点，再用 `Paste` 事件交回来（[`Self::preview_paste`]）。
    pub(crate) fn paste(&mut self, cx: &mut Context<Self>) {
        self.grid
            .update(cx, |grid, cx| grid.paste_from_clipboard(cx));
    }

    /// "从文件导入…"：系统的"打开"对话框，选一个现行表格式的文件，在后台读它、取预览。
    pub(crate) fn pick_import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(support::pick_files(false));
        cx.spawn_in(window, async move |this, cx| {
            // 取消选择、或者打不开选择框时什么都不做
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let _ = this.update_in(cx, |page, window, cx| page.import_from(path, window, cx));
        })
        .detach();
    }

    /// 读指定的文件取导入的预览（界面测试直接调，不弹选择框）。读文件放在后台线程。
    pub fn import_from(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(month) = self.open_month() else {
            return;
        };
        if self.importing {
            return;
        }
        let service = Arc::clone(&self.service);
        let scan_path = path.clone();
        self.importing = true;
        self.import_month = Some(month);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.preview_sheet_import(month, &scan_path) })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.import_previewed(path, result, window, cx)
            });
        })
        .detach();
    }

    /// 导入的预览取回来了：通过就弹预览对话框；服务层整批拒绝（认不出人的行……）弹出原因、只有"关闭"；
    /// 别的错（读不了文件……）弹通知。界面测试也直接调它，喂一份结果。
    ///
    /// 读文件的那一会儿使用者切走了月份（或者那个月份封账了）就不弹：预览是按发起时的月份算的，弹出来之后
    /// "确认写入"写的是此刻看着的月份，会把按 A 月算的改动写进 B 月。提醒一句，回到那个月份再导入一次。
    /// 界面测试直接喂结果时没有记月份（[`Self::import_month`] 是空的），照旧按正在看着的月份。
    pub fn import_previewed(
        &mut self,
        path: PathBuf,
        result: Result<EntryEditPreview, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.importing = false;
        let imported_for = self.import_month.take();
        if imported_for.is_some_and(|month| self.open_month() != Some(month)) {
            support::warn(IMPORT_MONTH_CHANGED_NOTICE, window, cx);
            cx.notify();
            return;
        }
        match result {
            Ok(preview) => self.open_preview(
                Origin::Imported {
                    file_name: file_name_of(&path),
                },
                preview,
                window,
                cx,
            ),
            Err(AppError::Issues(issues)) => self.open_refused(
                file_name_of(&path),
                issues
                    .errors
                    .into_iter()
                    .map(|error| error.message)
                    .collect(),
                window,
                cx,
            ),
            Err(error) => support::failure(error.to_string(), window, cx),
        }
        cx.notify();
    }

    /// 预览里点了"确认写入"：把预览里的 `changes` 原样交给 `set_entries`（来源记粘贴或导入），
    /// 用带回的新数据重画，这一批进撤销栈。服务层拒绝（预览之后有什么变了）时留在对话框里说明。
    pub fn confirm_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.open_preview.clone() else {
            return;
        };
        let Some((month, source, preview)) = form.read(cx).pending() else {
            return;
        };
        // 按钮本来就禁用，这里是第二道；看着的月份换了也不写
        if preview.error_cells > 0 || self.open_month() != Some(month) {
            return;
        }
        let batch = EditBatch {
            source,
            forward: preview.changes.clone(),
            prior: prior_of(&preview),
        };
        match self.service.set_entries(month, &preview.changes, source) {
            Ok(report) => {
                self.close_preview(window, cx);
                self.after_change(window, cx);
                self.record(month, batch);
                notices_after(&report, window, cx);
            }
            Err(error) => {
                let text = error.to_string();
                form.update(cx, |form, cx| form.set_problem(text, cx));
            }
        }
        cx.notify();
    }

    /// 关掉预览（"取消"，或者被拒的导入的"关闭"）：什么都不写，光标交回表格。
    pub fn close_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_preview = None;
        window.close_dialog(cx);
        self.grid
            .update(cx, |grid, cx| grid.focus_table(window, cx));
        cx.notify();
    }

    /// 预览被 Esc、点遮罩或右上角的关闭按钮关掉了（组件库的 `on_close`）：对话框已经不在了，
    /// 这里只把页面记着的那一份清掉，不再关一次。
    pub(crate) fn preview_dismissed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_preview = None;
        self.grid
            .update(cx, |grid, cx| grid.focus_table(window, cx));
        cx.notify();
    }

    /// 撤销最近的一批：再提交一批"改回原值"（经服务层，有校验和日志）。栈空时不响应。
    pub fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(month) = self.open_month() else {
            return;
        };
        let Some(batch) = self
            .histories
            .get_mut(&month)
            .and_then(|history| history.undo.pop())
        else {
            return;
        };
        self.replay(month, batch, true, window, cx);
    }

    /// 重做最近撤销的一批。栈空时不响应。
    pub fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(month) = self.open_month() else {
            return;
        };
        let Some(batch) = self
            .histories
            .get_mut(&month)
            .and_then(|history| history.redo.pop())
        else {
            return;
        };
        self.replay(month, batch, false, window, cx);
    }

    /// 切到别的月份之前：正在编辑、文字还没确认的那一格先交出来裁定。返回真表示要等裁定：组件接着发出
    /// `Commit`，写入之后在 [`Self::commit_cell`] 里切过去（[`Self::pending_month`]），拦下了就提醒一句、
    /// 留在本月（界面分册 2.1.4）。返回假表示可以切了（没在编辑，或者文字没改）。
    pub(super) fn edit_blocks_leaving(
        &mut self,
        target: PayMonth,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.grid.read(cx).editing_cell(cx).is_none() {
            self.pending_month = None;
            return false;
        }
        self.grid
            .update(cx, |grid, cx| grid.request_commit(window, cx));
        // 文字没改：组件当场结束编辑、不交；改了：记下要切去的月份，等裁定
        self.pending_month = self.grid.read(cx).pending().is_some().then_some(target);
        self.pending_month.is_some()
    }

    // --- 界面测试、自动截图读状态 -------------------------------------------------

    /// 让某一格进入编辑（测试用；真人双击）。只读的格、整表只读时返回 `false`。
    pub fn begin_edit(
        &mut self,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.grid
            .update(cx, |grid, cx| grid.begin_edit(row, col, window, cx))
    }

    /// 从选中的格（没选中时是第 0 行第一个可编辑的列）起铺开一段文本、弹预览：和 Ctrl+V 等价，
    /// 只是不读剪贴板（界面测试、自动截图、表格高度检查用）。正在编辑、整表只读时什么都不做。
    pub fn open_paste_preview(&mut self, text: &str, cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| grid.paste_text(text, cx));
    }

    /// 此刻开着的预览对话框。
    pub fn preview_form(&self) -> Option<&Entity<PastePreviewForm>> {
        self.open_preview.as_ref()
    }

    /// 正在看的月份的撤销栈里有几批（能撤销的次数）；不是编辑中的月份是 0。
    pub fn undo_depth(&self) -> usize {
        self.history_of_displayed()
            .map_or(0, EditHistory::undo_depth)
    }

    /// 正在看的月份的重做栈里有几批。
    pub fn redo_depth(&self) -> usize {
        self.history_of_displayed()
            .map_or(0, EditHistory::redo_depth)
    }

    fn history_of_displayed(&self) -> Option<&EditHistory> {
        let month = self.open_month()?;
        self.histories.get(&month)
    }

    /// 底部说明行此刻画着的出错说明（正在编辑的格被服务层拦下时的那一句）；没有是 `None`。
    pub fn cell_problem(&self) -> Option<&str> {
        self.shown_problem.as_deref()
    }

    /// 正在后台读导入的文件。
    pub fn importing(&self) -> bool {
        self.importing
    }
}

#[cfg(test)]
mod tests {
    //! 不依赖窗口：把服务层的预览翻成"改回原值"的一批、拼汇总的句子、预览表的行。

    use super::*;
    use hr_app::EmployeeId;

    fn change(employee: i64, item: &str, text: Option<&str>) -> EntryChange {
        EntryChange {
            employee: EmployeeId(employee),
            item_code: item.to_string(),
            amount_text: text.is_none().then(|| "1".to_string()),
            text: text.map(str::to_string),
        }
    }

    fn cell(
        employee: i64,
        item: &str,
        old_cents: Option<i64>,
        old_text: Option<&str>,
    ) -> PreviewCell {
        PreviewCell {
            employee: EmployeeId(employee),
            employee_no: format!("S{employee:04}"),
            name: format!("某{employee}"),
            item_code: item.to_string(),
            item_label: format!("项目{item}"),
            old_cents,
            new_cents: Some(100),
            old_text: old_text.map(str::to_string),
            new_text: None,
            rounded: false,
            problem: None,
        }
    }

    #[test]
    fn the_prior_batch_restores_what_the_cells_held_before() {
        let preview = EntryEditPreview {
            changes: vec![
                change(1, "a", None),
                change(2, "remark", Some("新备注")),
                change(3, "b", None),
            ],
            cells: vec![
                cell(1, "a", Some(123_456), None),
                cell(2, "remark", None, Some("旧备注")),
                cell(3, "b", None, None),
            ],
            error_cells: 0,
            rounded_cells: 0,
            employees: 3,
        };
        let prior = prior_of(&preview);
        assert_eq!(prior.len(), 3);
        // 金额：分拼成不带千分位的原文
        assert_eq!(prior[0].amount_text.as_deref(), Some("1234.56"));
        assert_eq!(prior[1].text.as_deref(), Some("旧备注"));
        // 原来是空的格：清空
        assert_eq!(prior[2].amount_text.as_deref(), Some(""));
        // 负数也对（小验证里 `-105` 拼成 "--1.95" 出过错）
        assert_eq!(plain_cents(-105), "-1.05");
        assert_eq!(plain_cents(-1), "-0.01");
    }

    #[test]
    fn the_problem_line_names_the_item_the_person_and_the_reason() {
        let mut problem = cell(7, "a", None, None);
        problem.problem = Some("不是金额，请写成 1234.56 这样的数字".to_string());
        assert_eq!(
            problem_text(&problem),
            "项目a（某7，S0007）：不是金额，请写成 1234.56 这样的数字"
        );
        let preview = EntryEditPreview {
            changes: vec![change(7, "a", None)],
            cells: vec![problem],
            error_cells: 1,
            rounded_cells: 0,
            employees: 1,
        };
        assert_eq!(
            first_problem(&preview).as_deref(),
            Some("项目a（某7，S0007）：不是金额，请写成 1234.56 这样的数字")
        );
    }

    #[test]
    fn the_summary_counts_cells_people_and_items_and_says_what_was_skipped() {
        let mut preview = EntryEditPreview {
            changes: vec![
                change(1, "a", None),
                change(1, "b", None),
                change(2, "a", None),
            ],
            cells: vec![
                cell(1, "a", None, None),
                cell(1, "b", None, None),
                cell(2, "a", None, None),
            ],
            error_cells: 0,
            rounded_cells: 0,
            employees: 2,
        };
        let (summary, error_line, hint) = describe(
            &Origin::Pasted {
                skipped: 2,
                from: "某一（S0001）的「考勤扣款」".to_string(),
            },
            &preview,
        );
        assert_eq!(
            summary,
            "将写入 3 格（2 人、2 项），从某一（S0001）的「考勤扣款」起铺开；跳过 2 格（只读列或越界）。"
        );
        assert_eq!(error_line, None);
        assert_eq!(hint, None);

        // 没有跳过的不写那一句；被取整的格要报
        preview.rounded_cells = 1;
        let (summary, _, _) = describe(
            &Origin::Pasted {
                skipped: 0,
                from: "选中的格".to_string(),
            },
            &preview,
        );
        assert_eq!(
            summary,
            "将写入 3 格（2 人、2 项），从选中的格起铺开；被取整 1 格。"
        );

        // 有一格有问题：另起一行红字
        preview.error_cells = 1;
        preview.cells[2].problem = Some("本月不计发的人不能编辑".to_string());
        let (summary, error_line, hint) = describe(
            &Origin::Imported {
                file_name: "某公司工资表202701.xlsx".to_string(),
            },
            &preview,
        );
        assert!(summary.starts_with(
            "从文件「某公司工资表202701.xlsx」导入：将写入 2 格（2 人、2 项）；被取整 1 格。"
        ));
        assert_eq!(
            error_line.as_deref(),
            Some("有 1 格有问题，这一块不会写入。")
        );
        assert_eq!(hint, None, "没有代扣医疗那一列的格时不提合并数");

        // 导入的格里有代扣医疗：顶部提醒合并数那一句；粘贴的同一格不提
        preview.cells[0].item_code = pay_item::SOCIAL_MEDICAL.to_string();
        let imported = Origin::Imported {
            file_name: String::new(),
        };
        assert_eq!(
            describe(&imported, &preview).2.as_deref(),
            Some(MERGED_MEDICAL_HINT)
        );
        let pasted = Origin::Pasted {
            skipped: 0,
            from: String::new(),
        };
        assert_eq!(describe(&pasted, &preview).2, None);
    }

    #[test]
    fn a_preview_row_shows_old_and_new_and_says_why_a_cell_is_refused() {
        let mut refused = cell(1, "a", Some(-150), None);
        refused.new_cents = None;
        refused.problem = Some("扣款项请填正数，系统当扣款项处理".to_string());
        let row = row_of(&refused);
        assert_eq!(row.old, "-1.50");
        assert_eq!(row.new, "");
        assert_eq!(row.note, "扣款项请填正数，系统当扣款项处理");
        assert_eq!(row.note_kind, NoteKind::Problem);
        assert!(row.problem);

        let mut rounded = cell(1, "a", None, None);
        rounded.rounded = true;
        let row = row_of(&rounded);
        assert_eq!(row.note, ROUNDED_NOTE);
        assert_eq!(row.note_kind, NoteKind::Rounded);
        assert!(!row.problem);

        // 文字项显示新旧文字，不显示金额
        let mut text = cell(1, "remark", None, Some("旧"));
        text.new_text = Some("新".to_string());
        let row = row_of(&text);
        assert_eq!((row.old.as_str(), row.new.as_str()), ("旧", "新"));
    }

    #[test]
    fn a_new_batch_clears_the_redo_stack_and_the_undo_stack_is_bounded() {
        let mut history = EditHistory::default();
        let batch = |n: i64| EditBatch {
            source: EntrySource::Single,
            forward: vec![change(n, "a", None)],
            prior: vec![change(n, "a", None)],
        };
        history.record(batch(1));
        history.record(batch(2));
        let undone = history.undo.pop().expect("有可撤销的");
        history.redo.push(undone);
        assert_eq!((history.undo_depth(), history.redo_depth()), (1, 1));
        // 新写一批：重做栈清空
        history.record(batch(3));
        assert_eq!((history.undo_depth(), history.redo_depth()), (2, 0));
        let over = i64::try_from(HISTORY_LIMIT + 4).expect("不越界");
        for n in 4..over {
            history.record(batch(n));
        }
        assert_eq!(history.undo_depth(), HISTORY_LIMIT, "太早的批次丢掉");
    }
}
