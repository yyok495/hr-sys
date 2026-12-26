//! 批量导入（WP19）：扣缴端税额文件、扣除记录，和三个导入共用的"读第一张工作表"小件
//! （二期开发方案 3.6；存储与服务分册 4.9）。工资表模板的导入在 [`crate::pay::sheet_import`]，
//! 薪酬标准的导入在 [`crate::pay::standards_import`]，做法都一样：
//!
//! - `preview_*` 在锁外读文件，在只读连接里对着库把每一行分类，不写；
//! - `apply_*` 先只读地把分类再跑一遍（有错误的行什么都不做，备份也不做），过了才
//!   [`HrService::guarded_transaction`] 先自动备份（`before-import-` 开头）、再开事务，
//!   在事务里逐行"分类一行、写一行"——分类读的就是当前事务里的库，前面几行写下去之后的样子
//!   它自然看得见，写进去的就是预览里看到的；任何一行出问题整个事务撤销，什么都不写；
//! - 每一行的原始值照一期导入留进 `import_batch` / `import_row`，`sheet` 一栏写导入的种类；
//!   另记一条导入日志（摘要不写金额）。
//!
//! 文件格式（第一张工作表、表头在第 1 行、按表头文字找列、列的顺序不限；扣缴端真实格式等经办人
//! 给样例——总纲问题 24，到时改这里的解析）：
//!
//! - **扣缴端税额**：工号、姓名、本期税额（元）。一行是某人这一期的税额。预览分五类：
//!   可写入（`rows`）/ 工号重复（`duplicate_numbers`，取第一次出现的）/ 姓名和档案对不上
//!   （`name_mismatches`，以工号为准，只提醒）/ 工号不在名单里或本月不计发（`unmatched`，
//!   提醒并跳过，**不算错误**——扣缴端导出的文件里常有这个月没发工资的人，不是文件的错）/
//!   税额不是数字或为负（`bad_amounts`，**唯一的一类错误**，有它整批不写）。写入走的是
//!   `check_agent_figures` + `write_agent_figures`（WP16 的两步，`source = imported`），
//!   所以同样只接受这一期的最后一笔；不重算——录入扣缴端的数不改变任何金额。
//! - **扣除记录**：工号、姓名、扣除项目、每月金额（元）、起始（税款所属期）、结束（可空）、备注。
//!   一行是某人某一种扣除的一段。新增 / 修改（同人同项目同起始：覆盖金额、截止、说明）/
//!   跳过（和已有的一样）/ 问题（工号找不到、项目不在「扣除项目」字典里或已停用、金额不是数字
//!   或为负、起始晚于结束、和已有的段重叠）。写入走手工保存的同一主体
//!   `save_tax_deduction_in`（字典、金额、起止、不重叠在里面全查一遍；它自己还逐条记日志）。

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use calamine::{Data, Reader, open_workbook_auto};
use hr_domain::clock;
use hr_domain::dates::{ParsedDate, YearMonth, parse_date_text};
use hr_domain::model::codes;
use hr_domain::model::{DictItem, EmployeeId, ImportBatch, ImportRow};
use hr_domain::money::{self, parse_cents};
use hr_domain::pay_model::{
    PayMember, PayMonth, PayPeriod, TaxDeduction, TaxDeductionId, TaxPeriod,
};
use hr_storage::backup;
use hr_storage::repo;
use rusqlite::Connection;
use rust_decimal::prelude::ToPrimitive;
use rust_xlsxwriter::{Format, Workbook, XlsxError};

use crate::error::AppError;
use crate::pay::audit_in;
use crate::pay::periods::Actor;
use crate::pay::tax_check::{
    AgentTaxSource, check_agent_figures, later_month_in_tax_period, write_agent_figures,
};
use crate::pay::tax_data::save_tax_deduction_in;
use crate::pay::view::{
    AgentTaxImportPreview, AgentTaxRow, SimpleImportPreview, SimpleImportResult,
};
use crate::pay::{ensure_editable, label_of, period_by_month};
use crate::service::HrService;

// ---------- 三个导入共用的"读第一张工作表"小件 ----------

/// 第一张工作表读出来的样子：表头文字和全部数据行。
///
/// 各导入的列不一样，这里只负责把文件读成"表头 + 每行格子文字"；按表头找列、
/// 对着库分类是各导入自己的事（[`crate::pay::standards_import`] 有一份旧一点的同类代码，
/// 那个文件不归本包改）。
pub(crate) struct RawSheet {
    /// 工作表的名字（预览里显示）。
    pub sheet: String,
    /// 第 1 行的表头文字（已去两端空白）。
    pub headers: Vec<String>,
    /// 数据行（第 1 行表头之后、不是整行全空的行），按文件里的顺序。
    pub rows: Vec<RawRow>,
}

/// 一行数据：Excel 里的行号（从 1 起、连表头一起数，给使用者指位置），和与表头一一对齐的格子文字。
pub(crate) struct RawRow {
    pub row_no: u32,
    pub cells: Vec<String>,
}

impl RawRow {
    /// 第 `at` 列的格子文字；行比表头短时是空串。
    pub(crate) fn cell(&self, at: usize) -> &str {
        self.cells.get(at).map(String::as_str).unwrap_or("")
    }
}

/// 在表头里找一个列：文字完全相等（去两端空白后）。`accepted` 给几个都认的写法。
pub(crate) fn header_position(headers: &[String], accepted: &[&str]) -> Option<usize> {
    headers
        .iter()
        .position(|text| accepted.contains(&text.as_str()))
}

/// 读第一张工作表（存储与服务分册 4.9）：`.xls` 和 `.xlsx` 都能读，表头在第 1 行、没有标题行。
///
/// 工作表按 `sheet_names()` 登记的顺序取第一张——`.xls` 的内部表集合没有顺序，直接遍历会打乱
/// （AGENTS.md 第 10 节）。行尾的空格子去掉、比表头短的行补齐到同样宽；整行全空的行不是数据。
pub(crate) fn read_first_sheet(path: &Path) -> Result<RawSheet, AppError> {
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
    let Some(headers) = all.first().cloned() else {
        return Err(AppError::message(format!(
            "工作表「{sheet}」是空的：第一行要有表头"
        )));
    };
    let width = headers.len();
    let rows = all
        .into_iter()
        .enumerate()
        .skip(1) // 第 1 行是表头
        .filter_map(|(index, mut cells)| {
            let last = cells
                .iter()
                .rposition(|cell| !cell.is_empty())
                .map_or(0, |last| last + 1);
            cells.truncate(last);
            cells.resize(width, String::new());
            if cells.iter().any(|cell| !cell.is_empty()) {
                Some(RawRow {
                    row_no: u32::try_from(index + 1).unwrap_or(u32::MAX),
                    cells,
                })
            } else {
                None
            }
        })
        .collect();
    let headers = headers
        .into_iter()
        .map(|text| text.trim().to_string())
        .collect();
    Ok(RawSheet {
        sheet,
        headers,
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

/// 只到月的写法（`2027-03`、`2027.3`、`2027年3月`、`202703`）直接认；填了整个日期的按它的年月算。
fn parse_month(text: &str) -> Option<YearMonth> {
    match parse_date_text(text)? {
        ParsedDate::Month(month) => Some(month),
        ParsedDate::Day(day) => YearMonth::new(day.year(), day.month()),
    }
}

/// 文件内容的指纹，用来认出"同一个文件又导了一次"。标准库的哈希不保证跨程序版本一样
/// （同一期导入的 `file_hash`；那个函数不归本包改，这里照着写一份）。
fn file_hash(path: &Path) -> Result<String, AppError> {
    let bytes = std::fs::read(path)
        .map_err(|err| AppError::message(format!("读不了文件（{}）：{err}", path.display())))?;
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Ok(format!("{:016x}", hasher.finish()))
}

/// 日志、预览里显示的文件名（不带目录）。
pub(crate) fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 事务里逐行分类、逐行写入时，任何一层报的问题都带上是哪一行，使用者找得到地方。
pub(crate) fn row_problem(row: &RawRow, text: impl std::fmt::Display) -> AppError {
    AppError::message(format!("第 {} 行：{text}", row.row_no))
}

/// 金额从"分"变成元的数值，只在写进 Excel 单元格时用：换算用 Decimal 完成，
/// 不拿浮点算钱（同一期名册导出的 `yuan`；那个函数不归本包改，这里照着写一份）。
fn yuan(cents: i64) -> f64 {
    money::cents_to_yuan(cents).to_f64().unwrap_or(0.0)
}

fn xlsx_error(err: XlsxError) -> AppError {
    AppError::message(format!("写出 Excel 文件失败：{err}"))
}

// ---------- 扣缴端税额 ----------

/// 导入的种类，写进 `import_row.sheet` 一栏留痕。
const AGENT_SHEET_KIND: &str = "扣缴端税额";

/// 表头文字，按它们找列；[`write_agent_tax_workbook`] 也写这些字。列的顺序不限。
const AGENT_HEADERS: [&str; 3] = ["工号", "姓名", "本期税额"];

/// [`write_agent_tax_workbook`] 的一行（存储与服务分册 3.6：工号、姓名、本期税额）。
/// 金额用整数"分"，写文件时才换成元。给界面测试当夹具用，数据由调用方给（测试里全是编造的）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTaxImportRow {
    pub employee_no: String,
    pub name: String,
    pub agent_cents: i64,
}

/// 写一个扣缴端税额导入文件：不在 `impl HrService` 里，不碰库、不记日志，给界面测试当夹具用。
/// 第一张工作表、表头在第 1 行；税额写成两位小数的数值单元格。
/// 写出的文件 [`HrService::preview_agent_tax_import`] 要能读回——读不回来就是两边有一边写错了格式，
/// 由测试指出。
pub fn write_agent_tax_workbook(path: &Path, rows: &[AgentTaxImportRow]) -> Result<(), AppError> {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name(AGENT_SHEET_KIND).map_err(xlsx_error)?;
    let amount_format = Format::new().set_num_format("0.00");
    for (index, text) in AGENT_HEADERS.iter().enumerate() {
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
            .write_number_with_format(line, 2, yuan(row.agent_cents), &amount_format)
            .map_err(xlsx_error)?;
    }
    book.save(path).map_err(|err| {
        AppError::message(format!("写出 Excel 文件失败（{}）：{err}", path.display()))
    })?;
    Ok(())
}

/// 各列在表头里的位置；三个列都是文件格式的一部分，缺了任何一个都读不下去。
struct AgentColumns {
    no: usize,
    name: usize,
    amount: usize,
}

fn agent_columns(sheet: &RawSheet) -> Result<AgentColumns, AppError> {
    let no = header_position(&sheet.headers, &["工号"]);
    let name = header_position(&sheet.headers, &["姓名"]);
    // 金额一列同时认"税额""本期税额（元）"两个别的写法
    let amount = header_position(&sheet.headers, &["本期税额", "本期税额（元）", "税额"]);
    let missing: Vec<String> = [("工号", no), ("姓名", name), ("本期税额", amount)]
        .iter()
        .filter(|(_, at)| at.is_none())
        .map(|(text, _)| (*text).to_string())
        .collect();
    if !missing.is_empty() {
        return Err(AppError::message(format!(
            "工作表「{}」的第一行要有这些列：{}；缺了{}。列的顺序不限",
            sheet.sheet,
            AGENT_HEADERS.join("、"),
            missing.join("、")
        )));
    }
    let need = |at: Option<usize>| at.expect("要求的列；缺了在上面已经拦住");
    Ok(AgentColumns {
        no: need(no),
        name: need(name),
        amount: need(amount),
    })
}

/// 对着库把扣缴端税额文件的每一行分类，不写库（预览和写入共用同一段判断）。
///
/// 一行的检查顺序（存储与服务分册 4.9）：工号重复取第一次出现的，后面的行不再看金额、不再认人；
/// 税额要能认成不为负的数——这是唯一的一类错误；然后按工号认人，这个人得在这个月的名单里、
/// 本月计发，否则提醒并跳过（不算错误）；对上了的人姓名和档案不一样时以工号为准，只提醒。
fn classify_agent_tax(
    conn: &Connection,
    period: &PayPeriod,
    file_name: &str,
    sheet: &RawSheet,
) -> Result<AgentTaxImportPreview, AppError> {
    let columns = agent_columns(sheet)?;
    // 整月名单取一次，在内存里查；"移出名单"（active = 0）的行也算不在名单里
    let members: HashMap<EmployeeId, PayMember> = repo::pay::pay_members(conn, period.id)?
        .into_iter()
        .map(|member| (member.employee_id, member))
        .collect();

    let mut preview = AgentTaxImportPreview {
        file_name: file_name.to_string(),
        rows: Vec::new(),
        duplicate_numbers: Vec::new(),
        name_mismatches: Vec::new(),
        unmatched: Vec::new(),
        bad_amounts: Vec::new(),
        has_errors: false,
    };
    // 见过的工号：重复的行取第一次出现的，后面出现的只记下位置
    let mut seen: HashSet<String> = HashSet::new();
    for row in &sheet.rows {
        let no = row.cell(columns.no).trim();
        if !no.is_empty() && !seen.insert(no.to_string()) {
            preview.duplicate_numbers.push((row.row_no, no.to_string()));
            continue;
        }
        let amount_text = row.cell(columns.amount).trim();
        let cents = match parse_cents(amount_text) {
            // 空白的税额也当"不是能用的数"：这一行是给某个人的，数读不出来就该改文件
            Ok(Some(cents)) if cents >= 0 => cents,
            Ok(_) | Err(_) => {
                preview
                    .bad_amounts
                    .push((row.row_no, amount_text.to_string()));
                continue;
            }
        };
        // 工号要能在员工档案里找到；作废的档案查不到（employee_by_no 只查没作废的）
        let Some(employee) = repo::employee::employee_by_no(conn, no)? else {
            preview.unmatched.push((row.row_no, no.to_string()));
            continue;
        };
        let writable = members
            .get(&employee.id)
            .is_some_and(|member| member.active && member.included);
        if !writable {
            preview.unmatched.push((row.row_no, no.to_string()));
            continue;
        }
        // 姓名以工号为准：文件里的名字和档案对不上时记下来提醒，照样写
        let name_in_file = row.cell(columns.name).trim();
        if name_in_file != employee.input.name {
            preview.name_mismatches.push((
                row.row_no,
                name_in_file.to_string(),
                employee.input.name.clone(),
            ));
        }
        preview.rows.push(AgentTaxRow {
            row_no: row.row_no,
            employee: employee.id,
            employee_no: employee.input.employee_no.clone(),
            name: employee.input.name.clone(),
            agent_cents: cents,
        });
    }
    preview.has_errors = !preview.bad_amounts.is_empty();
    Ok(preview)
}

/// 还有"税额不是能用的数"的行就拒绝写入：一句话说清还有几行，详情看预览。
fn reject_bad_amounts(preview: &AgentTaxImportPreview) -> Result<(), AppError> {
    let rows = preview.bad_amounts.len();
    if rows == 0 {
        return Ok(());
    }
    Err(AppError::message(format!(
        "还有 {rows} 行的本期税额不是能用的数，解决之后才能导入"
    )))
}

/// 本月不是这一期的最后一笔时，预览和写入前的只读校验被拒的那句话。和 `crate::pay::tax_check`
/// 的 `figures_belong_to_the_later_month` 是同一句（那个函数不归本包改；事务里
/// `check_agent_figures` 还有同一道拦截，两边说同一句话）。
fn figures_belong_to_the_later_month(later: PayMonth) -> String {
    format!(
        "这个税款所属期的扣缴端税额要录在后一笔 {} 上，扣缴端给的是这一期合起来的数",
        later.display()
    )
}

/// 预览和写入前的只读校验共用的两道前置检查（都发生在备份之前，被拒就不做备份）：
/// ① 月份得是编辑中的（存储与服务分册 4.0 的表：`preview_agent_tax_import` 读到已封账就报错）；
/// ② 本月必须是税款所属期的最后一笔（分册 4.7 第 1 条——同一期两笔时扣缴端的数录在后一笔上，
/// 前一笔上连预览都不能给出"可写入"的名单）。拿这个月交税的那份名单去查这个人还在不在，都在后面。
fn agent_tax_precheck(conn: &Connection, month: PayMonth) -> Result<PayPeriod, AppError> {
    let period = period_by_month(conn, month)?;
    ensure_editable(conn, period.id)?;
    if let Some(later) = later_month_in_tax_period(conn, &period)? {
        return Err(AppError::message(figures_belong_to_the_later_month(later)));
    }
    Ok(period)
}

impl HrService {
    /// 预览扣缴端税额导入文件（存储与服务分册 4.9）：读文件在锁的外面做，分类对着库、不写。
    /// 只有"税额不是数字或为负"的行算错误（`has_errors`）；工号重复、姓名不一致、不在名单里
    /// 都是提醒，不拦导入。已封账、已作废的月份，和同一税款所属期里不是最后一笔的月份，
    /// 预览被拒（[`agent_tax_precheck`]）。
    pub fn preview_agent_tax_import(
        &self,
        month: PayMonth,
        path: &Path,
    ) -> Result<AgentTaxImportPreview, AppError> {
        let sheet = read_first_sheet(path)?;
        let file_name = file_name_of(path);
        self.read(|conn| {
            let period = agent_tax_precheck(conn, month)?;
            classify_agent_tax(conn, &period, &file_name, &sheet)
        })
    }

    /// 确认导入扣缴端税额：先自动备份再写入，有错误的行（税额不是数或为负）、不是编辑中的月份、
    /// 本月不是这一期的最后一笔，什么都不做（备份也不做——写入之前先只读地把这些校验一遍）。
    /// 只写预览里"可写入"的那些行，走 [`check_agent_figures`] + [`write_agent_figures`] 的同一主体
    /// （WP16），封账的拦截在事务里还有一道（契约定的"事务里第一件事"）；每一行的原始值留痕。
    /// 返回写入的人数。
    ///
    /// 日志照 `set_agent_tax` 那一行记（`tax_check` / `pay_period` / 月份）："录入 2027-01 的
    /// 扣缴端税额：a 人（从文件 ××.xlsx 导入；跳过 b 人：不在名单里或本月不计发）"；
    /// 一个能写的行都没有时不记日志（同 `set_agent_tax` 的主体），留痕照记。
    pub fn apply_agent_tax_import(&self, month: PayMonth, path: &Path) -> Result<usize, AppError> {
        let sheet = read_first_sheet(path)?;
        let file_name = file_name_of(path);
        let hash = file_hash(path)?;
        // 先只读地校验一遍：被拒就什么都不做，备份也不做（同一期导入的做法）
        self.read(|conn| {
            let period = agent_tax_precheck(conn, month)?;
            let preview = classify_agent_tax(conn, &period, &file_name, &sheet)?;
            reject_bad_amounts(&preview)
        })?;
        let (_backup, written) =
            self.guarded_transaction(backup::PREFIX_BEFORE_IMPORT, |tx, _ctx, _safety| {
                let period = period_by_month(tx, month)?;
                // 针对月份的写用例：事务里第一件事是封账的拦截
                ensure_editable(tx, period.id)?;
                // 事务里把分类再跑一遍：写进去的就是预览里看到的
                let preview = classify_agent_tax(tx, &period, &file_name, &sheet)?;
                reject_bad_amounts(&preview)?;

                // 每一行的原始值留痕（一期 import_row 的样子），sheet 一栏写导入的种类
                let at = clock::now_text();
                let mut batch = ImportBatch {
                    id: 0,
                    file_name: file_name.clone(),
                    file_hash: hash.clone(),
                    imported_at: at.clone(),
                    operator: self.operator.clone(),
                };
                repo::system::insert_import_batch(tx, &mut batch)?;
                for row in &sheet.rows {
                    let status = if preview.rows.iter().any(|item| item.row_no == row.row_no) {
                        "updated"
                    } else if preview
                        .unmatched
                        .iter()
                        .any(|(no, _)| *no == row.row_no)
                    {
                        "skipped"
                    } else if preview
                        .duplicate_numbers
                        .iter()
                        .any(|(no, _)| *no == row.row_no)
                    {
                        "duplicate"
                    } else if preview.bad_amounts.iter().any(|(no, _)| *no == row.row_no) {
                        "error"
                    } else {
                        continue;
                    };
                    repo::system::insert_import_row(
                        tx,
                        &ImportRow {
                            batch_id: batch.id,
                            row_no: row.row_no,
                            sheet: AGENT_SHEET_KIND.to_string(),
                            raw_json: serde_json::to_string(&row.cells)
                                .unwrap_or_else(|_| "[]".to_string()),
                            status: status.to_string(),
                            errors: String::new(),
                        },
                    )?;
                }

                // 写名单行：WP16 的两步（校验 + 写入）。校验会再查一遍"本月是这一期的最后一笔"、
                // 每个人还在名单里、税额不为负——预览之后名单要是变了，这里整批不写
                let figures: Vec<(EmployeeId, i64)> = preview
                    .rows
                    .iter()
                    .map(|row| (row.employee, row.agent_cents))
                    .collect();
                let checked = check_agent_figures(tx, &period, &figures)?;
                let written =
                    write_agent_figures(tx, &at, &self.operator, &checked, AgentTaxSource::Imported)?;
                if written > 0 {
                    audit_in(
                        tx,
                        &at,
                        &self.operator,
                        codes::audit::TAX_CHECK,
                        codes::entity::PAY_PERIOD,
                        &period.month.display(),
                        format!(
                            "录入 {} 的扣缴端税额：{} 人（从文件 {} 导入；跳过 {} 人：不在名单里或本月不计发）",
                            period.month.display(),
                            written,
                            file_name,
                            preview.unmatched.len()
                        ),
                    )?;
                }
                Ok(written)
            })?;
        Ok(written)
    }
}

// ---------- 扣除记录 ----------

/// 导入的种类，写进 `import_row.sheet` 一栏留痕。
const DEDUCTION_SHEET_KIND: &str = "扣除记录";

/// 表头文字，按它们找列；列的顺序不限。金额一列同时认"金额"两个字的老写法。
const DEDUCTION_HEADERS: [&str; 7] = [
    "工号",
    "姓名",
    "扣除项目",
    "每月金额（元）",
    "起始",
    "结束",
    "备注",
];

/// 各列在表头里的位置。姓名一栏只要求在表头里有（文件格式的一部分），分类用不到它——认人按工号；
/// 结束、备注两列可空：整列没有时按"一直有效"、空说明处理。
struct DeductionColumns {
    no: usize,
    kind: usize,
    amount: usize,
    start: usize,
    end: Option<usize>,
    note: Option<usize>,
}

fn deduction_columns(sheet: &RawSheet) -> Result<DeductionColumns, AppError> {
    let no = header_position(&sheet.headers, &["工号"]);
    let name = header_position(&sheet.headers, &["姓名"]);
    let kind = header_position(&sheet.headers, &["扣除项目", "项目"]);
    let amount = header_position(&sheet.headers, &["每月金额（元）", "每月金额", "金额"]);
    let start = header_position(&sheet.headers, &["起始", "起始月份"]);
    let end = header_position(&sheet.headers, &["结束", "结束月份", "截止"]);
    let note = header_position(&sheet.headers, &["备注"]);
    let missing: Vec<String> = [
        ("工号", no),
        ("姓名", name),
        ("扣除项目", kind),
        ("每月金额（元）", amount),
        ("起始", start),
    ]
    .iter()
    .filter(|(_, at)| at.is_none())
    .map(|(text, _)| (*text).to_string())
    .collect();
    if !missing.is_empty() {
        return Err(AppError::message(format!(
            "工作表「{}」的第一行要有这些列：{}；缺了{}。列的顺序不限",
            sheet.sheet,
            DEDUCTION_HEADERS.join("、"),
            missing.join("、")
        )));
    }
    let need = |at: Option<usize>| at.expect("要求的列；缺了在上面已经拦住");
    Ok(DeductionColumns {
        no: need(no),
        kind: need(kind),
        amount: need(amount),
        start: need(start),
        end,
        note,
    })
}

/// 「扣除项目」字典的取值，整批读一次：按名称找编码、查停用。
fn deduction_dict(conn: &Connection) -> Result<Vec<DictItem>, AppError> {
    Ok(repo::dict::dict_items(conn, codes::dict::DEDUCTION_KIND)?)
}

/// 一行分出来的处理办法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// 同人同项目同起始还没有没作废的一段：新增。
    Insert,
    /// 有：覆盖金额、截止、说明。
    Update,
    /// 和已有的一样。
    Skip,
}

/// 分类过的行：怎么处理、要写的那一份（跳过的行没有）。
struct CheckedDeduction {
    action: Action,
    record: Option<TaxDeduction>,
}

/// 全部行的分类结果：各占多少行、哪些行有问题。
#[derive(Default)]
struct DeductionChecked {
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
struct DeductionWorkingSet {
    live: HashMap<(EmployeeId, String), Vec<TaxDeduction>>,
    next_fake_id: i64,
}

impl DeductionWorkingSet {
    /// 某人某一种扣除现行的各段（没作废的）；第一次用到时从库里读。
    fn segments(
        &mut self,
        conn: &Connection,
        employee: EmployeeId,
        kind: &str,
    ) -> Result<&mut Vec<TaxDeduction>, AppError> {
        // 没读过才读库；读过的（可能被工作集模拟改过的）不覆盖
        if let std::collections::hash_map::Entry::Vacant(entry) =
            self.live.entry((employee, kind.to_string()))
        {
            let mut segments = repo::pay::tax_deductions(conn, Some(employee), false)?;
            segments.retain(|record| record.kind == kind);
            entry.insert(segments);
        }
        Ok(self
            .live
            .get_mut(&(employee, kind.to_string()))
            .expect("上一行刚把这个人的各段放了进去"))
    }
}

/// 对着库把扣除记录文件的每一行分类，不写库。同一文件里前面几行的效果在
/// [`DeductionWorkingSet`] 里模拟着往下传。
fn classify_deduction_all(
    conn: &Connection,
    dict: &[DictItem],
    sheet: &RawSheet,
    columns: &DeductionColumns,
) -> Result<DeductionChecked, AppError> {
    let mut working = DeductionWorkingSet::default();
    let mut checked = DeductionChecked::default();
    for row in &sheet.rows {
        match classify_deduction_row(conn, dict, row, columns, &mut working)? {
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
fn classify_deduction_row(
    conn: &Connection,
    dict: &[DictItem],
    row: &RawRow,
    columns: &DeductionColumns,
    working: &mut DeductionWorkingSet,
) -> Result<Result<CheckedDeduction, String>, AppError> {
    let cell = |at: usize| row.cells.get(at).map(String::as_str).unwrap_or("");

    let employee_no = cell(columns.no);
    if employee_no.is_empty() {
        return Ok(Err("工号没有填".to_string()));
    }

    // 扣除项目按名称在字典里找编码；停用了的取值下拉框里选不到，新的记录不该再用它
    let kind_name = cell(columns.kind);
    let Some(kind_item) = dict.iter().find(|item| item.name == kind_name) else {
        return Ok(Err(format!(
            "扣除项目「{kind_name}」不在「扣除项目」字典里，请先到数据字典里把这一项建好"
        )));
    };
    if !kind_item.enabled {
        return Ok(Err(format!("扣除项目「{kind_name}」已经停用，请重新选择")));
    }
    let kind = kind_item.code.as_str();

    let amount_text = cell(columns.amount);
    let amount_cents = match parse_cents(amount_text) {
        Ok(Some(cents)) => cents,
        Ok(None) => return Ok(Err("每月金额没有填".to_string())),
        // 金额的两种写法问题（不是数字、超出范围）用领域层的原话
        Err(error) => return Ok(Err(error.to_string())),
    };
    if amount_cents < 0 {
        return Ok(Err(format!(
            "每月金额不能是负数（{amount_text}），请填 0 或正数"
        )));
    }

    // 起止都是税款所属期（存储与服务分册 4.4），写法宽容一点：只到月的直接认，整个日期按它的年月算
    let start_text = cell(columns.start);
    let Some(start_month) = parse_month(start_text) else {
        return Ok(Err(format!(
            "起始「{start_text}」认不出，请写成 2027-03 这样的年月（税款所属期）"
        )));
    };
    let start_month = TaxPeriod(start_month);
    let end_month = match columns.end.map(&cell).unwrap_or("").trim() {
        "" => None,
        end_text => match parse_month(end_text) {
            Some(month) => Some(TaxPeriod(month)),
            None => {
                return Ok(Err(format!(
                    "结束「{end_text}」认不出，请写成 2027-03 这样的年月，或留空表示一直有效"
                )));
            }
        },
    };
    if end_month.is_some_and(|end_month| end_month < start_month) {
        return Ok(Err("结束月份不能早于起始月份".to_string()));
    }

    let note = columns
        .note
        .map_or(String::new(), |at| cell(at).trim().to_string());

    // 工号要能在员工档案里找到；作废的档案查不到（employee_by_no 只查没作废的）
    let Some(employee) = repo::employee::employee_by_no(conn, employee_no)? else {
        return Ok(Err(format!("工号「{employee_no}」在员工档案里找不到")));
    };

    // 同人同项目同起始有没有没作废的一段：没有是新增，有就看要改还是要跳过
    let stored = working
        .segments(conn, employee.id, kind)?
        .iter()
        .find(|record| record.start_month == start_month)
        .cloned();
    let (action, candidate) = match stored {
        Some(record) => {
            if record.amount_cents == amount_cents
                && record.end_month == end_month
                && record.note == note
            {
                return Ok(Ok(CheckedDeduction {
                    action: Action::Skip,
                    record: None,
                }));
            }
            // 修改：只覆盖金额、截止、说明；人员、项目、起始月照库里那份
            let mut candidate = record;
            candidate.amount_cents = amount_cents;
            candidate.end_month = end_month;
            candidate.note = note;
            (Action::Update, candidate)
        }
        None => (
            Action::Insert,
            TaxDeduction {
                id: TaxDeductionId(0),
                employee_id: employee.id,
                kind: kind.to_string(),
                amount_cents,
                start_month,
                end_month,
                note,
                voided: false,
            },
        ),
    };

    // 和这个人同一种扣除的其余各段不重叠（save_tax_deduction_in 第 5 步的模拟，不动库）：
    // 首尾相接不算重叠，一段从中间伸进另一段才算
    let others: Vec<TaxDeduction> = working
        .segments(conn, employee.id, kind)?
        .iter()
        .filter(|record| record.id != candidate.id)
        .cloned()
        .collect();
    if let Some(existing) = others.iter().find(|record| overlaps(record, &candidate)) {
        let label = label_of(&employee.input.employee_no, &employee.input.name);
        return Ok(Err(format!(
            "{label}的「{kind_name}」{}，{}；请把这次的起止月份改到空着的月份，或者先作废原来那一条",
            existing_range_text(existing),
            new_range_text(&candidate),
        )));
    }

    // 分类成立：工作集记下这一段（新增的段在库里还没有编号，先记个负数假编号），
    // 同一文件里同一人的下一行按它往下分。修改的那一段必须**原地替换**（按编号找到原来那份换成
    // 这一份）——只 push 不换的话，工作集里新旧两段并存：后面同人的行按起始月 find 会拿到旧段
    // （改没改、跳没跳分不对），重叠检查也会拿旧段（多半还一直有效）误报重叠
    let mut in_set = candidate.clone();
    if in_set.id.0 == 0 {
        working.next_fake_id -= 1;
        in_set.id = TaxDeductionId(working.next_fake_id);
    }
    let segments = working.segments(conn, employee.id, kind)?;
    if action == Action::Update {
        let slot = segments
            .iter_mut()
            .find(|record| record.id == in_set.id)
            .expect("修改的那一段刚从工作集里查出来，编号还在");
        *slot = in_set;
    } else {
        segments.push(in_set);
    }
    segments.sort_by_key(|record| (record.start_month, record.id));

    Ok(Ok(CheckedDeduction {
        action,
        record: Some(candidate),
    }))
}

/// 两条扣除记录的日期段是否重叠：一段的起始落在另一段的范围里，就是重叠。首尾相接不算；
/// 截止为空表示一直有效，和后面任何一段都重叠。只比日期段、不看作废标记——调用方只把
/// 没作废的各段交给它。和 `crate::pay::tax_data` 里同名函数同一套口径（那个模块不归本包改）。
fn overlaps(left: &TaxDeduction, right: &TaxDeduction) -> bool {
    range_contains(left, right.start_month) || range_contains(right, left.start_month)
}

/// 某个税款所属期是否落在这一条扣除记录的日期段里：起始不晚于这一期、截止（有的话）不早于这一期。
fn range_contains(record: &TaxDeduction, month: TaxPeriod) -> bool {
    record.start_month <= month && record.end_month.is_none_or(|end_month| month <= end_month)
}

/// 重叠的那句话里说已有的一条：`在 2026-03 到 2026-12 已经有一条`；只有一期时是
/// `在 2026-03 已经有一条`；一直有效时是 `自 2026-03 起一直有效，已经有一条`。
/// 和 `crate::pay::tax_data` 的 `existing_phrase` 同一写法（那个模块不归本包改）。
fn existing_range_text(record: &TaxDeduction) -> String {
    let start = record.start_month.display();
    match record.end_month {
        Some(end_month) if end_month == record.start_month => format!("在 {start} 已经有一条"),
        Some(end_month) => format!("在 {start} 到 {} 已经有一条", end_month.display()),
        None => format!("自 {start} 起一直有效，已经有一条"),
    }
}

/// 重叠的那句话里说这次的这一段：`和这次的 2026-06 到 2027-05 重叠`；只有一期时是
/// `和这次的 2026-06 重叠`；一直有效时是 `和这次的自 2026-06 起一直有效的重叠`。
/// 和 `crate::pay::tax_data` 的 `new_phrase` 同一写法（那个模块不归本包改）。
fn new_range_text(record: &TaxDeduction) -> String {
    let start = record.start_month.display();
    match record.end_month {
        Some(end_month) if end_month == record.start_month => format!("和这次的 {start} 重叠"),
        Some(end_month) => format!("和这次的 {start} 到 {} 重叠", end_month.display()),
        None => format!("和这次的自 {start} 起一直有效的重叠"),
    }
}

/// 还有问题的行就拒绝写入：一句话说清还有几行，详情看预览（同一期导入的话）。
fn reject_deduction_problems(checked: &DeductionChecked) -> Result<(), AppError> {
    let rows = checked.problems.len();
    if rows == 0 {
        return Ok(());
    }
    Err(AppError::message(format!(
        "还有 {rows} 行有问题没有解决，解决之后才能导入"
    )))
}

/// 一次扣除记录导入写进库里的情况。
#[derive(Debug, Clone, Copy, Default)]
struct DeductionOutcome {
    /// 这次导入的批次号。
    batch_id: i64,
    inserted: usize,
    updated: usize,
    skipped: usize,
}

impl HrService {
    /// 预览扣除记录导入文件（存储与服务分册 4.9）：读文件在锁的外面做，分类对着库、不写。
    /// 问题清单是 `(Excel 行号, 一句话)`；有问题的行存在时 `has_errors` 为真，确认导入会被拒。
    pub fn preview_deduction_import(&self, path: &Path) -> Result<SimpleImportPreview, AppError> {
        let sheet = read_first_sheet(path)?;
        let columns = deduction_columns(&sheet)?;
        self.read(|conn| {
            let dict = deduction_dict(conn)?;
            let checked = classify_deduction_all(conn, &dict, &sheet, &columns)?;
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

    /// 确认导入扣除记录：先自动备份再写入，任何一行出问题整批撤销（备份也不做——写入之前
    /// 先只读地校验一遍）。每一行走和手工保存相同的主体 [`save_tax_deduction_in`]（字典、
    /// 金额、起止、不重叠在里面全查一遍，它自己还逐条记日志），原始值留痕，最后记一条导入日志。
    pub fn apply_deduction_import(&self, path: &Path) -> Result<SimpleImportResult, AppError> {
        let sheet = read_first_sheet(path)?;
        let columns = deduction_columns(&sheet)?;
        let file_name = file_name_of(path);
        let hash = file_hash(path)?;
        // 先只读地校验一遍：有问题的行什么都不做，备份也不做（同一期导入的做法）
        self.read(|conn| {
            let dict = deduction_dict(conn)?;
            let checked = classify_deduction_all(conn, &dict, &sheet, &columns)?;
            reject_deduction_problems(&checked)
        })?;
        let (backup, outcome) =
            self.guarded_transaction(backup::PREFIX_BEFORE_IMPORT, |tx, ctx, safety| {
                let dict = deduction_dict(tx)?;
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
                let mut outcome = DeductionOutcome {
                    batch_id: batch.id,
                    ..DeductionOutcome::default()
                };
                for row in &sheet.rows {
                    // 事务里逐行"分类一行、写一行"：分类读的就是当前事务里的库，
                    // 前面几行写下去之后的样子它自然看得见——写进去的就是预览里看到的
                    let mut working = DeductionWorkingSet::default();
                    let checked = classify_deduction_row(tx, &dict, row, &columns, &mut working)
                        .map_err(|error| row_problem(row, error))
                        .and_then(|inner| inner.map_err(|problem| row_problem(row, problem)))?;
                    let status = match checked.action {
                        Action::Insert | Action::Update => {
                            let Some(mut record) = checked.record else {
                                return Err(AppError::message(
                                    "内部错误：要写入的一行没有内容，整个导入已撤销",
                                ));
                            };
                            // 和手工保存同一套规矩：字典、金额、起止、不重叠都在主体里
                            // （追溯提示、参考标准提醒导入不返回，界面在个税资料页上看）
                            save_tax_deduction_in(tx, ctx, &actor, &mut record)?;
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
                            sheet: DEDUCTION_SHEET_KIND.to_string(),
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
                    codes::entity::TAX_DEDUCTION,
                    &batch.id.to_string(),
                    format!(
                        "导入扣除记录：新增 {} 条、修改 {} 条、跳过 {} 条；文件 {}；导入前的数据备份在 {}",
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
