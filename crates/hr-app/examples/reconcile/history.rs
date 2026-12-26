//! 读三种输入文件（WP40；交付分册 5.2.1、5.2.2 的格式）：
//! 历史工资表、① 扣除与期初数的表、② 姓名–工号对照表。③ 扣缴申报表本版不支持（表头文字没有样例可核对）。
//!
//! 历史工资表**按列位置**读（A 序号、B 姓名、E 年度薪酬、F～V 各项）：现行 23 列的表头原文
//! 还没有和实际文件核对过（交付分册 5.2.1 第 2.5 条），按表头文字认列会把没核实过的事当成事实；
//! 列的先后在开发方案 3.4 里是锁定的（导出也按它写），按位置读反而站得住。表头行按第 1 行处理
//! （现行工资表没有标题行，`hr_app::pay::export` 的既有约定），B 列空白或带"合计"字样的行跳过。
//!
//! ①②的表头按**文字**找（交付分册 5.2.2：列名以第 1 行的表头为准、顺序不限），这两份文件的格式
//! 是规格里直接给出的。

use std::collections::BTreeMap;
use std::path::Path;

use calamine::{Data, Reader, open_workbook_auto};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::{PayMonth, TaxPeriod};

use super::args::is_total_row;

/// 一个月历史工资表里的一行（一个人）。
#[derive(Debug, Clone)]
pub struct HistoryRow {
    /// Excel 里的行号，从 1 数；报错时说得清是哪一行。
    pub row_no: u32,
    /// 姓名（B 列）。
    pub name: String,
    /// 年度薪酬（E 列），单位"分"。
    pub annual_cents: i64,
    /// 要比较的列：列字母 → 历史值（单位"分"；空格子是 `None`）。手工项也在这里按列字母取。
    pub compare: BTreeMap<char, Option<i64>>,
}

/// ① 扣除记录工作表里的一行。
#[derive(Debug, Clone)]
pub struct DeductionLine {
    /// 工号列的原文。给了 ② 时按它认人；没给 ② 时不看。
    pub employee_no_text: String,
    pub name: String,
    /// 扣除项目的名称（要能对上系统字典「扣除项目」的预置取值）。
    pub kind_name: String,
    /// 每月金额，单位"分"。
    pub amount_cents: i64,
    /// 起始的税款所属期。
    pub start_month: TaxPeriod,
    /// 结束的税款所属期（含）；空表示一直有效。
    pub end_month: Option<TaxPeriod>,
    /// Excel 里的行号，报错时用。
    pub row_no: u32,
}

/// ① 期初累计数工作表里的一行。
#[derive(Debug, Clone)]
pub struct OpeningLine {
    pub employee_no_text: String,
    pub name: String,
    /// 截至哪个税款所属期（含）。
    pub as_of_month: TaxPeriod,
    pub cumulative_income_cents: i64,
    pub cumulative_special_deduction_cents: i64,
    pub cumulative_extra_deduction_cents: i64,
    pub cumulative_tax_cents: i64,
    pub months_employed: u32,
    /// Excel 里的行号，报错时用。
    pub row_no: u32,
}

/// ② 姓名–工号对照表：姓名 → 工号、工号 → 姓名，两个方向都要（① 按工号认人时还要核对姓名）。
#[derive(Debug, Clone, Default)]
pub struct NameMap {
    pub by_name: BTreeMap<String, String>,
    pub by_no: BTreeMap<String, String>,
}

/// ① 文件读出来的两份内容。
#[derive(Debug, Clone, Default)]
pub struct DeductionsBook {
    pub deductions: Vec<DeductionLine>,
    pub openings: Vec<OpeningLine>,
}

/// 把一个单元格转成文字（和 `hr_app::import::read` 的 `cell_text` 同一套规则；它是 `pub(crate)`，
/// example 和测试够不着，这里照着写一份）。数值格转出来的文字交给 `parse_cents` 解析，不直接用浮点算。
fn cell_text(data: &Data) -> String {
    match data {
        Data::Empty => String::new(),
        Data::String(text) => text.trim().to_string(),
        Data::Int(number) => number.to_string(),
        Data::Float(number) => {
            // 整数值不带小数点（序号 1、2、3），有小数的照原样；这只是在把 Excel 的格子变成文字，
            // 金额一旦转成"分"之后全部用整数比较
            if number.is_finite() && number.fract() == 0.0 && number.abs() < 1e15 {
                format!("{}", *number as i64)
            } else {
                number.to_string()
            }
        }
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

/// 打开一个工作簿；`.xls` / `.xlsx` 都行。
fn open_book(path: &Path) -> Result<calamine::Sheets<std::io::BufReader<std::fs::File>>, String> {
    if !path.is_file() {
        return Err(format!("找不到文件（{}）", path.display()));
    }
    open_workbook_auto(path).map_err(|error| {
        format!(
            "读不了这个文件（{}），只支持 Excel 的 .xls 和 .xlsx 文件：{error}",
            path.display()
        )
    })
}

/// 读一个工作表的全部内容成文字矩阵。
fn sheet_text(
    book: &mut calamine::Sheets<std::io::BufReader<std::fs::File>>,
    path: &Path,
    name: &str,
) -> Result<Vec<Vec<String>>, String> {
    let range = book
        .worksheet_range(name)
        .map_err(|error| format!("读不了工作表「{name}」（{}）：{error}", path.display()))?;
    Ok(range
        .rows()
        .map(|row| row.iter().map(cell_text).collect())
        .collect())
}

/// 工作表里一行的某一列；行不够长时当空格（Excel 的行是参差的）。
fn cell(row: &[String], column: usize) -> &str {
    row.get(column).map(String::as_str).unwrap_or("")
}

/// 金额文字换成整数"分"；解析不了时报错（说清文件、工作表、行）。空格当成没有，由调用方决定
/// 这一格允不允许空。
fn parse_amount(
    text: &str,
    file: &Path,
    sheet: &str,
    row_no: usize,
    column_label: &str,
) -> Result<i64, String> {
    parse_cents(text)
        .map_err(|_| {
            format!(
                "文件 {} 的工作表「{sheet}」第 {row_no} 行的{column_label}「{text}」认不出来，金额请写成 1,234.40 这样的数",
                file.display()
            )
        })?
        .ok_or_else(|| {
            format!(
                "文件 {} 的工作表「{sheet}」第 {row_no} 行的{column_label}是空的，这里要有一个数",
                file.display()
            )
        })
}

/// 月份文字换成税款所属期；解析不了时报错。
fn parse_month_text(
    text: &str,
    file: &Path,
    sheet: &str,
    row_no: usize,
    column_label: &str,
) -> Result<TaxPeriod, String> {
    TaxPeriod::parse(text).ok_or_else(|| {
        format!(
            "文件 {} 的工作表「{sheet}」第 {row_no} 行的{column_label}「{text}」认不出来，月份请写成 YYYY-MM（例如 2025-12）",
            file.display()
        )
    })
}

/// 在前几行里找表头行：这一行同时含指定的几个表头文字。找不到返回 `None`。
fn header_row(rows: &[Vec<String>], wanted: &[&str]) -> Option<usize> {
    rows.iter().take(10).position(|row| {
        wanted
            .iter()
            .all(|want| row.iter().any(|cell| cell.replace(' ', "").contains(want)))
    })
}

/// 按表头文字找列号；找不到时报错（列名写清楚）。
fn column_of(header: &[String], want: &str, file: &Path, sheet: &str) -> Result<usize, String> {
    header
        .iter()
        .position(|cell| cell.replace(' ', "") == want.replace(' ', ""))
        .or_else(|| {
            header
                .iter()
                .position(|cell| cell.replace(' ', "").contains(&want.replace(' ', "")))
        })
        .ok_or_else(|| {
            format!(
                "文件 {} 的工作表「{sheet}」的表头里找不到「{want}」这一列，请核对拿的是不是规格里的那份文件",
                file.display()
            )
        })
}

// ---------- 历史工资表 ----------

/// 23 列版式里各列的下标（0 起）。
mod layout {
    /// B 姓名。
    pub const NAME: usize = 1;
    /// E 年度薪酬。
    pub const ANNUAL: usize = 4;
    /// F 起才是要读的各项。
    pub const FIRST_COMPARE: usize = 5;
    /// 到 V（含）为止。
    pub const LAST_COMPARE: usize = 21;
}

/// 读一份历史工资表：第 1 个工作表，第 1 行表头、第 2 行起数据。
pub fn read_history_sheet(path: &Path, month: PayMonth) -> Result<Vec<HistoryRow>, String> {
    let mut book = open_book(path)?;
    let sheet_name = book
        .sheet_names()
        .first()
        .cloned()
        .ok_or_else(|| format!("文件 {} 里一个工作表都没有", path.display()))?;
    let rows = sheet_text(&mut book, path, &sheet_name)?;

    let mut history: Vec<HistoryRow> = Vec::new();
    // 数据行从 Excel 的第 2 行起（表头在第 1 行）；row_no 从 1 数，和 Excel 里看到的行号一致
    for (index, row) in rows.iter().enumerate().skip(1) {
        let row_no = index + 1;
        let name = cell(row, layout::NAME).trim().to_string();
        // 空行、合计行不算人（现行表有没有合计行还没核实，两种都容下）
        if name.is_empty() || is_total_row(&name) {
            continue;
        }
        // 同一份表里两个同名行认不出各是谁：历史表没有工号列（②也区分不了同名），宁可停下问清楚
        if history.iter().any(|row| row.name == name) {
            return Err(format!(
                "文件 {}（工资月份 {}）的第 {row_no} 行出现了重复的姓名「{name}」；历史工资表里没有工号，同名的人认不出各是哪一行",
                path.display(),
                month.display()
            ));
        }
        let annual_text = cell(row, layout::ANNUAL).trim();
        let annual_cents =
            parse_amount(annual_text, path, &sheet_name, row_no, "年度薪酬（E 列）")?;
        let mut compare = BTreeMap::new();
        for column in layout::FIRST_COMPARE..=layout::LAST_COMPARE {
            let letter = compare_letter(column)?;
            let text = cell(row, column).trim();
            let cents = if text.is_empty() {
                None
            } else {
                Some(parse_amount(
                    text,
                    path,
                    &sheet_name,
                    row_no,
                    &format!("{} 列", letter),
                )?)
            };
            compare.insert(letter, cents);
        }
        history.push(HistoryRow {
            row_no: u32::try_from(row_no).unwrap_or(u32::MAX),
            name,
            annual_cents,
            compare,
        });
    }
    if history.is_empty() {
        return Err(format!(
            "文件 {} 的第 1 个工作表「{sheet_name}」里没有读出任何人（B 列要有姓名，数据从第 2 行起）",
            path.display()
        ));
    }
    Ok(history)
}

/// 比较列的下标换成字母（F～V 连续，直接算）。
fn compare_letter(column: usize) -> Result<char, String> {
    // 'F' 是第 6 个大写字母；下标 5（0 起）对应 F
    let letter = char::from_u32(b'A' as u32 + column as u32)
        .ok_or_else(|| format!("内部错误：比较列的下标 {column} 换不出字母（只支持 F～V）"))?;
    Ok(letter)
}

// ---------- ① 扣除与期初数的表 ----------

/// ① 文件里两张工作表的名字（交付分册 5.2.2 的格式）。
pub const SHEET_DEDUCTIONS: &str = "扣除记录";
/// ① 文件里另一张工作表的名字。
pub const SHEET_OPENINGS: &str = "期初累计数";

/// 读①：两张工作表，一张扣除记录、一张期初累计数。
pub fn read_deductions(path: &Path) -> Result<DeductionsBook, String> {
    let mut book = open_book(path)?;
    let names = book.sheet_names();
    if !names.iter().any(|name| name == SHEET_DEDUCTIONS) {
        return Err(format!(
            "文件 {} 里没有「{SHEET_DEDUCTIONS}」工作表，请按交付说明的格式准备",
            path.display()
        ));
    }
    if !names.iter().any(|name| name == SHEET_OPENINGS) {
        return Err(format!(
            "文件 {} 里没有「{SHEET_OPENINGS}」工作表，请按交付说明的格式准备",
            path.display()
        ));
    }
    Ok(DeductionsBook {
        deductions: read_deduction_sheet(&mut book, path)?,
        openings: read_opening_sheet(&mut book, path)?,
    })
}

/// 读「扣除记录」工作表。
fn read_deduction_sheet(
    book: &mut calamine::Sheets<std::io::BufReader<std::fs::File>>,
    path: &Path,
) -> Result<Vec<DeductionLine>, String> {
    let rows = sheet_text(book, path, SHEET_DEDUCTIONS)?;
    let header_at = header_row(&rows, &["姓名"]).ok_or_else(|| {
        format!(
            "文件 {} 的工作表「{SHEET_DEDUCTIONS}」里找不到表头（要有「姓名」这一列）",
            path.display()
        )
    })?;
    let header = &rows[header_at];
    let no_at = column_of(header, "工号", path, SHEET_DEDUCTIONS)?;
    let name_at = column_of(header, "姓名", path, SHEET_DEDUCTIONS)?;
    let kind_at = column_of(header, "扣除项目", path, SHEET_DEDUCTIONS)?;
    let amount_at = column_of(header, "每月金额", path, SHEET_DEDUCTIONS)?;
    let start_at = column_of(header, "起始月", path, SHEET_DEDUCTIONS)?;
    let end_at = column_of(header, "截止月", path, SHEET_DEDUCTIONS).ok();

    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate().skip(header_at + 1) {
        let row_no = index + 1;
        let name = cell(row, name_at).trim().to_string();
        if name.is_empty() {
            continue;
        }
        let amount_text = cell(row, amount_at).trim();
        let kind = cell(row, kind_at).trim().to_string();
        if kind.is_empty() {
            return Err(format!(
                "文件 {} 的工作表「{SHEET_DEDUCTIONS}」第 {row_no} 行（{name}）的扣除项目是空的；要写系统字典「扣除项目」里的名称（子女教育、3 岁以下婴幼儿照护、继续教育、住房贷款利息、住房租金、赡养老人、其他扣除）",
                path.display()
            ));
        }
        lines.push(DeductionLine {
            employee_no_text: cell(row, no_at).trim().to_string(),
            name,
            kind_name: kind,
            amount_cents: parse_amount(amount_text, path, SHEET_DEDUCTIONS, row_no, "每月金额")?,
            start_month: parse_month_text(
                cell(row, start_at).trim(),
                path,
                SHEET_DEDUCTIONS,
                row_no,
                "起始月",
            )?,
            end_month: match end_at {
                Some(at) => match cell(row, at).trim() {
                    "" => None,
                    text => Some(parse_month_text(
                        text,
                        path,
                        SHEET_DEDUCTIONS,
                        row_no,
                        "截止月",
                    )?),
                },
                None => None,
            },
            row_no: u32::try_from(row_no).unwrap_or(u32::MAX),
        });
    }
    Ok(lines)
}

/// 读「期初累计数」工作表。
fn read_opening_sheet(
    book: &mut calamine::Sheets<std::io::BufReader<std::fs::File>>,
    path: &Path,
) -> Result<Vec<OpeningLine>, String> {
    let rows = sheet_text(book, path, SHEET_OPENINGS)?;
    let header_at = header_row(&rows, &["姓名"]).ok_or_else(|| {
        format!(
            "文件 {} 的工作表「{SHEET_OPENINGS}」里找不到表头（要有「姓名」这一列）",
            path.display()
        )
    })?;
    let header = &rows[header_at];
    let no_at = column_of(header, "工号", path, SHEET_OPENINGS)?;
    let name_at = column_of(header, "姓名", path, SHEET_OPENINGS)?;
    let as_of_at = column_of(header, "截至月份", path, SHEET_OPENINGS)?;
    let income_at = column_of(header, "累计收入", path, SHEET_OPENINGS)?;
    let special_at = column_of(header, "累计专项扣除", path, SHEET_OPENINGS)?;
    let extra_at = column_of(header, "累计专项附加扣除和其他扣除", path, SHEET_OPENINGS)?;
    let tax_at = column_of(header, "累计已预扣税额", path, SHEET_OPENINGS)?;
    let months_at = column_of(header, "任职受雇月份数", path, SHEET_OPENINGS)?;

    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate().skip(header_at + 1) {
        let row_no = index + 1;
        let name = cell(row, name_at).trim().to_string();
        if name.is_empty() {
            continue;
        }
        let months_text = cell(row, months_at).trim();
        let months_employed = months_text.parse::<u32>().map_err(|_| {
            format!(
                "文件 {} 的工作表「{SHEET_OPENINGS}」第 {row_no} 行（{name}）的任职受雇月份数「{months_text}」认不出来，请写一个整数",
                path.display()
            )
        })?;
        lines.push(OpeningLine {
            employee_no_text: cell(row, no_at).trim().to_string(),
            name,
            as_of_month: parse_month_text(
                cell(row, as_of_at).trim(),
                path,
                SHEET_OPENINGS,
                row_no,
                "截至月份",
            )?,
            cumulative_income_cents: parse_amount(
                cell(row, income_at).trim(),
                path,
                SHEET_OPENINGS,
                row_no,
                "累计收入",
            )?,
            cumulative_special_deduction_cents: parse_amount(
                cell(row, special_at).trim(),
                path,
                SHEET_OPENINGS,
                row_no,
                "累计专项扣除",
            )?,
            cumulative_extra_deduction_cents: parse_amount(
                cell(row, extra_at).trim(),
                path,
                SHEET_OPENINGS,
                row_no,
                "累计专项附加扣除和其他扣除",
            )?,
            cumulative_tax_cents: parse_amount(
                cell(row, tax_at).trim(),
                path,
                SHEET_OPENINGS,
                row_no,
                "累计已预扣税额",
            )?,
            months_employed,
            row_no: u32::try_from(row_no).unwrap_or(u32::MAX),
        });
    }
    Ok(lines)
}

// ---------- ② 姓名–工号对照表 ----------

/// 读②：找第一个带「工号」「姓名」两列的工作表（一期的在职名册导出文件就能用，多余的列不看）。
pub fn read_name_map(path: &Path) -> Result<NameMap, String> {
    let mut book = open_book(path)?;
    let names = book.sheet_names();
    let mut found: Option<(String, Vec<Vec<String>>)> = None;
    for name in &names {
        let rows = sheet_text(&mut book, path, name)?;
        if header_row(&rows, &["工号", "姓名"]).is_some() {
            found = Some((name.clone(), rows));
            break;
        }
    }
    let (sheet_name, rows) = found.ok_or_else(|| {
        format!(
            "文件 {} 里找不到带「工号」「姓名」两列表头的工作表",
            path.display()
        )
    })?;
    let header_at = header_row(&rows, &["工号", "姓名"]).expect("上面刚找到过");
    let header = &rows[header_at];
    let no_at = column_of(header, "工号", path, &sheet_name)?;
    let name_at = column_of(header, "姓名", path, &sheet_name)?;

    let mut map = NameMap::default();
    for (index, row) in rows.iter().enumerate().skip(header_at + 1) {
        let row_no = index + 1;
        let no = cell(row, no_at).trim().to_string();
        let name = cell(row, name_at).trim().to_string();
        if no.is_empty() && name.is_empty() {
            continue;
        }
        if no.is_empty() || name.is_empty() {
            return Err(format!(
                "文件 {} 的工作表「{sheet_name}」第 {row_no} 行的工号、姓名有一项是空的，请补齐或删掉这一行",
                path.display()
            ));
        }
        if let Some(existing) = map.by_no.get(&no) {
            return Err(format!(
                "文件 {} 的工作表「{sheet_name}」第 {row_no} 行的工号「{no}」已经在「{existing}」名下；对照表里工号不能重复",
                path.display()
            ));
        }
        map.by_no.insert(no, name);
    }
    // 一个姓名对着两个工号时，历史工资表按姓名换不出工号，先在这里停下来
    let mut reversed: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (no, name) in &map.by_no {
        reversed.entry(name.as_str()).or_default().push(no);
    }
    for (name, nos) in &reversed {
        if nos.len() > 1 {
            return Err(format!(
                "文件 {} 的工作表「{sheet_name}」里「{name}」对应了几个工号（{}）；历史工资表里只有姓名，这样认不出人，请把对照表里同名的人区分开",
                path.display(),
                nos.join("、")
            ));
        }
    }
    map.by_name = reversed
        .into_iter()
        .map(|(name, nos)| (name.to_string(), nos[0].to_string()))
        .collect();
    Ok(map)
}
