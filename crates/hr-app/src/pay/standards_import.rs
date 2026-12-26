//! 薪酬标准批量导入的用例（WP18）：预览、先备份再写入、写工作簿的夹具函数。
//!
//! 文件格式（存储与服务分册 4.9）：第一张工作表、表头在第 1 行，按表头文字找列、列的顺序不限——
//! 工号、姓名、发法、金额（元）、生效月份（`YYYY-MM`）、备注（可空）。一行是某人自某月起的一段。
//!
//! 流程同一期导入（`import/mod.rs`）：`preview_*` 在锁外读文件、在只读连接里对着库分类，不写；
//! `apply_*` 先只读地校验一遍（有问题的行什么都不做，备份也不做），过了才 [`HrService::guarded_transaction`]
//! 先备份、再开事务，在事务里逐行"分类一行、写一行"——分类读的就是当前事务里的库，前面几行写下去之后的样子
//! 它自然看得见，写进去的就是预览里看到的；任何一行出问题整个事务撤销，什么都不写。
//!
//! 每一行的分类：**新增**（这个人在这个生效月份没有没作废的一段）/ **修改**（有：覆盖发法、金额、说明）/
//! **跳过**（和已有的一样）/ **问题**（工号找不到、金额不是数字或为负、发法认不出、生效月份认不出、
//! 在中间插一段造成重叠）。衔接与重叠和手工保存（[`save_salary_standard_in`]）是同一套规矩：
//! 新的一段接在后面时，最晚的一段自动截止到新一段生效月份的上一个月；在中间插一段的要两头自己填对，重叠就是问题。
//! 预览时按行序在一个内存工作集里模拟"前面几行写下去之后的样子"——衔接截断过的前一段也一起记回
//! 工作集，同一文件里同一人的后几行才不会按"前一段还没截止"误报重叠；写入走的是同一个主体，两边的结论一致。
//!
//! 每一行的原始值照一期导入留进 `import_batch` / `import_row`（`sheet` 一栏写导入的种类）；日志的摘要不写金额。

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use calamine::{Data, Reader, open_workbook_auto};
use hr_domain::clock;
use hr_domain::dates::{ParsedDate, YearMonth, parse_date_text};
use hr_domain::model::codes;
use hr_domain::model::{EmployeeId, ImportBatch, ImportRow};
use hr_domain::money::{self, parse_cents};
use hr_domain::pay_model::{PayMethod, SalaryStandard, SalaryStandardId, StandardSource};
use hr_domain::payroll;
use hr_storage::backup;
use hr_storage::repo;
use rusqlite::Connection;
use rust_decimal::prelude::ToPrimitive;
use rust_xlsxwriter::{Format, Workbook, XlsxError};

use crate::error::AppError;
use crate::pay::audit_in;
use crate::pay::periods::Actor;
use crate::pay::standards::save_salary_standard_in;
use crate::pay::view::{SimpleImportPreview, SimpleImportResult};
use crate::service::HrService;

/// 导入的种类，写进 `import_row.sheet` 一栏留痕。
const SHEET_KIND: &str = "薪酬标准";

/// 表头文字，按它们找列；写工作簿的夹具函数也写这些字。金额一列同时认"金额"两个字的老写法。
const HEADERS: [&str; 6] = ["工号", "姓名", "发法", "金额（元）", "生效月份", "备注"];

// ---------- 写工作簿的夹具函数 ----------

/// [`write_standards_workbook`] 的一行（存储与服务分册 3.6）：工号、姓名、发法、金额、生效月份、备注。
/// 金额用整数"分"，写文件时才换成元。给界面测试当夹具用，数据由调用方给（测试里全是编造的）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandardsImportRow {
    pub employee_no: String,
    pub name: String,
    pub method: PayMethod,
    pub amount_cents: i64,
    pub effective_from: YearMonth,
    pub note: String,
}

/// 写一个薪酬标准导入文件：不在 `impl HrService` 里，不碰库、不记日志，给界面测试当夹具用。
/// 第一张工作表、表头在第 1 行；发法写成文字，金额写成两位小数的数值单元格，年月写成 `YYYY-MM` 的文本格。
/// 写出的文件 [`HrService::preview_standards_import`] 要能读回——读不回来就是两边有一边写错了格式，由测试指出。
pub fn write_standards_workbook(path: &Path, rows: &[StandardsImportRow]) -> Result<(), AppError> {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name(SHEET_KIND).map_err(xlsx_error)?;
    let amount_format = Format::new().set_num_format("0.00");
    for (index, text) in HEADERS.iter().enumerate() {
        sheet
            .write_string(0, index as u16, *text)
            .map_err(xlsx_error)?;
    }
    for (index, row) in rows.iter().enumerate() {
        let line = (index + 1) as u32;
        sheet
            .write_string(line, 0, row.employee_no.as_str())
            .map_err(xlsx_error)?;
        sheet
            .write_string(line, 1, row.name.as_str())
            .map_err(xlsx_error)?;
        sheet
            .write_string(line, 2, row.method.label())
            .map_err(xlsx_error)?;
        sheet
            .write_number_with_format(line, 3, yuan(row.amount_cents), &amount_format)
            .map_err(xlsx_error)?;
        sheet
            .write_string(line, 4, row.effective_from.display())
            .map_err(xlsx_error)?;
        sheet
            .write_string(line, 5, row.note.as_str())
            .map_err(xlsx_error)?;
    }
    book.save(path).map_err(|err| {
        AppError::message(format!("写出 Excel 文件失败（{}）：{err}", path.display()))
    })?;
    Ok(())
}

fn xlsx_error(err: XlsxError) -> AppError {
    AppError::message(format!("写出 Excel 文件失败：{err}"))
}

/// 金额从"分"变成元的数值，只在写进 Excel 单元格时用：换算用 Decimal 完成，除法不拿浮点算钱
/// （同一期名册导出的 `yuan`；那个函数不归本包改，这里照着写一份）。
fn yuan(cents: i64) -> f64 {
    money::cents_to_yuan(cents).to_f64().unwrap_or(0.0)
}

// ---------- 读文件（锁外，不碰库） ----------

/// 第一张工作表读出来的样子：表头的列位置和全部数据行。
struct SheetFile {
    sheet: String,
    columns: Columns,
    rows: Vec<SheetRow>,
}

/// 各列在表头里的位置（按表头文字找的，顺序不限）。姓名一栏只要求在表头里有（文件格式的一部分），
/// 分类用不到它——认人按工号。
struct Columns {
    no: usize,
    method: usize,
    amount: usize,
    month: usize,
    /// 备注列可空：整列没有时按空说明处理。
    note: Option<usize>,
}

/// 一行数据：Excel 里的行号（从 1 起，连表头一起数），和与表头一一对齐的格子文字。
struct SheetRow {
    row_no: u32,
    cells: Vec<String>,
}

fn read_sheet_rows(path: &Path) -> Result<SheetFile, AppError> {
    if !path.is_file() {
        return Err(AppError::message(format!(
            "找不到文件（{}）",
            path.display()
        )));
    }
    let mut book = open_workbook_auto(path).map_err(|err| {
        AppError::message(format!(
            "读不了这个文件（{}），只支持 Excel 的 .xls 和 .xlsx 文件：{err}",
            path.display()
        ))
    })?;
    // 工作表按 sheet_names() 登记的顺序取第一张：.xls 的内部表集合没有顺序，直接遍历会打乱
    // （AGENTS.md 第 10 节）；契约定的格式就是"第一张工作表、表头在第 1 行"
    let Some(sheet) = book.sheet_names().first().cloned() else {
        return Err(AppError::message(format!(
            "这个文件（{}）里没有工作表",
            path.display()
        )));
    };
    let range = book.worksheet_range(&sheet).map_err(|err| {
        AppError::message(format!(
            "读不了工作表「{sheet}」（{}）：{err}",
            path.display()
        ))
    })?;
    let all: Vec<Vec<String>> = range
        .rows()
        .map(|row| row.iter().map(cell_text).collect())
        .collect();
    let Some(header) = all.first().cloned() else {
        return Err(AppError::message(format!(
            "工作表「{sheet}」是空的：第一行要有表头（{}）",
            HEADERS.join("、")
        )));
    };

    let pick = |accepted: &[&str]| {
        header
            .iter()
            .position(|text| accepted.contains(&text.as_str()))
    };
    let no = pick(&["工号"]);
    let name = pick(&["姓名"]);
    let method = pick(&["发法"]);
    let amount = pick(&["金额（元）", "金额"]);
    let month = pick(&["生效月份"]);
    let note = pick(&["备注"]);
    let missing: Vec<String> = [
        ("工号", no),
        ("姓名", name),
        ("发法", method),
        ("金额（元）", amount),
        ("生效月份", month),
    ]
    .iter()
    .filter(|(_, at)| at.is_none())
    .map(|(text, _)| (*text).to_string())
    .collect();
    if !missing.is_empty() {
        return Err(AppError::message(format!(
            "工作表「{sheet}」的第一行要有这些列：{}；缺了{}。列的顺序不限",
            HEADERS.join("、"),
            missing.join("、")
        )));
    }
    let need = |at: Option<usize>| at.expect("要求的列；缺了在上面已经拦住");
    let columns = Columns {
        no: need(no),
        method: need(method),
        amount: need(amount),
        month: need(month),
        note,
    };

    let width = header.len();
    let rows = all
        .into_iter()
        .enumerate()
        .skip(1) // 第 1 行是表头
        .filter_map(|(index, mut cells)| {
            // 行尾的空格子去掉，比表头短的行补齐到同样宽：格子按列号取就不会错位
            let last = cells
                .iter()
                .rposition(|cell| !cell.is_empty())
                .map_or(0, |last| last + 1);
            cells.truncate(last);
            cells.resize(width, String::new());
            // 整行全空的格子不是数据
            if cells.iter().any(|cell| !cell.is_empty()) {
                Some(SheetRow {
                    row_no: u32::try_from(index + 1).unwrap_or(u32::MAX),
                    cells,
                })
            } else {
                None
            }
        })
        .collect();
    Ok(SheetFile {
        sheet,
        columns,
        rows,
    })
}

/// 单元格的值转成文字：空白、文字、数字、日期。和一期 `import/read.rs` 里的做法一致
/// （那个模块不归本包改，这里照着写一份）。
fn cell_text(data: &Data) -> String {
    match data {
        Data::Empty => String::new(),
        Data::String(text) => text.trim().to_string(),
        Data::Int(number) => number.to_string(),
        Data::Float(number) => float_text(*number),
        Data::Bool(value) => {
            if *value {
                "TRUE".to_string()
            } else {
                "FALSE".to_string()
            }
        }
        Data::DateTime(date) if date.is_datetime() => {
            let (year, month, day, hour, minute, second, _) = date.to_ymd_hms_milli();
            if (hour, minute, second) == (0, 0, 0) {
                format!("{year}-{month:02}-{day:02}")
            } else {
                format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
            }
        }
        Data::DateTime(date) => date.to_string(),
        Data::DateTimeIso(text) | Data::DurationIso(text) => text.trim().to_string(),
        Data::Error(error) => error.to_string(),
    }
}

/// 数值单元格的文字：整数值不带小数点（6000），有小数的照原样（1234.56）。
fn float_text(number: f64) -> String {
    if number.is_finite() && number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{}", number as i64)
    } else {
        number.to_string()
    }
}

/// 生效月份：只到月的写法（`2027-03`、`2027.3`、`2027年3月`、`202703`）直接认；
/// 填了整个日期的按它的年月算。
fn parse_month(text: &str) -> Option<YearMonth> {
    match parse_date_text(text)? {
        ParsedDate::Month(month) => Some(month),
        ParsedDate::Day(day) => YearMonth::new(day.year(), day.month()),
    }
}

/// 文件内容的指纹，用来认出"同一个文件又导了一次"。用的是标准库的哈希，不保证跨程序版本一样
/// （同一期导入的 `file_hash`；那个函数不归本包改，这里照着写一份）。
fn file_hash(path: &Path) -> Result<String, AppError> {
    let bytes = std::fs::read(path)
        .map_err(|err| AppError::message(format!("读不了文件（{}）：{err}", path.display())))?;
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Ok(format!("{:016x}", hasher.finish()))
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

// ---------- 分类（预览和写入共用同一段判断） ----------

/// 一行分出来的处理办法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// 这个生效月份没有没作废的一段：新增。
    Insert,
    /// 有：覆盖发法、金额、说明。
    Update,
    /// 和已有的一样。
    Skip,
}

/// 分类过的行：怎么处理、要写的那一份（跳过的行没有）。
struct CheckedRow {
    action: Action,
    standard: Option<SalaryStandard>,
}

/// 全部行的分类结果：各占多少行、哪些行有问题。
#[derive(Default)]
struct Checked {
    inserted: usize,
    updated: usize,
    skipped: usize,
    /// (Excel 行号, 问题的一句话)。
    problems: Vec<(u32, String)>,
}

/// 内存里的"现行各段"工作集：预览时把前面几行的效果模拟着记下来，后面的行按它往下分
/// （写入时逐行对着当前事务里的库分类，每行一个空的工作集，读到的就是已写入的样子）。
/// 新增的段还没有编号，先记一个负数假编号，只在这个工作集里有意义。
#[derive(Default)]
struct WorkingSet {
    live: HashMap<EmployeeId, Vec<SalaryStandard>>,
    next_fake_id: i64,
}

impl WorkingSet {
    /// 某人现行的各段（没作废的，按生效月份、编号排列）；第一次用到时从库里读。
    fn segments(
        &mut self,
        conn: &Connection,
        employee: EmployeeId,
    ) -> Result<&mut Vec<SalaryStandard>, AppError> {
        // 没读过才读库；读过的（可能被工作集模拟改过的）不覆盖
        if let std::collections::hash_map::Entry::Vacant(entry) = self.live.entry(employee) {
            let segments = repo::pay::salary_standards(conn, Some(employee), false)?;
            entry.insert(segments);
        }
        Ok(self
            .live
            .get_mut(&employee)
            .expect("上一行刚把这个人的各段放了进去"))
    }
}

/// 对着库把每一行分类，不写库。同一文件里前面几行的效果在 [`WorkingSet`] 里模拟着往下传。
fn classify_all(conn: &Connection, sheet: &SheetFile) -> Result<Checked, AppError> {
    let mut working = WorkingSet::default();
    let mut checked = Checked::default();
    for row in &sheet.rows {
        match classify_row(conn, row, &sheet.columns, &mut working)? {
            Ok(checked_row) => match checked_row.action {
                Action::Insert => checked.inserted += 1,
                Action::Update => checked.updated += 1,
                Action::Skip => checked.skipped += 1,
            },
            Err(problem) => checked.problems.push((row.row_no, problem)),
        }
    }
    Ok(checked)
}

/// 分一行的类。外层是存储层的错误；里层是这一行自己的问题（一句话，给预览的问题清单）。
#[allow(clippy::type_complexity)]
fn classify_row(
    conn: &Connection,
    row: &SheetRow,
    columns: &Columns,
    working: &mut WorkingSet,
) -> Result<Result<CheckedRow, String>, AppError> {
    let cell = |at: usize| row.cells.get(at).map(String::as_str).unwrap_or("");

    let employee_no = cell(columns.no);
    if employee_no.is_empty() {
        return Ok(Err("工号没有填".to_string()));
    }

    let month_text = cell(columns.month);
    let Some(month) = parse_month(month_text) else {
        return Ok(Err(format!(
            "生效月份「{month_text}」认不出，请写成 2027-03 这样的年月"
        )));
    };

    let amount_text = cell(columns.amount);
    let amount_cents = match parse_cents(amount_text) {
        Ok(Some(cents)) => cents,
        Ok(None) => return Ok(Err("金额没有填".to_string())),
        // 金额的两种写法问题（不是数字、超出范围）用领域层的原话
        Err(error) => return Ok(Err(error.to_string())),
    };
    if amount_cents < 0 {
        return Ok(Err(format!(
            "金额不能是负数（{amount_text}），请填 0 或正数"
        )));
    }

    let method_text = cell(columns.method);
    let Some(method) = PayMethod::ALL
        .iter()
        .copied()
        .find(|method| method.label() == method_text)
    else {
        return Ok(Err(format!(
            "发法「{method_text}」认不出，请写「年薪制」或「固定月金额」"
        )));
    };

    let note = columns
        .note
        .map_or(String::new(), |at| cell(at).trim().to_string());

    // 工号要能在员工档案里找到；作废的档案查不到（employee_by_no 只查没作废的）
    let Some(employee) = repo::employee::employee_by_no(conn, employee_no)? else {
        return Ok(Err(format!("工号「{employee_no}」在员工档案里找不到")));
    };

    // 这个生效月份有没有没作废的一段：没有是新增，有就看要改还是要跳过
    let stored = working.segments(conn, employee.id)?.clone();
    let (action, candidate) = match stored
        .iter()
        .find(|segment| segment.effective_from == month)
    {
        Some(segment) => {
            if segment.method == method
                && segment.amount_cents == amount_cents
                && segment.note == note
            {
                return Ok(Ok(CheckedRow {
                    action: Action::Skip,
                    standard: None,
                }));
            }
            // 修改：只覆盖发法、金额、说明；起止月份、来源、归属的人都照库里那份
            let mut standard = segment.clone();
            standard.method = method;
            standard.amount_cents = amount_cents;
            standard.note = note;
            (Action::Update, standard)
        }
        None => (
            Action::Insert,
            SalaryStandard {
                id: SalaryStandardId(0),
                employee_id: employee.id,
                method,
                effective_from: month,
                effective_to: None,
                amount_cents,
                source: StandardSource::Manual,
                note,
                voided: false,
            },
        ),
    };

    // 衔接与重叠（save_salary_standard_in 里 link_previous_in、check_segments 的模拟，不动库）：
    // 新的一段接在后面时最晚的一段自动截止到上一个月；在中间插一段的要两头自己填对，重叠就是这一行的问题
    let mut others: Vec<SalaryStandard> = stored
        .iter()
        .filter(|segment| segment.id != candidate.id)
        .cloned()
        .collect();
    others.sort_by(|left, right| {
        (left.effective_from, left.id).cmp(&(right.effective_from, right.id))
    });
    if let Some(latest) = others.last_mut()
        && candidate.effective_from > latest.effective_from
        && latest
            .effective_to
            .is_none_or(|effective_to| effective_to >= candidate.effective_from)
    {
        let Some(month_before) = candidate.effective_from.previous() else {
            return Ok(Err(format!(
                "生效月份 {} 太早，前面那一段没有办法截止到它的上一个月；请把生效月份改成 0001-01 或更晚",
                candidate.effective_from.display()
            )));
        };
        latest.effective_to = Some(month_before);
    }
    others.push(candidate.clone());
    if let Err(error) = payroll::check_segments(&others) {
        // 文字是领域层的原话（"自 ×× 起和自 ×× 起的两段薪酬标准时间上重叠"）
        return Ok(Err(error.message));
    }

    // 分类成立：工作集整个换成衔接之后的样子，后面的行按它分。截断过的前一段必须一起写回去——
    // 漏了它，同一文件里同一人的下一行就会按"前一段还没截止"去查重叠，报出假的重叠。
    // 新增的段在库里还没有编号，工作集里先记个负数假编号
    let mut in_set = candidate.clone();
    if in_set.id.0 == 0 {
        working.next_fake_id -= 1;
        in_set.id = SalaryStandardId(working.next_fake_id);
    }
    *others.last_mut().expect("上面刚把这一段放了进去") = in_set;
    let segments = working.segments(conn, employee.id)?;
    *segments = others;
    segments.sort_by(|left, right| {
        (left.effective_from, left.id).cmp(&(right.effective_from, right.id))
    });

    Ok(Ok(CheckedRow {
        action,
        standard: Some(candidate),
    }))
}

/// 事务里逐行分类、逐行写入时，任何一层报的问题都带上是哪一行，使用者找得到地方。
fn row_problem(row: &SheetRow, text: impl std::fmt::Display) -> AppError {
    AppError::message(format!("第 {} 行：{text}", row.row_no))
}

/// 还有问题的行就拒绝写入：一句话说清还有几行，详情看预览（同一期导入的话）。
fn reject_problems(checked: &Checked) -> Result<(), AppError> {
    let rows = checked.problems.len();
    if rows == 0 {
        return Ok(());
    }
    Err(AppError::message(format!(
        "还有 {rows} 行有问题没有解决，解决之后才能导入"
    )))
}

// ---------- 用例 ----------

/// 一次导入写进库里的情况。
#[derive(Debug, Clone, Copy, Default)]
struct ImportOutcome {
    /// 这次导入的批次号。
    batch_id: i64,
    inserted: usize,
    updated: usize,
    skipped: usize,
}

impl HrService {
    /// 预览薪酬标准导入文件（存储与服务分册 4.9）：读文件在锁的外面做，分类对着库、不写。
    /// 问题清单是 `(Excel 行号, 一句话)`；有问题的行存在时 `has_errors` 为真，确认导入会被拒。
    pub fn preview_standards_import(&self, path: &Path) -> Result<SimpleImportPreview, AppError> {
        let sheet = read_sheet_rows(path)?;
        self.read(|conn| {
            let checked = classify_all(conn, &sheet)?;
            let has_errors = !checked.problems.is_empty();
            Ok(SimpleImportPreview {
                file_name: file_name_of(path),
                sheet: sheet.sheet.clone(),
                rows: sheet.rows.len(),
                to_insert: checked.inserted,
                to_update: checked.updated,
                to_skip: checked.skipped,
                problems: checked.problems,
                has_errors,
            })
        })
    }

    /// 确认导入：先自动备份再写入，任何一行出问题整批撤销（备份也不做——写入之前先只读地校验一遍）。
    /// 每一行走和手工保存相同的主体（衔接、不重叠都在里面），原始值留痕，记一条日志。
    pub fn apply_standards_import(&self, path: &Path) -> Result<SimpleImportResult, AppError> {
        let sheet = read_sheet_rows(path)?;
        let file_name = file_name_of(path);
        let hash = file_hash(path)?;
        // 先只读地校验一遍：有问题的行什么都不做，备份也不做（同一期导入的做法）
        self.read(|conn| {
            let checked = classify_all(conn, &sheet)?;
            reject_problems(&checked)
        })?;
        let (backup, outcome) =
            self.guarded_transaction(backup::PREFIX_BEFORE_IMPORT, |tx, _ctx, safety| {
                // 事务里逐行"分类一行、写一行"：分类读的就是当前事务里的库，
                // 前面几行写下去之后的样子它自然看得见——写进去的就是预览里看到的
                let at = clock::now_text();
                let actor = Actor {
                    at: &at,
                    operator: &self.operator,
                };
                let mut batch = ImportBatch {
                    id: 0,
                    file_name: file_name.clone(),
                    file_hash: hash.clone(),
                    imported_at: at.clone(),
                    operator: self.operator.clone(),
                };
                repo::system::insert_import_batch(tx, &mut batch)?;
                let mut outcome = ImportOutcome {
                    batch_id: batch.id,
                    ..ImportOutcome::default()
                };
                for row in &sheet.rows {
                    let mut working = WorkingSet::default();
                    let checked = classify_row(tx, row, &sheet.columns, &mut working)
                        .map_err(|error| row_problem(row, error))
                        .and_then(|inner| inner.map_err(|problem| row_problem(row, problem)))?;
                    let status = match checked.action {
                        Action::Insert | Action::Update => {
                            let Some(mut standard) = checked.standard else {
                                return Err(AppError::message(
                                    "内部错误：要写入的一行没有内容，整个导入已撤销",
                                ));
                            };
                            // 和手工保存同一套规矩：衔接、不重叠、追溯提示都在主体里（追溯提示导入不返回，界面看薪酬标准页）
                            save_salary_standard_in(tx, &actor, &mut standard)?;
                            if matches!(checked.action, Action::Insert) {
                                outcome.inserted += 1;
                                "inserted"
                            } else {
                                outcome.updated += 1;
                                "updated"
                            }
                        }
                        Action::Skip => {
                            outcome.skipped += 1;
                            "skipped"
                        }
                    };
                    // 每一行的原始值留痕（一期 import_row 的样子），sheet 一栏写导入的种类
                    repo::system::insert_import_row(
                        tx,
                        &ImportRow {
                            batch_id: batch.id,
                            row_no: row.row_no,
                            sheet: SHEET_KIND.to_string(),
                            raw_json: serde_json::to_string(&row.cells)
                                .unwrap_or_else(|_| "[]".to_string()),
                            status: status.to_string(),
                            errors: String::new(),
                        },
                    )?;
                }
                audit_in(
                    tx,
                    &at,
                    &self.operator,
                    codes::audit::IMPORT,
                    codes::entity::SALARY_STANDARD,
                    &batch.id.to_string(),
                    format!(
                        "导入薪酬标准：新增 {} 条、修改 {} 条、跳过 {} 条；文件 {}；导入前的数据备份在 {}",
                        outcome.inserted,
                        outcome.updated,
                        outcome.skipped,
                        file_name,
                        safety.display()
                    ),
                )?;
                Ok(outcome)
            })?;
        Ok(SimpleImportResult {
            backup,
            batch_id: outcome.batch_id,
            inserted: outcome.inserted,
            updated: outcome.updated,
            skipped: outcome.skipped,
        })
    }
}
