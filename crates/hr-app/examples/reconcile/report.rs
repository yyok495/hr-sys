//! 差异报告的写盘与屏幕汇总（WP40；交付分册 5.2.4 的格式）：每个月一个工作簿、四张工作表
//! （汇总、差异明细、逐人逐项、没对上的人），文件名带工资月份和运行时间，放在输出目录（仓库外）。
//! 报告里不写身份证号——对账临时库里的证件号本来就是占位文字，也进不了报告。
//!
//! 金额格的写法与导出同一套约定（`hr_app::pay::export`）：数值格、"分"换算成元的数值只在写进
//! Excel 的那一步出现浮点，不参与任何计算；空格子写成"—"文字，让"没数"和"0"分得开。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hr_app::pay::view::PayrollView;
use hr_domain::pay_model::PayMonth;
use rust_xlsxwriter::{Format, FormatAlign, FormatBorder, Workbook};

use super::engine::{COMPARE_COLUMNS, DiffRowData, MonthSummary, UnmatchedRow};
use super::history::HistoryRow;

/// 报告首页要用的事实（由引擎每月收集）。
#[derive(Debug, Clone)]
pub struct ReportFacts {
    pub month: PayMonth,
    pub tax_period: hr_domain::pay_model::TaxPeriod,
    /// "命令行给的" / "按发薪规则带出"。
    pub tax_source: &'static str,
    /// 认人方式：真 = 按姓名（没给 ②），假 = 按对照表的工号。
    pub by_name_recognized: bool,
    /// 历史表里的行数。
    pub row_count: usize,
    /// 参与比较的人数（两边对上的）。
    pub person_count: usize,
    /// 比较了多少格。
    pub compared_cells: usize,
    /// 这次给了哪些输入。
    pub given_inputs: Vec<String>,
    /// 缺了哪些输入（含③本版不支持的那句）。
    pub missing_inputs: Vec<String>,
    /// 这次对账用的参数和版本。
    pub rules_note: String,
}

/// 报告各工作表的名字。
const SHEET_SUMMARY: &str = "汇总";
/// 差异明细表的名字。
const SHEET_DIFFS: &str = "差异明细";
/// 逐人逐项表的名字。
const SHEET_ROWS: &str = "逐人逐项";
/// 没对上的人表的名字。
const SHEET_UNMATCHED: &str = "没对上的人";

/// 空格子写成的文字（让"没数"和 0 分得开）。
const EMPTY_CELL: &str = "—";

/// 写一个月的报告，返回文件的路径。
#[allow(clippy::too_many_arguments)]
pub fn write_report(
    output_dir: &Path,
    view: &PayrollView,
    rows: &[HistoryRow],
    name_to_no: &BTreeMap<String, String>,
    diffs: &[DiffRowData],
    unmatched: &[UnmatchedRow],
    facts: &ReportFacts,
) -> Result<PathBuf, String> {
    let stamp = hr_domain::clock::now_text().replace(['-', ' ', ':'], "");
    let file_name = format!("对账报告-{}-{}.xlsx", stamp_of_month(facts.month), stamp);
    let path = output_dir.join(file_name);

    let mut book = Workbook::new();
    write_summary_sheet(book.add_worksheet(), diffs, unmatched, facts);
    write_diff_sheet(book.add_worksheet(), diffs);
    write_row_sheet(book.add_worksheet(), view, rows, name_to_no);
    write_unmatched_sheet(book.add_worksheet(), unmatched);
    book.save(&path)
        .map_err(|error| format!("保存对账报告失败（{}）：{error}", path.display()))?;
    Ok(path)
}

/// 工资月份压成 `YYYYMM`（文件名里不用写横杠）。
fn stamp_of_month(month: PayMonth) -> String {
    format!("{}{:02}", month.0.year, month.0.month)
}

/// 表头格式：加粗、灰底、居中、细边框。
fn head_format() -> Format {
    Format::new()
        .set_bold()
        .set_align(FormatAlign::Center)
        .set_border(FormatBorder::Thin)
}

/// 文字格式：细边框。
fn text_format() -> Format {
    Format::new().set_border(FormatBorder::Thin)
}

/// 金额格式：两位小数、千分位、细边框（数值格；写进去的数值是"元"，由"分"换来的显示值）。
fn money_format() -> Format {
    Format::new()
        .set_border(FormatBorder::Thin)
        .set_num_format("#,##0.00")
}

/// 汇总（首页）：两列的键值清单，按交付分册 5.2.4 列的内容逐行写。
fn write_summary_sheet(
    sheet: &mut rust_xlsxwriter::Worksheet,
    diffs: &[DiffRowData],
    unmatched: &[UnmatchedRow],
    facts: &ReportFacts,
) {
    let head = head_format();
    let text = text_format();
    let _ = sheet.set_name(SHEET_SUMMARY);
    let _ = sheet.set_column_width(0, 26.0);
    let _ = sheet.set_column_width(1, 90.0);
    let _ = sheet.write_string_with_format(0, 0, "项目", &head);
    let _ = sheet.write_string_with_format(0, 1, "内容", &head);

    let diff_count = diffs.len();
    let diff_count_excl_tax = diffs.iter().filter(|diff| diff.column != 'R').count();
    let mut by_reason: BTreeMap<String, usize> = BTreeMap::new();
    for diff in diffs {
        *by_reason.entry(diff.reason.clone()).or_insert(0) += 1;
    }
    let mut by_column: BTreeMap<char, usize> = BTreeMap::new();
    for diff in diffs {
        *by_column.entry(diff.column).or_insert(0) += 1;
    }
    let reason_text = if by_reason.is_empty() {
        "（没有差异）".to_string()
    } else {
        by_reason
            .iter()
            .map(|(reason, count)| format!("{reason}：{count} 处"))
            .collect::<Vec<_>>()
            .join("；")
    };
    let column_text = if by_column.is_empty() {
        "（没有差异）".to_string()
    } else {
        by_column
            .iter()
            .map(|(letter, count)| format!("{letter} 列：{count} 处"))
            .collect::<Vec<_>>()
            .join("；")
    };

    let mut lines: Vec<(String, String)> = vec![
        ("工资月份".to_string(), facts.month.display()),
        (
            "税款所属期".to_string(),
            format!("{}（{}）", facts.tax_period.display(), facts.tax_source),
        ),
        (
            "认人方式".to_string(),
            if facts.by_name_recognized {
                "按姓名（没有给姓名–工号对照表，临时库里按行序编了工号）".to_string()
            } else {
                "按对照表的工号".to_string()
            },
        ),
        (
            "给了的输入".to_string(),
            if facts.given_inputs.is_empty() {
                "（一个可选输入都没给）".to_string()
            } else {
                facts.given_inputs.join("、")
            },
        ),
        (
            "缺了的输入".to_string(),
            if facts.missing_inputs.is_empty() {
                "（三个可选输入都齐了）".to_string()
            } else {
                facts.missing_inputs.join("；")
            },
        ),
        ("历史表人数".to_string(), facts.row_count.to_string()),
        (
            "参与比较的人数".to_string(),
            format!(
                "{} 人（历史表和系统名单对上的；没对上的 {} 人列在「{SHEET_UNMATCHED}」表）",
                facts.person_count,
                unmatched.len()
            ),
        ),
        (
            "比较格数".to_string(),
            format!(
                "{} 格（每人 {} 列）",
                facts.compared_cells,
                COMPARE_COLUMNS.len()
            ),
        ),
        (
            "差异处数".to_string(),
            format!(
                "含 R 列 {} 处；除 R 列 {} 处",
                diff_count, diff_count_excl_tax
            ),
        ),
        (
            "判定".to_string(),
            format!(
                "含 R 列：{}；除 R 列：{}（差 0.01 元也算差异；拿不到①时 R 列只能报「个税断链」，判定看除 R 列的口径）",
                if diff_count == 0 {
                    "一致"
                } else {
                    "不一致"
                },
                if diff_count_excl_tax == 0 {
                    "一致"
                } else {
                    "不一致"
                },
            ),
        ),
        ("差异的原因分类".to_string(), reason_text),
        ("差异按列分布".to_string(), column_text),
        (
            "这次对账用的参数和版本".to_string(),
            facts.rules_note.clone(),
        ),
    ];
    for (index, (label, content)) in lines.drain(..).enumerate() {
        let row = (index + 1) as u32;
        let _ = sheet.write_string_with_format(row, 0, &label, &text);
        let _ = sheet.write_string_with_format(row, 1, &content, &text);
    }
}

/// 差异明细：序号、工号、姓名、列字母、列名、历史值、系统值、差额（系统 − 历史）、原因分类、说明（留给人工填）。
fn write_diff_sheet(sheet: &mut rust_xlsxwriter::Worksheet, diffs: &[DiffRowData]) {
    let head = head_format();
    let text = text_format();
    let money = money_format();
    let _ = sheet.set_name(SHEET_DIFFS);
    let headers = [
        "序号",
        "工号",
        "姓名",
        "列",
        "列名",
        "历史值",
        "系统值",
        "差额（系统−历史）",
        "原因分类",
        "说明（人工填）",
    ];
    for (index, header) in headers.iter().enumerate() {
        let _ = sheet.write_string_with_format(0, index as u16, *header, &head);
        let _ = sheet.set_column_width(index as u16, column_width_of(header));
    }
    for (index, diff) in diffs.iter().enumerate() {
        let row = (index + 1) as u32;
        let _ = sheet.write_number_with_format(row, 0, (index + 1) as f64, &text);
        let _ = sheet.write_string_with_format(row, 1, &diff.employee_no, &text);
        let _ = sheet.write_string_with_format(row, 2, &diff.name, &text);
        let _ = sheet.write_string_with_format(row, 3, diff.column.to_string(), &text);
        let _ = sheet.write_string_with_format(row, 4, &diff.column_label, &text);
        write_money_cell(sheet, row, 5, diff.history_cents, &money, &text);
        write_money_cell(sheet, row, 6, diff.system_cents, &money, &text);
        write_money_cell(sheet, row, 7, Some(diff.diff_cents), &money, &text);
        let _ = sheet.write_string_with_format(row, 8, &diff.reason, &text);
        let _ = sheet.write_blank(row, 9, &text);
    }
}

/// 表头的估宽（中文表头按两个字一档放一列宽）。
fn column_width_of(header: &str) -> f64 {
    let chars = header.chars().count() as f64;
    (chars * 2.5 + 6.0).max(8.0)
}

/// 金额格：有值写数值（分换元），空写"—"。
fn write_money_cell(
    sheet: &mut rust_xlsxwriter::Worksheet,
    row: u32,
    column: u16,
    cents: Option<i64>,
    money: &Format,
    text: &Format,
) {
    match cents {
        Some(cents) => {
            // 全流程唯一出现浮点的地方：整数"分"换成元的数值写进格子，不参与任何计算
            let yuan = cents as f64 / 100.0;
            let _ = sheet.write_number_with_format(row, column, yuan, money);
        }
        None => {
            let _ = sheet.write_string_with_format(row, column, EMPTY_CELL, text);
        }
    }
}

/// 逐人逐项：每人一行，F～V 每列"历史值、系统值"两格——全量，给使用者自己判。
fn write_row_sheet(
    sheet: &mut rust_xlsxwriter::Worksheet,
    view: &PayrollView,
    rows: &[HistoryRow],
    name_to_no: &BTreeMap<String, String>,
) {
    let head = head_format();
    let text = text_format();
    let money = money_format();
    let _ = sheet.set_name(SHEET_ROWS);
    let _ = sheet.write_string_with_format(0, 0, "工号", &head);
    let _ = sheet.write_string_with_format(0, 1, "姓名", &head);
    let _ = sheet.set_column_width(0, 10.0);
    let _ = sheet.set_column_width(1, 10.0);
    // 每列两格：表头 "F 固定工资（历史）"、"F 固定工资（系统）"
    let mut column_index = 2u16;
    for column in COMPARE_COLUMNS {
        let label = &column.label;
        for suffix in ["历史", "系统"] {
            let header = format!("{} {}（{suffix}）", column.letter, label);
            let _ = sheet.write_string_with_format(0, column_index, &header, &head);
            let _ = sheet.set_column_width(column_index, 13.0);
            column_index += 1;
        }
    }

    let mut row_index = 1u32;
    for row in rows {
        let Some(employee_no) = name_to_no.get(&row.name) else {
            // 没登记上的人没有系统行可配，"没对上的人"表里有它的原因
            continue;
        };
        let Some(line) = view
            .lines
            .iter()
            .find(|line| &line.employee_no == employee_no)
        else {
            continue;
        };
        let _ = sheet.write_string_with_format(row_index, 0, employee_no, &text);
        let _ = sheet.write_string_with_format(row_index, 1, &row.name, &text);
        let mut cell_index = 2u16;
        for column in COMPARE_COLUMNS {
            let history_cents = row.compare.get(&column.letter).copied().flatten();
            let system_cents = system_cents_of(line, column.item_codes);
            write_money_cell(sheet, row_index, cell_index, history_cents, &money, &text);
            cell_index += 1;
            write_money_cell(sheet, row_index, cell_index, system_cents, &money, &text);
            cell_index += 1;
        }
        row_index += 1;
    }
}

/// 系统一行在某一列的数（这一列的几个项目相加；和引擎的取法一致）。
fn system_cents_of(line: &hr_app::pay::view::PayLineView, item_codes: &[&str]) -> Option<i64> {
    let mut total: Option<i64> = None;
    for code in item_codes {
        if let Some(Some(cents)) = line.amounts.get(*code) {
            total = Some(total.map_or(*cents, |sum| sum + *cents));
        }
    }
    total
}

/// 没对上的人：工号、姓名、原因。
fn write_unmatched_sheet(sheet: &mut rust_xlsxwriter::Worksheet, unmatched: &[UnmatchedRow]) {
    let head = head_format();
    let text = text_format();
    let _ = sheet.set_name(SHEET_UNMATCHED);
    for (index, header) in ["工号", "姓名", "原因"].iter().enumerate() {
        let _ = sheet.write_string_with_format(0, index as u16, *header, &head);
        let _ = sheet.set_column_width(index as u16, column_width_of(header));
    }
    for (index, row) in unmatched.iter().enumerate() {
        let row_no = (index + 1) as u32;
        let no_text = if row.employee_no.is_empty() {
            EMPTY_CELL
        } else {
            row.employee_no.as_str()
        };
        let _ = sheet.write_string_with_format(row_no, 0, no_text, &text);
        let _ = sheet.write_string_with_format(row_no, 1, &row.name, &text);
        let _ = sheet.write_string_with_format(row_no, 2, &row.reason, &text);
    }
}

/// 运行完在屏幕上打印各月汇总（交付分册 5.2.2 第 6 条：月份、税款所属期和它的来源、人数、
/// 比较了多少格、差了几处、两种口径的判定），连同各月报告的路径。
pub fn print_overview(
    summaries: &[MonthSummary],
    given_inputs: &[String],
    missing_inputs: &[String],
) {
    println!("==== 历史对账完成 ====");
    if !given_inputs.is_empty() {
        println!("给了的输入：{}", given_inputs.join("、"));
    }
    if !missing_inputs.is_empty() {
        println!("缺了的输入：");
        for line in missing_inputs {
            println!("  - {line}");
        }
    }
    for summary in summaries {
        let unmatched_note = if summary.unmatched.is_empty() {
            String::new()
        } else {
            format!("；没对上 {} 人（见报告）", summary.unmatched.len())
        };
        println!(
            "{}：税款所属期 {}（{}）；参与比较 {} 人、{} 格；差异 {} 处（除 R 列 {} 处）{}；判定：含 R 列 {}、除 R 列 {}",
            summary.month.display(),
            summary.tax_period.display(),
            summary.tax_source.text(),
            summary.person_count,
            summary.compared_cells,
            summary.diff_count,
            summary.diff_count_excl_tax,
            unmatched_note,
            if summary.passed_with_tax() {
                "一致"
            } else {
                "不一致"
            },
            if summary.passed_without_tax() {
                "一致"
            } else {
                "不一致"
            },
        );
        let by_reason = summary.counts_by_reason();
        if !by_reason.is_empty() {
            let text = by_reason
                .iter()
                .map(|(reason, count)| format!("{reason} {count} 处"))
                .collect::<Vec<_>>()
                .join("；");
            println!("  原因分类：{text}");
        }
        let by_column = summary.counts_by_column();
        if !by_column.is_empty() {
            let text = by_column
                .iter()
                .map(|(letter, count)| format!("{letter} 列 {count} 处"))
                .collect::<Vec<_>>()
                .join("；");
            println!("  按列：{text}");
        }
        println!("  报告：{}", summary.report_path.display());
    }
}
