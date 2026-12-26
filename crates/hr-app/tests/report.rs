//! 工资及社保报表底座的验收：`HrService::pay_facts`、`pay_report`、`employee_pay_year`、
//! `person_stats`、`export_report`（2026-12-26 登记的共用底座）。
//!
//! 示例库由 `HrService::with_sample` 建出来：工资月份是 2026-08、2026-11（已封账）和
//! 2026-12（编辑中）。**期望值不抄程序的输出**：工资口径的合计用逐月 `payroll_view` 的
//! `totals`（另一种独立的加法路径）核对；社保单位部分用缴费明细表导出、`calamine` 读回、
//! 只取名单内人员的行来核对（明细表是参保口径的独立实现）。金额断言不写死会随示例数据
//! 变的数。人名、工号全是示例模块里的编造数据；每个测试用自己的临时目录，测完清理。

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use calamine::{Data, Reader, open_workbook_auto};
use hr_app::pay::report::DepartmentOption;
use hr_app::{AppError, EmployeeFilter, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{Department, DepartmentId, ItemStatus, UnitId};
use hr_domain::pay_model::PayMonth;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::report::{
    HeadcountDimension, ReportDimension, ReportFilter, ReportMeasure, SocialSide, by_month,
    count_by, social_by_kind, summarize,
};
use hr_storage::repo;
use rusqlite::Connection;

/// 缴费明细表工作表的名字（与导出实现一致）。
const SHEET_DETAIL: &str = "社保缴费明细";
/// 缴费明细表的列：工号、险种名称、单位部分（17 列里的第 1、5、10 列，从 0 数）。
const COLUMN_EMPLOYEE_NO: usize = 1;
const COLUMN_KIND_NAME: usize = 5;
const COLUMN_UNIT_AMOUNT: usize = 10;

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("hr_sys_report_{}_{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 示例库的三个工资月份，从小到大。
const SAMPLE_MONTHS: [(i16, i8); 3] = [(2026, 8), (2026, 11), (2026, 12)];

fn open_sample(tag: &str) -> (Arc<HrService>, TempDir) {
    let dir = TempDir::new(tag);
    let (service, _) = HrService::with_sample(dir.path(), "测试用户").expect("带示例数据打开");
    (service, dir)
}

/// 某个月的工资月份值。
fn month(of: (i16, i8)) -> PayMonth {
    PayMonth(YearMonth::new(of.0, of.1).expect("测试月份有效"))
}

/// 某个月的年月值。
fn year_month(of: (i16, i8)) -> YearMonth {
    YearMonth::new(of.0, of.1).expect("测试月份有效")
}

/// 事实里全部计发行的某项金额之和（另一种独立的加法：直接对工资表视图的合计求和）。
fn expected_pay_total(
    service: &HrService,
    code: &str,
    months: &[(i16, i8)],
) -> Result<i64, AppError> {
    let mut total = 0i64;
    for (year, m) in months {
        let view = service.payroll(month((*year, *m)))?;
        total += view.totals.get(code).copied().unwrap_or(0);
    }
    Ok(total)
}

/// 缴费明细表导出后按名单内工号读回的险种金额合计：(险种名称, 合计"分")。
/// 明细表的口径是"库里有参保记录的人"，比名单宽（如 12 月才入职的人在更早的月份也有参保），
/// 所以只取名单内人员的行——和事实的口径对齐。
fn expected_unit_by_kind_from_export(
    service: &HrService,
    of: (i16, i8),
    roster_nos: &HashSet<String>,
    dir: &TempDir,
) -> Vec<(String, i64)> {
    let path = dir.path().join(format!("明细-{}{:02}", of.0, of.1));
    let export = service
        .export_social_detail(month(of), &path, false)
        .expect("导出缴费明细");
    let mut workbook = open_workbook_auto(&export.path).expect("打开明细工作簿");
    let range = workbook
        .worksheet_range(SHEET_DETAIL)
        .expect("读到明细工作表");
    let mut sums: Vec<(String, i64)> = Vec::new();
    for row in 1..range.height() {
        // 末行是合计行（第一格写着"合计"），不参与核对
        if range.get((row, 0)).map(Data::to_string).as_deref() == Some("合计") {
            continue;
        }
        let employee_no = range.get((row, COLUMN_EMPLOYEE_NO)).map(Data::to_string);
        if !employee_no
            .as_deref()
            .is_some_and(|no| roster_nos.contains(no.trim()))
        {
            continue;
        }
        let kind_name = range
            .get((row, COLUMN_KIND_NAME))
            .map(Data::to_string)
            .unwrap_or_default();
        let cents = match range.get((row, COLUMN_UNIT_AMOUNT)) {
            Some(Data::Float(value)) => (value * 100.0).round() as i64,
            // 其他单位缴的一行是文字、空格不参与
            _ => continue,
        };
        if let Some(entry) = sums.iter_mut().find(|(name, _)| *name == kind_name) {
            entry.1 += cents;
        } else {
            sums.push((kind_name, cents));
        }
    }
    sums.sort();
    sums
}

/// 事实里某个月、名单内的人的单位社保合计（按险种名称分组）。
fn facts_unit_by_kind(
    facts: &[hr_domain::report::MonthFacts],
    of: (i16, i8),
) -> Vec<(String, i64)> {
    let mut sums: Vec<(String, i64)> = Vec::new();
    for fact in facts.iter().filter(|fact| fact.month == year_month(of)) {
        for social in &fact.social {
            let cents = social.unit_cents.unwrap_or(0);
            if let Some(entry) = sums.iter_mut().find(|(name, _)| *name == social.kind_name) {
                entry.1 += cents;
            } else {
                sums.push((social.kind_name.clone(), cents));
            }
        }
    }
    sums.sort();
    sums
}

/// 按姓名找员工的编号。
fn employee_id_by_name(service: &HrService, name: &str) -> hr_domain::model::EmployeeId {
    service
        .employees(&EmployeeFilter::default())
        .expect("员工列表")
        .into_iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("示例员工 {name} 不在库里"))
        .id
}

/// 按名称找部门下拉项（缩进的全角空格不算在名称里）。
fn option_by_label(options: &[DepartmentOption], label: &str) -> DepartmentOption {
    options
        .iter()
        .find(|option| option.label.trim_start() == label.trim())
        .unwrap_or_else(|| panic!("部门下拉里没有「{label}」"))
        .clone()
}

/// 报表合计行里某个金额列的值。
fn total_money(table: &hr_domain::report::ReportTable, key: &str) -> i64 {
    let column = table
        .columns
        .iter()
        .position(|column| column.key == key)
        .unwrap_or_else(|| panic!("报表里没有 {key} 列"));
    let total = table.rows.last().expect("合计行存在");
    assert!(total.is_total, "末行应是合计行");
    match &total.cells[column] {
        hr_domain::report::ReportCell::Money(cents) => *cents,
        other => panic!("合计行的 {key} 不是金额格：{other:?}"),
    }
}

#[test]
fn span_years_and_facts_cover_the_three_sample_months() {
    let (service, _dir) = open_sample("span");
    assert_eq!(
        service.pay_month_span(),
        Some((year_month((2026, 8)), year_month((2026, 12)))),
        "最早、最晚月份是示例的两头"
    );
    assert_eq!(service.pay_report_years(), vec![2026], "只有 2026 一年");

    let facts = service
        .pay_facts(year_month((2026, 8)), year_month((2026, 12)))
        .expect("取事实");
    let months: BTreeSet<YearMonth> = facts.iter().map(|fact| fact.month).collect();
    let expected: BTreeSet<YearMonth> = SAMPLE_MONTHS.iter().copied().map(year_month).collect();
    assert_eq!(months, expected, "三个月份都有事实");
    // 每个月的事实里既有计发也有不计发（魏二十五在三个月里都不计发）
    for fact in facts.iter().filter(|fact| fact.name == "魏二十五") {
        assert!(!fact.included, "魏二十五 {} 不计发", fact.month.display());
        assert!(fact.amounts.is_empty(), "不计发的行没有工资金额");
        assert!(
            fact.social.iter().any(|social| social.unit_cents.is_some()),
            "不计发但参保照缴，单位部分照算"
        );
    }
    // 封账与编辑中的标记跟着月份走
    for fact in facts
        .iter()
        .filter(|fact| fact.month == year_month((2026, 12)))
    {
        assert!(!fact.closed, "2026-12 是编辑中的月份");
    }
}

#[test]
fn summary_totals_match_the_payroll_views_month_by_month() {
    let (service, _dir) = open_sample("totals");
    let facts = service
        .pay_facts(year_month((2026, 8)), year_month((2026, 12)))
        .expect("取事实");
    let table = summarize(&facts, ReportDimension::All, &ReportFilter::default()).expect("汇总");
    // 两种独立的加法：工资表的合计（存格 / 现算的视图）对事实汇总
    for (key, code) in [
        ("gross", pay_item::GROSS_PAY),
        ("net", pay_item::NET_PAY),
        ("tax", pay_item::INCOME_TAX),
        ("union", pay_item::UNION_FEE),
        ("social_person", pay_item::SOCIAL_TOTAL),
    ] {
        let expected = expected_pay_total(&service, code, &SAMPLE_MONTHS).expect("逐月工资表合计");
        assert_eq!(
            total_money(&table, key),
            expected,
            "{key} 的汇总合计应等于三个月工资表计发行之和"
        );
    }
    // 费用合计 = 应发 + 单位社保
    let unit_column = table
        .columns
        .iter()
        .position(|column| column.key == "social_unit")
        .expect("有单位社保列");
    let unit_total = match &table.rows.last().expect("合计行").cells[unit_column] {
        hr_domain::report::ReportCell::Money(cents) => *cents,
        other => panic!("单位社保合计不是金额格：{other:?}"),
    };
    assert_eq!(
        total_money(&table, "cost"),
        total_money(&table, "gross") + unit_total,
        "费用合计 = 应发 + 单位社保"
    );
}

#[test]
fn unit_social_matches_the_social_detail_export_per_kind() {
    let (service, dir) = open_sample("unit");
    let facts = service
        .pay_facts(year_month((2026, 8)), year_month((2026, 12)))
        .expect("取事实");
    for (year, m) in SAMPLE_MONTHS {
        // 名单内工号：这个月事实里的全部人
        let roster_nos: HashSet<String> = facts
            .iter()
            .filter(|fact| fact.month == year_month((year, m)))
            .map(|fact| fact.employee_no.clone())
            .collect();
        let expected = expected_unit_by_kind_from_export(&service, (year, m), &roster_nos, &dir);
        assert!(
            !expected.is_empty(),
            "示例 {}{:02} 的明细不该是空的",
            year,
            m
        );
        assert_eq!(
            facts_unit_by_kind(&facts, (year, m)),
            expected,
            "{}{:02} 的单位社保按险种应与缴费明细表（只取名单内的人）一致",
            year,
            m
        );
    }
    // 领域层的按险种构成（图表的入口）与事实一致
    let by_kind =
        social_by_kind(&facts, &ReportFilter::default(), SocialSide::Unit).expect("按险种汇总");
    let mut total_from_kinds = 0i64;
    for (kind, _, cents) in &by_kind {
        let expected: i64 = facts
            .iter()
            .flat_map(|fact| fact.social.iter())
            .filter(|social| &social.kind == kind)
            .map(|social| social.unit_cents.unwrap_or(0))
            .sum();
        assert_eq!(*cents, expected, "险种 {kind} 的构成合计");
        total_from_kinds += cents;
    }
    let all_units: i64 = facts.iter().map(|fact| fact.social_unit_cents()).sum();
    assert_eq!(
        total_from_kinds, all_units,
        "各险种构成相加等于单位社保总额"
    );
}

#[test]
fn department_rows_match_departments_with_paid_people() {
    let (service, _dir) = open_sample("departments");
    let facts = service
        .pay_facts(year_month((2026, 8)), year_month((2026, 12)))
        .expect("取事实");
    let expected: BTreeSet<Option<i64>> = facts
        .iter()
        .filter(|fact| fact.included)
        .map(|fact| fact.department_id.map(|id| id.0))
        .collect();
    let table = summarize(
        &facts,
        ReportDimension::Department,
        &ReportFilter::default(),
    )
    .expect("按部门汇总");
    assert_eq!(
        table.rows.len() - 1,
        expected.len(),
        "部门行数 = 有计发人员的部门数（合计行不算）"
    );
    // 每个数据行的部门名都来自事实
    for row in &table.rows {
        if row.is_total {
            continue;
        }
        assert!(
            facts.iter().any(|fact| fact.department == row.label) || row.label == "未登记",
            "行「{}」应来自某个部门",
            row.label
        );
    }
}

#[test]
fn closed_only_excludes_the_open_month() {
    let (service, _dir) = open_sample("closed_only");
    let facts = service
        .pay_facts(year_month((2026, 8)), year_month((2026, 12)))
        .expect("取事实");
    let filter = ReportFilter {
        closed_only: true,
        ..ReportFilter::default()
    };
    let table = summarize(&facts, ReportDimension::All, &filter).expect("只看已封账");
    let expected = expected_pay_total(&service, pay_item::GROSS_PAY, &[(2026, 8), (2026, 11)])
        .expect("两个已封账月份的合计");
    assert_eq!(
        total_money(&table, "gross"),
        expected,
        "closed_only 之后 2026-12 不再进合计"
    );
    assert!(!table.title.contains("含编辑中的月份"), "{}", table.title);
    // 分月表里没有 2026-12 的列
    let monthly =
        by_month(&facts, ReportDimension::All, ReportMeasure::Gross, &filter).expect("分月");
    assert!(
        monthly.columns.iter().all(|column| column.key != "2026-12"),
        "只看已封账时不应有 2026-12 的列：{:?}",
        monthly.columns
    );
}

#[test]
fn employee_dimension_totals_equal_the_all_dimension() {
    let (service, _dir) = open_sample("employees");
    let facts = service
        .pay_facts(year_month((2026, 8)), year_month((2026, 12)))
        .expect("取事实");
    let by_all =
        summarize(&facts, ReportDimension::All, &ReportFilter::default()).expect("全体汇总");
    let by_person =
        summarize(&facts, ReportDimension::Employee, &ReportFilter::default()).expect("逐人汇总");
    for key in ["gross", "social_person", "tax", "union", "net", "cost"] {
        assert_eq!(
            total_money(&by_all, key),
            total_money(&by_person, key),
            "{key} 的逐人合计应等于全体合计"
        );
    }
    // 逐人行带员工编号，供界面跳档案
    let zhang = employee_id_by_name(&service, "张三丰");
    let zhang_row = by_person
        .rows
        .iter()
        .find(|row| row.employee == Some(zhang))
        .expect("逐人表里应有张三丰");
    assert_eq!(zhang_row.person_months, 3, "张三丰三个月都计发");
}

#[test]
fn employee_pay_year_lists_months_and_zero_for_excluded_people() {
    let (service, _dir) = open_sample("year");
    let zhang = employee_id_by_name(&service, "张三丰");
    let facts = service
        .employee_pay_year(zhang, 2026)
        .expect("张三丰的年度");
    let months: Vec<YearMonth> = facts.iter().map(|fact| fact.month).collect();
    assert_eq!(
        months,
        vec![
            year_month((2026, 8)),
            year_month((2026, 11)),
            year_month((2026, 12))
        ],
        "张三丰 2026 年有三个月"
    );
    assert!(facts.iter().all(|fact| fact.included));
    assert!(facts.iter().all(|fact| fact.gross_cents() > 0));

    // 魏二十五在名单里但不计发：金额为 0（社保照缴）
    let wei = employee_id_by_name(&service, "魏二十五");
    let wei_facts = service
        .employee_pay_year(wei, 2026)
        .expect("魏二十五的年度");
    assert_eq!(wei_facts.len(), 3, "魏二十五在三个月里都有事实");
    for fact in &wei_facts {
        assert_eq!(
            fact.gross_cents(),
            0,
            "{} 不计发，应发为 0",
            fact.month.display()
        );
        assert_eq!(fact.net_cents(), 0);
        assert_eq!(fact.social_person_cents(), 0);
        assert!(
            fact.social_unit_cents() > 0,
            "{} 社保照缴，单位部分不为 0",
            fact.month.display()
        );
    }
    // 换个年份：没有记录，返回空列表
    let other = service.employee_pay_year(zhang, 2025).expect("2025 年度");
    assert!(other.is_empty(), "2025 年没有工资表");
}

#[test]
fn a_department_filter_keeps_only_that_department() {
    let (service, _dir) = open_sample("dept_filter");
    let options = service.department_options();
    let finance = option_by_label(&options, "财务部");
    // 展开含下级（口径 5）；示例的部门都是平的，展开后仍只有它自己
    let mut ids = HashSet::new();
    for id in service.expand_department(finance.id) {
        ids.insert(id);
    }
    let filter = ReportFilter {
        from: Some(year_month((2026, 8))),
        to: Some(year_month((2026, 12))),
        closed_only: false,
        department_ids: Some(ids),
    };
    let facts = service
        .pay_facts(year_month((2026, 8)), year_month((2026, 12)))
        .expect("取事实");
    let table = summarize(&facts, ReportDimension::Department, &filter).expect("按部门汇总");
    assert_eq!(table.rows.len(), 2, "财务部一行 + 合计");
    assert_eq!(table.rows[0].label, "财务部");
    // 合计等于财务部事实的应发之和
    let expected: i64 = facts
        .iter()
        .filter(|fact| fact.included && fact.department_id == Some(finance.id))
        .map(|fact| fact.gross_cents())
        .sum();
    assert_eq!(total_money(&table, "gross"), expected);
    assert!(expected > 0, "示例的财务部该有工资");
}

#[test]
fn person_stats_buckets_always_sum_to_the_headcount() {
    let (service, _dir) = open_sample("person_stats");
    let rows = service.person_stats().expect("人员统计");
    let headcount = service
        .employees(&EmployeeFilter::default())
        .expect("员工列表")
        .len() as u32;
    assert_eq!(rows.len() as u32, headcount, "未作废的人一人一行");
    for dimension in [
        HeadcountDimension::Department,
        HeadcountDimension::Category,
        HeadcountDimension::Status,
        HeadcountDimension::Gender,
        HeadcountDimension::AgeBand,
        HeadcountDimension::Education,
    ] {
        let buckets = count_by(&rows, dimension, None);
        let total: u32 = buckets.iter().map(|bucket| bucket.count).sum();
        assert_eq!(
            total, headcount,
            "{dimension:?} 的各桶人数之和应等于总人数（桶：{buckets:?}）"
        );
    }
    // 状态筛选：只数在岗编码的人，等于明细行里在岗编码的人数
    let on_duty_in_rows = rows
        .iter()
        .filter(|row| row.status_code == codes::status::ON_DUTY)
        .count() as u32;
    assert!(on_duty_in_rows > 0, "示例该有在岗的人");
    assert!(on_duty_in_rows < headcount, "示例里也有离职退休的人");
    let on_duty = vec![codes::status::ON_DUTY.to_string()];
    let buckets = count_by(&rows, HeadcountDimension::Status, Some(&on_duty));
    let total: u32 = buckets.iter().map(|bucket| bucket.count).sum();
    assert_eq!(total, on_duty_in_rows, "状态筛选只数在岗编码的人");
}

#[test]
fn export_report_writes_an_excel_that_reads_back() {
    let (service, dir) = open_sample("export");
    let facts = service
        .pay_facts(year_month((2026, 8)), year_month((2026, 12)))
        .expect("取事实");
    let table = summarize(
        &facts,
        ReportDimension::Department,
        &ReportFilter::default(),
    )
    .expect("汇总");
    let path = dir.path().join("工资及社保报表");
    service.export_report(&table, &path).expect("导出报表");
    let path = path.with_extension("xlsx");
    assert!(path.exists(), "导出的文件应存在：{}", path.display());

    let mut workbook = open_workbook_auto(&path).expect("打开导出的工作簿");
    let names = workbook.sheet_names().to_vec();
    assert_eq!(names.len(), 1, "一个工作表");
    assert_eq!(names[0], "工资及社保汇总_部门", "工作表名是短名，不截标题");
    let range = workbook.worksheet_range(&names[0]).expect("读到工作表");
    assert_eq!(
        range.get((0usize, 0usize)).map(Data::to_string),
        Some(table.title.clone())
    );
    for (index, column) in table.columns.iter().enumerate() {
        assert_eq!(
            range.get((1usize, index)).map(Data::to_string),
            Some(column.label.clone()),
            "表头第 {} 列应是「{}」",
            index,
            column.label
        );
    }
    // 合计行在最后，行数 = 数据行 + 合计 + 标题 + 表头；之后空一行、一行脚注
    // （示例里 2026-12 还在编辑，标题带着"含编辑中的月份"）
    assert_eq!(
        range.height() as usize,
        table.rows.len() + 4,
        "标题、表头之外应有数据行、合计行和一行脚注"
    );
    assert_eq!(
        range.get((table.rows.len() + 3, 0)).map(Data::to_string),
        Some("注：含编辑中的月份，这些月份的数字还会变。".to_string()),
        "表下的脚注说明编辑中的月份"
    );
    // 导出记了一条操作日志（不含金额、不含路径）
    let logged = service
        .audit_log(None, 500)
        .expect("操作日志")
        .into_iter()
        .any(|entry| {
            entry.action == codes::audit::EXPORT
                && entry.entity_type == "pay_report"
                && entry.summary.contains(&table.title)
                && !entry.summary.contains("分")
        });
    assert!(logged, "导出应记操作日志");
}

/// 表下的脚注：给了区间时没有工资表的月份逐个点名；逐人表解释"计发月数"。
/// （表头的自动筛选读取库读不到，没在这里断言。）
#[test]
fn export_report_names_the_months_without_payroll_in_a_footnote() {
    let (service, dir) = open_sample("export_notes");
    let filter = ReportFilter {
        from: Some(year_month((2026, 8))),
        to: Some(year_month((2026, 12))),
        ..ReportFilter::default()
    };
    let by_dept = service
        .pay_report(filter.clone(), ReportDimension::Department, None)
        .expect("按部门汇总");
    assert_eq!(
        by_dept.months_without_facts,
        vec![year_month((2026, 9)), year_month((2026, 10))],
        "示例库 9、10 月没有工资表"
    );
    let path = dir.path().join("按部门");
    service.export_report(&by_dept, &path).expect("导出");
    let mut workbook = open_workbook_auto(path.with_extension("xlsx")).expect("打开导出的工作簿");
    assert_eq!(
        workbook.sheet_names()[0],
        "工资及社保汇总_部门",
        "汇总表的工作表名"
    );
    let name = workbook.sheet_names()[0].to_string();
    let range = workbook.worksheet_range(&name).expect("读到工作表");
    let footnote = |row: usize| range.get((row, 0)).map(Data::to_string);
    assert_eq!(
        footnote(by_dept.rows.len() + 3),
        Some("注：含编辑中的月份，这些月份的数字还会变。".to_string())
    );
    assert_eq!(
        footnote(by_dept.rows.len() + 4),
        Some("注：2026-09、2026-10 没有工资表，表里留空。".to_string())
    );

    let by_person = service
        .pay_report(filter, ReportDimension::Employee, None)
        .expect("逐人汇总");
    let count = by_person
        .columns
        .iter()
        .position(|column| column.key == "headcount")
        .expect("有计发月数列");
    assert_eq!(by_person.columns[count].label, "计发月数");
    let path = dir.path().join("逐人");
    service.export_report(&by_person, &path).expect("导出");
    let mut workbook = open_workbook_auto(path.with_extension("xlsx")).expect("打开导出的工作簿");
    assert_eq!(
        workbook.sheet_names()[0],
        "工资及社保汇总_姓名",
        "逐人表的工作表名带维度"
    );
    let name = workbook.sheet_names()[0].to_string();
    let range = workbook.worksheet_range(&name).expect("读到工作表");
    assert_eq!(
        range
            .get((by_person.rows.len() + 5, 0))
            .map(Data::to_string),
        Some(
            "注：“计发月数”是这个人在期间内计发工资的月份数；合计行是各月计发人数之和（人月数）。"
                .to_string()
        ),
        "逐人表的第三条脚注解释计发月数"
    );

    // 分月表：有“合计”列，工作表名的前半是“分月”
    let monthly = service
        .pay_report(
            ReportFilter {
                from: Some(year_month((2026, 8))),
                to: Some(year_month((2026, 12))),
                ..ReportFilter::default()
            },
            ReportDimension::Department,
            Some(ReportMeasure::Gross),
        )
        .expect("分月");
    let path = dir.path().join("分月");
    service.export_report(&monthly, &path).expect("导出");
    let workbook = open_workbook_auto(path.with_extension("xlsx")).expect("打开导出的工作簿");
    assert_eq!(
        workbook.sheet_names()[0],
        "工资及社保分月_部门",
        "分月表的工作表名"
    );
}

#[test]
fn a_reversed_range_is_rejected_everywhere() {
    let (service, _dir) = open_sample("reversed");
    let error = service
        .pay_facts(year_month((2026, 12)), year_month((2026, 8)))
        .expect_err("起晚于止要报错");
    assert!(error.to_string().contains("起始月份不能晚于结束月份"));
    let filter = ReportFilter {
        from: Some(year_month((2026, 12))),
        to: Some(year_month((2026, 8))),
        ..ReportFilter::default()
    };
    let error = service
        .pay_report(filter, ReportDimension::Department, None)
        .expect_err("起晚于止要报错");
    assert!(error.to_string().contains("起始月份不能晚于结束月份"));
}

/// 一个打开着的服务和它的数据目录。测试数据直接写进同一个数据文件，用例走服务层。
/// 字段按这个顺序声明：服务（连同它打开的连接）先释放、直接打开的连接随后（只为了
/// 挂着它按顺序关，语句里不再读）、临时目录最后删（Windows 上文件被占用着删不了）。
struct TreeFixture {
    service: Arc<HrService>,
    _conn: Connection,
    _dir: TempDir,
}

#[test]
fn department_options_and_expansion_cover_the_tree() {
    let fixture = open_sample_with_child_department("dept_tree");
    let options = fixture.service.department_options();
    assert!(!options.is_empty(), "示例库有部门");
    // 父在前：任何 depth > 0 的项，它的上级应出现在它前面
    for (index, option) in options.iter().enumerate() {
        if option.depth > 0 {
            assert!(
                options[..index]
                    .iter()
                    .any(|earlier| earlier.depth < option.depth),
                "层级缩进应随树序加深：{} 之前应有上级",
                option.label
            );
        }
    }
    // 总经办下新挂的子部门：展开含下级（口径 5）
    let hq = option_by_label(&options, "总经办");
    let child = option_by_label(&options, "测试子部（编造）");
    assert_eq!(child.depth, 1, "子部门缩进一层");
    assert!(
        options.iter().position(|o| o.id == hq.id) < options.iter().position(|o| o.id == child.id),
        "父部门排在子部门前面"
    );
    let expanded = fixture.service.expand_department(hq.id);
    assert!(expanded.contains(&hq.id));
    assert!(expanded.contains(&child.id), "展开应含下级");
    assert_eq!(expanded.len(), 2, "总经办只有这一个子部门");
    // 没有下级的部门展开只有自己
    assert_eq!(fixture.service.expand_department(child.id), vec![child.id]);
    // 显式关掉直接打开的连接，临时目录才删得掉
    drop(fixture);
}

/// 打开示例库，并在"总经办"下挂一个编造的子部门（直接写库，与社保导出测试同一做法）。
fn open_sample_with_child_department(tag: &str) -> TreeFixture {
    let (service, dir) = open_sample(tag);
    let conn = Connection::open(service.database_path()).expect("直接打开数据文件");
    conn.pragma_update(None, "foreign_keys", "ON")
        .expect("打开外键检查");
    // 找到总经办：直接读部门表
    let parent_id: i64 = conn
        .query_row(
            "SELECT id FROM department WHERE name = '总经办'",
            [],
            |row| row.get(0),
        )
        .expect("读总经办");
    let unit_id: i64 = conn
        .query_row(
            "SELECT unit_id FROM department WHERE id = ?1",
            [parent_id],
            |row| row.get(0),
        )
        .expect("读单位");
    let mut child = Department {
        id: DepartmentId(0),
        unit_id: UnitId(unit_id),
        parent_id: Some(DepartmentId(parent_id)),
        code: "TD01".to_string(),
        name: "测试子部（编造）".to_string(),
        sort_order: 99,
        status: ItemStatus::Active,
    };
    repo::org::insert_department(&conn, &mut child, "2026-12-01 09:00:00", "测试用户")
        .expect("写子部门");
    TreeFixture {
        service,
        _conn: conn,
        _dir: dir,
    }
}
