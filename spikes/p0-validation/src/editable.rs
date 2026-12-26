//! 可编辑表格小验证（二期 WP0）：工资表要的手感，在锁定的 gpui-kit 1.0.0 上做不做得出来。
//!
//! 一张 30 行 × 27 列的编造数据表：前四列固定、其余横向滚动；双击改一格；Tab / Enter 跳到下一个
//! 可编辑的格；Ctrl+V 整块粘贴先弹预览、确认后才写入；Ctrl+Z / Ctrl+Y 撤销重做。改动只记在内存里，
//! 不接数据库——页面怎么接服务层不在小验证里。结论写在 `docs/phase2-dev/grid-spike.md`。
//!
//! 第 0 期已经验证过的"双击进入编辑、回车保存并下移、焦点离开也保存"照搬 `app.rs` 的做法当起点，不重做。
//! 表格外面的容器和一期 `crates/hr-ui/src/table_fit.rs` 的 `host` 同构（那一层是 `hr-ui` 的 `pub(crate)`，
//! 这个工程调不到）：带唯一编号、撑满高度、排版后按基准宽度的比例分列宽。

use rust_decimal::Decimal;

use crate::checks;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogFooter, DialogId};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Sizable as _, StyledExt as _, Theme, WindowExt, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, ElementId, Entity, Focusable, Hsla,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Pixels, Render, SharedString,
    Stateful, Styled, TestSupportExt, WeakEntity, Window, div, px,
};

/// 表格行高，同一期 `crates/hr-ui/src/metrics.rs` 的 `ROW_HEIGHT`。
pub const ROW_HEIGHT: Pixels = px(44.);
/// 表头行高，同一期的 `HEADER_ROW_HEIGHT`。
const HEADER_ROW_HEIGHT: Pixels = px(36.);
/// 按钮高度，同一期的 `CONTROL_HEIGHT`。
const CONTROL_HEIGHT: Pixels = px(36.);
/// 卡片圆角，同一期的 `CARD_RADIUS`。
const CARD_RADIUS: Pixels = px(12.);

/// 表格这一层的按键上下文：设在 `DataTable` 外面那层容器上（它是表格的上级）。
const GRID_CONTEXT: &str = "EditableGrid";
/// 单元格编辑框外面那层的按键上下文。它在 `DataTable` 的里面，Esc 在这里先被接住，
/// 到不了组件库表格自己的"Esc 清选择"（见 [`GridDelegate::render_editor`]）。
const CELL_EDITOR_CONTEXT: &str = "EditableCellEditor";

/// 编辑框的元素编号前缀，完整编号是"前缀 + 行-列"。同一时刻只有一个编辑框，所以不会重复。
pub const CELL_INPUT_PREFIX: &str = "edit-cell-";

/// 一列最窄多少（像素），免得被拖得看不见。
const MIN_COLUMN_WIDTH: f32 = 48.;
/// 各列铺满表格时留出的余量（像素），同一期的 `FILL_SLACK`。
const FILL_SLACK: f32 = 2.;

/// 表里能存的最大的金额（分）：9,999,999.99 元。
const MAX_AMOUNT_CENTS: i64 = 999_999_999;
/// 文字列最多几个字。
const TEXT_MAX_CHARS: usize = 20;

/// 粘贴预览对话框的宽度（像素），照界面分册 5.9。
const PASTE_DIALOG_WIDTH: Pixels = px(920.);
/// 粘贴预览里那张表的高度（像素）。
const PREVIEW_TABLE_HEIGHT: Pixels = px(300.);

/// 模拟粘贴用的样例文本：和 Excel 复制 3 行 × 4 列得到的文本一个样子，其中一格是 `abc`（不是金额）。
pub const SAMPLE_PASTE: &str = "300\t1200\tabc\t0\n450\t1100\t950\t0\n600\t1000\t880\t0\n";

/// 单元格编辑框的元素编号。
pub fn cell_input_id(row: usize, col: usize) -> ElementId {
    ElementId::from(format!("{CELL_INPUT_PREFIX}{row}-{col}"))
}

// 表格这一层的动作。
gpui_kit::actions!(
    editable_grid,
    [
        GridTabNext,
        GridTabPrev,
        GridPaste,
        GridUndo,
        GridRedo,
        GridEscape
    ]
);

/// 注册按键绑定。程序入口和无头界面测试都要调用，否则快捷键不生效。
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", GridTabNext, Some(GRID_CONTEXT)),
        KeyBinding::new("shift-tab", GridTabPrev, Some(GRID_CONTEXT)),
        KeyBinding::new("ctrl-v", GridPaste, Some(GRID_CONTEXT)),
        KeyBinding::new("ctrl-z", GridUndo, Some(GRID_CONTEXT)),
        KeyBinding::new("ctrl-y", GridRedo, Some(GRID_CONTEXT)),
        KeyBinding::new("escape", GridEscape, Some(CELL_EDITOR_CONTEXT)),
    ]);
}

// ---------------------------------------------------------------------------
// 列、行和编造的数据
// ---------------------------------------------------------------------------

/// 一列里放什么，决定怎么校验。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    /// 文字（备注）。
    Text,
    /// 金额：表里按文字存"1234.56"，显示时排成千分位。
    Amount,
}

/// 一列的样子。`width` 是基准宽度（像素，也就是最小宽度）。
#[derive(Debug, Clone, Copy)]
pub struct ColumnSpec {
    pub key: &'static str,
    pub title: &'static str,
    pub width: f32,
    /// 能不能双击修改、粘贴时写不写。
    pub editable: bool,
    /// 固定在左边，不随横向滚动。
    pub fixed: bool,
    pub kind: CellKind,
}

const fn column(
    key: &'static str,
    title: &'static str,
    width: f32,
    editable: bool,
    fixed: bool,
    kind: CellKind,
) -> ColumnSpec {
    ColumnSpec {
        key,
        title,
        width,
        editable,
        fixed,
        kind,
    }
}

/// 工号那一列。
pub const COL_EMPLOYEE_NO: usize = 0;
/// 姓名那一列。
pub const COL_NAME: usize = 1;
/// 部门名称那一列。
pub const COL_DEPARTMENT: usize = 2;
/// "本月计发"开关列：它不是工资项目，界面自己插在部门后面。
pub const COL_INCLUDED: usize = 3;
/// 固定在左边的列数。
pub const FIXED_COLUMNS: usize = 4;
/// 考勤扣款那一列（第一个可编辑的列）。
pub const COL_ATTENDANCE: usize = 8;
/// 驻村补贴那一列。
pub const COL_VILLAGE: usize = 9;
/// 应发工资那一列：只读，夹在两个可编辑列中间。
pub const COL_GROSS_PAY: usize = 10;
/// 代扣养老那一列。
pub const COL_PENSION: usize = 11;
/// 代缴公积金那一列：离固定列远，测试用它看"编辑中的格被滚出视野"。
pub const COL_HOUSING_FUND: usize = 16;
/// 扣款合计那一列。
pub const COL_DEDUCTION_TOTAL: usize = 19;
/// 实发工资那一列。
pub const COL_NET_PAY: usize = 22;
/// 备注那一列。
pub const COL_REMARK: usize = 23;

/// 27 列：前四列固定（工号、姓名、部门名称、"本月计发"开关），其余 23 列横向滚动，只读列和可编辑列
/// 穿插着放，最后三列当作"使用者后加的项目"。样子照界面分册 2.1.2。
pub const COLUMNS: [ColumnSpec; 27] = [
    column("employee_no", "工号", 92., false, true, CellKind::Text),
    column("name", "姓名", 80., false, true, CellKind::Text),
    column("department", "部门名称", 110., false, true, CellKind::Text),
    column("included", "本月计发", 100., false, true, CellKind::Text),
    column("id_number", "身份证号", 190., false, false, CellKind::Text),
    column(
        "annual_salary",
        "年度薪酬",
        120.,
        false,
        false,
        CellKind::Amount,
    ),
    column(
        "fixed_wage",
        "固定工资",
        120.,
        false,
        false,
        CellKind::Amount,
    ),
    column(
        "advance_performance",
        "预发绩效",
        120.,
        false,
        false,
        CellKind::Amount,
    ),
    column(
        "attendance_deduction",
        "考勤扣款",
        120.,
        true,
        false,
        CellKind::Amount,
    ),
    column(
        "village_allowance",
        "驻村补贴",
        120.,
        true,
        false,
        CellKind::Amount,
    ),
    column(
        "gross_pay",
        "应发工资",
        120.,
        false,
        false,
        CellKind::Amount,
    ),
    column(
        "social_pension",
        "代扣养老",
        120.,
        true,
        false,
        CellKind::Amount,
    ),
    column(
        "social_pension_other",
        "代扣其他单位养老",
        140.,
        true,
        false,
        CellKind::Amount,
    ),
    column(
        "social_unemployment",
        "代扣失业",
        120.,
        true,
        false,
        CellKind::Amount,
    ),
    column(
        "social_unemployment_other",
        "代扣其他单位失业",
        140.,
        true,
        false,
        CellKind::Amount,
    ),
    column(
        "social_medical",
        "代扣医疗基本险",
        140.,
        true,
        false,
        CellKind::Amount,
    ),
    column(
        "social_hpf",
        "代缴公积金",
        120.,
        true,
        false,
        CellKind::Amount,
    ),
    column(
        "social_total",
        "代扣代缴社保公积金合计",
        180.,
        false,
        false,
        CellKind::Amount,
    ),
    column(
        "income_tax",
        "代扣个人所得税",
        130.,
        false,
        false,
        CellKind::Amount,
    ),
    column(
        "deduction_total",
        "扣款合计",
        120.,
        false,
        false,
        CellKind::Amount,
    ),
    column(
        "after_tax",
        "税后工资",
        120.,
        false,
        false,
        CellKind::Amount,
    ),
    column(
        "union_fee",
        "代扣工会经费",
        130.,
        false,
        false,
        CellKind::Amount,
    ),
    column("net_pay", "实发工资", 130., false, false, CellKind::Amount),
    column("remark", "备注", 200., true, false, CellKind::Text),
    column(
        "extra_transport",
        "交通补贴",
        120.,
        true,
        false,
        CellKind::Amount,
    ),
    column(
        "extra_meal",
        "伙食补贴",
        120.,
        true,
        false,
        CellKind::Amount,
    ),
    column(
        "extra_duty",
        "值班补贴",
        120.,
        true,
        false,
        CellKind::Amount,
    ),
];

/// 表格的行数。
pub const ROW_COUNT: usize = 30;

/// 表格的一行：三个固定列的值、"本月计发"的开关、其余各列的文字（下标就是列号，固定列的位置留空）。
#[derive(Debug, Clone, PartialEq)]
pub struct GridRow {
    pub employee_no: String,
    pub name: String,
    pub department: String,
    /// 这个人这个月计不计发。不计发的行合计时不加。
    pub included: bool,
    /// 各列的文字，下标是列号；前几个固定列的位置留空（它们的值在上面三个字段里）。
    pub cells: Vec<String>,
}

impl GridRow {
    /// 第 `col` 列现在存着的文字（金额是不带千分位的"1234.56"）；开关列给"计发 / 不计发"。
    pub fn get(&self, col: usize) -> String {
        match col {
            COL_EMPLOYEE_NO => self.employee_no.clone(),
            COL_NAME => self.name.clone(),
            COL_DEPARTMENT => self.department.clone(),
            COL_INCLUDED => if self.included { "计发" } else { "不计发" }.to_string(),
            other => self.cells.get(other).cloned().unwrap_or_default(),
        }
    }

    /// 写第 `col` 列。固定列只读，写了也不改。
    fn set(&mut self, col: usize, value: String) {
        if col >= FIXED_COLUMNS && col < self.cells.len() {
            self.cells[col] = value;
        }
    }
}

/// 编造的部门，轮着用。
const DEPARTMENTS: [&str; 4] = ["综合办公室", "财务科", "生产一车间", "供销部"];

/// 1 到 99 的中文写法："一"到"九十九"。
fn chinese_number(n: usize) -> String {
    const DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    let (tens, ones) = (n / 10, n % 10);
    match (tens, ones) {
        (0, _) => DIGITS[ones].to_string(),
        (1, 0) => "十".to_string(),
        (1, _) => format!("十{}", DIGITS[ones]),
        (_, 0) => format!("{}十", DIGITS[tens]),
        (_, _) => format!("{}十{}", DIGITS[tens], DIGITS[ones]),
    }
}

/// 把"分"排成给人看的金额：千分位、两位小数。
pub fn format_cents(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let (whole, fraction) = (cents.unsigned_abs() / 100, cents.unsigned_abs() % 100);
    let digits = whole.to_string();
    // 从末尾每三位一档，先倒着切、再正着拼
    let grouped: Vec<&str> = digits
        .as_bytes()
        .rchunks(3)
        .rev()
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
        .collect();
    format!("{sign}{}.{fraction:02}", grouped.join(","))
}

/// 把"分"排成表里存的文字：不带千分位，"1234.56"。按绝对值拼、前面补负号，和二期的 `money::format_cents` 同一个写法
/// （验证工程不依赖 `hr-domain`，调不到它）。不能拿 `cents / 100` 和 `rem_euclid` 拼：整数除法向零截断、
/// 余数却是正的，负数会算成 "-0.99"、"--1.95"（独立评审 2026-12-22 指出）。
fn plain_cents(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let absolute = cents.unsigned_abs();
    format!("{sign}{}.{:02}", absolute / 100, absolute % 100)
}

/// 编造的示例数据：工号 S0001 起、姓名"某一"到"某三十"，金额随意（全是整数算出来的），第 13 行不计发。
pub fn sample_rows() -> Vec<GridRow> {
    (1..=ROW_COUNT)
        .map(|n| {
            let cells: Vec<String> = (0..COLUMNS.len())
                .map(|col| {
                    if col < FIXED_COLUMNS {
                        String::new()
                    } else {
                        sample_cell(n, col)
                    }
                })
                .collect();
            GridRow {
                employee_no: format!("S{n:04}"),
                name: format!("某{}", chinese_number(n)),
                department: DEPARTMENTS[(n - 1) % DEPARTMENTS.len()].to_string(),
                included: n != 13,
                cells,
            }
        })
        .collect()
}

/// 第 `n` 行第 `col` 列的编造值。金额全用整数"分"算，不用浮点：
/// 固定工资 8000 元起、每行多 137.50 元；每 5 行有一笔考勤扣款（每行 12.50 元）、每 3 行有一笔驻村补贴 300 元。
fn sample_cell(n: usize, col: usize) -> String {
    let row = n as i64;
    let fixed = 8_000_000 + row * 13_750;
    let advance = fixed / 4;
    let attendance = if n.is_multiple_of(5) { row * 1_250 } else { 0 };
    let village = if n.is_multiple_of(3) { 30_000 } else { 0 };
    let gross = fixed + advance - attendance + village;
    let pension = fixed * 8 / 100;
    let unemployment = fixed / 200;
    let medical = fixed * 2 / 100;
    let hpf = fixed * 12 / 100;
    let social = pension + unemployment + medical + hpf;
    // 减除费用按每月 5000 元算，只为了编出看着像样的数
    let taxable = gross - 50_000_000 - social;
    let tax = if taxable > 0 { taxable * 3 / 100 } else { 0 };
    let deduction = social + tax;
    let cents = match COLUMNS[col].key {
        "annual_salary" => 12_000_000 + row * 3_000_000,
        "fixed_wage" => fixed,
        "advance_performance" => advance,
        "attendance_deduction" => attendance,
        "village_allowance" => village,
        "gross_pay" => gross,
        "social_pension" => pension,
        "social_unemployment" => unemployment,
        "social_medical" => medical,
        "social_hpf" => hpf,
        "social_total" => social,
        "income_tax" => tax,
        "deduction_total" => deduction,
        "after_tax" => gross - social,
        "net_pay" => gross - deduction,
        // 编造的掩码号码，中间用星号，不像真的证件号
        "id_number" => return format!("5301**{}**{:04}", 100_000 + row * 3701, row),
        "remark" => {
            return if n.is_multiple_of(9) {
                "补发上月差额".to_string()
            } else {
                String::new()
            };
        }
        _ => 0,
    };
    plain_cents(cents)
}

// ---------------------------------------------------------------------------
// 校验、粘贴的落点、撤销栈
// ---------------------------------------------------------------------------

/// 把一段文字读成"分"——**只是小验证的占位，不要搬进正式代码**。正式代码换"分"一律用 `hr_domain::money::parse_cents`
/// （总纲 2.2），这里的口径和它不一样，搬过去就成了两套：
/// - 三位小数这里直接拒绝，正式的按四舍五入取到分（`1.234` → `1.23`）——界面分册 5.9 的"被取整 N 格"靠它才出得来；
/// - 负数这里拒绝（小验证的列都是扣款、补贴，这只是这里的假设），正式的接受；
/// - 这里只去半角逗号，正式的还认全角逗号、人民币符号、"元"字和空白，空白算没填。
///
/// 小验证里：只认金额，允许千分位的逗号，最多两位小数，不能是负数，不能太大。不通过时返回给使用者看的原因。
pub fn parse_cents(text: &str) -> Result<i64, String> {
    let plain: String = text.chars().filter(|&ch| ch != ',').collect();
    let not_amount = || "不是金额，请写成 1234.56 这样的数字".to_string();
    let value = Decimal::from_str_exact(plain.trim()).map_err(|_| not_amount())?;
    if value.is_sign_negative() {
        return Err("金额不能是负数，扣款请填正数".to_string());
    }
    if value.normalize().scale() > 2 {
        return Err("小数最多两位".to_string());
    }
    let cents = checks::decimal_to_cents(value).ok_or_else(|| "这个数太大，填不了".to_string())?;
    if cents > MAX_AMOUNT_CENTS {
        return Err(format!(
            "金额不能超过 {} 元",
            format_cents(MAX_AMOUNT_CENTS)
        ));
    }
    Ok(cents)
}

/// 单格确认和粘贴预览共用的校验——**只是小验证的占位，代替服务层的那一段，不要搬进正式代码**。
/// 正式代码里校验在服务层（界面分册 3.1、5.9：组件只发 `Commit` / `Paste`，页面走 `preview_entries`，界面不做对照，
/// `AGENTS.md` 第 2 节）；这里除了金额口径和正式的不同（见 [`parse_cents`]），也没有"本月不计发的人不能编辑"这类业务规则。
///
/// 小验证里：通过时返回要写进表格的文字，不通过时返回"为什么、怎么改"。只读列不给改。
pub fn check_cell(col: usize, text: &str) -> Result<String, String> {
    let spec = &COLUMNS[col];
    if !spec.editable {
        return Err(format!(
            "「{}」是算出来的或来自档案的，不能在这里改",
            spec.title
        ));
    }
    let text = text.trim();
    match spec.kind {
        CellKind::Text => {
            if text.chars().count() > TEXT_MAX_CHARS {
                Err(format!("文字太长，最多 {TEXT_MAX_CHARS} 个字"))
            } else {
                Ok(text.to_string())
            }
        }
        CellKind::Amount => {
            if text.is_empty() {
                return Ok(String::new());
            }
            Ok(plain_cents(parse_cents(text)?))
        }
    }
}

/// Excel 复制出来的文本（制表符分列、换行分行）切成一块。末尾的空行不算数据。
pub fn parse_block(text: &str) -> Vec<Vec<String>> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = normalized.trim_end_matches('\n');
    if body.is_empty() {
        return Vec::new();
    }
    body.split('\n')
        .map(|line| line.split('\t').map(str::to_string).collect())
        .collect()
}

/// 粘贴预览里的一格：写到哪、原来是什么、新的是什么、有没有问题。工号、姓名、项目名在这里就备好，
/// 界面只管画（正式代码里由服务层翻好）。
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedCell {
    pub row: usize,
    pub col: usize,
    pub employee_no: String,
    pub name: String,
    pub item: String,
    pub old: String,
    pub new: String,
    pub problem: Option<String>,
}

/// 一块粘贴算好落点之后的样子。
#[derive(Debug, Clone, PartialEq)]
pub struct PastePlan {
    /// 从哪一格起铺开（已经落到可编辑的格上）。
    pub anchor: (usize, usize),
    /// 这一块有几列。
    pub width: usize,
    pub cells: Vec<PlannedCell>,
    /// 只读列上、越出右边界或底边的格：丢弃，不写。
    pub skipped: usize,
}

impl PastePlan {
    /// 有问题的格数。
    pub fn problem_count(&self) -> usize {
        self.cells
            .iter()
            .filter(|cell| cell.problem.is_some())
            .count()
    }

    /// 涉及几个人（不同的行数）。
    pub fn people(&self) -> usize {
        let mut rows: Vec<usize> = self.cells.iter().map(|cell| cell.row).collect();
        rows.sort_unstable();
        rows.dedup();
        rows.len()
    }

    /// 预览最上面那一行汇总。
    pub fn summary(&self, rows: &[GridRow]) -> String {
        let (row, col) = self.anchor;
        let who = rows
            .get(row)
            .map(|row| format!("{}（{}）", row.name, row.employee_no))
            .unwrap_or_default();
        let writable = self.cells.len() - self.problem_count();
        format!(
            "将写入 {writable} 格（{} 人 × {} 项），从{who}的「{}」起铺开；跳过 {} 格（只读列或越界）。",
            self.people(),
            self.width,
            COLUMNS[col].title,
            self.skipped
        )
    }
}

/// 从 `anchor` 起把一块文字铺开，算出每一格的落点。起点落在只读列上时，落到它右边第一个可编辑的格；
/// 只写可编辑的列，越界的部分丢弃。
pub fn plan_paste(text: &str, anchor: (usize, usize), rows: &[GridRow]) -> PastePlan {
    let block = parse_block(text);
    let mut plan = PastePlan {
        anchor: (
            anchor.0,
            (anchor.1..COLUMNS.len())
                .find(|&col| COLUMNS[col].editable)
                .unwrap_or(COLUMNS.len()),
        ),
        width: block.iter().map(Vec::len).max().unwrap_or(0),
        cells: Vec::new(),
        skipped: 0,
    };
    for (row_offset, line) in block.iter().enumerate() {
        let row = anchor.0 + row_offset;
        let Some(target) = rows.get(row) else {
            // 越出底边：整行丢弃
            plan.skipped += line.len();
            continue;
        };
        for (col_offset, text) in line.iter().enumerate() {
            let col = plan.anchor.1 + col_offset;
            if col >= COLUMNS.len() {
                // 越出右边界：这一格丢弃
                plan.skipped += 1;
                continue;
            }
            if !COLUMNS[col].editable {
                // 只读列：这一格跳过，右边的格接着往右铺
                plan.skipped += 1;
                continue;
            }
            let (new, problem) = match check_cell(col, text) {
                Ok(new) => (new, None),
                Err(problem) => (text.trim().to_string(), Some(problem)),
            };
            plan.cells.push(PlannedCell {
                row,
                col,
                employee_no: target.employee_no.clone(),
                name: target.name.clone(),
                item: COLUMNS[col].title.to_string(),
                old: target.get(col),
                new,
                problem,
            });
        }
    }
    plan
}

/// 一批确认过的改动：一次单格确认，或一次整块粘贴。撤销就是把每一格改回 `old`。
#[derive(Debug, Clone, PartialEq)]
pub struct Batch {
    /// "单格"或"粘贴"。
    pub label: &'static str,
    pub changes: Vec<PlannedCell>,
}

impl Batch {
    /// 把这一批反过来：撤销时提交的那一批。
    fn inverse(&self) -> Batch {
        Batch {
            label: self.label,
            changes: self
                .changes
                .iter()
                .map(|cell| PlannedCell {
                    old: cell.new.clone(),
                    new: cell.old.clone(),
                    ..cell.clone()
                })
                .collect(),
        }
    }
}

/// 第一个可编辑的列；一个都没有时是列数（也就是"没有"）。
fn first_editable_column() -> usize {
    (0..COLUMNS.len())
        .find(|&col| COLUMNS[col].editable)
        .unwrap_or(COLUMNS.len())
}

/// 最后一个可编辑的列；一个都没有时是 0。
fn last_editable_column() -> usize {
    (0..COLUMNS.len())
        .rev()
        .find(|&col| COLUMNS[col].editable)
        .unwrap_or(0)
}

/// 从 (行, 列) 出发，沿着 `forward` 方向找下一个可编辑的格：跳过只读列，行尾转到下一行
/// （反向是上一行）的第一个（最后一个）可编辑的格。到头了返回 `None`。
fn next_editable(row: usize, col: usize, forward: bool) -> Option<(usize, usize)> {
    let is_editable = |&col: &usize| COLUMNS[col].editable;
    let in_row = if forward {
        (col + 1..COLUMNS.len()).find(is_editable)
    } else {
        (0..col).rev().find(is_editable)
    };
    if let Some(next_col) = in_row {
        return Some((row, next_col));
    }
    if forward {
        (row + 1 < ROW_COUNT).then(|| (row + 1, first_editable_column()))
    } else {
        row.checked_sub(1).map(|row| (row, last_editable_column()))
    }
}

// ---------------------------------------------------------------------------
// 列宽：和一期 table_fit::ColumnWidths 同构
// ---------------------------------------------------------------------------

/// 一张表各列的宽度分配：表格比各列基准宽度之和更宽时，把多出来的按基准宽度的比例分给各列；
/// 更窄时保持基准宽度，由表格自己横向滚动。
#[derive(Debug, Clone)]
struct ColumnWidths {
    base: Vec<f32>,
    current: Vec<Pixels>,
    table_width: Option<Pixels>,
}

impl ColumnWidths {
    fn new(base: impl IntoIterator<Item = Pixels>) -> Self {
        let current: Vec<Pixels> = base.into_iter().collect();
        Self {
            base: current.iter().map(|width| f32::from(*width)).collect(),
            current,
            table_width: None,
        }
    }

    /// 第 `ix` 列现在该有多宽。
    fn get(&self, ix: usize) -> Pixels {
        self.current[ix]
    }

    /// 表格的实际宽度变了之后调用，返回列宽是否有变化。
    fn fit(&mut self, table_width: Pixels) -> bool {
        self.table_width = Some(table_width);
        self.layout()
    }

    /// 使用者拖完列边界之后调用，`dragged` 是表格报上来的各列新宽度。返回列宽是否因此又变了。
    fn resize_finished(&mut self, dragged: &[Pixels]) -> bool {
        let Some(ix) = (0..self.current.len()).find(|&ix| {
            dragged
                .get(ix)
                .is_some_and(|width| (f32::from(*width) - f32::from(self.current[ix])).abs() > 0.5)
        }) else {
            return false;
        };
        let dragged_width = f32::from(dragged[ix]);
        let old_base = self.base[ix];
        let total_base: f32 = self.base.iter().sum();
        let fill = self.fill_width().unwrap_or_default();
        let extra = (fill - total_base).max(0.);
        // 表格没有被撑满时，列宽就是基准宽度；被撑满时，新宽度里有一部分是分到的多余宽度，
        // 要换算回去才能让这一列保持拖出来的宽度
        let new_base = if extra > 0. {
            let rest = fill - dragged_width;
            if rest > 1. {
                dragged_width * (total_base - old_base) / rest
            } else {
                (dragged_width - extra * old_base / total_base).max(0.)
            }
        } else {
            dragged_width
        };
        self.base[ix] = new_base.max(MIN_COLUMN_WIDTH);
        self.current = dragged[..self.current.len()].to_vec();
        self.layout()
    }

    /// 最近一次排版时各列可以铺满的宽度：表格的实际宽度去掉余量；还没排过版时是 `None`。
    fn fill_width(&self) -> Option<f32> {
        self.table_width
            .map(|width| (f32::from(width) - FILL_SLACK).max(0.))
    }

    /// 按基准宽度和表格宽度算出各列宽度，返回和上一次相比是否有变化。
    fn layout(&mut self) -> bool {
        let Some(table_width) = self.fill_width() else {
            return false;
        };
        let Some(last) = self.base.len().checked_sub(1) else {
            return false;
        };
        let total_base: f32 = self.base.iter().sum();
        let extra = (table_width - total_base).max(0.);
        let mut used = 0f32;
        let next: Vec<Pixels> = self
            .base
            .iter()
            .enumerate()
            .map(|(ix, base)| {
                // 最后一列补掉舍入误差，各列加起来正好等于可以铺满的宽度
                let width = if ix == last {
                    (table_width - used).max(*base)
                } else {
                    base + extra * base / total_base
                };
                used += width;
                px(width)
            })
            .collect();
        let changed = next
            .iter()
            .zip(&self.current)
            .any(|(new, old)| (f32::from(*new) - f32::from(*old)).abs() > 0.5);
        if changed {
            self.current = next;
        }
        changed
    }
}

// ---------------------------------------------------------------------------
// 表格的委托
// ---------------------------------------------------------------------------

/// 表格的委托：列定义、斑马行、画格子；正在编辑的那一格画成输入框。
struct GridDelegate {
    rows: Vec<GridRow>,
    /// 正在编辑的 (行, 列)。
    editing: Option<(usize, usize)>,
    /// 编辑中的格有没有校验问题（有的话编辑框描红）。
    editing_error: bool,
    cell_input: Entity<InputState>,
    /// 页面的弱引用：编辑框外面那一层收到 Esc 时、开关被拨动时要通知页面。
    page: WeakEntity<EditableApp>,
    widths: ColumnWidths,
}

impl GridDelegate {
    fn new(
        rows: Vec<GridRow>,
        cell_input: Entity<InputState>,
        page: WeakEntity<EditableApp>,
    ) -> Self {
        Self {
            rows,
            editing: None,
            editing_error: false,
            cell_input,
            page,
            widths: ColumnWidths::new(COLUMNS.iter().map(|column| px(column.width))),
        }
    }

    /// 这一格画给人看的文字：金额排成千分位。
    fn display_text(&self, row_ix: usize, col_ix: usize) -> String {
        let stored = self
            .rows
            .get(row_ix)
            .map(|row| row.get(col_ix))
            .unwrap_or_default();
        if COLUMNS[col_ix].kind != CellKind::Amount || stored.trim().is_empty() {
            return stored;
        }
        match parse_cents(&stored) {
            Ok(cents) => format_cents(cents),
            // 存进去的都是校验过的金额，到不了这里；真到了就原样显示，不藏着
            Err(_) => stored,
        }
    }

    /// 正在编辑的那一格：输入框外面套一层带按键上下文的容器。
    ///
    /// 组件库的 `DataTable` 自己把 Esc 绑成"清选择"，而它在编辑框的外面：Esc 从输入框一路往外传，
    /// 先到表格、把这一格的选中清掉，页面在外面那层容器上再怎么绑都排在它后面。所以这里在表格的
    /// 里面、输入框的外面再套一层，Esc 在这一层就被接住，交给页面取消编辑。
    ///
    /// 这一层还监听"鼠标在它外面按下"：组件库对不可选中的列（只读格）点了不抢焦点，输入框不失焦、
    /// 值就一直挂着不保存。不靠失焦事件，点哪里都先结束编辑并保存（Excel 的习惯）。
    fn render_editor(&self, row_ix: usize, col_ix: usize, theme: &Theme) -> AnyElement {
        let page = self.page.clone();
        let outside = page.clone();
        // 格子上下各有 4px 内边距，编辑框填满剩下的高度
        let input = Styled::w_full(Styled::h(
            Input::new(&self.cell_input).id(cell_input_id(row_ix, col_ix)),
            ROW_HEIGHT - px(8.),
        ));
        // 出错的编辑框拿到光标时也保持红框（同一期 support::text_input 的做法）
        let input = if self.editing_error {
            Styled::border_color(Input::focus_bordered(input, false), theme.danger)
        } else {
            input
        };
        div()
            .key_context(CELL_EDITOR_CONTEXT)
            .size_full()
            .on_action(move |_: &GridEscape, window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.cancel_edit(window, cx));
                }
            })
            .on_mouse_down_out(move |_, window, cx| {
                if let Some(page) = outside.upgrade() {
                    page.update(cx, |page, cx| page.click_outside_editor(window, cx));
                }
            })
            .child(input)
            .into_any_element()
    }

    /// "本月计发"开关所在的那一格：只放开关，不放文字（固定列窄，放不下原因的长短）。
    fn render_switch(&self, row_ix: usize) -> AnyElement {
        let page = self.page.clone();
        let (checked, name) = self
            .rows
            .get(row_ix)
            .map(|row| (row.included, row.name.clone()))
            .unwrap_or((false, String::new()));
        h_flex()
            .child(
                Switch::new(ElementId::from(("included", row_ix)))
                    .checked(checked)
                    .accessibility_label(format!("{name} 本月计发"))
                    .on_click(move |checked, _window, cx| {
                        if let Some(page) = page.upgrade() {
                            page.update(cx, |page, cx| page.set_included(row_ix, *checked, cx));
                        }
                    }),
            )
            .into_any_element()
    }
}

impl TableDelegate for GridDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        COLUMNS.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        let spec = &COLUMNS[col_ix];
        Column::new(spec.key, spec.title)
            .resizable(true)
            .movable(false)
            .width(self.widths.get(col_ix))
            .min_width(px(MIN_COLUMN_WIDTH))
            .when(spec.kind == CellKind::Amount, |column| column.text_right())
            .when(spec.fixed, |column| column.fixed_left())
            // 只读列不参与选择：选不中、双击不发事件，方向键跳格自动跳过
            .when(!spec.editable, |column| column.selectable(false))
    }

    // 斑马纹只画在数据行上（组件库的 stripe 会在最后一行下面接着画空的斑马行）
    fn render_tr(
        &mut self,
        row_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div()
            .id(ElementId::from(("row", row_ix)))
            .when(row_ix % 2 == 1, |row| row.bg(cx.theme().tokens.table_even))
    }

    // 各列铺满表格之后，末尾不再留组件库默认的空隙
    fn render_last_empty_col(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div().h_full().flex_shrink_0()
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        if self.editing == Some((row_ix, col_ix)) {
            return self.render_editor(row_ix, col_ix, &theme);
        }
        if col_ix == COL_INCLUDED {
            return self.render_switch(row_ix);
        }
        let spec = &COLUMNS[col_ix];
        let text = self.display_text(row_ix, col_ix);
        let empty = text.is_empty();
        div()
            .size_full()
            // 只读的公式列、档案列铺浅灰底；可编辑的列是表格自己的白底
            .when(!spec.editable && !spec.fixed, |cell| cell.bg(theme.muted))
            .when(empty, |cell| {
                cell.child("—").text_color(theme.muted_foreground)
            })
            .when(!empty, |cell| cell.child(text))
            .when(col_ix == COL_EMPLOYEE_NO, |cell| {
                // 工号用等宽字体，上下行容易对齐
                cell.font_family(theme.mono_font_family.clone())
            })
            .into_any_element()
    }

    /// 读屏软件读这一格的内容（组件库只把这里返回的文字交给读屏）。
    fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
        self.rows
            .get(row_ix)
            .map(|row| row.get(col_ix))
            .map(SharedString::from)
    }
}

// ---------------------------------------------------------------------------
// 粘贴预览里的表
// ---------------------------------------------------------------------------

/// 预览表的列：(键, 列名, 基准宽度)。
const PREVIEW_COLUMNS: [(&str, &str, f32); 6] = [
    ("employee_no", "工号", 92.),
    ("name", "姓名", 80.),
    ("item", "项目", 170.),
    ("old", "原来的值", 130.),
    ("new", "新的值", 130.),
    ("note", "说明", 270.),
];
/// 预览表里"说明"那一列的下标。
const PREVIEW_COL_NOTE: usize = 5;

/// 粘贴预览里的表：逐格列出原值、新值和问题。
#[derive(Default)]
struct PreviewDelegate {
    cells: Vec<PlannedCell>,
}

impl TableDelegate for PreviewDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        PREVIEW_COLUMNS.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.cells.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        let (key, title, width) = PREVIEW_COLUMNS[col_ix];
        Column::new(key, title)
            .resizable(false)
            .movable(false)
            .width(px(width))
            .when((3..PREVIEW_COL_NOTE).contains(&col_ix), |column| {
                column.text_right()
            })
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(cell) = self.cells.get(row_ix) else {
            return div().into_any_element();
        };
        // "说明"那一列没有内容就空着；其余列空值写"—"
        let (text, danger) = match col_ix {
            PREVIEW_COL_NOTE => match &cell.problem {
                Some(problem) => (problem.clone(), true),
                None => (String::new(), false),
            },
            0 => (cell.employee_no.clone(), false),
            1 => (cell.name.clone(), false),
            2 => (cell.item.clone(), false),
            3 => (cell.old.clone(), false),
            _ => (cell.new.clone(), false),
        };
        let text = if text.is_empty() && col_ix != PREVIEW_COL_NOTE {
            "—".to_string()
        } else {
            text
        };
        div()
            .size_full()
            .child(text)
            .when(danger, |cell| cell.text_color(theme.danger))
            .into_any_element()
    }

    fn render_last_empty_col(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div().h_full().flex_shrink_0()
    }
}

// ---------------------------------------------------------------------------
// 表格外面的容器：和一期 table_fit::host 同构
// ---------------------------------------------------------------------------

/// 表格排版完成后调用：按表格的实际宽度重排列宽，返回列宽是否变了。
///
/// 排版过程中发出的重画请求会被丢弃，调用方要留到下一帧再让页面重画（见 [`grid_host`]）。
fn after_layout(
    table: &Entity<TableState<GridDelegate>>,
    table_width: Pixels,
    cx: &mut App,
) -> bool {
    table.update(cx, |table, cx| {
        if table.delegate_mut().widths.fit(table_width) {
            table.refresh(cx);
            true
        } else {
            false
        }
    })
}

/// 表格外面那一层容器，写法同一期的 `table_fit::host`。
///
/// 表格的实际宽度会变（窗口最大化、还原），每次排版后把宽度报回去重排列宽；列宽变了就安排下一帧
/// 重画所在的页面。这一层靠 `flex_1` + `h_full` 拿到高度：`div()` 默认是块布局，少了 `h_full`
/// 表格就只剩表头那么高。组件库把表格根节点的编号写死成 "table"，所以这层容器要带一个唯一的编号。
fn grid_host(
    table: &Entity<TableState<GridDelegate>>,
    page: &Entity<EditableApp>,
) -> Stateful<Div> {
    let table = table.clone();
    let page = page.clone();
    div()
        .id(ElementId::from(format!(
            "grid-host-{}",
            table.entity_id().as_u64()
        )))
        .flex_1()
        .min_h_0()
        .h_full()
        .on_prepaint(move |bounds, window, cx| {
            if after_layout(&table, bounds.size.width, cx) {
                window.on_next_frame(move |_, cx| page.update(cx, |_, cx| cx.notify()));
            }
        })
}

// ---------------------------------------------------------------------------
// 页面
// ---------------------------------------------------------------------------

/// 确认一格之后往哪走。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 确认后留在原地（焦点离开编辑框）。
    Stay,
    /// 回车：到下一行同一列。
    Down,
    /// Tab：到右边下一个可编辑的格，行尾转到下一行。
    Next,
    /// Shift+Tab：反着来。
    Prev,
}

/// 可编辑表格小验证的页面。
pub struct EditableApp {
    table: Entity<TableState<GridDelegate>>,
    cell_input: Entity<InputState>,
    preview_table: Entity<TableState<PreviewDelegate>>,
    /// 撤销栈：每次确认过的改动一批。
    undo: Vec<Batch>,
    redo: Vec<Batch>,
    /// 粘贴预览打开时的计划；`None` 表示没开。
    paste: Option<PastePlan>,
    /// 粘贴预览对话框的编号，关它的时候用。
    paste_dialog: Option<DialogId>,
    /// 底部状态行的文字。
    status: String,
    /// 一共提交过几格。
    committed: usize,
    /// 合计行滚动视口的宽度（排版之后才知道，首帧之前是 0）。半露在视口两边的列不画合计，
    /// 免得露出半截数字；见 [`Self::render_totals`]。
    totals_viewport: Pixels,
}

impl EditableApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cell_input = cx.new(|cx| InputState::new(window, cx));
        let page = cx.weak_entity();
        let table = cx.new(|cx| {
            TableState::new(
                GridDelegate::new(sample_rows(), cell_input.clone(), page),
                window,
                cx,
            )
            // 开单元格选择才有选中格、双击的事件；关掉行选择和组件库自动加的行首列
            .cell_selectable(true)
            .row_selectable(false)
            .col_selectable(false)
            .row_header(false)
            .sortable(false)
        });
        let preview_table = cx.new(|cx| {
            TableState::new(PreviewDelegate::default(), window, cx)
                .row_selectable(true)
                .cell_selectable(false)
                .col_selectable(false)
                .sortable(false)
        });
        cx.subscribe_in(
            &cell_input,
            window,
            |this, _, event: &InputEvent, window, cx| this.on_cell_input_event(event, window, cx),
        )
        .detach();
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, window, cx| {
            this.on_table_event(event, window, cx)
        })
        .detach();
        // 表格一重画（横向滚动也是它自己通知的），合计行要跟着重排；正在编辑的格被滚出视野时
        // 输入框不再画出来、按键没有去处，所以这时就确认（见 commit_if_scrolled_away）
        cx.observe_in(&table, window, |this, _, window, cx| {
            this.commit_if_scrolled_away(window, cx);
            cx.notify();
        })
        .detach();
        Self {
            table,
            cell_input,
            preview_table,
            undo: Vec::new(),
            redo: Vec::new(),
            paste: None,
            paste_dialog: None,
            status: "双击白底的格就可以改".to_string(),
            committed: 0,
            totals_viewport: px(0.),
        }
    }

    // --- 读状态（界面测试和自动截图用） -------------------------------------

    /// 正在编辑的格。
    pub fn editing_cell(&self, cx: &App) -> Option<(usize, usize)> {
        self.table.read(cx).delegate().editing
    }

    /// 编辑框里现在的文字。
    pub fn editing_value(&self, cx: &App) -> String {
        self.cell_input.read(cx).value().to_string()
    }

    /// 第 `row` 行第 `col` 列存着的文字（金额不带千分位）。
    pub fn cell_value(&self, row: usize, col: usize, cx: &App) -> String {
        self.table
            .read(cx)
            .delegate()
            .rows
            .get(row)
            .map(|row| row.get(col))
            .unwrap_or_default()
    }

    /// 现在选中的格。
    pub fn selected_cell(&self, cx: &App) -> Option<(usize, usize)> {
        self.table.read(cx).selected_cell()
    }

    /// 键盘焦点是不是在表格上（界面测试用：确认 Esc、跳到头之后光标回到了表格）。
    pub fn table_is_focused(&self, window: &Window, cx: &App) -> bool {
        self.table.read(cx).focus_handle(cx).is_focused(window)
    }

    /// 第 `col` 列的合计（分）：只加计发的人。不是金额列、或者一格都没加时是 `None`。
    pub fn column_total(&self, col: usize, cx: &App) -> Option<i64> {
        if COLUMNS[col].kind != CellKind::Amount {
            return None;
        }
        let mut total = 0;
        let mut counted = false;
        for row in &self.table.read(cx).delegate().rows {
            if !row.included {
                continue;
            }
            let stored = row.get(col);
            if stored.trim().is_empty() {
                continue;
            }
            total += parse_cents(&stored).ok()?;
            counted = true;
        }
        counted.then_some(total)
    }

    /// 计发的人数。
    pub fn included_count(&self, cx: &App) -> usize {
        self.table
            .read(cx)
            .delegate()
            .rows
            .iter()
            .filter(|row| row.included)
            .count()
    }

    /// 底部状态行的文字。
    pub fn status(&self) -> String {
        self.status.clone()
    }

    /// 撤销栈、重做栈各有几批。
    pub fn stack_depths(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }

    /// 一共提交过几格。
    pub fn committed_cells(&self) -> usize {
        self.committed
    }

    /// 粘贴预览是不是开着。
    pub fn paste_is_open(&self) -> bool {
        self.paste.is_some()
    }

    /// 预览最上面那一行汇总；预览没开时是空串。
    pub fn paste_summary(&self, cx: &App) -> String {
        let Some(plan) = &self.paste else {
            return String::new();
        };
        plan.summary(&self.table.read(cx).delegate().rows)
    }

    /// 横向滚动现在滚了多远（像素，0 表示在最左边）。
    pub fn horizontal_scroll(&self, cx: &App) -> Pixels {
        -self.table.read(cx).horizontal_scroll_handle.offset().x
    }

    /// 横向最多能滚多远（上一帧排版记下的值；表格没画过时是 0）。
    pub fn max_horizontal_scroll(&self, cx: &App) -> Pixels {
        self.table.read(cx).horizontal_scroll_handle.max_offset().x
    }

    /// 第 `col` 列现在画多宽。
    pub fn column_width(&self, col: usize, cx: &App) -> Option<Pixels> {
        self.table.read(cx).col_width(col)
    }

    /// 滚动区里现在看得见的列（绝对列号）：固定列永远在视野里，不在这个范围里。
    pub fn visible_columns(&self, cx: &App) -> std::ops::Range<usize> {
        let range = self.table.read(cx).visible_range().cols().clone();
        FIXED_COLUMNS + range.start..FIXED_COLUMNS + range.end
    }

    // --- 编辑 ---------------------------------------------------------------

    fn on_table_event(&mut self, event: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        match *event {
            TableEvent::DoubleClickedCell(row, col) => self.begin_edit(row, col, window, cx),
            // 使用者拖完列边界：记住新的宽度，其余各列相应让位（同一期 table_fit::after_column_resize）
            TableEvent::ColumnWidthsChanged(ref widths) => {
                self.table.update(cx, |table, cx| {
                    if table.delegate_mut().widths.resize_finished(widths) {
                        table.refresh(cx);
                    }
                });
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
            InputEvent::PressEnter { .. } => self.commit_and_move(Step::Down, window, cx),
            // 焦点离开编辑框即保存（第 0 期的做法），避免用户点到别处时丢掉刚输入的值
            InputEvent::Blur => {
                if self.editing_cell(cx).is_some() {
                    self.commit_and_move(Step::Stay, window, cx);
                }
            }
            InputEvent::Change | InputEvent::Focus => {}
        }
        cx.notify();
    }

    /// 让某一格进入编辑状态：输入框里是原值、光标在框里。只读的格不进编辑。
    pub fn begin_edit(
        &mut self,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !COLUMNS[col].editable || row >= self.table.read(cx).delegate().rows.len() {
            return;
        }
        let current = self.cell_value(row, col, cx);
        self.cell_input.update(cx, |input, cx| {
            input.set_value(current, window, cx);
            input.focus(window, cx);
        });
        self.table.update(cx, |table, cx| {
            table.delegate_mut().editing = Some((row, col));
            table.delegate_mut().editing_error = false;
            table.set_selected_cell(row, col, cx);
            // 跳进来的格可能在横向滚动看不见的列上，或者在视野外的行上
            table.scroll_to_row(row, cx);
            table.scroll_to_col(col, cx);
        });
        let status = format!(
            "正在编辑：{}的「{}」",
            self.who(row, cx),
            COLUMNS[col].title
        );
        self.status = status;
        cx.notify();
    }

    /// 改写编辑框里的文字（自动截图和界面测试用；真人打字走输入框自己的路径）。
    pub fn set_editing_value(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.cell_input.update(cx, |input, cx| {
            input.set_value(value.to_string(), window, cx)
        });
    }

    /// Tab / Shift+Tab / Enter 的动作：确认这一格，再按 `step` 跳到下一格接着编辑。
    /// 内容有问题时留在编辑状态，编辑框描红、原因写在底部状态行，不弹窗。
    pub fn commit_and_move(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, col)) = self.editing_cell(cx) else {
            return;
        };
        let text = self.editing_value(cx);
        match check_cell(col, &text) {
            Ok(new) => {
                let old = self.cell_value(row, col, cx);
                self.end_editing(cx);
                if old == new {
                    self.status = "没有改动".to_string();
                } else {
                    let change = PlannedCell {
                        row,
                        col,
                        employee_no: self.cell_value(row, COL_EMPLOYEE_NO, cx),
                        name: self.cell_value(row, COL_NAME, cx),
                        item: COLUMNS[col].title.to_string(),
                        old,
                        new,
                        problem: None,
                    };
                    let summary = format!(
                        "已提交 1 格（{}的「{}」）",
                        self.who(row, cx),
                        COLUMNS[col].title
                    );
                    self.commit(
                        Batch {
                            label: "单格",
                            changes: vec![change],
                        },
                        cx,
                    );
                    self.status = summary;
                }
                let row_count = self.table.read(cx).delegate().rows.len();
                let next = match step {
                    Step::Stay => None,
                    Step::Down => (row + 1 < row_count).then_some((row + 1, col)),
                    Step::Next | Step::Prev => next_editable(row, col, step == Step::Next),
                };
                match next {
                    Some((next_row, next_col)) => self.begin_edit(next_row, next_col, window, cx),
                    // 留在原地、或者最后一行最后一格之后（第一行第一格之前）：结束编辑，光标回表格
                    None => self.focus_table(window, cx),
                }
            }
            Err(problem) => {
                self.table.update(cx, |table, cx| {
                    table.delegate_mut().editing_error = true;
                    cx.notify();
                });
                self.status = format!(
                    "{}的「{}」：{problem}",
                    self.who(row, cx),
                    COLUMNS[col].title
                );
            }
        }
        cx.notify();
    }

    /// 鼠标在编辑框外面按下：结束编辑并保存。值有问题时照 `commit_and_move` 的规矩留在编辑里、描红。
    fn click_outside_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_cell(cx).is_some() {
            self.commit_and_move(Step::Stay, window, cx);
        }
    }

    /// 取消编辑：这一格的修改不要了，保持选中，光标回到表格。
    pub fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, col)) = self.editing_cell(cx) else {
            return;
        };
        self.end_editing(cx);
        // 先结束编辑再移走焦点：之后输入框的失焦事件看到没有在编辑的格，就不会把值写回去
        self.table
            .update(cx, |table, cx| table.set_selected_cell(row, col, cx));
        self.focus_table(window, cx);
        self.status = format!(
            "已取消修改：{}的「{}」",
            self.who(row, cx),
            COLUMNS[col].title
        );
        cx.notify();
    }

    /// 不在编辑时按 Tab：交给根节点做焦点遍历，键盘用户才走得出去。
    fn on_grid_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_cell(cx).is_none() {
            cx.propagate();
            return;
        }
        let step = if forward { Step::Next } else { Step::Prev };
        self.commit_and_move(step, window, cx);
    }

    /// 正在编辑的格被滚出视野：输入框元素不再画出来，按键就没有去处（滚回来才恢复；2026-12-22 无头测试
    /// 看到的：纵向滚到底部后按回车，值还在输入框里、但没有写进表格）。所以它一离开可见范围就确认，
    /// 不存在"看不见编辑框却还在编辑"的状态；半露的格编辑框还画得出来，不算。
    ///
    /// 跳到视野外的格时 `begin_edit` 自己也会让表格滚动，曾担心滚动晚一帧生效、把刚进入的格误当成滚出视野；
    /// 实测不会（组件库在 `scroll_to_col` 里就更新可见范围），所以这里不加"只在滚动时判断"之类的防御。
    fn commit_if_scrolled_away(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, col)) = self.editing_cell(cx) else {
            return;
        };
        let (rows, cols) = {
            let range = self.table.read(cx).visible_range();
            (range.rows().clone(), range.cols().clone())
        };
        // 固定列永远在视野里；滚动列的范围是相对滚动区数的
        let row_visible = rows.contains(&row);
        let col_visible = col < FIXED_COLUMNS || cols.contains(&(col - FIXED_COLUMNS));
        if !row_visible || !col_visible {
            self.commit_and_move(Step::Stay, window, cx);
        }
    }

    fn end_editing(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().editing = None;
            table.delegate_mut().editing_error = false;
            cx.notify();
        });
    }

    fn focus_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.table.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// "某一（S0001）"：状态行里指明是谁。
    fn who(&self, row: usize, cx: &App) -> String {
        format!(
            "{}（{}）",
            self.cell_value(row, COL_NAME, cx),
            self.cell_value(row, COL_EMPLOYEE_NO, cx)
        )
    }

    // --- 撤销 / 重做 ---------------------------------------------------------

    /// 把一批改动写进表格、进撤销栈，清空重做栈。
    fn commit(&mut self, batch: Batch, cx: &mut Context<Self>) {
        self.committed += batch.changes.len();
        self.apply(&batch, cx);
        self.undo.push(batch);
        self.redo.clear();
    }

    fn apply(&mut self, batch: &Batch, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            for change in &batch.changes {
                if let Some(row) = table.delegate_mut().rows.get_mut(change.row) {
                    row.set(change.col, change.new.clone());
                }
            }
            cx.notify();
        });
    }

    /// 撤销最近的一批；栈空时不动。正在编辑时不响应（编辑框里按 Ctrl+Z 是输入框自己的撤销）。
    pub fn undo(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_cell(cx).is_some() {
            return;
        }
        let Some(batch) = self.undo.pop() else {
            self.status = "没有可撤销的".to_string();
            cx.notify();
            return;
        };
        self.apply(&batch.inverse(), cx);
        self.status = format!("已撤销 {} 格", batch.changes.len());
        self.redo.push(batch);
        cx.notify();
    }

    /// 重做最近撤销的一批；栈空时不动。
    pub fn redo(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_cell(cx).is_some() {
            return;
        }
        let Some(batch) = self.redo.pop() else {
            self.status = "没有可重做的".to_string();
            cx.notify();
            return;
        };
        self.apply(&batch, cx);
        self.status = format!("已重做 {} 格", batch.changes.len());
        self.undo.push(batch);
        cx.notify();
    }

    // --- 粘贴 ---------------------------------------------------------------

    /// 读系统剪贴板里的文本，算落点、弹预览。
    pub fn paste_from_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            self.status = "剪贴板里没有文本，请先在 Excel 里选中区域并复制".to_string();
            cx.notify();
            return;
        };
        self.paste_text(&text, window, cx);
    }

    /// 从选中的格起铺开一块文本，先弹预览；确认才写入（[`Self::confirm_paste`]）。
    pub fn paste_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_cell(cx).is_some() {
            return;
        }
        let rows = self.table.read(cx).delegate().rows.clone();
        let anchor = self
            .selected_cell(cx)
            .unwrap_or((0, first_editable_column()));
        let plan = plan_paste(text, anchor, &rows);
        if plan.cells.is_empty() && plan.skipped == 0 {
            self.status = "剪贴板里没有可粘贴的内容".to_string();
            cx.notify();
            return;
        }
        let summary = plan.summary(&rows);
        let problem_count = plan.problem_count();
        self.preview_table.update(cx, |table, cx| {
            table.delegate_mut().cells = plan.cells.clone();
            table.refresh(cx);
        });
        self.paste = Some(plan);

        let page = cx.entity();
        let danger = cx.theme().danger;
        let preview_table = self.preview_table.clone();
        self.paste_dialog = Some(window.open_dialog(cx, move |dialog, _window, _cx| {
            dialog
                .title(SharedString::from("从 Excel 粘贴：先看一遍再写入"))
                .w(PASTE_DIALOG_WIDTH)
                .child(paste_preview_body(
                    &summary,
                    problem_count,
                    &preview_table,
                    danger,
                ))
                .footer(
                    DialogFooter::new()
                        .child(Button::new("paste-cancel").label("取消").on_click({
                            let page = page.clone();
                            move |_, window, cx| {
                                page.update(cx, |page, cx| page.dismiss_paste(window, cx))
                            }
                        }))
                        // 有错整批不写：有问题的格时确认按钮不能点
                        .child(
                            Button::new("paste-confirm")
                                .label("确认写入")
                                .primary()
                                .disabled(problem_count > 0)
                                .on_click({
                                    let page = page.clone();
                                    move |_, window, cx| {
                                        page.update(cx, |page, cx| page.confirm_paste(window, cx))
                                    }
                                }),
                        ),
                )
                // 右上角的关闭按钮：一样什么都不写
                .on_close({
                    let page = page.clone();
                    move |_, window, cx| page.update(cx, |page, cx| page.dismiss_paste(window, cx))
                })
                // Esc、点遮罩关掉对话框时组件库不通知打开的人，页面就没法知道预览已经不在了；
                // 所以只留"取消""确认写入"和右上角的关闭按钮这三条路，页面的状态和对话框对得上
                .keyboard(false)
                .overlay_closable(false)
        }));
        self.status = "粘贴预览：确认之后才写入".to_string();
        cx.notify();
    }

    /// 使用者在预览里点了"确认写入"：整块写进表格，进撤销栈。
    pub fn confirm_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.paste.take() else {
            return;
        };
        if plan.problem_count() > 0 {
            // 有问题的格不会被写入；按钮本来就禁用，这里是第二道
            self.paste = Some(plan);
            return;
        }
        self.close_paste_dialog(window, cx);
        let count = plan.cells.len();
        self.commit(
            Batch {
                label: "粘贴",
                changes: plan.cells,
            },
            cx,
        );
        self.status = format!("已提交 {count} 格（粘贴）");
        self.focus_table(window, cx);
        cx.notify();
    }

    /// 关掉预览，什么都不写。
    pub fn dismiss_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.paste = None;
        self.close_paste_dialog(window, cx);
        self.status = "已取消粘贴，什么都没有写入".to_string();
        // 对话框关掉后焦点没有去处，交回表格：下一次 Ctrl+V 才接得到
        self.focus_table(window, cx);
        cx.notify();
    }

    fn close_paste_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.paste_dialog.take() {
            window.close_dialog_by_id(id, cx);
        }
    }

    // --- 其它 -----------------------------------------------------------------

    /// 选中一格，并把它滚进视野（自动截图和界面测试用）。
    pub fn select_cell(&mut self, row: usize, col: usize, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.set_selected_cell(row, col, cx);
            table.scroll_to_row(row, cx);
            table.scroll_to_col(col, cx);
        });
        cx.notify();
    }

    /// 把某一列滚进视野（自动截图用）。
    pub fn scroll_to_column(&mut self, col: usize, cx: &mut Context<Self>) {
        self.table
            .update(cx, |table, cx| table.scroll_to_col(col, cx));
        cx.notify();
    }

    /// 纵向滚到最后一行、让它落在视口顶部（测试和自动截图用）。
    pub fn scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        let last = self.table.read(cx).delegate().rows.len().saturating_sub(1);
        self.table
            .update(cx, |table, cx| table.scroll_to_row(last, cx));
        cx.notify();
    }

    /// 横向滚到给定的距离（像素，正数；测试用）。调用方自己保证不超出能滚的范围。
    pub fn scroll_horizontally_to(&mut self, scrolled: f32, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let mut offset = table.horizontal_scroll_handle.offset();
            offset.x = px(-scrolled);
            table.horizontal_scroll_handle.set_offset(offset);
            cx.notify();
        });
        cx.notify();
    }

    /// 滚到最右边：偏移设成上一帧记下的最大偏移。不设超界的值——组件库要到滚动容器排版时才把超界的
    /// 偏移夹回来，在那之前表格的兄弟元素会按超界的偏移画（见 [`Self::render_totals`]）。
    /// 调用之前表格至少要画过一帧，否则最大偏移还是 0。
    pub fn scroll_to_far_right(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let mut offset = table.horizontal_scroll_handle.offset();
            offset.x = -table.horizontal_scroll_handle.max_offset().x;
            table.horizontal_scroll_handle.set_offset(offset);
            cx.notify();
        });
        cx.notify();
    }

    /// 拨动某一行的"本月计发"开关。
    pub fn set_included(&mut self, row: usize, included: bool, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            if let Some(target) = table.delegate_mut().rows.get_mut(row) {
                target.included = included;
            }
            cx.notify();
        });
        let state = if included { "计发" } else { "不计发" };
        self.status = format!("{}本月{state}", self.who(row, cx));
        cx.notify();
    }

    // --- 渲染 ---------------------------------------------------------------

    fn render_title_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let total = |col: usize| match self.column_total(col, cx) {
            Some(cents) => format_cents(cents),
            None => "—".to_string(),
        };
        h_flex()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_4()
            .pt_4()
            .pb_3()
            .child(div().text_sm().font_semibold().child("工资表"))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "应发合计 {} · 代扣合计 {} · 实发合计 {}",
                        total(COL_GROSS_PAY),
                        total(COL_DEDUCTION_TOTAL),
                        total(COL_NET_PAY)
                    )),
            )
            .into_any_element()
    }

    fn render_tool_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let (undo_depth, redo_depth) = self.stack_depths();
        h_flex()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_4()
            .pb_3()
            .child(
                Button::new("paste")
                    .label("粘贴（Ctrl+V）")
                    .h(CONTROL_HEIGHT)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.paste_from_clipboard(window, cx)),
                    ),
            )
            // 给人手点的按钮：不占剪贴板也能看到预览；自动截图也调同一个方法
            .child(
                Button::new("paste-sample")
                    .label("模拟粘贴（样例文本）")
                    .h(CONTROL_HEIGHT)
                    .on_click(
                        cx.listener(|this, _, window, cx| {
                            this.paste_text(SAMPLE_PASTE, window, cx)
                        }),
                    ),
            )
            .child(div().flex_1())
            .child(
                Button::new("undo")
                    .label("撤销")
                    .h(CONTROL_HEIGHT)
                    .disabled(undo_depth == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.undo(window, cx))),
            )
            .child(
                Button::new("redo")
                    .label("重做")
                    .h(CONTROL_HEIGHT)
                    .disabled(redo_depth == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.redo(window, cx))),
            )
            .into_any_element()
    }

    /// 合计行：画在表格下面单独一行。左边的固定列不跟着滚，右边按表格的横向滚动偏移平移，
    /// 所以每一格都和上面的列对得上。
    ///
    /// 只画整格落在视口里的列：表格的可视区右边常落在某一列的中间（1366 宽时"代扣养老"只露出左边
    /// 43px），表格自己的那一列露出来的是右边对齐的文字、看不出来，合计的数字却比单元格里的长，
    /// 会露出半个数字的开头。视口宽度由滚动视口在排版后报回来（[`Self::totals_viewport`]），
    /// 首帧之前是 0，这时全画。
    fn render_totals(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (offset, max_offset) = {
            let handle = &self.table.read(cx).horizontal_scroll_handle;
            (handle.offset().x, handle.max_offset().x)
        };
        // 组件库要到滚动容器排版时才把超界的偏移夹回来，而且不通知；合计行在页面的渲染里先画，
        // 自己先夹一道，免得按超界的偏移画出一行空的、之后没人再触发重画
        let offset = offset.max(-max_offset);
        let widths: Vec<Pixels> = COLUMNS
            .iter()
            .enumerate()
            .map(|(col, spec)| self.column_width(col, cx).unwrap_or(px(spec.width)))
            .collect();
        let included = self.included_count(cx);
        // 固定列的合计格挨着排；滚动列的合计格各按自己在视口里的起点绝对定位，这样半露的格不画
        // 也不会让后面的格跟着左移
        let cell = |col: usize, text: String, left: Option<Pixels>| {
            div()
                .id(ElementId::from(("total", col)))
                .test_support()
                .w(widths[col])
                .h_full()
                .px_2()
                .flex()
                .items_center()
                .whitespace_nowrap()
                .when(COLUMNS[col].kind == CellKind::Amount, |cell| {
                    cell.justify_end()
                })
                .when_some(left, |cell, left| cell.absolute().left(left))
                .when(left.is_none(), |cell| cell.flex_shrink_0())
                .child(text)
        };
        let fixed: Vec<AnyElement> = (0..FIXED_COLUMNS)
            .map(|col| {
                let text = match col {
                    COL_EMPLOYEE_NO => "合计".to_string(),
                    COL_DEPARTMENT => format!("计发 {included} 人"),
                    _ => String::new(),
                };
                cell(col, text, None).into_any_element()
            })
            .collect();
        // 滚动列在视口里的起点：从固定列的右边缘起算，再加上滚过去的距离（组件库的偏移向左滚是负数）
        let viewport = f32::from(self.totals_viewport);
        let mut left = f32::from(offset);
        let scrolling: Vec<AnyElement> = (FIXED_COLUMNS..COLUMNS.len())
            .filter_map(|col| {
                let start = left;
                let width = f32::from(widths[col]);
                left += width;
                let whole = viewport <= 0. || (start >= 0. && start + width <= viewport);
                if !whole {
                    return None;
                }
                let text = match self.column_total(col, cx) {
                    Some(cents) => format_cents(cents),
                    None => String::new(),
                };
                Some(cell(col, text, Some(px(start))).into_any_element())
            })
            .collect();
        // 视口的宽度在排版后才有：报回页面，变了就让页面下一帧重画（排版中发的重画请求不起作用）
        let page = cx.entity();
        h_flex()
            .id("grid-totals")
            .test_support()
            .flex_shrink_0()
            .w_full()
            .h(ROW_HEIGHT)
            .border_t_1()
            .border_color(theme.border)
            .font_semibold()
            .children(fixed)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .on_prepaint(move |bounds, window, cx| {
                        let changed = page.update(cx, |page, _| {
                            if page.totals_viewport == bounds.size.width {
                                false
                            } else {
                                page.totals_viewport = bounds.size.width;
                                true
                            }
                        });
                        if changed {
                            let page = page.clone();
                            window.on_next_frame(move |_, cx| page.update(cx, |_, cx| cx.notify()));
                        }
                    })
                    .children(scrolling),
            )
            .into_any_element()
    }

    fn render_status_row(&self, theme: &Theme) -> AnyElement {
        h_flex()
            .id("grid-status")
            .test_support()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap_3()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(theme.border)
            .text_sm()
            .child(
                // 横向容器里的长文字要能折行，否则句子一长就伸出窗口被切掉
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(theme.muted_foreground)
                    .child("双击白底的格修改 · Tab / Enter 跳到下一格 · Ctrl+V 从 Excel 粘贴（先预览） · Ctrl+Z 撤销 · Ctrl+Y 重做"),
            )
            .child(div().flex_1().min_w_0().child(self.status.clone()))
            .into_any_element()
    }

    fn render_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        // 按键上下文设在这一层：它是 DataTable 的上级。编辑框里按 Tab，单行输入框自己不处理，
        // 按键传到这里被接住，排在外层根节点的焦点遍历之前
        let host =
            grid_host(&self.table, &cx.entity())
                .key_context(GRID_CONTEXT)
                .on_action(cx.listener(|this, _: &GridTabNext, window, cx| {
                    this.on_grid_tab(true, window, cx)
                }))
                .on_action(cx.listener(|this, _: &GridTabPrev, window, cx| {
                    this.on_grid_tab(false, window, cx)
                }))
                .on_action(cx.listener(|this, _: &GridPaste, window, cx| {
                    this.paste_from_clipboard(window, cx)
                }))
                .on_action(cx.listener(|this, _: &GridUndo, window, cx| this.undo(window, cx)))
                .on_action(cx.listener(|this, _: &GridRedo, window, cx| this.redo(window, cx)))
                .child(
                    DataTable::new(&self.table)
                        .bordered(false)
                        .with_size(ROW_HEIGHT)
                        .header_row_height(HEADER_ROW_HEIGHT),
                );
        div()
            .v_flex()
            .min_w_0()
            .min_h_0()
            .flex_1()
            .rounded(CARD_RADIUS)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .overflow_hidden()
            .child(self.render_title_row(cx))
            .child(self.render_tool_row(cx))
            .child(host)
            .child(self.render_totals(cx))
            .child(self.render_status_row(&theme))
            .into_any_element()
    }
}

/// 粘贴预览对话框的内容：汇总一行（有错时另起一行红字）、下面的预览表。
fn paste_preview_body(
    summary: &str,
    problem_count: usize,
    preview_table: &Entity<TableState<PreviewDelegate>>,
    danger: Hsla,
) -> AnyElement {
    div()
        .p_4()
        .v_flex()
        .gap_3()
        .child(
            v_flex()
                .id("paste-summary")
                .test_support()
                .gap_1()
                .child(summary.to_string())
                .when(problem_count > 0, |this| {
                    this.child(
                        div()
                            .text_color(danger)
                            .child(format!("有 {problem_count} 格有问题，这一块不会写入。")),
                    )
                }),
        )
        // 组件库写死的表格编号 "table" 同屏只许有一个：预览表外面套一层带编号的容器，
        // 它的完整路径就和主表不一样了
        .child(
            div()
                .id("paste-table")
                .test_support()
                .v_flex()
                .h(PREVIEW_TABLE_HEIGHT)
                .child(DataTable::new(preview_table).bordered(true)),
        )
        .into_any_element()
}

impl Render for EditableApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .id("grid-root")
            .size_full()
            .font_family(theme.font_family.clone())
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                div()
                    .size_full()
                    .p_4()
                    .v_flex()
                    .gap_3()
                    .child(
                        // 页头：大标题加一句说明
                        v_flex()
                            .flex_shrink_0()
                            .gap_1()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .child("2027 年 1 月工资表（小验证）"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child("30 行 × 27 列的编造数据：前四列固定，其余横向滚动；改动只记在内存里"),
                            ),
                    )
                    .child(self.render_card(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    //! 不依赖窗口的那一部分：金额的读写、校验、粘贴的落点、跳格。

    use super::*;

    /// 千分位从末尾每三位一档；0 和不满一元的也排成两位小数。
    #[test]
    fn cents_are_grouped_from_the_right() {
        assert_eq!(format_cents(999), "9.99");
        assert_eq!(format_cents(1_000), "10.00");
        assert_eq!(format_cents(123_456_789), "1,234,567.89");
        assert_eq!(format_cents(0), "0.00");
        assert_eq!(format_cents(5), "0.05");
        assert_eq!(format_cents(-150), "-1.50");
    }

    /// 表里存的不带千分位；负数按绝对值拼、前面补负号。原来用 `cents / 100` 和 `rem_euclid` 拼，
    /// -1 算成 "-0.99"、-105 算成 "--1.95"（独立评审 2026-12-22 指出）。
    #[test]
    fn plain_cents_keeps_negative_amounts_right() {
        assert_eq!(plain_cents(123_456), "1234.56");
        assert_eq!(plain_cents(5), "0.05");
        assert_eq!(plain_cents(0), "0.00");
        assert_eq!(plain_cents(-1), "-0.01");
        assert_eq!(plain_cents(-99), "-0.99");
        assert_eq!(plain_cents(-100), "-1.00");
        assert_eq!(plain_cents(-105), "-1.05");
        assert_eq!(plain_cents(-12_345), "-123.45");
        // 和给人看的那一个只差千分位
        assert_eq!(plain_cents(-12_345_678), "-123456.78");
        assert_eq!(format_cents(-12_345_678), "-123,456.78");
    }

    /// 读金额：认千分位，拒绝负数、三位小数、字母和太大的数。
    #[test]
    fn parsing_cents_accepts_amounts_and_rejects_the_rest() {
        assert_eq!(parse_cents("1234.56"), Ok(123_456));
        assert_eq!(parse_cents("1,234.5"), Ok(123_450));
        assert_eq!(parse_cents(" 1500 "), Ok(150_000));
        assert_eq!(parse_cents("0.00"), Ok(0));
        for (text, starts_with) in [
            ("-5", "金额不能是负数"),
            ("1.234", "小数最多两位"),
            ("abc", "不是金额"),
            ("", "不是金额"),
            ("1e3", "不是金额"),
            ("NaN", "不是金额"),
            ("100000000.00", "金额不能超过"),
        ] {
            let problem = parse_cents(text).expect_err("应当拒绝");
            assert!(
                problem.starts_with(starts_with),
                "{text:?} 应拒绝为 {starts_with:?}，实际 {problem:?}"
            );
        }
    }

    /// 单格确认用的校验：空金额算清空，文字按字数算，只读列不给改。
    #[test]
    fn check_cell_writes_plain_text_and_explains_problems() {
        assert_eq!(
            check_cell(COL_ATTENDANCE, "1500.5"),
            Ok("1500.50".to_string())
        );
        assert_eq!(check_cell(COL_ATTENDANCE, ""), Ok(String::new()));
        assert_eq!(
            check_cell(COL_REMARK, " 工资补发 "),
            Ok("工资补发".to_string())
        );
        assert!(check_cell(COL_REMARK, "字").is_ok());
        let too_long = "字".repeat(TEXT_MAX_CHARS + 1);
        assert_eq!(
            check_cell(COL_REMARK, &too_long),
            Err(format!("文字太长，最多 {TEXT_MAX_CHARS} 个字"))
        );
        // 只读的公式列：不给改，说明里带着这一列的名称
        let problem = check_cell(COL_GROSS_PAY, "1").expect_err("只读列应拒绝");
        assert!(
            problem.contains(COLUMNS[COL_GROSS_PAY].title) && problem.contains("不能在这里改"),
            "{problem}"
        );
    }

    /// Excel 的文本按制表符和换行切开，末尾的空行不算。
    #[test]
    fn excel_text_is_cut_into_a_block() {
        let block = parse_block("a\tb\r\n1\t2\r\n\r\n");
        assert_eq!(
            block,
            vec![
                vec!["a".to_string(), "b".to_string()],
                vec!["1".to_string(), "2".to_string()]
            ]
        );
        assert!(parse_block("\r\n\r\n").is_empty());
    }

    /// 粘贴的落点：起点在只读列上时落到右边第一个可编辑的格，只读列跳过，越界的丢弃，有问题的格标出来。
    #[test]
    fn paste_lands_on_editable_cells_only() {
        let rows = sample_rows();
        // 起点选在"应发工资"（只读）上：落到代扣养老（11）。块 2 行 × 3 列：11、12、13 都可编辑
        let plan = plan_paste("100\tabc\t7\n200\t300\t8\n", (0, COL_GROSS_PAY), &rows);
        assert_eq!(plan.anchor, (0, COL_PENSION));
        assert_eq!(plan.width, 3);
        assert_eq!(plan.cells.len(), 6);
        assert_eq!(plan.problem_count(), 1);
        assert_eq!(plan.skipped, 0);
        assert_eq!(plan.cells[0].new, "100.00");
        assert_eq!(
            plan.cells[1].problem.as_deref(),
            Some("不是金额，请写成 1234.56 这样的数字")
        );
        assert_eq!(plan.cells[1].old, rows[0].get(12));
        assert_eq!(plan.cells[1].name, "某一");
        assert_eq!(plan.cells[1].item, COLUMNS[12].title);

        // 从"驻村补贴"（9）起铺 3 行 × 4 列：第二列落在只读的应发工资上，跳过 3 格
        let plan = plan_paste(SAMPLE_PASTE, (0, COL_VILLAGE), &rows);
        assert_eq!(plan.anchor, (0, COL_VILLAGE));
        assert_eq!(plan.cells.len(), 9);
        assert_eq!(plan.skipped, 3);
        assert_eq!(plan.problem_count(), 1);
        assert_eq!(plan.people(), 3);
        assert_eq!(
            plan.summary(&rows),
            "将写入 8 格（3 人 × 4 项），从某一（S0001）的「驻村补贴」起铺开；跳过 3 格（只读列或越界）。"
        );

        // 越出右边界：从最后一列起铺两列，第二列丢弃
        let plan = plan_paste("1\t2\n", (0, COLUMNS.len() - 1), &rows);
        assert_eq!(plan.cells.len(), 1);
        assert_eq!(plan.skipped, 1);

        // 越出底边：从最后一行起铺两行，第二行整行丢弃
        let plan = plan_paste("1\t2\n3\t4\n", (rows.len() - 1, COL_ATTENDANCE), &rows);
        assert_eq!(plan.cells.len(), 2);
        assert_eq!(plan.skipped, 2);

        // 空文本什么都不写
        let plan = plan_paste("\n", (0, COL_ATTENDANCE), &rows);
        assert!(plan.cells.is_empty());
        assert_eq!(plan.skipped, 0);
    }

    /// Tab 的落点：跳过只读列，行尾转到下一行第一个可编辑的格，最后一行最后一格之后结束；反向对称。
    #[test]
    fn tab_skips_read_only_columns_and_wraps_at_row_ends() {
        // 驻村补贴（9）右边是只读的应发工资（10），再到代扣养老（11）
        assert_eq!(next_editable(0, COL_VILLAGE, true), Some((0, COL_PENSION)));
        // 这一行的最后一个可编辑格（备注，23）之后是三个后加的项目，仍在本行
        assert_eq!(next_editable(0, COL_REMARK, true), Some((0, 24)));
        // 行尾转到下一行第一个可编辑的格
        assert_eq!(
            next_editable(0, COLUMNS.len() - 1, true),
            Some((1, COL_ATTENDANCE))
        );
        // 第一行第一个可编辑格之前：到头了
        assert_eq!(next_editable(0, COL_ATTENDANCE, false), None);
        // 反向越过行首：到上一行最后一个可编辑的格
        assert_eq!(
            next_editable(1, COL_ATTENDANCE, false),
            Some((0, COLUMNS.len() - 1))
        );
        assert_eq!(next_editable(0, COL_PENSION, false), Some((0, COL_VILLAGE)));
        // 最后一行最后一格之后：到头了
        assert_eq!(next_editable(ROW_COUNT - 1, COLUMNS.len() - 1, true), None);
    }

    /// 列的常量和列清单对得上，固定的都在最前，可编辑的列正是手工的那几列。
    #[test]
    fn column_constants_match_the_column_list() {
        assert_eq!(COLUMNS.len(), 27);
        assert_eq!(COLUMNS[COL_ATTENDANCE].key, "attendance_deduction");
        assert_eq!(COLUMNS[COL_VILLAGE].key, "village_allowance");
        assert_eq!(COLUMNS[COL_GROSS_PAY].key, "gross_pay");
        assert_eq!(COLUMNS[COL_PENSION].key, "social_pension");
        assert_eq!(COLUMNS[COL_DEDUCTION_TOTAL].key, "deduction_total");
        assert_eq!(COLUMNS[COL_NET_PAY].key, "net_pay");
        assert_eq!(COLUMNS[COL_REMARK].key, "remark");
        assert!(COLUMNS[..FIXED_COLUMNS].iter().all(|column| column.fixed));
        assert!(COLUMNS[FIXED_COLUMNS..].iter().all(|column| !column.fixed));
        assert_eq!(COLUMNS.iter().filter(|column| column.editable).count(), 12);
    }

    /// 编造的数据：30 行、工号从 S0001 起、姓名"某一"到"某三十"，每格金额都是不带千分位的合法数。
    #[test]
    fn sample_rows_are_made_up_and_consistent() {
        let rows = sample_rows();
        assert_eq!(rows.len(), ROW_COUNT);
        assert_eq!(rows[0].employee_no, "S0001");
        assert_eq!(rows[0].name, "某一");
        assert_eq!(rows[9].name, "某十");
        assert_eq!(rows[14].name, "某十五");
        assert_eq!(rows[19].name, "某二十");
        assert_eq!(rows[29].name, "某三十");
        assert_eq!(rows[29].employee_no, "S0030");
        assert_eq!(rows.iter().filter(|row| !row.included).count(), 1);
        for row in &rows {
            assert_eq!(row.cells.len(), COLUMNS.len());
            assert!(row.cells[..FIXED_COLUMNS].iter().all(String::is_empty));
            for (col, column) in COLUMNS.iter().enumerate().skip(FIXED_COLUMNS) {
                let stored = row.get(col);
                if column.kind == CellKind::Amount && !stored.is_empty() {
                    assert!(
                        parse_cents(&stored).is_ok(),
                        "{} 的「{}」不是合法金额：{stored:?}",
                        row.employee_no,
                        column.title
                    );
                    assert!(!stored.contains(','), "表里存的金额不带千分位：{stored:?}");
                }
            }
        }
    }

    /// 列宽：表格更窄时保持基准宽度，更宽时按基准宽度的比例分掉多余的宽度。
    #[test]
    fn column_widths_follow_the_base_widths() {
        let mut widths = ColumnWidths::new([px(100.), px(200.), px(60.)]);
        assert!(!widths.fit(px(300.)));
        assert_eq!(widths.get(0), px(100.));
        assert!(widths.fit(px(540.)));
        let total = f32::from(widths.get(0)) + f32::from(widths.get(1)) + f32::from(widths.get(2));
        assert!((total - (540. - FILL_SLACK)).abs() < 0.5, "{total}");
    }
}
