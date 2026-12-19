//! 验证程序的界面：左侧菜单 + 七个验证页。
//!
//! 交互模式下按页人工验证；自动巡航（`autopilot.rs`）和无头界面测试（`tests/ui.rs`）
//! 都通过这里的公开方法驱动同一套逻辑，所以放在库里面而不只是程序里。

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::checks::{self, CheckResult, FormRow};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::chart::BarChart;
use gpui_kit::component::date_picker::{DatePicker, DatePickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::table::{
    Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
};
use gpui_kit::component::{ActiveTheme, IndexPath, StyledExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EntityInputHandler, FontWeight,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Render, SharedString, Styled,
    Window, div, px,
};
use rust_decimal::Decimal;
use rust_decimal::prelude::FromStr;

/// 表格页的按键上下文：只有焦点在表格页里时，Ctrl+V 才粘贴进表格。
const PAYROLL_GRID_CONTEXT: &str = "PayrollGrid";

// 表格页的"粘贴"快捷键动作。
gpui_kit::actions!(validation, [PasteIntoGrid]);

/// 注册界面需要的按键绑定。程序入口和无头界面测试都要调用，否则快捷键不生效。
pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "ctrl-v",
        PasteIntoGrid,
        Some(PAYROLL_GRID_CONTEXT),
    )]);
}

/// 字符消息注入用的中英混排样例。
const IME_SAMPLE: &str = "张三 工资表 2026（元）";

/// 下拉框的部门选项（编造）。
const DEPARTMENTS: [&str; 4] = ["财务部", "人事部", "生产部", "销售部"];

/// 表格页的列：(键, 标题, 是否可编辑)。第 0 列是序号，不可编辑。
const PAYROLL_COLUMNS: [(&str, &str, bool); 6] = [
    ("no", "序号", false),
    ("emp_no", "工号", true),
    ("name", "姓名", true),
    ("dept", "部门", true),
    ("base_pay", "基本工资", true),
    ("bonus", "奖金", true),
];

/// 验证页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Overview,
    Ime,
    Table,
    Form,
    Db,
    Excel,
    Chart,
}

impl Page {
    pub const ALL: [Page; 7] = [
        Page::Overview,
        Page::Ime,
        Page::Table,
        Page::Form,
        Page::Db,
        Page::Excel,
        Page::Chart,
    ];

    fn title(self) -> &'static str {
        match self {
            Page::Overview => "自检总览",
            Page::Ime => "中文输入",
            Page::Table => "表格与 Excel 粘贴",
            Page::Form => "表单控件",
            Page::Db => "SQLite 数据库",
            Page::Excel => "Excel 导入导出",
            Page::Chart => "图表",
        }
    }
}

/// 中文输入页的两个输入框。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImeField {
    Name,
    Masked,
}

/// 当前时刻，格式 `HH:MM:SS.mmm`（只用于诊断日志，不引入日期库）。
fn clock() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() % 86_400_000)
        .unwrap_or(0);
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        millis / 3_600_000,
        (millis % 3_600_000) / 60_000,
        (millis % 60_000) / 1_000,
        millis % 1_000
    )
}

// ---------------------------------------------------------------------------
// 表格页：工资表（可编辑 + 粘贴）
// ---------------------------------------------------------------------------

/// 工资表的一行。金额在这里先按文本保存，正式代码里应解析为 Decimal。
#[derive(Debug, Clone, PartialEq)]
pub struct PayrollRow {
    emp_no: String,
    name: String,
    dept: String,
    base_pay: String,
    bonus: String,
}

impl PayrollRow {
    fn new(emp_no: &str, name: &str, dept: &str, base_pay: &str, bonus: &str) -> Self {
        Self {
            emp_no: emp_no.to_string(),
            name: name.to_string(),
            dept: dept.to_string(),
            base_pay: base_pay.to_string(),
            bonus: bonus.to_string(),
        }
    }

    /// 按列号取值；列号与 [`PAYROLL_COLUMNS`] 对应。
    fn get(&self, col: usize) -> String {
        match col {
            1 => self.emp_no.clone(),
            2 => self.name.clone(),
            3 => self.dept.clone(),
            4 => self.base_pay.clone(),
            5 => self.bonus.clone(),
            _ => String::new(),
        }
    }

    /// 按列号写值；不可编辑的列直接忽略。
    fn set(&mut self, col: usize, value: String) {
        match col {
            1 => self.emp_no = value,
            2 => self.name = value,
            3 => self.dept = value,
            4 => self.base_pay = value,
            5 => self.bonus = value,
            _ => {}
        }
    }

    fn summary(&self) -> String {
        format!(
            "{} {} {} 基本工资 {} 奖金 {}",
            self.emp_no, self.name, self.dept, self.base_pay, self.bonus
        )
    }
}

/// 造 200 行示例工资（编造数据）。
fn sample_rows() -> Vec<PayrollRow> {
    (0..200)
        .map(|i| {
            PayrollRow::new(
                &format!("E{i:05}"),
                &format!("测试员工{i}"),
                DEPARTMENTS[i % DEPARTMENTS.len()],
                &format!("{}.{:02}", 8000 + (i % 7) * 137, i % 100),
                "0.00",
            )
        })
        .collect()
}

/// 工资表的委托：负责画单元格；正在编辑的单元格画成输入框。
struct PayrollDelegate {
    rows: Vec<PayrollRow>,
    /// 正在编辑的 (行, 列)。
    editing: Option<(usize, usize)>,
    /// 单元格编辑框（由界面持有，这里只留句柄用于绘制）。
    cell_input: Entity<InputState>,
}

impl TableDelegate for PayrollDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        PAYROLL_COLUMNS.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        let (key, name, editable) = PAYROLL_COLUMNS[col_ix];
        let column = Column::new(key, name)
            .sortable()
            .resizable(editable)
            .movable(false);
        if editable {
            column
        } else {
            column.width(px(56.))
        }
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) {
        // 排序会打乱行号，先结束编辑，避免把值写进错误的行。
        self.editing = None;
        match sort {
            ColumnSort::Default => self.rows.sort_by(|a, b| a.emp_no.cmp(&b.emp_no)),
            ColumnSort::Ascending => self.rows.sort_by_key(|row| row.get(col_ix)),
            ColumnSort::Descending => self
                .rows
                .sort_by_key(|row| std::cmp::Reverse(row.get(col_ix))),
        }
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if self.editing == Some((row_ix, col_ix)) {
            return Input::new(&self.cell_input)
                .id(SharedString::from(format!("cell-{row_ix}-{col_ix}")))
                .into_any_element();
        }
        let text = match (col_ix, self.rows.get(row_ix)) {
            (0, _) => (row_ix + 1).to_string(),
            (_, Some(row)) => row.get(col_ix),
            (_, None) => String::new(),
        };
        div().child(text).into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 表单页：已保存记录（只读表格）
// ---------------------------------------------------------------------------

const SAVED_COLUMNS: [(&str, &str); 5] = [
    ("emp_no", "工号"),
    ("name", "姓名"),
    ("base_pay", "基本工资（元）"),
    ("dept", "部门"),
    ("hire_date", "入职日期"),
];

struct SavedDelegate {
    rows: Vec<FormRow>,
}

impl TableDelegate for SavedDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        SAVED_COLUMNS.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        let (key, name) = SAVED_COLUMNS[col_ix];
        Column::new(key, name).sortable().movable(false)
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) {
        let key = |row: &FormRow| match col_ix {
            0 => row.emp_no.clone(),
            1 => row.name.clone(),
            2 => row.base_pay_cents.to_string(),
            3 => row.dept.clone(),
            _ => row.hire_date.clone(),
        };
        match sort {
            ColumnSort::Default => self.rows.sort_by(|a, b| a.emp_no.cmp(&b.emp_no)),
            ColumnSort::Ascending => self.rows.sort_by_key(key),
            ColumnSort::Descending => self.rows.sort_by_key(|row| std::cmp::Reverse(key(row))),
        }
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let text = match self.rows.get(row_ix) {
            Some(row) if col_ix == 2 => {
                let cents = row.base_pay_cents;
                format!("{}.{:02}", cents.div_euclid(100), cents.rem_euclid(100))
            }
            Some(row) => match col_ix {
                0 => row.emp_no.clone(),
                1 => row.name.clone(),
                3 => row.dept.clone(),
                _ => row.hire_date.clone(),
            },
            None => String::new(),
        };
        div().child(text).into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 界面主体
// ---------------------------------------------------------------------------

/// 验证程序的界面状态。
pub struct ValidationApp {
    page: Page,
    out_dir: PathBuf,
    /// 不依赖界面的自检结果（启动时跑一次，之后可在对应页重跑）。
    checks: Vec<CheckResult>,

    // 中文输入页
    ime_name: Entity<InputState>,
    ime_masked: Entity<InputState>,
    ime_log: Vec<SharedString>,

    // 表格页
    table: Entity<TableState<PayrollDelegate>>,
    cell_input: Entity<InputState>,
    table_status: SharedString,

    // 表单页
    form_no: Entity<InputState>,
    form_name: Entity<InputState>,
    form_pay: Entity<InputState>,
    form_dept: Entity<SelectState<Vec<String>>>,
    form_date: Entity<DatePickerState>,
    form_saved: Entity<TableState<SavedDelegate>>,
    form_status: SharedString,

    // 数据库页 / Excel 页
    db_status: SharedString,
    excel_status: SharedString,
}

impl ValidationApp {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        checks: Vec<CheckResult>,
        out_dir: PathBuf,
    ) -> Self {
        let ime_name = cx
            .new(|cx| InputState::new(window, cx).placeholder("请用中文输入法输入，例如：张三丰"));
        let ime_masked = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("掩码显示")
        });
        let cell_input = cx.new(|cx| InputState::new(window, cx));
        let table = cx.new(|cx| {
            let delegate = PayrollDelegate {
                rows: sample_rows(),
                editing: None,
                cell_input: cell_input.clone(),
            };
            TableState::new(delegate, window, cx)
                .cell_selectable(true)
                .row_selectable(true)
                .col_selectable(false)
        });

        let form_no = cx.new(|cx| InputState::new(window, cx).placeholder("如 E00001"));
        let form_name = cx.new(|cx| InputState::new(window, cx).placeholder("如 李四"));
        let form_pay = cx.new(|cx| InputState::new(window, cx).default_value("8500.50"));
        let form_dept = cx.new(|cx| {
            let items: Vec<String> = DEPARTMENTS.iter().map(|dept| dept.to_string()).collect();
            SelectState::new(items, Some(IndexPath::new(0)), window, cx)
        });
        let form_date = cx.new(|cx| DatePickerState::new(window, cx));
        let saved = checks::load_form_rows(&out_dir).unwrap_or_default();
        let saved_count = saved.len();
        let form_saved = cx.new(|cx| {
            TableState::new(SavedDelegate { rows: saved }, window, cx)
                .row_selectable(true)
                .cell_selectable(false)
        });

        cx.subscribe_in(&ime_name, window, |this, _, event: &InputEvent, _, cx| {
            this.on_ime_event(ImeField::Name, event, cx);
        })
        .detach();
        cx.subscribe_in(&ime_masked, window, |this, _, event: &InputEvent, _, cx| {
            this.on_ime_event(ImeField::Masked, event, cx);
        })
        .detach();
        cx.subscribe_in(
            &cell_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                this.on_cell_input_event(event, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, window, cx| {
            this.on_table_event(event, window, cx);
        })
        .detach();

        Self {
            page: Page::Overview,
            out_dir,
            checks,
            ime_name,
            ime_masked,
            ime_log: Vec::new(),
            table,
            cell_input,
            table_status: "单击选中；双击编辑；回车保存并下移".into(),
            form_no,
            form_name,
            form_pay,
            form_dept,
            form_date,
            form_saved,
            form_status: if saved_count == 0 {
                "尚未保存记录".into()
            } else {
                format!("数据库里已有 {saved_count} 条记录").into()
            },
            db_status: "点击按钮重新跑一遍写入与汇总".into(),
            excel_status: "点击按钮导出并读回校验".into(),
        }
    }

    // --- 中文输入页 -------------------------------------------------------

    fn on_ime_event(&mut self, field: ImeField, event: &InputEvent, cx: &mut Context<Self>) {
        let input = match field {
            ImeField::Name => &self.ime_name,
            ImeField::Masked => &self.ime_masked,
        };
        let value = input.read(cx).value().to_string();
        let composing = input.read(cx).is_composing();
        let event_name = match event {
            InputEvent::Change => "变更",
            InputEvent::PressEnter { .. } => "回车",
            InputEvent::Focus => "获得焦点",
            InputEvent::Blur => "失去焦点",
        };
        let field_name = match field {
            ImeField::Name => "姓名框",
            ImeField::Masked => "掩码框",
        };
        let line = format!(
            "{}  {}｜{}｜字符 {}｜字节 {}｜输入法组合中 = {}｜值 = {:?}",
            clock(),
            field_name,
            event_name,
            value.chars().count(),
            value.len(),
            composing,
            value
        );
        self.ime_log.insert(0, line.into());
        self.ime_log.truncate(10);
        cx.notify();
    }

    /// 把焦点放进姓名框（自动巡航与"模拟字符消息"按钮共用）。
    pub fn focus_ime_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ime_name
            .update(cx, |input, cx| input.focus(window, cx));
    }

    /// 姓名框当前内容。
    pub fn ime_value(&self, cx: &App) -> String {
        self.ime_name.read(cx).value().to_string()
    }

    /// 姓名框是否处于输入法组合中（拼音还没上屏）。
    pub fn ime_is_composing(&self, cx: &App) -> bool {
        self.ime_name.read(cx).is_composing()
    }

    /// 模拟输入法的预编辑（拼音）串：与 Windows 平台层收到组合串消息时的调用一致，
    /// 把拼音"标记"进姓名框。无头测试用，真实的输入法消息走的是同一个接口。
    pub fn ime_mark(&mut self, composition: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.ime_name.update(cx, |input, cx| {
            // 光标停在预编辑串末尾（按 UTF-16 单元计），与平台层取不到光标位置时的做法一致
            let caret = composition.encode_utf16().count();
            EntityInputHandler::replace_and_mark_text_in_range(
                input,
                None,
                composition,
                Some(caret..caret),
                window,
                cx,
            );
        });
    }

    /// 模拟输入法上屏：与 Windows 平台层收到结果串消息时的调用一致，
    /// 用选好的文字替换正在组合的拼音。
    pub fn ime_commit(&mut self, result: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.ime_name.update(cx, |input, cx| {
            EntityInputHandler::replace_text_in_range(input, None, result, window, cx);
        });
    }

    /// 清空中文输入页的两个输入框和日志。
    pub fn reset_ime_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for input in [&self.ime_name, &self.ime_masked] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.ime_log.clear();
        cx.notify();
    }

    /// 切换到指定页（自动巡航用）。
    pub fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }

    // --- 表格页 -----------------------------------------------------------

    fn on_table_event(&mut self, event: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        match *event {
            TableEvent::DoubleClickedCell(row, col) => self.begin_edit(row, col, window, cx),
            TableEvent::SelectCell(row, col) => {
                // 进入编辑状态时程序自己也会选中单元格并触发本事件；
                // 这时保留"正在编辑"的提示，避免被"已选中"覆盖
                if self.table.read(cx).delegate().editing.is_none() {
                    self.table_status =
                        format!("已选中 (行 {row}, 列 {col})，可按 Ctrl+V 粘贴").into();
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn on_cell_input_event(
        &mut self,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::PressEnter { .. } => {
                if let Some((row, col)) = self.commit_edit(cx) {
                    self.table_status = format!("已保存 (行 {row}, 列 {col})").into();
                    let row_count = self.table.read(cx).delegate().rows.len();
                    if row + 1 < row_count {
                        self.begin_edit(row + 1, col, window, cx);
                    }
                }
            }
            // 焦点离开编辑框即保存，避免用户点到别处时丢掉刚输入的值
            InputEvent::Blur => {
                self.commit_edit(cx);
            }
            InputEvent::Change | InputEvent::Focus => {}
        }
        cx.notify();
    }

    /// 让某个单元格进入编辑状态。
    pub fn begin_edit(
        &mut self,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !PAYROLL_COLUMNS[col].2 {
            return;
        }
        let Some(current) = self
            .table
            .read(cx)
            .delegate()
            .rows
            .get(row)
            .map(|r| r.get(col))
        else {
            return;
        };
        self.cell_input.update(cx, |input, cx| {
            input.set_value(current, window, cx);
            input.focus(window, cx);
        });
        self.table.update(cx, |table, cx| {
            table.delegate_mut().editing = Some((row, col));
            table.set_selected_cell(row, col, cx);
        });
        self.table_status = format!("正在编辑 (行 {row}, 列 {})", PAYROLL_COLUMNS[col].1).into();
        cx.notify();
    }

    /// 结束编辑并把编辑框里的值写回单元格；返回刚保存的 (行, 列)。
    fn commit_edit(&mut self, cx: &mut Context<Self>) -> Option<(usize, usize)> {
        let (row, col) = self.table.read(cx).delegate().editing?;
        let value = self.cell_input.read(cx).value().trim().to_string();
        self.table.update(cx, |table, cx| {
            if let Some(cell) = table.delegate_mut().rows.get_mut(row) {
                cell.set(col, value);
            }
            table.delegate_mut().editing = None;
            table.refresh(cx);
        });
        Some((row, col))
    }

    /// 从系统剪贴板读取文本（Excel 复制出来的是制表符分隔的多行文本），
    /// 从当前选中单元格开始铺进表格。
    pub fn paste_from_clipboard(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            self.table_status = "剪贴板里没有文本，请先在 Excel 里选中区域并复制".into();
            cx.notify();
            return;
        };
        // Excel 复制的文本以换行结尾，末尾的空行不算数据。
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let block: Vec<Vec<&str>> = normalized
            .split('\n')
            .filter(|line| !line.is_empty())
            .map(|line| line.split('\t').collect())
            .collect();
        let block_width = block.iter().map(Vec::len).max().unwrap_or(0);
        // 第 0 列是序号，不能作为粘贴起点。
        let (row0, col0) = self.table.read(cx).selected_cell().unwrap_or((0, 1));
        let col0 = col0.max(1);

        let mut pasted_rows = 0;
        self.table.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            for (row_offset, line) in block.iter().enumerate() {
                let Some(cell_row) = delegate.rows.get_mut(row0 + row_offset) else {
                    break;
                };
                for (col_offset, cell) in line.iter().enumerate() {
                    let col = col0 + col_offset;
                    if PAYROLL_COLUMNS[col].2 {
                        cell_row.set(col, cell.trim().to_string());
                    }
                }
                pasted_rows += 1;
            }
            delegate.editing = None;
            table.refresh(cx);
        });
        self.table_status = format!(
            "已粘贴 {pasted_rows} 行 × {block_width} 列，起始单元格 (行 {row0}, 列 {col0})"
        )
        .into();
        cx.notify();
    }

    /// 选中指定单元格（自动巡航用）。
    pub fn select_cell(&mut self, row: usize, col: usize, cx: &mut Context<Self>) {
        self.table
            .update(cx, |table, cx| table.set_selected_cell(row, col, cx));
    }

    /// 改写正在编辑的单元格输入框里的值（自动巡航用）。
    pub fn set_editing_value(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.cell_input.update(cx, |input, cx| {
            input.set_value(value.to_string(), window, cx)
        });
    }

    /// 结束编辑，回到纯展示状态。
    pub fn end_edit(&mut self, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        cx.notify();
    }

    /// 工资表前几行的文字摘要（自动巡航写报告用）。
    pub fn table_summary(&self, cx: &App, rows: usize) -> Vec<String> {
        self.table
            .read(cx)
            .delegate()
            .rows
            .iter()
            .take(rows)
            .map(PayrollRow::summary)
            .collect()
    }

    pub fn table_status(&self) -> String {
        self.table_status.to_string()
    }

    // --- 表单页 -----------------------------------------------------------

    /// 填入表单各字段（自动巡航用）。
    pub fn fill_form(
        &mut self,
        emp_no: &str,
        name: &str,
        base_pay: &str,
        dept_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.form_no.update(cx, |input, cx| {
            input.set_value(emp_no.to_string(), window, cx)
        });
        self.form_name.update(cx, |input, cx| {
            input.set_value(name.to_string(), window, cx)
        });
        self.form_pay.update(cx, |input, cx| {
            input.set_value(base_pay.to_string(), window, cx)
        });
        self.form_dept.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::new(dept_index)), window, cx);
        });
        cx.notify();
    }

    /// 校验表单并写入 SQLite，然后刷新已保存列表。
    pub fn save_form(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let emp_no = self.form_no.read(cx).value().trim().to_string();
        let name = self.form_name.read(cx).value().trim().to_string();
        let pay_text = self.form_pay.read(cx).value().trim().to_string();
        let dept_index = self
            .form_dept
            .read(cx)
            .selected_index(cx)
            .map_or(0, |path| path.row);
        let dept = DEPARTMENTS
            .get(dept_index)
            .copied()
            .unwrap_or(DEPARTMENTS[0]);
        // DatePicker 未选择时 Display 输出 "nil"，这里转成空串，入库和展示都按"未选择"处理
        let picked = self.form_date.read(cx).date().to_string();
        let hire_date = if picked == "nil" {
            String::new()
        } else {
            picked
        };

        if emp_no.is_empty() || name.is_empty() {
            self.form_status = "工号和姓名不能为空".into();
            cx.notify();
            return;
        }
        let Ok(pay) = Decimal::from_str(&pay_text) else {
            self.form_status = format!("基本工资“{pay_text}”不是合法金额").into();
            cx.notify();
            return;
        };
        let Some(cents) = checks::decimal_to_cents(pay) else {
            self.form_status = format!("基本工资“{pay_text}”超出可存储范围").into();
            cx.notify();
            return;
        };

        let row = FormRow {
            emp_no: emp_no.clone(),
            name: name.clone(),
            base_pay_cents: cents,
            dept: dept.to_string(),
            hire_date: hire_date.clone(),
        };
        match checks::upsert_form_row(&self.out_dir, &row) {
            Ok(()) => {
                let hire_text = if hire_date.is_empty() {
                    "未选择".to_string()
                } else {
                    hire_date.clone()
                };
                self.form_status = format!(
                    "已保存：{emp_no} {name} {dept} {pay} 元（入库 {cents} 分），入职日期 {hire_text}"
                )
                .into();
                self.reload_saved(cx);
            }
            Err(error) => {
                self.form_status = format!("保存失败：{error:#}").into();
            }
        }
        cx.notify();
    }

    fn reload_saved(&mut self, cx: &mut Context<Self>) {
        let rows = checks::load_form_rows(&self.out_dir).unwrap_or_default();
        self.form_saved.update(cx, |table, cx| {
            table.delegate_mut().rows = rows;
            table.refresh(cx);
        });
    }

    /// 把焦点放进基本工资框（测试用：验证数字框的键盘输入行为）。
    pub fn focus_form_pay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form_pay
            .update(cx, |input, cx| input.focus(window, cx));
    }

    /// 基本工资输入框里的原始文本（测试用）。
    pub fn form_pay_value(&self, cx: &App) -> String {
        self.form_pay.read(cx).value().to_string()
    }

    pub fn form_status(&self) -> String {
        self.form_status.to_string()
    }

    /// 图表数据：已保存记录的基本工资（没有记录时用编造的月度数据）。
    fn chart_data(&self, cx: &App) -> Vec<(String, f64)> {
        let saved: Vec<(String, f64)> = self
            .form_saved
            .read(cx)
            .delegate()
            .rows
            .iter()
            .map(|row| (row.name.clone(), row.base_pay_cents as f64 / 100.0))
            .collect();
        if saved.is_empty() {
            // 仅用于画图：图表组件的数值类型是 f64，正式代码只能在展示边界做这一步转换。
            [
                ("1月", 128_400.0),
                ("2月", 119_800.0),
                ("3月", 135_250.0),
                ("4月", 141_000.0),
                ("5月", 138_600.0),
                ("6月", 146_900.0),
            ]
            .iter()
            .map(|(month, total)| (month.to_string(), *total))
            .collect()
        } else {
            saved
        }
    }

    // --- 数据库页 / Excel 页 ----------------------------------------------

    /// 重跑 SQLite 自检并刷新状态。
    pub fn rerun_sqlite(&mut self, cx: &mut Context<Self>) {
        let result = checks::check_sqlite(&self.out_dir);
        self.db_status = SharedString::from(format_check(&result));
        self.replace_check(result);
        cx.notify();
    }

    /// 重跑 Excel 自检并刷新状态。
    pub fn rerun_excel(&mut self, cx: &mut Context<Self>) {
        let result = checks::check_excel(&self.out_dir);
        self.excel_status = SharedString::from(format_check(&result));
        self.replace_check(result);
        cx.notify();
    }

    fn replace_check(&mut self, result: CheckResult) {
        if let Some(slot) = self.checks.iter_mut().find(|old| old.name == result.name) {
            *slot = result;
        } else {
            self.checks.push(result);
        }
    }

    /// 全部自检结果（自动巡航写报告用）。
    pub fn checks(&self) -> &[CheckResult] {
        &self.checks
    }

    /// 自检产物的输出目录（自动巡航按同一目录查库）。
    pub fn out_dir(&self) -> &std::path::Path {
        &self.out_dir
    }

    // --- 渲染 ---------------------------------------------------------------

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut menu = SidebarMenu::new();
        for page in Page::ALL {
            menu = menu.child(
                SidebarMenuItem::new(page.title())
                    .active(self.page == page)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.page = page;
                        cx.notify();
                    })),
            );
        }
        Sidebar::new("sidebar")
            .w(px(208.))
            .header(
                div()
                    .v_flex()
                    .gap_1()
                    .py_2()
                    .child(Label::new("HR_SYS 第 0 期技术验证"))
                    .child(div().text_xs().child("GPUI Kit 0.13.0 · 单机版")),
            )
            .child(SidebarGroup::new("验证项").child(menu))
    }

    fn render_page(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.page {
            Page::Overview => self.render_overview(cx),
            Page::Ime => self.render_ime(cx),
            Page::Table => self.render_table(cx),
            Page::Form => self.render_form(cx),
            Page::Db => self.render_db(cx),
            Page::Excel => self.render_excel(cx),
            Page::Chart => self.render_chart(cx),
        }
    }

    fn render_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut list = div().v_flex().gap_2();
        for check in &self.checks {
            let (tag, color) = if check.ok {
                ("通过", theme.green)
            } else {
                ("失败", theme.red)
            };
            list = list.child(
                div()
                    .h_flex()
                    .gap_2()
                    .items_start()
                    .child(div().w(px(32.)).text_sm().text_color(color).child(tag))
                    .child(div().w(px(120.)).text_sm().child(check.name))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(check.detail.clone()),
                    ),
            );
        }
        div()
            .v_flex()
            .gap_3()
            .size_full()
            .child(heading("自检总览"))
            .child(div().text_sm().child(
                "以下三项不依赖界面，启动时已自动执行一次；带 ★ 的项目需要人工或自动巡航验证，见对应页。",
            ))
            .child(list)
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .text_sm()
                    .child("★ Windows 中文输入法：见「中文输入」页，必须人工用输入法实测")
                    .child("★ 表格单元格编辑与 Excel 粘贴：见「表格与 Excel 粘贴」页")
                    .child("★ 表单控件（数字、下拉、日期）：见「表单控件」页"),
            )
            .into_any_element()
    }

    fn render_ime(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut log = div().v_flex().gap_1();
        if self.ime_log.is_empty() {
            log = log.child(div().text_sm().child("（尚无输入事件）"));
        }
        for line in &self.ime_log {
            log = log.child(div().text_sm().child(line.clone()));
        }
        div()
            .v_flex()
            .gap_3()
            .size_full()
            .child(heading("中文输入（输入法实测）"))
            .child(div().v_flex().gap_2().w(px(560.)).child(
                field("单行输入框", Input::new(&self.ime_name).id("ime-name")),
            ))
            .child(field("掩码输入框", Input::new(&self.ime_masked).id("ime-masked")))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        Button::new("ime-wmchar")
                            .label("模拟字符消息：插入“张三 工资表 2026（元）”")
                            .on_click(cx.listener(|this, _, window, cx| {
                                // 与 Zed #56327 里出问题的样例同构：代码 / 数字 / 中文注释混在一行
                                match crate::win::hwnd_of(window) {
                                    Ok(hwnd) => {
                                        crate::win::post_chars(hwnd, IME_SAMPLE);
                                    }
                                    Err(error) => this.ime_log.insert(0, SharedString::from(error)),
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("ime-reset")
                            .label("清空")
                            .on_click(cx.listener(|this, _, window, cx| this.reset_ime_page(window, cx))),
                    ),
            )
            .child(checklist(vec![
                "1. 切到中文输入法，在姓名框连续输入“张三丰”。期望：框里只有“张三丰”，没有残留的拼音字母，也没有重复的字。",
                "2. 输入拼音到一半时用鼠标点窗口别处。期望：不崩溃；再点回来继续输入不乱码。",
                "3. 按退格删一个字。期望：一次正好删掉一个汉字。",
                "4. 在掩码框输入中文。期望：显示为圆点，圆点个数与汉字个数一致。",
                "5. 中英混排：“工资2026年12月（元）, OK”。期望：标点、数字、汉字都正确。",
                "下面的事件日志每次输入都会刷新：正常情况下“输入法组合中”在选字前为 true、选字后为 false。",
            ]))
            .child(heading_small("事件日志（最新在上）"))
            .child(log)
            .into_any_element()
    }

    fn render_table(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("table-page")
            .key_context(PAYROLL_GRID_CONTEXT)
            .v_flex()
            .gap_3()
            .size_full()
            .on_action(cx.listener(|this, _: &PasteIntoGrid, window, cx| {
                this.paste_from_clipboard(window, cx);
            }))
            .child(heading("表格与 Excel 粘贴"))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("paste")
                            .primary()
                            .label("从剪贴板粘贴（Ctrl+V）")
                            .on_click(cx.listener(|this, _, window, cx| this.paste_from_clipboard(window, cx))),
                    )
                    .child(div().text_sm().child(self.table_status.clone())),
            )
            .child(div().flex_1().min_h_0().child(
                DataTable::new(&self.table).stripe(true).bordered(true),
            ))
            .child(checklist(vec![
                "先在 Excel 里选中一块区域（例如 3 行 × 4 列）按 Ctrl+C，再回到这里单击选中起始单元格，按 Ctrl+V 或点上面的按钮。",
                "单击选中，双击进入编辑，回车保存并跳到下一行；点表头可排序，列宽可拖动。",
            ]))
            .into_any_element()
    }

    fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .v_flex()
            .gap_3()
            .size_full()
            .child(heading("表单控件"))
            .child(
                div()
                    .h_flex()
                    .gap_6()
                    .items_start()
                    .child(
                        div()
                            .v_flex()
                            .gap_2()
                            .w(px(360.))
                            .child(field("工号", Input::new(&self.form_no)))
                            .child(field("姓名", Input::new(&self.form_name)))
                            .child(field("基本工资（元）", NumberInput::new(&self.form_pay)))
                            .child(field("部门", Select::new(&self.form_dept)))
                            .child(field("入职日期", DatePicker::new(&self.form_date)))
                            .child(
                                Button::new("form-save")
                                    .primary()
                                    .label("保存到 SQLite")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_form(window, cx)
                                    })),
                            )
                            .child(div().text_sm().child(self.form_status.clone())),
                    )
                    .child(
                        div()
                            .v_flex()
                            .gap_2()
                            .flex_1()
                            .min_w_0()
                            .h(px(300.))
                            .child(Label::new("已保存记录（读自 SQLite，金额以分存储）"))
                            .child(DataTable::new(&self.form_saved).stripe(true).bordered(true)),
                    ),
            )
            .into_any_element()
    }

    fn render_db(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .v_flex()
            .gap_3()
            .size_full()
            .child(heading("SQLite 数据库（rusqlite，内置 SQLite）"))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        Button::new("db-rerun")
                            .label("事务内写入 1 万行并汇总")
                            .on_click(cx.listener(|this, _, _, cx| this.rerun_sqlite(cx))),
                    )
                    .child(div().text_sm().child("数据库文件："))
                    .child(
                        div()
                            .text_sm()
                            .child(self.out_dir.join("p0-check.db").display().to_string()),
                    ),
            )
            .child(div().text_sm().child(self.db_status.clone()))
            .into_any_element()
    }

    fn render_excel(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .v_flex()
            .gap_3()
            .size_full()
            .child(heading("Excel 导入导出（rust_xlsxwriter / calamine）"))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        Button::new("excel-rerun")
                            .label("导出工资表并读回校验")
                            .on_click(cx.listener(|this, _, _, cx| this.rerun_excel(cx))),
                    )
                    .child(div().text_sm().child(self.excel_status.clone())),
            )
            .into_any_element()
    }

    fn render_chart(&self, cx: &mut Context<Self>) -> AnyElement {
        let data = self.chart_data(cx);
        div()
            .v_flex()
            .gap_3()
            .size_full()
            .child(heading("图表（BarChart）"))
            .child(
                div()
                    .text_sm()
                    .child("已保存记录的基本工资；没有记录时显示编造的月度工资总额"),
            )
            .child(
                div().w_full().h(px(360.)).child(
                    BarChart::new(data)
                        .band(|(label, _)| label.clone())
                        .value(|(_, value)| *value)
                        // 数值轴的刻度标签默认关闭，需要显式打开并指定刻度数
                        .value_axis(true)
                        .value_tick_count(5),
                ),
            )
            .into_any_element()
    }
}

fn heading(text: &str) -> gpui_kit::AnyElement {
    div()
        .text_xl()
        .font_weight(FontWeight::BOLD)
        .child(text.to_string())
        .into_any_element()
}

fn heading_small(text: &str) -> gpui_kit::AnyElement {
    div()
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .child(text.to_string())
        .into_any_element()
}

/// "标签 + 控件"的纵向组合。
///
/// 注意：`Label::new` 的元素编号默认取自调用处的代码位置，所以封装成函数后
/// 必须给每个标签显式指定不同的编号，否则同一画面出现两个就会编号重复
/// （调试版直接崩溃，发布版静默丢弃该无障碍节点）。
fn field(label: &str, control: impl IntoElement) -> gpui_kit::AnyElement {
    div()
        .v_flex()
        .gap_1()
        .child(Label::new(label.to_string()).id(SharedString::from(format!("field-label:{label}"))))
        .child(control)
        .into_any_element()
}

fn checklist(items: Vec<&str>) -> gpui_kit::AnyElement {
    let mut list = div().v_flex().gap_1().text_sm();
    for item in items {
        list = list.child(div().child(item.to_string()));
    }
    list.into_any_element()
}

fn format_check(result: &CheckResult) -> String {
    let tag = if result.ok { "通过" } else { "失败" };
    format!("[{tag}] {}", result.detail)
}

impl Render for ValidationApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .id("root")
            .size_full()
            .h_flex()
            .font_family(theme.font_family.clone())
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p_4()
                    .child(self.render_page(cx)),
            )
    }
}
