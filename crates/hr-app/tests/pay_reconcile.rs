//! WP40 的验收：历史对账工具（`examples/reconcile`）。
//!
//! 用 `#[path]` 把 example 的四个模块引进来直接调 `engine::run`（命令行的解析另有几个小用例）：
//! 编造的历史工资表、① 扣除与期初数、② 姓名–工号对照表都用 `rust_xlsxwriter` 现写，报告用
//! `calamine` 读回来核对。系统值怎么进历史表：先跑一遍、从它建的临时库里把工资表读出来
//! （`HrService::payroll`），按系统值回填历史表再跑第二遍——第二遍"除 R 列外全部一致"
//! 就是真的逐格对上过；R 列要么故意不改（报"个税断链"）、要么也回填（带了①时连 R 一致）。
//!
//! 人名、工号、金额全部编造（"测试甲"……）；身份证号一列按历史表的实情留空，对账也不写它。
//! 每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属目录），测完清理。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use calamine::{Data, Reader, open_workbook};
use hr_app::HrService;
use hr_app::pay::view::{PayLineView, PayrollView};
use hr_domain::pay_model::{PayMonth, TaxPeriod};
use rust_xlsxwriter::Workbook;

#[path = "../examples/reconcile/args.rs"]
mod args;
#[path = "../examples/reconcile/engine.rs"]
mod engine;
#[path = "../examples/reconcile/history.rs"]
mod history;
#[path = "../examples/reconcile/report.rs"]
mod report;

/// 服务层的操作人（读临时库时日志里记的名字）。
const BY: &str = "测试用户";

// ---------- 临时目录 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_reconcile_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建测试临时目录");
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

// ---------- 造输入文件 ----------

/// 历史工资表里一个人的行：姓名、年度薪酬（E 列）和有值的格（列字母 → 金额文字，单位元）。
/// 金额用 `String`：回填系统值时要写进运行时算出来的数。
struct Line {
    name: &'static str,
    annual: &'static str,
    cells: Vec<(char, String)>,
}

/// 一行样例的简便写法：`(列字母, 金额文字)` 的列表。
fn line(name: &'static str, annual: &'static str, cells: &[(&str, &str)]) -> Line {
    Line {
        name,
        annual,
        cells: cells
            .iter()
            .map(|(letter, value)| (letter.chars().next().expect("列字母"), value.to_string()))
            .collect(),
    }
}

/// 23 列的表头文字。工具按列位置读（表头文字没有和现行表核对过），这里照规格 3.4 的项目名写一份，
/// 让手工打开看的人不迷糊。
const SHEET_HEADERS: [&str; 23] = [
    "序号",
    "姓名",
    "部门名称",
    "身份证号",
    "年度薪酬",
    "固定工资",
    "预发绩效",
    "考勤扣款",
    "驻村补贴",
    "应发工资",
    "代扣养老",
    "代扣其他单位养老",
    "代扣失业",
    "代扣其他单位失业",
    "代扣医疗基本险",
    "代缴公积金",
    "代扣代缴社保公积金合计",
    "代扣个人所得税",
    "扣款合计",
    "税后工资",
    "代扣工会经费",
    "实发工资",
    "备注",
];

/// 列字母 → 表里的下标（0 起）。A=0 …… V=21、W=22。
fn column_index(letter: char) -> u16 {
    (letter as u16) - ('A' as u16)
}

/// 写一份历史工资表：第 1 行表头、第 2 行起数据（和现行表一样没有标题行）。
fn write_history_sheet(path: &Path, lines: &[Line]) {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    for (index, header) in SHEET_HEADERS.iter().enumerate() {
        sheet
            .write_string(0, index as u16, *header)
            .expect("写表头");
    }
    for (row_index, line) in lines.iter().enumerate() {
        let row = (row_index + 1) as u32;
        sheet
            .write_string(row, column_index('B'), line.name)
            .expect("写姓名");
        sheet
            .write_string(row, column_index('E'), line.annual)
            .expect("写年度薪酬");
        for (letter, text) in &line.cells {
            sheet
                .write_string(row, column_index(*letter), text.as_str())
                .expect("写金额格");
        }
    }
    book.save(path).expect("保存历史工资表");
}

/// ① 扣除记录工作表的一行：（工号、姓名、扣除项目、每月金额、起始月、截止月）。
type DeductionRow<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str, Option<&'a str>);
/// ① 期初累计数工作表的一行：（工号、姓名、截至月份、累计收入、累计专项扣除、
/// 累计专项附加扣除和其他扣除、累计已预扣税额、任职受雇月份数）。
type OpeningRow<'a> = (
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    &'a str,
);

/// 写① 扣除与期初数的表。
fn write_deductions_book(
    path: &Path,
    deductions: &[DeductionRow<'_>],
    openings: &[OpeningRow<'_>],
) {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet
        .set_name(history::SHEET_DEDUCTIONS)
        .expect("设工作表名");
    for (index, header) in ["工号", "姓名", "扣除项目", "每月金额", "起始月", "截止月"]
        .iter()
        .enumerate()
    {
        sheet
            .write_string(0, index as u16, *header)
            .expect("写表头");
    }
    for (row_index, (no, name, kind, amount, start, end)) in deductions.iter().enumerate() {
        let row = (row_index + 1) as u32;
        sheet.write_string(row, 0, *no).expect("写工号");
        sheet.write_string(row, 1, *name).expect("写姓名");
        sheet.write_string(row, 2, *kind).expect("写扣除项目");
        sheet.write_string(row, 3, *amount).expect("写金额");
        sheet.write_string(row, 4, *start).expect("写起始月");
        if let Some(end) = end {
            sheet.write_string(row, 5, *end).expect("写截止月");
        }
    }
    let sheet = book.add_worksheet();
    sheet.set_name(history::SHEET_OPENINGS).expect("设工作表名");
    for (index, header) in [
        "工号",
        "姓名",
        "截至月份",
        "累计收入",
        "累计专项扣除",
        "累计专项附加扣除和其他扣除",
        "累计已预扣税额",
        "任职受雇月份数",
    ]
    .iter()
    .enumerate()
    {
        sheet
            .write_string(0, index as u16, *header)
            .expect("写表头");
    }
    for (row_index, values) in openings.iter().enumerate() {
        let row = (row_index + 1) as u32;
        let cells = [
            values.0, values.1, values.2, values.3, values.4, values.5, values.6, values.7,
        ];
        for (column, value) in cells.iter().enumerate() {
            sheet
                .write_string(row, column as u16, *value)
                .expect("写期初数");
        }
    }
    book.save(path).expect("保存①文件");
}

/// 写② 姓名–工号对照表：第 1 行是标题、第 2 行是表头（规格说任何一张带"工号""姓名"两列
/// 表头的工作表都行，一期名册导出的文件就是带标题行的）。
fn write_name_map(path: &Path, rows: &[(&str, &str)]) {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet
        .write_string(0, 0, "在职名册（编造的对照用）")
        .expect("写标题");
    sheet.write_string(1, 0, "工号").expect("写表头");
    sheet.write_string(1, 1, "姓名").expect("写表头");
    for (row_index, (no, name)) in rows.iter().enumerate() {
        let row = (row_index + 2) as u32;
        sheet.write_string(row, 0, *no).expect("写工号");
        sheet.write_string(row, 1, *name).expect("写姓名");
    }
    book.save(path).expect("保存②文件");
}

/// 一份历史工资表的输入：文件、工资月份、可选的税款所属期。
fn sheet_input(path: &Path, month_text: &str, tax_text: Option<&str>) -> args::SheetInput {
    args::SheetInput {
        path: path.to_path_buf(),
        month: PayMonth::parse(month_text).expect("测试工资月份有效"),
        tax_period: tax_text.map(|text| TaxPeriod::parse(text).expect("测试税款所属期有效")),
    }
}

/// 组一次对账的输入（③ 永远不传：本版不支持）。
fn reconcile_input(
    output_dir: &Path,
    sheets: Vec<args::SheetInput>,
    deductions: Option<&Path>,
    name_map: Option<&Path>,
) -> args::ReconcileInput {
    args::ReconcileInput {
        output_dir: output_dir.to_path_buf(),
        sheets,
        deductions: deductions.map(Path::to_path_buf),
        name_map: name_map.map(Path::to_path_buf),
        agent_tax: None,
    }
}

// ---------- 读临时库与回填 ----------

/// 打开引擎建的临时库，读一个月的工资表。块结束就把服务关掉（Windows 上文件占用着删不了目录）。
fn payroll_of(db_dir: &Path, month: PayMonth) -> PayrollView {
    let (service, _) = HrService::open(db_dir, BY).expect("打开对账临时库");
    service.payroll(month).expect("读临时库的工资表")
}

/// 某一行某一列的系统值（几个项目相加；和引擎的取法一致）。
fn system_cents(line: &PayLineView, codes: &[&str]) -> Option<i64> {
    let mut total: Option<i64> = None;
    for code in codes {
        if let Some(Some(cents)) = line.amounts.get(*code) {
            total = Some(total.map_or(*cents, |sum| sum + *cents));
        }
    }
    total
}

/// 整数"分"写成 Excel 的金额文字（两位小数；全程不用浮点）。
fn cents_text(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.abs();
    format!("{sign}{}.{:02}", abs / 100, abs % 100)
}

/// 把系统值回填进历史行：F～V 每列取临时库工资表的系统值（`skip` 是故意留错的列，
/// 比如不带①时留错的 R）。回填的手工项（K～P）本来就是录进去的原值，写回不改变它们。
fn refill_from_view(lines: &mut [Line], view: &PayrollView, skip: char) {
    for line in lines {
        let Some(sys) = view.lines.iter().find(|sys| sys.name == line.name) else {
            panic!("临时库里找不到 {}", line.name);
        };
        let mut filled: Vec<(char, String)> = Vec::new();
        for column in engine::COMPARE_COLUMNS {
            if column.letter == skip {
                continue;
            }
            if let Some(cents) = system_cents(sys, column.item_codes) {
                filled.push((column.letter, cents_text(cents)));
            }
        }
        for (letter, text) in filled {
            match line.cells.iter_mut().find(|(mark, _)| *mark == letter) {
                Some((_, value)) => *value = text,
                None => line.cells.push((letter, text)),
            }
        }
    }
}

// ---------- 通用的样例数据（全部编造） ----------

/// 三个人单月的样例行：考勤扣款、代扣各项都是整数元（不会被项目的取整方式改数）；
/// R 列每人先放一个占位的数（故意错），回填时不改它，好让"个税断链"有处可挂。
fn three_lines() -> Vec<Line> {
    vec![
        line(
            "测试甲",
            "180,000.00",
            &[
                ("H", "200.00"),
                ("K", "800.00"),
                ("M", "100.00"),
                ("O", "60.00"),
                ("P", "800.00"),
                ("R", "99.00"),
            ],
        ),
        line(
            "测试乙",
            "144,000.00",
            &[("K", "640.00"), ("P", "600.00"), ("R", "88.00")],
        ),
        line("测试丙", "120,000.00", &[("R", "77.00")]),
    ]
}

/// ① 文件的样例内容：测试甲的继续教育从 2026-03 起；期初累计数截至 2026-02
/// （对账从年度中间的月份起，期初数才有"启用前一期"可给）。四个累计数按两个月大致自洽的数编造
/// （累计收入 17,400.00、三险一金 1,760.00、专项附加 800.00、已预扣 298.80），不会把税算到实发为负。
fn sample_deductions(path: &Path) {
    write_deductions_book(
        path,
        &[("E0001", "测试甲", "继续教育", "400.00", "2026-03", None)],
        &[(
            "E0001",
            "测试甲",
            "2026-02",
            "17,400.00",
            "1,760.00",
            "800.00",
            "298.80",
            "2",
        )],
    );
}

/// ② 对照表的样例：工号和引擎无关，是使用者名册里的编造工号。
fn sample_name_map(path: &Path) {
    write_name_map(
        path,
        &[
            ("E0001", "测试甲"),
            ("E0002", "测试乙"),
            ("E0003", "测试丙"),
        ],
    );
}

// ---------- 用例 ----------

/// 验收第 1、3 条：单个月份，除个税（R 列）之外的各列逐人一致；缺①时 R 列报"个税断链"、
/// 其余列照常比；报告首页写明缺了哪些输入。
#[test]
fn single_month_matches_outside_tax_column_and_reports_tax_break() {
    let dir = TempDir::new("single");
    let history_path = dir.path().join("3月工资.xlsx");
    let mut lines = three_lines();
    write_history_sheet(&history_path, &lines);

    // 第一遍：历史值是占位数，只为从临时库里拿系统值
    let first = reconcile_input(
        dir.path().join("第一遍").as_path(),
        vec![sheet_input(&history_path, "2026-03", None)],
        None,
        None,
    );
    let summary = engine::run(&first).expect("第一遍对账跑通");
    assert_eq!(summary.months.len(), 1);
    assert!(
        summary
            .missing_inputs
            .iter()
            .any(|line| line.contains("扣除与期初数")),
        "没给①时缺的输入里要有扣除与期初数：{:?}",
        summary.missing_inputs
    );
    let view = payroll_of(&summary.db_dir, PayMonth::parse("2026-03").unwrap());

    // 第二遍：把系统值回填（R 列故意留错），其余列应当逐人一致
    refill_from_view(&mut lines, &view, 'R');
    write_history_sheet(&history_path, &lines);
    let second = reconcile_input(
        dir.path().join("第二遍").as_path(),
        vec![sheet_input(&history_path, "2026-03", None)],
        None,
        None,
    );
    let summary = engine::run(&second).expect("第二遍对账跑通");
    let month = &summary.months[0];
    assert!(
        month.passed_without_tax(),
        "除 R 列外应当一致，差异是：{:?}",
        month.diffs
    );
    assert!(
        !month.passed_with_tax(),
        "R 列故意留错，含 R 列的口径应当不一致"
    );
    // R 列的差异全部归"个税断链"
    let tax_diffs: Vec<_> = month
        .diffs
        .iter()
        .filter(|diff| diff.column == 'R')
        .collect();
    assert_eq!(tax_diffs.len(), 3, "三个人各有一处 R 列差异");
    for diff in &tax_diffs {
        assert_eq!(diff.reason, "个税断链");
        assert!(diff.diff_cents != 0);
    }
    assert_eq!(
        month.diffs.len(),
        tax_diffs.len(),
        "除 R 列之外不应有别的差异"
    );
    assert!(month.unmatched.is_empty(), "不应有没对上的人");
    // 差额的算法（系统 − 历史）：抽查测试甲那一行
    let first_row = tax_diffs
        .iter()
        .find(|diff| diff.name == "测试甲")
        .expect("测试甲的 R 差异");
    assert_eq!(
        first_row.diff_cents,
        first_row.system_cents.unwrap() - first_row.history_cents.unwrap()
    );

    // 报告读回来核对（差异明细、首页缺哪些输入）
    read_back_report(&month.report_path, month, &lines);
}

/// 用 calamine 把报告读回来，核对四张表的内容（验收：差异报告要真的读回来核对）。
fn read_back_report(path: &Path, month: &engine::MonthSummary, lines: &[Line]) {
    let mut book: calamine::Xlsx<std::io::BufReader<std::fs::File>> =
        open_workbook(path).expect("打开对账报告");
    let names = book.sheet_names();
    for wanted in ["汇总", "差异明细", "逐人逐项", "没对上的人"] {
        assert!(
            names.iter().any(|name| name == wanted),
            "报告里要有「{wanted}」工作表，实际是 {names:?}"
        );
    }
    // 差异明细：行数与引擎的汇总一致；抽查每列的内容
    let range = book.worksheet_range("差异明细").expect("读差异明细表");
    let text = |row: u32, column: u16| -> String {
        range
            .get_value((row, u32::from(column)))
            .map(cell_text)
            .unwrap_or_default()
    };
    assert_eq!(
        range.height() - 1,
        month.diffs.len(),
        "差异明细的行数和差异数一致"
    );
    for (index, diff) in month.diffs.iter().enumerate() {
        let row = (index + 1) as u32;
        assert_eq!(text(row, 1), diff.employee_no, "第 {} 行的工号", index + 1);
        assert_eq!(text(row, 2), diff.name);
        assert_eq!(text(row, 3), diff.column.to_string(), "列字母");
        assert_eq!(text(row, 8), diff.reason, "原因分类");
        assert_eq!(text(row, 9), "", "说明一栏留给人工填，工具不写");
        // 历史值、系统值是数值格，读回来按元比对
        for (column, cents) in [(5u16, diff.history_cents), (6, diff.system_cents)] {
            match cents {
                Some(cents) => {
                    let written = range
                        .get_value((row, u32::from(column)))
                        .map(money_cents)
                        .expect("金额格要有数");
                    assert_eq!(written, cents, "第 {} 行第 {} 列的金额", index + 1, column);
                }
                None => assert_eq!(text(row, column), "—"),
            }
        }
    }
    // 汇总（首页）：工资月份、缺了的输入、两种口径的判定
    let range = book.worksheet_range("汇总").expect("读汇总表");
    let mut lines_map: BTreeMap<String, String> = BTreeMap::new();
    for row in range.rows() {
        let label = row.first().map(cell_text).unwrap_or_default();
        let content = row.get(1).map(cell_text).unwrap_or_default();
        lines_map.insert(label, content);
    }
    assert_eq!(lines_map["工资月份"], month.month.display());
    let missing = &lines_map["缺了的输入"];
    assert!(
        missing.contains("扣除与期初数"),
        "首页要写明缺了①：{missing}"
    );
    assert!(
        missing.contains("R 列没有和扣缴申报表比"),
        "首页要写明③本版不支持：{missing}"
    );
    let verdict = &lines_map["判定"];
    assert!(verdict.contains("一致"), "判定里要有两种口径：{verdict}");
    // 逐人逐项：每个历史行一行
    let range = book.worksheet_range("逐人逐项").expect("读逐人逐项表");
    assert_eq!(range.height() - 1, lines.len(), "逐人逐项每人一行");
    // 没对上的人：空的时候只有表头
    let range = book.worksheet_range("没对上的人").expect("读没对上的人表");
    assert_eq!(range.height(), 1, "没有没对上的人时只有表头");
}

/// calamine 的单元格按报告里的写法读成"分"（金额是两位小数的数值格）。
fn money_cents(data: &Data) -> i64 {
    let text = cell_text(data);
    hr_domain::money::parse_cents(&text)
        .expect("报告里的金额写法有效")
        .expect("报告里的金额不是空格")
}

/// calamine 的单元格转文字（和引擎读输入同一套）。
fn cell_text(data: &Data) -> String {
    match data {
        Data::Empty => String::new(),
        Data::String(text) => text.trim().to_string(),
        Data::Int(number) => number.to_string(),
        Data::Float(number) => {
            if number.fract() == 0.0 && number.abs() < 1e15 {
                format!("{}", *number as i64)
            } else {
                number.to_string()
            }
        }
        other => other.to_string(),
    }
}

/// 验收第 2 条：连续两个月、带了扣除与期初数，第二个月（以及第一个月）的 R 和历史一致。
#[test]
fn two_months_with_deductions_match_including_tax_column() {
    let dir = TempDir::new("two_months");
    let march = dir.path().join("3月工资.xlsx");
    let april = dir.path().join("4月工资.xlsx");
    let deductions_path = dir.path().join("扣除与期初数.xlsx");
    let mut march_lines = three_lines();
    let mut april_lines = three_lines();
    write_history_sheet(&march, &march_lines);
    write_history_sheet(&april, &april_lines);
    sample_deductions(&deductions_path);

    let sheets = |march_path: &Path, april_path: &Path| {
        vec![
            sheet_input(march_path, "2026-03", None),
            sheet_input(april_path, "2026-04", None),
        ]
    };
    // 第一遍：拿两个月的系统值
    let first = reconcile_input(
        dir.path().join("第一遍").as_path(),
        sheets(&march, &april),
        Some(&deductions_path),
        None,
    );
    let summary = engine::run(&first).expect("第一遍对账跑通");
    assert_eq!(summary.months.len(), 2);
    assert!(
        summary
            .given_inputs
            .iter()
            .any(|line| line.contains("扣除与期初数")),
        "给了①时输入清单里要有它：{:?}",
        summary.given_inputs
    );
    let march_view = payroll_of(&summary.db_dir, PayMonth::parse("2026-03").unwrap());
    let april_view = payroll_of(&summary.db_dir, PayMonth::parse("2026-04").unwrap());

    // 第二遍：R 也回填——带了①，两个月的 R 都应当和历史一致
    refill_from_view(&mut march_lines, &march_view, ' ');
    refill_from_view(&mut april_lines, &april_view, ' ');
    write_history_sheet(&march, &march_lines);
    write_history_sheet(&april, &april_lines);
    let second = reconcile_input(
        dir.path().join("第二遍").as_path(),
        sheets(&march, &april),
        Some(&deductions_path),
        None,
    );
    let summary = engine::run(&second).expect("第二遍对账跑通");
    assert_eq!(summary.months.len(), 2);
    for month in &summary.months {
        assert!(
            month.passed_with_tax(),
            "{} 含 R 列也应当一致，差异是：{:?}",
            month.month.display(),
            month.diffs
        );
        assert!(
            month.diffs.is_empty(),
            "{} 不应有任何差异：{:?}",
            month.month.display(),
            month.diffs
        );
    }
    // 第二个月的税款所属期是"按规则带出"（没有发薪日规则 → 计划发放日期是下月 1 日 → 下一个月）
    assert_eq!(summary.months[0].tax_source, engine::TaxSource::Derived);
    assert_eq!(
        summary.months[0].tax_period.display(),
        "2026-04",
        "2026-03 的工资，税款所属期按计划发放日期（下月 1 日）落在 2026-04"
    );
    assert_eq!(summary.months[1].tax_period.display(), "2026-05");
}

/// 验收第 4 条：重名又没有对照表时报错停下。
#[test]
fn duplicate_names_without_name_map_fail() {
    let dir = TempDir::new("dup_names");
    let history_path = dir.path().join("3月工资.xlsx");
    let mut lines = three_lines();
    // 第三个人也用"测试乙"的名字
    lines[2].name = "测试乙";
    write_history_sheet(&history_path, &lines);
    let input = reconcile_input(
        dir.path(),
        vec![sheet_input(&history_path, "2026-03", None)],
        None,
        None,
    );
    let error = engine::run(&input).expect_err("重名要报错停下");
    assert!(error.contains("测试乙"), "报错要写出重名的姓名：{error}");
    assert!(error.contains("重复"), "报错要说清是重复：{error}");
    // 临时库不应该留下来（错误发生在读文件阶段，还没建库）
    assert!(
        !dir.path().join(args::TEMP_DB_DIR).exists(),
        "报错时不要建临时库"
    );
}

/// 验收第 5 条：同一个月份给了两份、月份不连续时报错停下，缺月要说明缺哪几个月。
#[test]
fn duplicate_month_and_month_gap_fail() {
    let dir = TempDir::new("gap");
    let march = dir.path().join("3月工资.xlsx");
    let april = dir.path().join("4月工资.xlsx");
    let june = dir.path().join("6月工资.xlsx");
    let lines = three_lines();
    write_history_sheet(&march, &lines);
    write_history_sheet(&april, &lines);
    write_history_sheet(&june, &lines);

    // 同一个月份两份
    let input = reconcile_input(
        dir.path().join("重复月份").as_path(),
        vec![
            sheet_input(&march, "2026-03", None),
            sheet_input(&april, "2026-03", None),
        ],
        None,
        None,
    );
    let error = engine::run(&input).expect_err("同一月份两份要报错");
    assert!(
        error.contains("两份"),
        "报错要说清同一月份给了两份：{error}"
    );
    assert!(error.contains("2026-03"));

    // 中间缺月：3 月和 6 月之间缺 4、5 月
    let input = reconcile_input(
        dir.path().join("缺月").as_path(),
        vec![
            sheet_input(&march, "2026-03", None),
            sheet_input(&june, "2026-06", None),
        ],
        None,
        None,
    );
    let error = engine::run(&input).expect_err("缺月要报错");
    assert!(error.contains("不连续"), "报错要说清月份不连续：{error}");
    assert!(error.contains("2026-04"), "要写出缺的是哪几个月：{error}");
    assert!(error.contains("2026-05"), "要写出缺的是哪几个月：{error}");
}

/// 验收第 6 条：命令行给了税款所属期时建月份用给的那个；没给时和按规则带出的一致
/// （没有发薪日规则 → 计划发放日期取下月 1 日 → 税款所属期落在下一个月）；
/// 给的税款所属期比前一个工资月份还早时报错停下。
#[test]
fn tax_period_from_cli_is_used_and_derived_matches_the_rule() {
    let dir = TempDir::new("tax_period");
    let history_path = dir.path().join("3月工资.xlsx");
    let lines = three_lines();
    write_history_sheet(&history_path, &lines);

    // 给了：建月份用给的那个
    let given_dir = dir.path().join("给了");
    let input = reconcile_input(
        given_dir.as_path(),
        vec![sheet_input(&history_path, "2026-03", Some("2026-03"))],
        None,
        None,
    );
    let summary = engine::run(&input).expect("给了税款所属期要跑通");
    assert_eq!(summary.months[0].tax_source, engine::TaxSource::Given);
    assert_eq!(summary.months[0].tax_period.display(), "2026-03");
    let (service, _) = HrService::open(&summary.db_dir, BY).expect("打开临时库");
    let periods = service.pay_periods().expect("读月份");
    assert_eq!(periods.len(), 1);
    assert_eq!(
        periods[0].tax_period.display(),
        "2026-03",
        "create_period 用的税款所属期要写进库里"
    );
    drop(service);

    // 没给：按规则带出（无发薪日 → 下月 1 日 → 下一个月）
    let derived_dir = dir.path().join("没给");
    let input = reconcile_input(
        derived_dir.as_path(),
        vec![sheet_input(&history_path, "2026-03", None)],
        None,
        None,
    );
    let summary = engine::run(&input).expect("没给税款所属期要跑通");
    assert_eq!(summary.months[0].tax_source, engine::TaxSource::Derived);
    assert_eq!(
        summary.months[0].tax_period.display(),
        "2026-04",
        "按规则带出的税款所属期 = 计划发放日期（下月 1 日）所在的月"
    );

    // 给的比前一个工资月份还早：报错并写出是哪两个月份
    let april = dir.path().join("4月工资.xlsx");
    write_history_sheet(&april, &lines);
    let input = reconcile_input(
        dir.path().join("早的税款所属期").as_path(),
        vec![
            sheet_input(&history_path, "2026-03", None),
            sheet_input(&april, "2026-04", Some("2025-12")),
        ],
        None,
        None,
    );
    let error = engine::run(&input).expect_err("税款所属期早于前一个工资月份要报错");
    assert!(error.contains("2026-04"), "要写出是哪两个月份：{error}");
    assert!(error.contains("2026-03"), "要写出是哪两个月份：{error}");
    assert!(error.contains("还早"), "要说明问题：{error}");
}

/// 验收第 7 条：没给对照表时按姓名认人，① 里对不上人的行列进"没对上的人"；
/// 有对照表时按工号认人，历史表里有对照表外的人报错停下、① 的工号对不上也报错停下。
#[test]
fn people_matching_by_name_and_by_name_map() {
    let dir = TempDir::new("matching");
    let history_path = dir.path().join("3月工资.xlsx");
    // 干净的①（只有对账月份里有的人）和带外人的①（多一个对账月份里没有的人）
    let clean_deductions = dir.path().join("扣除与期初数.xlsx");
    sample_deductions(&clean_deductions);
    let deductions_with_stranger = dir.path().join("扣除与期初数-带外人.xlsx");
    write_deductions_book(
        &deductions_with_stranger,
        &[
            ("E0001", "测试甲", "继续教育", "400.00", "2026-03", None),
            ("Z9999", "测试外人", "其他扣除", "100.00", "2026-01", None),
        ],
        &[],
    );
    let lines = three_lines();
    write_history_sheet(&history_path, &lines);

    // 没给 ②：按姓名认人，① 里的"测试外人"搁置进"没对上的人"，不报错
    let by_name_dir = dir.path().join("按姓名");
    let input = reconcile_input(
        by_name_dir.as_path(),
        vec![sheet_input(&history_path, "2026-03", None)],
        Some(&deductions_with_stranger),
        None,
    );
    let summary = engine::run(&input).expect("①里认不上的人不算错");
    let unmatched = &summary.months[0].unmatched;
    assert_eq!(unmatched.len(), 1, "只有①里的外人没对上");
    assert_eq!(unmatched[0].name, "测试外人");
    assert!(
        unmatched[0].reason.contains("离开") || unmatched[0].reason.contains("没有的人"),
        "原因要说明这是对账月份里没有的人：{}",
        unmatched[0].reason
    );
    // 认人方式写的是"按姓名"
    assert!(summary.by_name_recognized);
    // 没给 ② 时按行序编的工号进了临时库
    let (service, _) = HrService::open(&summary.db_dir, BY).expect("打开临时库");
    let first = service
        .employee_by_no("R0001")
        .expect("读临时库")
        .expect("按行序编的工号 R0001");
    assert_eq!(first.input.name, "测试甲");
    drop(service);

    // 有 ②：历史工资表按对照表换成工号登记
    let name_map_path = dir.path().join("名册.xlsx");
    sample_name_map(&name_map_path);
    let by_no_dir = dir.path().join("按工号");
    let input = reconcile_input(
        by_no_dir.as_path(),
        vec![sheet_input(&history_path, "2026-03", None)],
        Some(&clean_deductions),
        Some(&name_map_path),
    );
    let summary = engine::run(&input).expect("有②时要跑通");
    assert!(!summary.by_name_recognized);
    let (service, _) = HrService::open(&summary.db_dir, BY).expect("打开临时库");
    let first = service
        .employee_by_no("E0001")
        .expect("读临时库")
        .expect("有②时用对照表的工号");
    assert_eq!(first.input.name, "测试甲");
    drop(service);

    // 历史工资表里有对照表外的人：报错停下
    let mut with_stranger = three_lines();
    with_stranger.push(line("测试外人", "120,000.00", &[]));
    let stranger_path = dir.path().join("带外人的工资表.xlsx");
    write_history_sheet(&stranger_path, &with_stranger);
    let input = reconcile_input(
        dir.path().join("对照表外人").as_path(),
        vec![sheet_input(&stranger_path, "2026-03", None)],
        None,
        Some(&name_map_path),
    );
    let error = engine::run(&input).expect_err("历史表里有对照表外的人要报错");
    assert!(error.contains("测试外人"), "报错要点出是谁：{error}");
    assert!(error.contains("对照表"), "报错要说明和对照表有关：{error}");

    // 有 ② 时 ① 的工号在对照表里找不到：报错停下
    let input = reconcile_input(
        dir.path().join("①工号对不上").as_path(),
        vec![sheet_input(&history_path, "2026-03", None)],
        Some(&deductions_with_stranger),
        Some(&name_map_path),
    );
    let error = engine::run(&input).expect_err("①的工号对不上要报错");
    assert!(error.contains("Z9999"), "报错要点出是哪一行：{error}");
}

/// ③ 扣缴申报表本版不支持：带了 --agent-tax 时报"还不认得这个文件的格式"并停下（不建库）。
#[test]
fn agent_tax_is_reported_as_unsupported() {
    let dir = TempDir::new("agent_tax");
    let history_path = dir.path().join("3月工资.xlsx");
    let lines = three_lines();
    write_history_sheet(&history_path, &lines);
    let input = args::ReconcileInput {
        output_dir: dir.path().to_path_buf(),
        sheets: vec![sheet_input(&history_path, "2026-03", None)],
        deductions: None,
        name_map: None,
        agent_tax: Some(dir.path().join("申报.xlsx")),
    };
    let error = engine::run(&input).expect_err("带了③要停下");
    assert!(error.contains("还不认得"), "话术按交付分册 5.2.2：{error}");
    assert!(
        !dir.path().join(args::TEMP_DB_DIR).exists(),
        "停下时不要建临时库"
    );
}

/// 差异报告的"没对上的人"工作表：历史表里 E 列空着的人报错停下（年度薪酬是算薪必需的输入，
/// 规格的"缺薪酬标准"指系统侧；这里核对报错文字说得清是哪一行）。
#[test]
fn missing_annual_salary_stops_with_a_clear_message() {
    let dir = TempDir::new("no_annual");
    let history_path = dir.path().join("3月工资.xlsx");
    let mut lines = three_lines();
    lines[2].annual = "";
    write_history_sheet(&history_path, &lines);
    let input = reconcile_input(
        dir.path(),
        vec![sheet_input(&history_path, "2026-03", None)],
        None,
        None,
    );
    let error = engine::run(&input).expect_err("年度薪酬空着要停下");
    assert!(error.contains("年度薪酬"), "报错要说清哪一项：{error}");
}

/// 命令行解析：月份的写法、开关、同一个开关给两次；用法说明里写得出三个开关。
#[test]
fn command_line_parsing() {
    let usage = args::usage();
    assert!(usage.contains("--deductions"));
    assert!(usage.contains("--name-map"));
    assert!(usage.contains("--agent-tax"));
    assert!(usage.contains("YYYY-MM"));

    let argv: Vec<String> = [
        "出目录",
        "a.xlsx=2026-03",
        "b.xlsx=2026-04:2026-04",
        "--deductions",
        "ded.xlsx",
        "--name-map",
        "map.xlsx",
    ]
    .iter()
    .map(|text| text.to_string())
    .collect();
    let input = args::parse_args(&argv).expect("命令行能解析");
    assert_eq!(input.output_dir, PathBuf::from("出目录"));
    assert_eq!(input.sheets.len(), 2);
    assert_eq!(input.sheets[0].month.display(), "2026-03");
    assert!(input.sheets[0].tax_period.is_none());
    assert_eq!(input.sheets[1].tax_period.unwrap().display(), "2026-04");
    assert_eq!(
        input.deductions.as_deref(),
        Some(Path::new("ded.xlsx")),
        "①的文件"
    );
    assert_eq!(input.name_map.as_deref(), Some(Path::new("map.xlsx")));

    // 月份写错
    let argv = vec!["出目录".to_string(), "a.xlsx=2026年3月".to_string()];
    let error = args::parse_args(&argv).expect_err("月份认不出来要报错");
    assert!(error.contains("YYYY-MM"));

    // 开关缺值、开关给两次
    let argv = vec!["出目录".to_string(), "--deductions".to_string()];
    assert!(args::parse_args(&argv).is_err());
    let argv = vec![
        "出目录".to_string(),
        "--name-map".to_string(),
        "a.xlsx".to_string(),
        "--name-map".to_string(),
        "b.xlsx".to_string(),
    ];
    assert!(args::parse_args(&argv).is_err());

    // 一份工资表都没有
    let argv = vec!["出目录".to_string()];
    assert!(args::parse_args(&argv).is_err());
}
