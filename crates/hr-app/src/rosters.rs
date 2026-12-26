//! 花名册：在职、离职、内退、未正式入职四张表的取数和 Excel 导出。
//!
//! 每一行由领域层的 [`roster::build_row`] 按截止日算出来（工龄、年龄、合同情况、名册口径都
//! 不在这里写）；这里只负责取齐材料、排序、生成标题和文件名、写 Excel。金额在库里是"分"，
//! 只在写进 Excel 的那一步才换算成元并转成数值。

use std::path::{Path, PathBuf};

use hr_domain::civil::Date;
use hr_domain::dates;
use hr_domain::model::codes;
use hr_domain::model::{Employee, EmployeeId, RosterKind};
use hr_domain::money;
use hr_domain::roster::{self, RosterCell, RosterColumn, RosterOptions, RosterPerson};
use hr_storage::repo;
use rust_decimal::prelude::ToPrimitive;
use rust_xlsxwriter::{Format, FormatAlign, FormatBorder, Workbook, XlsxError};

use crate::error::AppError;
use crate::service::{Context, HrService, Records};

const ENTITY_ROSTER: &str = "roster";

/// 一张名册算好之后的样子。
#[derive(Debug, Clone)]
pub struct Roster {
    pub kind: RosterKind,
    pub cutoff: Date,
    /// 标题行，按系统参数里的模板生成。
    pub title: String,
    /// 导出的文件名，不含扩展名。
    pub file_name: String,
    pub columns: Vec<RosterColumn>,
    /// 每个人一行，和 [`Roster::people`] 一一对应。
    pub rows: Vec<Vec<RosterCell>>,
    pub people: Vec<EmployeeId>,
}

/// 标题模板的键：`report.title.<名册编码>`。
fn title_key(kind: RosterKind) -> String {
    format!("report.title.{}", kind.code())
}

/// 离职花名册的统计期间从截止日所在年的 1 月 1 日起算。
fn year_start(cutoff: Date) -> Date {
    Date::new(cutoff.year(), 1, 1).unwrap_or(cutoff)
}

/// 标题里的占位符换成实际内容。
fn render_title(template: &str, kind: RosterKind, ctx: &Context, cutoff: Date) -> String {
    let (company, date) = (ctx.company.as_str(), roster::date_value(cutoff));
    let period = roster::period_value(year_start(cutoff), cutoff);
    match kind {
        RosterKind::Left => roster::render_template(
            template,
            &[("company", company), ("date", &date), ("period", &period)],
        ),
        _ => roster::render_template(template, &[("company", company), ("date", &date)]),
    }
}

/// 文件名里不能出现的字符换成下划线（Windows 的规定）。
fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| match ch {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            other if other.is_control() => '_',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "名册".to_string()
    } else {
        trimmed.to_string()
    }
}

fn xlsx_error(err: XlsxError) -> AppError {
    AppError::message(format!("写出 Excel 文件失败：{err}"))
}

/// Excel 的工作表名最长 31 个字符，也不能带几个特殊字符；这里用名册自己的名称。
fn sheet_name(kind: RosterKind) -> String {
    safe_file_name(kind.name()).chars().take(31).collect()
}

/// 一列的宽度（Excel 的字符宽度）：按表头估算，长文字的列放宽一些。
pub(crate) fn column_width(column: &RosterColumn) -> f64 {
    let base: f64 = column
        .header
        .chars()
        .map(|ch| if ch.is_ascii() { 1.1 } else { 2.1 })
        .sum::<f64>()
        + 2.0;
    let cap = match column.key {
        "remark" | "address" | "contact" | "severance_note" => 36.0,
        "full_time_school" | "in_service_school" => 30.0,
        "reason" | "assessments" => 24.0,
        _ => 20.0,
    };
    base.clamp(7.0, cap)
}

/// 金额从"分"变成元的数值。只在写进 Excel 时用；除法用 Decimal 完成，不拿浮点算钱。
pub(crate) fn yuan(cents: i64) -> f64 {
    money::cents_to_yuan(cents).to_f64().unwrap_or(0.0)
}

impl HrService {
    /// 算一张名册：在册的人按截止日各算出一行。
    ///
    /// 谁进哪张名册由「在岗状态」字典上的属性决定；排序按部门的顺序，再按工号。
    /// `reveal_sensitive` 为真时身份证号、地址、联系方式、补偿金额写完整值（导出完整值要单独确认并记日志）。
    pub fn roster(
        &self,
        kind: RosterKind,
        cutoff: Date,
        reveal_sensitive: bool,
    ) -> Result<Roster, AppError> {
        self.read(|storage| {
            let ctx = Context::load(storage)?;
            let rules = ctx.roster_rules();
            let options = RosterOptions {
                cutoff,
                tenure_cutoff: ctx.tenure_cutoff,
                mask: ctx.mask,
                reveal_sensitive,
                retirement_rules: &ctx.retirement_rules,
                policy_start: ctx.policy_start,
                retirement_age_original: ctx.retirement_age_original,
            };
            let mut picked: Vec<(u32, String, Employee, Records)> = Vec::new();
            for employee in
                repo::employee::employees(storage, &repo::employee::EmployeeQuery::default())?
            {
                if rules.roster_of(&employee.input.employment_status) != Some(kind) {
                    continue;
                }
                let records = Records::load(
                    storage,
                    employee.id,
                    hr_domain::status_flow::is_departure(&employee.input.employment_status),
                )?;
                let order = ctx.names.department_order(employee.input.department_id);
                let number = employee.input.employee_no.clone();
                picked.push((order, number, employee, records));
            }
            picked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            // WP33：内退名册的两个金额不再读内退信息表——税前取现行薪酬标准的每月金额，
            // 税后取最近一期已封账工资表的实发，都算到截止日所在的月；其余名册不用
            let month = hr_domain::pay_model::PayMonth::of(cutoff);
            let early_amounts = if kind == RosterKind::EarlyRetired {
                picked
                    .iter()
                    .map(|(_, _, employee, _)| {
                        Ok((
                            crate::pay::standards::standard_amount_on(storage, employee.id, month)?,
                            crate::pay::closing::latest_closed_net_in(storage, employee.id, month)?,
                        ))
                    })
                    .collect::<Result<Vec<(Option<i64>, Option<i64>)>, AppError>>()?
            } else {
                vec![(None, None); picked.len()]
            };
            let (rows, people): (Vec<_>, Vec<_>) = picked
                .iter()
                .enumerate()
                .map(|(index, (_, _, employee, records))| {
                    let grade = employee
                        .input
                        .job_grade_id
                        .and_then(|id| ctx.names.grade(id));
                    let track = grade.and_then(|grade| {
                        grade
                            .track
                            .as_deref()
                            .filter(|track| !track.is_empty())
                            .map(|track| ctx.names.dict(codes::dict::JOB_TRACK, track))
                    });
                    let (early_amount, early_net) = early_amounts[index];
                    let person = RosterPerson {
                        employee,
                        unit_name: &ctx.names.unit_name(employee.input.unit_id),
                        department_name: &ctx.names.department_name(employee.input.department_id),
                        position_name: &ctx.names.position_name(employee.input.position_id),
                        job_grade: grade,
                        track_name: track.as_deref(),
                        contracts: &records.contracts,
                        education: &records.education,
                        qualifications: &records.qualifications,
                        departure: records.departure.as_ref(),
                        early_retirement: records.early_retirement.as_ref(),
                        early_retirement_amount_cents: early_amount,
                        early_retirement_net_cents: early_net,
                        assessments: &records.assessments,
                    };
                    let row = roster::build_row(kind, &person, &ctx, &options, index as u32 + 1);
                    (row, employee.id)
                })
                .collect();
            let columns = roster::columns(kind, &ctx.group_entry_label);
            let title = render_title(&ctx.value(&title_key(kind)), kind, &ctx, cutoff);
            let file_rule = ctx.value("report.file_name_rule");
            let file_name = roster::file_name(kind, &ctx.company_short, &file_rule, ctx.today);
            Ok(Roster {
                kind,
                cutoff,
                title,
                file_name: safe_file_name(&file_name),
                columns,
                rows,
                people,
            })
        })
    }

    /// 把一张名册写成 Excel 并记操作日志。返回算好的名册（界面接着显示导出了多少人）。
    ///
    /// `columns` 是要导出的列在 [`Roster::columns`] 里的下标，按导出顺序给；空表示全部列
    /// （界面上的"我的视图"决定给哪些）。`merge_departments` 为真时相邻的同部门单元格合并成一格。
    pub fn export_roster(
        &self,
        kind: RosterKind,
        cutoff: Date,
        path: impl AsRef<Path>,
        reveal_sensitive: bool,
        merge_departments: bool,
        columns: &[usize],
    ) -> Result<Roster, AppError> {
        let roster = self.roster(kind, cutoff, reveal_sensitive)?;
        let path = with_extension(path.as_ref());
        write_workbook(&roster, &path, merge_departments, columns)?;
        self.transaction(|tx| {
            self.audit(
                tx,
                codes::audit::EXPORT,
                ENTITY_ROSTER,
                kind.code(),
                format!(
                    "导出{}（截止 {}），共 {} 人{}",
                    kind.name(),
                    dates::format_day(cutoff),
                    roster.rows.len(),
                    if reveal_sensitive {
                        "，含敏感信息的完整值"
                    } else {
                        ""
                    }
                ),
                "",
            )
        })?;
        Ok(roster)
    }

    /// 某张名册的标题模板（系统参数，没设置时用默认值）。
    pub fn roster_title_template(&self, kind: RosterKind) -> Result<String, AppError> {
        self.read(|storage| {
            let ctx = Context::load(storage)?;
            Ok(ctx.value(&title_key(kind)))
        })
    }
}

/// 没写扩展名时补上 `.xlsx`。
pub(crate) fn with_extension(path: &Path) -> PathBuf {
    let has_xlsx = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"));
    if has_xlsx {
        path.to_path_buf()
    } else {
        path.with_extension("xlsx")
    }
}

/// 一份格式。表头和数据都带细边框，和现有表格一致。
pub(crate) struct Styles {
    pub(crate) title: Format,
    pub(crate) head: Format,
    pub(crate) text: Format,
    pub(crate) number: Format,
    pub(crate) money: Format,
}

impl Styles {
    pub(crate) fn new() -> Self {
        let boxed = Format::new().set_border(FormatBorder::Thin);
        Self {
            title: Format::new()
                .set_bold()
                .set_font_size(16)
                .set_align(FormatAlign::Center),
            head: boxed
                .clone()
                .set_bold()
                .set_align(FormatAlign::Center)
                .set_text_wrap(),
            text: boxed.clone().set_align(FormatAlign::Center).set_text_wrap(),
            number: boxed.clone().set_align(FormatAlign::Center),
            money: boxed.set_num_format("#,##0.00"),
        }
    }
}

/// 把名册写成一个工作表：标题行、一层或两层表头、数据行；表头冻结。
///
/// `columns` 是要写的列的下标（按写出顺序），空表示全部。`merge_departments` 为真时，
/// "部门"那一列相邻的同名单元格合并成一格（和现有表格一样，代价是不能筛选）。
pub(crate) fn write_workbook(
    roster: &Roster,
    path: &Path,
    merge_departments: bool,
    columns: &[usize],
) -> Result<(), AppError> {
    let selected: Vec<usize> = if columns.is_empty() {
        (0..roster.columns.len()).collect()
    } else {
        columns
            .iter()
            .copied()
            .filter(|index| *index < roster.columns.len())
            .collect()
    };
    if selected.is_empty() {
        return Err(AppError::message("这张名册没有可以导出的列"));
    }
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet
        .set_name(sheet_name(roster.kind))
        .map_err(xlsx_error)?;
    let styles = Styles::new();
    let last_col = (selected.len() - 1) as u16;

    sheet
        .merge_range(0, 0, 0, last_col, &roster.title, &styles.title)
        .map_err(xlsx_error)?;
    sheet.set_row_height(0, 30).map_err(xlsx_error)?;

    let layered = roster.columns.iter().any(|column| column.group.is_some());
    let (head_row, first_data_row) = if layered { (1, 3) } else { (1, 2) };
    for (out, index) in selected.iter().enumerate() {
        let column = &roster.columns[*index];
        let out = out as u16;
        sheet
            .set_column_width(out, column_width(column))
            .map_err(xlsx_error)?;
        match column.group {
            // 分组行的那一格由后面统一合并；这里只写第二层
            Some(_) => sheet
                .write_string_with_format(head_row + 1, out, &column.header, &styles.head)
                .map_err(xlsx_error)?,
            None if layered => sheet
                .merge_range(
                    head_row,
                    out,
                    head_row + 1,
                    out,
                    &column.header,
                    &styles.head,
                )
                .map_err(xlsx_error)?,
            None => sheet
                .write_string_with_format(head_row, out, &column.header, &styles.head)
                .map_err(xlsx_error)?,
        };
    }
    if layered {
        // 相邻且同组的列在分组行合成一格
        let mut start = 0usize;
        while start < selected.len() {
            let group = roster.columns[selected[start]].group;
            let Some(group) = group else {
                start += 1;
                continue;
            };
            let mut end = start;
            while end + 1 < selected.len() && roster.columns[selected[end + 1]].group == Some(group)
            {
                end += 1;
            }
            sheet
                .merge_range(
                    head_row,
                    start as u16,
                    head_row,
                    end as u16,
                    group,
                    &styles.head,
                )
                .map_err(xlsx_error)?;
            start = end + 1;
        }
    }

    for (row_ix, row) in roster.rows.iter().enumerate() {
        let out_row = (first_data_row + row_ix) as u32;
        sheet.set_row_height(out_row, 22).map_err(xlsx_error)?;
        for (out, index) in selected.iter().enumerate() {
            let out = out as u16;
            match row.get(*index) {
                Some(RosterCell::Text(text)) => sheet
                    .write_string_with_format(out_row, out, text, &styles.text)
                    .map_err(xlsx_error)?,
                Some(RosterCell::Integer(number)) => sheet
                    .write_number_with_format(out_row, out, *number as f64, &styles.number)
                    .map_err(xlsx_error)?,
                Some(RosterCell::Cents(cents)) => sheet
                    .write_number_with_format(out_row, out, yuan(*cents), &styles.money)
                    .map_err(xlsx_error)?,
                None => sheet
                    .write_blank(out_row, out, &styles.text)
                    .map_err(xlsx_error)?,
            };
        }
    }
    if let Some(department) = selected
        .iter()
        .position(|index| roster.columns[*index].key == "department")
        && merge_departments
    {
        merge_column(sheet, roster, department, first_data_row, &styles.text)?;
    }
    sheet
        .set_freeze_panes(u32::try_from(first_data_row).unwrap_or(u32::MAX), 0)
        .map_err(xlsx_error)?;
    workbook.save(path).map_err(|err| {
        AppError::message(format!("保存导出文件失败（{}）：{err}", path.display()))
    })?;
    Ok(())
}

/// 把某一列里相邻的同名单元格合并成一格。
fn merge_column(
    sheet: &mut rust_xlsxwriter::Worksheet,
    roster: &Roster,
    column: usize,
    first_data_row: usize,
    format: &Format,
) -> Result<(), AppError> {
    let text_at = |row: usize| -> Option<String> {
        roster.rows.get(row).and_then(|row| match row.get(column) {
            Some(RosterCell::Text(text)) if !text.is_empty() => Some(text.clone()),
            _ => None,
        })
    };
    let mut start = 0usize;
    while start < roster.rows.len() {
        let Some(text) = text_at(start) else {
            start += 1;
            continue;
        };
        let mut end = start;
        while end + 1 < roster.rows.len() && text_at(end + 1).as_deref() == Some(text.as_str()) {
            end += 1;
        }
        if end > start {
            sheet
                .merge_range(
                    (first_data_row + start) as u32,
                    column as u16,
                    (first_data_row + end) as u32,
                    column as u16,
                    &text,
                    format,
                )
                .map_err(xlsx_error)?;
        }
        start = end + 1;
    }
    Ok(())
}
