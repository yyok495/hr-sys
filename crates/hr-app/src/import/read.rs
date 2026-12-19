//! 导入的第一步：把 Excel 文件读成文字，找出每个工作表的标题、表头和数据行。
//!
//! `.xls` 和 `.xlsx` 都由 `calamine` 读取。单元格在这里一律转成文字，日期单元格转成
//! `YYYY-MM-DD`；后面怎么解释每一列（日期、字典取值、合同起止……）在标准化和校验里做。
//! 这一步不查库、不写库。

use std::fs;
use std::io::BufReader;
use std::path::Path;

use calamine::{Data, Reader, SheetVisible, open_workbook_auto};
use hr_domain::import_map;
use hr_domain::model::RosterKind;

use crate::error::AppError;

/// 一个工作表读成文字之后的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawSheet {
    pub name: String,
    /// 表头各列的文字。
    pub header: Vec<String>,
    /// 有内容的数据行，不含标题和表头。
    pub rows: Vec<RawRow>,
}

/// 一行的原始内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawRow {
    /// Excel 里的行号，从 1 数。
    pub row_no: u32,
    pub cells: Vec<String>,
    /// 哪几格在 Excel 里是数值格式。身份证号以数值保存时，后几位会被 Excel 改掉。
    pub numeric: Vec<bool>,
}

/// 扫描出来的一个工作表：界面第一步列出来，由使用者确认它对应哪张名册。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedSheet {
    pub name: String,
    /// 标题（表头上面最近的一行）。
    pub title: String,
    pub header: Vec<String>,
    /// 有内容的行数，不含标题和表头。
    pub row_count: usize,
    /// 按标题、工作表名和表头猜的名册类型；猜不出时是 `None`。
    pub suggested: Option<RosterKind>,
}

/// 扫描出来的文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedWorkbook {
    /// 不带路径的文件名。
    pub file_name: String,
    /// 可见的工作表，按文件里的顺序。
    pub sheets: Vec<ScannedSheet>,
}

/// 表头最多在文件的前几行里找。
const HEADER_SEARCH_DEPTH: usize = 10;

/// 把单元格的值转成文字：空白、文字、数字、日期（`YYYY-MM-DD`）。
pub(crate) fn cell_text(data: &Data) -> String {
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

/// 数值单元格的文字：整数值不带小数点（`2010`），有小数的照原样（`2010.05`）。
fn float_text(number: f64) -> String {
    if number.is_finite() && number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{}", number as i64)
    } else {
        number.to_string()
    }
}

fn is_number(data: &Data) -> bool {
    matches!(data, Data::Int(_) | Data::Float(_))
}

fn open(path: &Path) -> Result<calamine::Sheets<BufReader<fs::File>>, AppError> {
    if !path.is_file() {
        return Err(AppError::message(format!(
            "找不到文件（{}）",
            path.display()
        )));
    }
    open_workbook_auto(path).map_err(|err| {
        AppError::message(format!(
            "读不了这个文件（{}），只支持 Excel 的 .xls 和 .xlsx 文件：{err}",
            path.display()
        ))
    })
}

/// 读出全部可见的工作表，连同猜出来的名册类型。
pub(crate) fn scan(path: &Path) -> Result<ScannedWorkbook, AppError> {
    let mut book = open(path)?;
    let hidden: Vec<String> = book
        .sheets_metadata()
        .iter()
        .filter(|sheet| sheet.visible != SheetVisible::Visible)
        .map(|sheet| sheet.name.clone())
        .collect();
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut sheets = Vec::new();
    // 按工作簿里登记的名称顺序取表：`.xls` 的内部表集合没有顺序，直接遍历时
    // 工作表会打乱（与 Excel 里看到的顺序不一致）
    for name in book.sheet_names() {
        if hidden.contains(&name) {
            continue;
        }
        let range = book.worksheet_range(&name).map_err(|err| {
            AppError::message(format!(
                "读不了工作表「{name}」（{}）：{err}",
                path.display()
            ))
        })?;
        let rows = to_rows(range.rows());
        let header_at = header_index(&rows);
        let title = header_at.and_then(|at| {
            rows[..at]
                .iter()
                .rev()
                .find_map(|row| row.cells.iter().find(|cell| !cell.is_empty()).cloned())
        });
        let header = header_at.map_or_else(Vec::new, |at| trimmed(&rows[at].cells));
        let data_rows = header_at.map_or(0, |at| data_rows(&rows, at).len());
        let suggested = header_at.and_then(|_| {
            import_map::guess_kind(
                &name,
                title.as_deref().unwrap_or_default(),
                &header,
                DEFAULT_GROUP_ENTRY_LABEL,
            )
        });
        sheets.push(ScannedSheet {
            name,
            title: title.unwrap_or_default(),
            header,
            row_count: data_rows,
            suggested,
        });
    }
    Ok(ScannedWorkbook { file_name, sheets })
}

/// 猜名册类型时用的默认叫法；正式对应时用系统参数里的名称。
const DEFAULT_GROUP_ENTRY_LABEL: &str = "进入上级体系时间";

/// 按安排读出一个工作表的数据行。
pub(crate) fn read_sheet(path: &Path, sheet_name: &str) -> Result<RawSheet, AppError> {
    let mut book = open(path)?;
    let range = book
        .worksheet_range(sheet_name)
        .map_err(|err| AppError::message(format!("读不了工作表「{sheet_name}」：{err}")))?;
    let rows = to_rows(range.rows());
    let header_at = header_index(&rows).ok_or_else(|| {
        AppError::message(format!(
            "工作表「{sheet_name}」里找不到表头（要有「姓名」这一列）"
        ))
    })?;
    Ok(RawSheet {
        name: sheet_name.to_string(),
        header: trimmed(&rows[header_at].cells),
        rows: data_rows(&rows, header_at).into_iter().cloned().collect(),
    })
}

fn to_rows<'a>(rows: impl Iterator<Item = &'a [Data]>) -> Vec<RawRow> {
    rows.enumerate()
        .map(|(index, row)| {
            let cells: Vec<String> = row.iter().map(cell_text).collect();
            let numeric: Vec<bool> = row.iter().map(is_number).collect();
            RawRow {
                row_no: u32::try_from(index + 1).unwrap_or(u32::MAX),
                cells,
                numeric,
            }
        })
        .collect()
}

/// 去掉末尾全空的列。
fn trimmed(cells: &[String]) -> Vec<String> {
    let last = cells
        .iter()
        .rposition(|cell| !cell.is_empty())
        .map_or(0, |last| last + 1);
    cells[..last].to_vec()
}

/// 表头行的位置：前几行里带"姓名"的那一行；找不到时用第一个有内容的行。
fn header_index(rows: &[RawRow]) -> Option<usize> {
    let has_name = |row: &RawRow| {
        row.cells
            .iter()
            .any(|cell| cell.replace(' ', "").contains("姓名"))
    };
    rows.iter()
        .take(HEADER_SEARCH_DEPTH)
        .position(has_name)
        .or_else(|| rows.iter().position(|row| !trimmed(&row.cells).is_empty()))
}

/// 表头下面的数据行：有内容的才算。
fn data_rows(rows: &[RawRow], header_at: usize) -> Vec<&RawRow> {
    rows.get(header_at + 1..)
        .unwrap_or(&[])
        .iter()
        .filter(|row| !trimmed(&row.cells).is_empty())
        .collect()
}
