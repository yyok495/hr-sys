//! 历史对账的主流程（WP40；交付分册 5.2.2 的步骤）：校验输入 → 建临时库 → 登记人与薪酬标准、
//! 扣除与期初数 → 逐月建月份、录手工项、计算、比较、封账（下个月的个税累计才带得过去）→ 出报告。
//!
//! 认人的两条路（交付分册 5.2.2）：
//! - 给了 ②：历史工资表按姓名经对照表换成工号登记；① 按**工号列**认人（姓名还要和 ② 对得上，
//!   对不上的行多半是拿错了文件，报错停下）；
//! - 没给 ②：临时库里的人按历史工资表的行序编工号（`R` 加四位流水），① 也按姓名认——对不上人的行
//!   不算错，列进报告的"没对上的人"（多半是对账月份之前就离开的人）。
//!
//! 差异的原因分类是交付分册 5.2.3 的那五种，工具按"取整 → 驻村补贴没加进应发 → 个税断链 → 补差 → 其他"
//! 的顺序给出**可能**的归因，最终由使用者在报告"说明"一栏裁定。

use std::collections::BTreeMap;
use std::path::PathBuf;

use hr_app::pay::view::{EntryChange, EntrySource, PayLineView, PayrollView};
use hr_app::{AppError, HrService};
use hr_domain::civil::Date;
use hr_domain::model::codes;
use hr_domain::model::{
    Department, DepartmentId, Employee, EmployeeId, EmployeeInput, ItemStatus, Unit, UnitId,
};
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    PayMethod, PayMonth, PayRule, SalaryStandard, SalaryStandardId, StandardSource, TaxDeduction,
    TaxDeductionId, TaxOpening, TaxOpeningId, TaxPeriod,
};
use hr_domain::pay_rule;

use super::args::{self, ReconcileInput, SheetInput};
use super::history;
use super::report;

/// 一个人在临时库里的样子：姓名是输入文件认人的钥匙，工号是库里认人的钥匙。
#[derive(Debug, Clone)]
struct Person {
    name: String,
    employee_no: String,
}

/// 要比较的一列：列字母、预置列名（使用者改过项目名时以库里的现名为准）、这一列对应的项目
/// （O 列是医疗基本险和大病医疗并起来的一列，相加）。
pub(crate) struct CompareColumn {
    pub(crate) letter: char,
    pub(crate) label: &'static str,
    pub(crate) item_codes: &'static [&'static str],
}

/// F～V 的比较列，字母和项目编码的对应照预置的导出列（与 `hr_app::pay::export` 同源，
/// 二期开发方案 3.4 锁定）。A～E、W 不比：序号、姓名、部门、身份证号是认人和输入，备注是文字。
pub(crate) const COMPARE_COLUMNS: &[CompareColumn] = &[
    CompareColumn {
        letter: 'F',
        label: "固定工资",
        item_codes: &[pay_item::FIXED_WAGE],
    },
    CompareColumn {
        letter: 'G',
        label: "预发绩效",
        item_codes: &[pay_item::ADVANCE_PERFORMANCE],
    },
    CompareColumn {
        letter: 'H',
        label: "考勤扣款",
        item_codes: &[pay_item::ATTENDANCE_DEDUCTION],
    },
    CompareColumn {
        letter: 'I',
        label: "驻村补贴",
        item_codes: &[pay_item::VILLAGE_ALLOWANCE],
    },
    CompareColumn {
        letter: 'J',
        label: "应发工资",
        item_codes: &[pay_item::GROSS_PAY],
    },
    CompareColumn {
        letter: 'K',
        label: "代扣养老",
        item_codes: &[pay_item::SOCIAL_PENSION],
    },
    CompareColumn {
        letter: 'L',
        label: "代扣其他单位养老",
        item_codes: &[pay_item::SOCIAL_PENSION_OTHER],
    },
    CompareColumn {
        letter: 'M',
        label: "代扣失业",
        item_codes: &[pay_item::SOCIAL_UNEMPLOYMENT],
    },
    CompareColumn {
        letter: 'N',
        label: "代扣其他单位失业",
        item_codes: &[pay_item::SOCIAL_UNEMPLOYMENT_OTHER],
    },
    CompareColumn {
        letter: 'O',
        label: "代扣医疗基本险",
        item_codes: &[pay_item::SOCIAL_MEDICAL, pay_item::SOCIAL_CRITICAL_ILLNESS],
    },
    CompareColumn {
        letter: 'P',
        label: "代缴公积金",
        item_codes: &[pay_item::SOCIAL_HPF],
    },
    CompareColumn {
        letter: 'Q',
        label: "代扣代缴社保公积金合计",
        item_codes: &[pay_item::SOCIAL_TOTAL],
    },
    CompareColumn {
        letter: 'R',
        label: "代扣个人所得税",
        item_codes: &[pay_item::INCOME_TAX],
    },
    CompareColumn {
        letter: 'S',
        label: "扣款合计",
        item_codes: &[pay_item::DEDUCTION_TOTAL],
    },
    CompareColumn {
        letter: 'T',
        label: "税后工资",
        item_codes: &[pay_item::AFTER_TAX],
    },
    CompareColumn {
        letter: 'U',
        label: "代扣工会经费",
        item_codes: &[pay_item::UNION_FEE],
    },
    CompareColumn {
        letter: 'V',
        label: "实发工资",
        item_codes: &[pay_item::NET_PAY],
    },
];

/// 手工项要录进系统的列：列字母 → 项目编码。O 列（医疗基本险 + 大病医疗）在历史表上是一格，
/// 全记到"代扣医疗基本险"：系统算 Q（合计）时两项相加、比较时也相加，拆不拆开不影响结果。
const MANUAL_COLUMNS: &[(char, &str)] = &[
    ('H', pay_item::ATTENDANCE_DEDUCTION),
    ('I', pay_item::VILLAGE_ALLOWANCE),
    ('K', pay_item::SOCIAL_PENSION),
    ('L', pay_item::SOCIAL_PENSION_OTHER),
    ('M', pay_item::SOCIAL_UNEMPLOYMENT),
    ('N', pay_item::SOCIAL_UNEMPLOYMENT_OTHER),
    ('O', pay_item::SOCIAL_MEDICAL),
    ('P', pay_item::SOCIAL_HPF),
];

/// 一处差异（报告"差异明细"的一行，也是自动测试核对的对象）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRowData {
    pub employee_no: String,
    pub name: String,
    /// 列字母（F～V）。
    pub column: char,
    /// 列名（预置项目或使用者改过的现名）。
    pub column_label: String,
    /// 历史值，单位"分"；历史表这格空着是 `None`。
    pub history_cents: Option<i64>,
    /// 系统值，单位"分"；系统没算出这一格是 `None`。
    pub system_cents: Option<i64>,
    /// 差额（系统 − 历史），单位"分"。
    pub diff_cents: i64,
    /// 可能的原因分类（交付分册 5.2.3 的五种之一）。
    pub reason: String,
}

/// 一个没对上的人（报告"没对上的人"的一行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmatchedRow {
    pub employee_no: String,
    pub name: String,
    /// 为什么没对上。
    pub reason: String,
}

/// 税款所属期的来源（报告首页逐月写明）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaxSource {
    /// 命令行给的。
    Given,
    /// 按发薪规则带出（规则里没有发薪日时按工资月份下一个月的 1 日算）。
    Derived,
}

impl TaxSource {
    /// 报告和屏幕汇总里的话。
    pub fn text(self) -> &'static str {
        match self {
            TaxSource::Given => "命令行给的",
            TaxSource::Derived => "按发薪规则带出",
        }
    }
}

/// 一个月的对账结果。
#[derive(Debug, Clone)]
pub struct MonthSummary {
    pub month: PayMonth,
    pub tax_period: TaxPeriod,
    pub tax_source: TaxSource,
    /// 参与比较的人数（两边对上的）。
    pub person_count: usize,
    /// 比较了多少格（对上的人 × 比较列数）。
    pub compared_cells: usize,
    /// 差异处数（含 R 列）。
    pub diff_count: usize,
    /// 差异处数（除 R 列——拿不到①时"个税断链"不计入判定的那种口径）。
    pub diff_count_excl_tax: usize,
    /// 报告文件的路径。
    pub report_path: PathBuf,
    pub diffs: Vec<DiffRowData>,
    pub unmatched: Vec<UnmatchedRow>,
}

impl MonthSummary {
    /// 含 R 列的判定。
    pub fn passed_with_tax(&self) -> bool {
        self.diff_count == 0
    }

    /// 除 R 列的判定。
    pub fn passed_without_tax(&self) -> bool {
        self.diff_count_excl_tax == 0
    }

    /// 按原因分类的差异计数。
    pub fn counts_by_reason(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for diff in &self.diffs {
            *counts.entry(diff.reason.clone()).or_insert(0) += 1;
        }
        counts
    }

    /// 按列的差异计数。
    pub fn counts_by_column(&self) -> BTreeMap<char, usize> {
        let mut counts = BTreeMap::new();
        for diff in &self.diffs {
            *counts.entry(diff.column).or_insert(0) += 1;
        }
        counts
    }
}

/// 一次对账的全部结果。
#[derive(Debug, Clone)]
pub struct RunSummary {
    /// 各月的结果，按工资月份从早到晚。
    pub months: Vec<MonthSummary>,
    /// 临时库的目录（建在输出目录下）。
    pub db_dir: PathBuf,
    /// 这次给了哪些输入、缺了哪些（报告首页写明）。
    pub given_inputs: Vec<String>,
    pub missing_inputs: Vec<String>,
    /// 认人方式：真 = 按姓名（没给 ②），假 = 按对照表的工号。
    pub by_name_recognized: bool,
}

/// 整数"分"变成 `1234.40` 这样的文字（给服务层解析；全程不用浮点）。
fn cents_to_text(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.abs();
    format!("{sign}{}.{:02}", abs / 100, abs % 100)
}

/// 服务层的错误变成一句给使用者看的话。
fn error_text(error: AppError) -> String {
    error.to_string()
}

/// 工资月份的下一个月的 1 日（发薪规则里没有发薪日时的计划发放日期；交付分册 5.2.2）。
fn next_month_first_day(month: PayMonth) -> Result<Date, String> {
    let next = month.next().ok_or_else(|| {
        format!(
            "工资月份 {} 的下一个月超出了日期范围，没法安排计划发放日期",
            month.display()
        )
    })?;
    next.0.first_day().ok_or_else(|| {
        format!(
            "工资月份 {} 的下一个月的 1 日超出了日期范围",
            month.display()
        )
    })
}

/// 检查输入：月份不重复、连续，给定的税款所属期不早于前一个工资月份。
/// `sheets` 要先按工资月份从早到晚排好。
fn validate_sheets(sheets: &[(SheetInput, Vec<history::HistoryRow>)]) -> Result<(), String> {
    for pair in sheets.windows(2) {
        let (left, right) = (&pair[0].0, &pair[1].0);
        if left.month == right.month {
            return Err(format!(
                "同一个工资月份 {} 给了两份（{} 和 {}）；对账一次只吃一份",
                left.month.display(),
                left.path.display(),
                right.path.display()
            ));
        }
        // 连续性：个税是按税款所属期累计的，中间缺一个月，后面每个月的 R 都对不上
        let next = left
            .month
            .next()
            .ok_or_else(|| format!("工资月份 {} 的下一个月超出范围", left.month.display()))?;
        if next != right.month {
            let mut missing = Vec::new();
            let mut cursor = Some(next);
            while let Some(month) = cursor {
                if month >= right.month {
                    break;
                }
                missing.push(month.display());
                cursor = month.next();
            }
            return Err(format!(
                "工资月份不连续：{} 和 {} 之间缺了 {}；个税是累计的，缺一个月后面都对不上，请把缺的月份补齐再对",
                left.month.display(),
                right.month.display(),
                missing.join("、")
            ));
        }
        // 命令行给的税款所属期早于前一个工资月份：正常的发放不会是这个顺序，多半是写错了。
        // 这是对命令行输入的技术检查（交付分册 5.2.2）；按规则带出来的税款所属期由服务层在建月份时把关
        if let Some(tax) = right.tax_period
            && tax.0 < left.month.0
        {
            return Err(format!(
                "{} 的税款所属期 {} 比前一个工资月份 {} 还早（后面的月份归到了更早的期）；正常的发放不会是这个顺序，请核对命令行",
                right.month.display(),
                tax.display(),
                left.month.display()
            ));
        }
    }
    Ok(())
}

/// 认人的结果。给了 ② 又认不上是硬错误（多半拿错了文件，整个对账停下）；
/// 没给 ② 认不上是软错误（这个人不参与对账，列进"没对上的人"）。
enum MatchError {
    /// 说清原因，整个对账停下。
    Hard(String),
    /// 说清原因，这个人搁置（进"没对上的人"）。
    Soft(String),
}

/// 对账人名 → 临时库员工的登记表：给了 ② 的按对照表给工号，没给的按行序编（`R` 加四位流水）。
struct PersonRegistry {
    by_name: BTreeMap<String, Person>,
    next_sequence: u32,
}

impl PersonRegistry {
    /// 从一份姓名–工号对照表起（给了 ② 时）。
    fn from_name_map(map: &history::NameMap) -> Self {
        Self {
            by_name: map
                .by_name
                .iter()
                .map(|(name, no)| {
                    (
                        name.clone(),
                        Person {
                            name: name.clone(),
                            employee_no: no.clone(),
                        },
                    )
                })
                .collect(),
            next_sequence: 1,
        }
    }

    /// 没给 ② 时从空表起。
    fn empty() -> Self {
        Self {
            by_name: BTreeMap::new(),
            next_sequence: 1,
        }
    }

    /// 认一个人：认不出时说明原因（软 / 硬由有没有 ② 决定，见 [`MatchError`]）。
    fn person_for(
        &mut self,
        name: &str,
        name_map: Option<&history::NameMap>,
        file_text: &str,
        row_no: u32,
    ) -> Result<Person, MatchError> {
        if let Some(person) = self.by_name.get(name) {
            return Ok(person.clone());
        }
        if name_map.is_some() {
            return Err(MatchError::Hard(format!(
                "{file_text} 第 {row_no} 行的姓名「{name}」不在姓名–工号对照表里；对照表里没有的人认不出工号，请把它补进对照表（对账月份里已经离开的人也要补）"
            )));
        }
        // 没给 ②：按行序编工号。`R` 是 reconcile 的记号，四位流水在一次对账里够用
        let employee_no = format!("R{:04}", self.next_sequence);
        self.next_sequence += 1;
        let person = Person {
            name: name.to_string(),
            employee_no,
        };
        self.by_name.insert(name.to_string(), person.clone());
        Ok(person)
    }

    /// 姓名 → 工号（报告配"逐人逐项"用）。
    fn name_to_no(&self) -> BTreeMap<String, String> {
        self.by_name
            .iter()
            .map(|(name, person)| (name.clone(), person.employee_no.clone()))
            .collect()
    }
}

/// ① 的行认人（交付分册 5.2.2"认人"那一条）：给了 ② 按**工号列**认、姓名还要对得上
/// （对不上是硬错误）；没给 ② 按姓名认，认不上是软错误（搁置）。
fn match_input_person(
    employee_no_text: &str,
    name: &str,
    registry: &PersonRegistry,
    name_map: Option<&history::NameMap>,
    row_no: u32,
) -> Result<Person, MatchError> {
    if let Some(map) = name_map {
        let no = employee_no_text.trim();
        let Some(expected_name) = map.by_no.get(no) else {
            return Err(MatchError::Hard(format!(
                "① 文件第 {row_no} 行（{name}）的工号「{no}」在姓名–工号对照表里找不到；多半是拿错了文件，请核对"
            )));
        };
        if expected_name != name {
            return Err(MatchError::Hard(format!(
                "① 文件第 {row_no} 行的工号「{no}」在对照表里是「{expected_name}」，和这一行的姓名「{name}」对不上；多半是拿错了文件，请核对"
            )));
        }
        return registry.by_name.get(name).cloned().ok_or_else(|| {
            MatchError::Hard(format!(
                "① 文件第 {row_no} 行的「{name}」没有在临时库里登记过（历史工资表里没有这个人）"
            ))
        });
    }
    // 没给 ②：① 的工号列不看，按姓名认
    match registry.by_name.get(name).cloned() {
        Some(person) => Ok(person),
        None => Err(MatchError::Soft(
            "① 里有而这次对账的月份里没有的人（多半是对账之前就离开了）".to_string(),
        )),
    }
}

/// 运行一次对账。出错时的话直接可以显示给使用者（各步报错都写清了是哪份文件、哪个月）。
pub fn run(input: &ReconcileInput) -> Result<RunSummary, String> {
    // ③ 的导出格式没有样例（交付分册 5.2.2 的问题 24），本版不支持：不建库、不跑，直接说明
    if let Some(path) = &input.agent_tax {
        return Err(format!(
            "还不认得这个文件的格式（{}）：扣缴申报表的「姓名」「证件号码」「应预扣预缴税额」三列的表头文字要拿到样例才能定下来（交付分册 5.2.2 的问题 24）；本版先不支持 --agent-tax，请去掉它再跑，R 列改和历史表的 R 列比",
            path.display()
        ));
    }

    args::ensure_output_dir(&input.output_dir)?;

    // ---------- 读文件 ----------
    let mut sheets_with_rows: Vec<(SheetInput, Vec<history::HistoryRow>)> = Vec::new();
    for sheet in &input.sheets {
        let rows = history::read_history_sheet(&sheet.path, sheet.month)?;
        sheets_with_rows.push((sheet.clone(), rows));
    }
    // 月份可以不按顺序给：按工资月份从早到晚处理
    sheets_with_rows.sort_by_key(|(sheet, _)| sheet.month);
    validate_sheets(&sheets_with_rows)?;

    let name_map = match &input.name_map {
        Some(path) => Some(history::read_name_map(path)?),
        None => None,
    };
    let deductions = match &input.deductions {
        Some(path) => Some(history::read_deductions(path)?),
        None => None,
    };

    // ---------- 建临时库 ----------
    let db_dir = input.output_dir.join(args::TEMP_DB_DIR);
    if db_dir.exists() {
        return Err(format!(
            "临时库的目录（{}）已经有了：那是上一次对账留下的库，不能往里续着算（个税的累计会错位）。确认不要了就整个删掉这个目录再跑",
            db_dir.display()
        ));
    }
    std::fs::create_dir_all(&db_dir)
        .map_err(|error| format!("建不了临时库目录（{}）：{error}", db_dir.display()))?;
    let (service, _) =
        HrService::open(&db_dir, "对账工具").map_err(|error| format!("建临时库失败：{error}"))?;

    // ---------- 报告首页的输入清单 ----------
    let given_inputs = [
        input
            .deductions
            .is_some()
            .then(|| "① 扣除与期初数的表".to_string()),
        input
            .name_map
            .is_some()
            .then(|| "② 姓名–工号对照表".to_string()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    let mut missing_inputs = Vec::new();
    if deductions.is_none() {
        missing_inputs.push(
            "① 扣除与期初数的表（--deductions）：没有它 R 列对不了，只能报「个税断链」".to_string(),
        );
    }
    if name_map.is_none() {
        missing_inputs
            .push("② 姓名–工号对照表（--name-map）：没有它各份文件都按姓名认人".to_string());
    }
    // ③ 无论给没给都要写明：本版不支持，R 列和历史表的 R 列比
    missing_inputs
        .push("③ 扣缴申报表（--agent-tax）：本版不支持（拿不到样例、表头文字定不下来），R 列没有和扣缴申报表比".to_string());

    prepare_department(&service)?;

    // ---------- 填参数（交付分册 5.2.2 第 3 步：参考值，对账前按参数确认表核对过） ----------
    // 预置清单里带参考值的键各存一版，从最早的对账月份起生效；没有参考值的（发薪日两项）不存——
    // 税款所属期照交付分册的办法按"计划发放日期取工资月份下一个月的 1 日"带出
    let first_month = sheets_with_rows
        .first()
        .map(|(sheet, _)| sheet.month)
        .expect("上面校验过至少一份工资表");
    for spec in pay_rule::RULES {
        if let Some(value) = pay_rule::default_value(spec.key)
            && !value.is_empty()
        {
            service
                .save_pay_rule(spec.key, first_month.0, value, "历史对账：预置参考值")
                .map_err(error_text)?;
        }
    }

    // ---------- 登记人（按月份顺序、行序，行序编的工号才稳定） ----------
    let mut registry = match &name_map {
        Some(map) => PersonRegistry::from_name_map(map),
        None => PersonRegistry::empty(),
    };
    for (sheet, rows) in &sheets_with_rows {
        for row in rows {
            let file_text = sheet.path.display().to_string();
            registry
                .person_for(&row.name, name_map.as_ref(), &file_text, row.row_no)
                .map_err(|error| match error {
                    MatchError::Hard(text) => text,
                    MatchError::Soft(text) => text,
                })?;
        }
    }
    for (_sheet, rows) in &sheets_with_rows {
        for row in rows {
            let Some(person) = registry.by_name.get(&row.name) else {
                return Err(format!("内部错误：「{}」没有进登记表", row.name));
            };
            // 同一个人在好几个月的表里都有：登记过就不再登记（工号撞上的报错在 register_person 里）
            if service
                .employee_by_no(&person.employee_no)
                .map_err(error_text)?
                .is_some()
            {
                continue;
            }
            register_person(&service, person)?;
        }
    }

    // ---------- 存扣除记录与期初累计数；① 里认不上的人进"没对上的人" ----------
    let mut input_unmatched: Vec<UnmatchedRow> = Vec::new();
    if let Some(book) = &deductions {
        input_unmatched.extend(save_deductions(
            &service,
            book,
            &registry,
            name_map.as_ref(),
        )?);
        input_unmatched.extend(save_openings(&service, book, &registry, name_map.as_ref())?);
    }

    // ---------- 这次对账用的参数和版本（报告首页写明） ----------
    let rules: Vec<PayRule> = service
        .pay_rules()
        .map_err(error_text)?
        .into_iter()
        .flat_map(|view| view.versions)
        .collect();
    let rules_note = format!(
        "参考参数（工资规则的预置参考值，工资月份 {} 起）：{} 个键；程序版本 {}",
        sheets_with_rows
            .first()
            .map(|(sheet, _)| sheet.month.display())
            .unwrap_or_default(),
        rules.len(),
        env!("CARGO_PKG_VERSION")
    );

    // ---------- 逐月建账、算账、比较、封账 ----------
    let mut summaries: Vec<MonthSummary> = Vec::new();
    for (index, (sheet, rows)) in sheets_with_rows.iter().enumerate() {
        // ① 里认不上的人放进第一个月的报告（他们在任何一个月都不参与比较）
        let extra_unmatched = if index == 0 {
            input_unmatched.clone()
        } else {
            Vec::new()
        };
        let summary = reconcile_month(
            &service,
            sheet,
            rows,
            &registry,
            input,
            &given_inputs,
            &missing_inputs,
            &rules_note,
            extra_unmatched,
        )?;
        summaries.push(summary);
    }

    report::print_overview(&summaries, &given_inputs, &missing_inputs);
    Ok(RunSummary {
        months: summaries,
        db_dir,
        given_inputs,
        missing_inputs,
        by_name_recognized: name_map.is_none(),
    })
}

/// 准备一个放对账人的部门（临时库是空的：一个单位、一个部门）。
fn prepare_department(service: &HrService) -> Result<(), String> {
    let unit_id = match service.units().map_err(error_text)?.first() {
        Some(unit) => unit.id,
        None => {
            let mut unit = Unit {
                id: UnitId(0),
                code: "RECON".to_string(),
                name: "对账临时单位".to_string(),
                short_name: "对账".to_string(),
                sort_order: 1,
                status: ItemStatus::Active,
            };
            service.save_unit(&mut unit).map_err(error_text)?;
            unit.id
        }
    };
    let mut department = Department {
        id: DepartmentId(0),
        unit_id,
        parent_id: None,
        code: "RECON".to_string(),
        name: DEPARTMENT_NAME.to_string(),
        sort_order: 1,
        status: ItemStatus::Active,
    };
    service
        .save_department(&mut department)
        .map_err(error_text)?;
    Ok(())
}

/// 对账部门的名称（登记人和找部门都用它）。
const DEPARTMENT_NAME: &str = "对账临时部门";

/// 登记一个人。历史工资表里只有姓名：证件类型用"其他"（不做身份证校验位检查）、号码放占位文字
/// （不写任何真实号码；对账全程用不到它），入职日期放一个很早的固定日期——历史表里没有入职日期，
/// 放固定早日期保证这个人每个对账月份都在职、都进名单；"月中入职要折算"的情形对不出来，这是
/// 对账工具的已知限制（交付分册 5.2.1 第 3 条要使用者另外核对档案）。
fn register_person(service: &HrService, person: &Person) -> Result<(), String> {
    if service
        .employee_by_no(&person.employee_no)
        .map_err(error_text)?
        .is_some()
    {
        // 对照表里的工号撞了已登记的人：停（正常流程到不了这里，registry 按姓名去重过）
        return Err(format!(
            "工号「{}」在临时库里已经有档案，对照表里的工号和已登记的人撞了，请核对",
            person.employee_no
        ));
    }
    let entry_day = Date::new(2000, 1, 1)
        .map_err(|error| format!("内部错误：占位的入职日期建不出来：{error}"))?;
    let department_id = service
        .departments()
        .map_err(error_text)?
        .into_iter()
        .find(|department| department.name == DEPARTMENT_NAME)
        .map(|department| department.id)
        .ok_or_else(|| "内部错误：对账临时部门没有建出来".to_string())?;
    let input = EmployeeInput {
        employee_no: person.employee_no.clone(),
        name: person.name.clone(),
        id_type: Some("other".to_string()),
        // 占位的证件号不是任何人的真实号码：临时库只用它保证证件号不重复、档案存得下
        id_number: format!("RECON{}", person.employee_no),
        category_code: Some("staff".to_string()),
        employment_status: codes::status::ON_DUTY.to_string(),
        company_entry_date: Some(entry_day),
        first_entry_date: Some(entry_day),
        department_id: Some(department_id),
        ..EmployeeInput::default()
    };
    let mut employee = Employee::new(input);
    service.save_employee(&mut employee).map_err(error_text)?;
    Ok(())
}

/// 按工号找临时库里的员工编号。
fn employee_id_by_no(service: &HrService, employee_no: &str) -> Result<EmployeeId, String> {
    service
        .employee_by_no(employee_no)
        .map_err(error_text)?
        .map(|employee| employee.id)
        .ok_or_else(|| {
            format!("临时库里找不到工号「{employee_no}」的档案（内部错误，登记应该已经完成）")
        })
}

/// 把①的扣除记录存进临时库（逐条走服务层的保存用例，校验和日志都过一遍）。
/// 返回认不上、搁置的人（没给 ② 时才可能有）。
fn save_deductions(
    service: &HrService,
    book: &history::DeductionsBook,
    registry: &PersonRegistry,
    name_map: Option<&history::NameMap>,
) -> Result<Vec<UnmatchedRow>, String> {
    let mut skipped = Vec::new();
    for line in &book.deductions {
        let person = match match_input_person(
            &line.employee_no_text,
            &line.name,
            registry,
            name_map,
            line.row_no,
        ) {
            Ok(person) => person,
            Err(MatchError::Hard(text)) => return Err(text),
            Err(MatchError::Soft(reason)) => {
                skipped.push(UnmatchedRow {
                    employee_no: String::new(),
                    name: line.name.clone(),
                    reason,
                });
                continue;
            }
        };
        let kind_code = deduction_kind_code(&line.kind_name).ok_or_else(|| {
            format!(
                "① 文件里「{SHEET}」工作表第 {} 行（{}）的扣除项目「{}」不在系统字典「扣除项目」的取值里（子女教育、3 岁以下婴幼儿照护、继续教育、住房贷款利息、住房租金、赡养老人、其他扣除），请改这一行",
                line.row_no,
                line.name,
                line.kind_name
            )
        })?;
        let mut record = TaxDeduction {
            id: TaxDeductionId(0),
            employee_id: employee_id_by_no(service, &person.employee_no)?,
            kind: kind_code.to_string(),
            amount_cents: line.amount_cents,
            start_month: line.start_month,
            end_month: line.end_month,
            note: "历史对账录入".to_string(),
            voided: false,
        };
        service
            .save_tax_deduction(&mut record)
            .map_err(error_text)?;
    }
    Ok(skipped)
}

/// ①「扣除记录」工作表的名字（报错时引用）。
const SHEET: &str = history::SHEET_DEDUCTIONS;

/// 把①的期初累计数存进临时库（按纳税年度分组，一年存一次）。返回认不上、搁置的人。
fn save_openings(
    service: &HrService,
    book: &history::DeductionsBook,
    registry: &PersonRegistry,
    name_map: Option<&history::NameMap>,
) -> Result<Vec<UnmatchedRow>, String> {
    let mut skipped = Vec::new();
    let mut by_year: BTreeMap<i16, Vec<TaxOpening>> = BTreeMap::new();
    for line in &book.openings {
        let person = match match_input_person(
            &line.employee_no_text,
            &line.name,
            registry,
            name_map,
            line.row_no,
        ) {
            Ok(person) => person,
            Err(MatchError::Hard(text)) => return Err(text),
            Err(MatchError::Soft(reason)) => {
                skipped.push(UnmatchedRow {
                    employee_no: String::new(),
                    name: line.name.clone(),
                    reason,
                });
                continue;
            }
        };
        by_year
            .entry(line.as_of_month.tax_year())
            .or_default()
            .push(TaxOpening {
                id: TaxOpeningId(0),
                employee_id: employee_id_by_no(service, &person.employee_no)?,
                tax_year: line.as_of_month.tax_year(),
                as_of_month: line.as_of_month,
                cumulative_income_cents: line.cumulative_income_cents,
                cumulative_special_deduction_cents: line.cumulative_special_deduction_cents,
                cumulative_extra_deduction_cents: line.cumulative_extra_deduction_cents,
                cumulative_tax_cents: line.cumulative_tax_cents,
                months_employed: line.months_employed,
                // 来源和界面上"从文件导入"的记号一致
                source: "imported".to_string(),
                note: "历史对账录入".to_string(),
            });
    }
    for (tax_year, rows) in by_year {
        service
            .save_tax_openings(tax_year, rows)
            .map_err(error_text)?;
    }
    Ok(skipped)
}

/// 字典「扣除项目」的预置名称 → 编码（预置的七个取值，`hr_app::seed` 同源）。
fn deduction_kind_code(name: &str) -> Option<&'static str> {
    let cleaned = name.replace(' ', "");
    // 带"3 岁"的取值里有一个半角空格，比对前把空白去掉
    match cleaned.as_str() {
        "子女教育" => Some("child_education"),
        "3岁以下婴幼儿照护" => Some("infant_care"),
        "继续教育" => Some("continuing_education"),
        "住房贷款利息" => Some("housing_loan"),
        "住房租金" => Some("housing_rent"),
        "赡养老人" => Some("elderly_support"),
        "其他扣除" => Some("other"),
        _ => None,
    }
}

/// 对一个月：登记标准 → 建月份 → 录手工项 → 计算 → 比较 → 封账 → 写报告。
#[allow(clippy::too_many_arguments)]
fn reconcile_month(
    service: &HrService,
    sheet: &SheetInput,
    rows: &[history::HistoryRow],
    registry: &PersonRegistry,
    input: &ReconcileInput,
    given_inputs: &[String],
    missing_inputs: &[String],
    rules_note: &str,
    extra_unmatched: Vec<UnmatchedRow>,
) -> Result<MonthSummary, String> {
    let month = sheet.month;

    // 1. 薪酬标准：和历史表同额（E 变了的月份存新的一段，前面的段由服务层自动截止到上一个月）
    for row in rows {
        let person = registry
            .by_name
            .get(&row.name)
            .ok_or_else(|| format!("内部错误：{} 的「{}」没有登记", month.display(), row.name))?;
        let employee_id = employee_id_by_no(service, &person.employee_no)?;
        let current = service
            .current_salary_standard(employee_id, month)
            .map_err(error_text)?;
        if current.map(|standard| standard.amount_cents) != Some(row.annual_cents) {
            let mut standard = SalaryStandard {
                id: SalaryStandardId(0),
                employee_id,
                method: PayMethod::Annual,
                effective_from: month.0,
                effective_to: None,
                amount_cents: row.annual_cents,
                source: StandardSource::Manual,
                note: "历史对账录入".to_string(),
                voided: false,
            };
            service
                .save_salary_standard(&mut standard)
                .map_err(error_text)?;
        }
    }

    // 2. 税款所属期与计划发放日期：给了用给的，没给按发薪规则带出（规则里没有发薪日时，
    //    计划发放日期取工资月份下一个月的 1 日）
    let rules: Vec<PayRule> = service
        .pay_rules()
        .map_err(error_text)?
        .into_iter()
        .flat_map(|view| view.versions)
        .collect();
    let payday = pay_rule::resolve_payday(&rules, month).map_err(|error| error.message)?;
    let pay_date = match pay_rule::default_pay_date(payday.as_ref(), month) {
        Some(date) => date,
        None => next_month_first_day(month)?,
    };
    let (tax_period, tax_source) = match sheet.tax_period {
        Some(tax) => (tax, TaxSource::Given),
        None => (TaxPeriod::of(pay_date), TaxSource::Derived),
    };

    // 3. 建月份（税款所属期作为 create_period 的第三个参数传进去；计划发放日期只是临时库里的一个日期）
    service
        .create_period(month, pay_date, Some(tax_period))
        .map_err(|error| format!("建 {} 的工资表失败：{error}", month.display()))?;

    // 4. 手工项：H、I、K～P 按历史表照录（金额的文字交给服务层解析、取整）
    let mut changes: Vec<EntryChange> = Vec::new();
    for row in rows {
        let person = registry
            .by_name
            .get(&row.name)
            .ok_or_else(|| format!("内部错误：{} 的「{}」没有登记", month.display(), row.name))?;
        let employee_id = employee_id_by_no(service, &person.employee_no)?;
        for (letter, code) in MANUAL_COLUMNS {
            if let Some(Some(cents)) = row.compare.get(letter) {
                changes.push(EntryChange {
                    employee: employee_id,
                    item_code: code.to_string(),
                    amount_text: Some(cents_to_text(*cents)),
                    text: None,
                });
            }
        }
    }
    if !changes.is_empty() {
        service
            .set_entries(month, &changes, EntrySource::Imported)
            .map_err(|error| format!("{} 录手工项失败：{error}", month.display()))?;
    }

    // 5. 计算
    service
        .calculate_payroll(month)
        .map_err(|error| format!("{} 计算失败：{error}", month.display()))?;

    // 6. 比较（项目现名从库里拿：使用者改过名的列跟数据走）
    let items = service.pay_items().map_err(error_text)?;
    let view = service.payroll(month).map_err(error_text)?;
    let (diffs, mut unmatched, compared_cells) =
        compare_month(&view, rows, registry, &items, input.deductions.is_some());
    unmatched.extend(extra_unmatched);

    // 7. 封账：下个月的个税累计从这里带过去。说明固定非空——对账没有扣缴端税额，
    //    封账检查里"没有扣缴端税额"那条凭说明放行
    service
        .close_period(month, pay_date, "历史对账：没有扣缴端税额")
        .map_err(|error| format!("{} 封账失败：{error}", month.display()))?;

    // 8. 报告
    let person_count = compared_cells / COMPARE_COLUMNS.len().max(1);
    let facts = report::ReportFacts {
        month,
        tax_period,
        tax_source: tax_source.text(),
        by_name_recognized: input.name_map.is_none(),
        row_count: rows.len(),
        person_count,
        compared_cells,
        given_inputs: given_inputs.to_vec(),
        missing_inputs: missing_inputs.to_vec(),
        rules_note: rules_note.to_string(),
    };
    let report_path = report::write_report(
        &input.output_dir,
        &view,
        rows,
        &registry.name_to_no(),
        &diffs,
        &unmatched,
        &facts,
    )?;

    let diff_count = diffs.len();
    let diff_count_excl_tax = diffs.iter().filter(|diff| diff.column != 'R').count();
    Ok(MonthSummary {
        month,
        tax_period,
        tax_source,
        person_count,
        compared_cells,
        diff_count,
        diff_count_excl_tax,
        report_path,
        diffs,
        unmatched,
    })
}

/// 一个月的比较：历史行按认人结果换成工号，和系统的工资表行配对，逐列比。
/// 返回（差异、没对上的人、比较格数）。
fn compare_month(
    view: &PayrollView,
    rows: &[history::HistoryRow],
    registry: &PersonRegistry,
    items: &[hr_domain::pay_model::PayItem],
    has_deductions: bool,
) -> (Vec<DiffRowData>, Vec<UnmatchedRow>, usize) {
    let label_of = |letter: char| -> String {
        COMPARE_COLUMNS
            .iter()
            .find(|column| column.letter == letter)
            .map(|column| {
                // 一列对应几个项目时（O），列名由排在前的项目提供（导出同源）
                let first = column.item_codes[0];
                items
                    .iter()
                    .find(|item| item.code == first)
                    .map(|item| item.name.clone())
                    .unwrap_or_else(|| column.label.to_string())
            })
            .unwrap_or_else(|| letter.to_string())
    };

    let mut unmatched: Vec<UnmatchedRow> = Vec::new();
    let mut diffs: Vec<DiffRowData> = Vec::new();
    let mut compared_cells = 0usize;

    // 历史行 → 工号
    let mut history_by_no: BTreeMap<String, &history::HistoryRow> = BTreeMap::new();
    for row in rows {
        let Some(person) = registry.by_name.get(&row.name) else {
            unmatched.push(UnmatchedRow {
                employee_no: String::new(),
                name: row.name.clone(),
                reason: "这个人没有登记进临时库".to_string(),
            });
            continue;
        };
        history_by_no.insert(person.employee_no.clone(), row);
    }

    // 系统名单里有、历史表里没有的人
    for line in &view.lines {
        if !history_by_no.contains_key(&line.employee_no) {
            unmatched.push(UnmatchedRow {
                employee_no: line.employee_no.clone(),
                name: line.name.clone(),
                reason: "历史表里没有这个人".to_string(),
            });
        }
    }

    for (employee_no, row) in &history_by_no {
        let Some(line) = view
            .lines
            .iter()
            .find(|line| &line.employee_no == employee_no)
        else {
            unmatched.push(UnmatchedRow {
                employee_no: employee_no.clone(),
                name: row.name.clone(),
                reason: "这个人不在系统这个月的名单里".to_string(),
            });
            continue;
        };
        if !line.included {
            unmatched.push(UnmatchedRow {
                employee_no: employee_no.clone(),
                name: row.name.clone(),
                reason: "这个月在系统名单里不计发".to_string(),
            });
            continue;
        }
        compared_cells += COMPARE_COLUMNS.len();
        for column in COMPARE_COLUMNS {
            let system_cents = system_column_cents(line, column.item_codes);
            let history_cents = row.compare.get(&column.letter).copied().flatten();
            if system_cents == history_cents {
                continue;
            }
            let diff = match (system_cents, history_cents) {
                (Some(system), Some(history)) => system - history,
                (Some(system), None) => system,
                (None, Some(history)) => -history,
                (None, None) => continue,
            };
            diffs.push(DiffRowData {
                employee_no: employee_no.clone(),
                name: row.name.clone(),
                column: column.letter,
                column_label: label_of(column.letter),
                history_cents,
                system_cents,
                diff_cents: diff,
                reason: classify_diff(column.letter, diff, row, has_deductions).to_string(),
            });
        }
    }
    (diffs, unmatched, compared_cells)
}

/// 系统一行在某一列的数：这一列的几个项目相加（没填的不算，全空是 `None`）——和导出同一套取法。
fn system_column_cents(line: &PayLineView, item_codes: &[&str]) -> Option<i64> {
    let mut total: Option<i64> = None;
    for code in item_codes {
        if let Some(Some(cents)) = line.amounts.get(*code) {
            total = Some(total.map_or(*cents, |sum| sum + *cents));
        }
    }
    total
}

/// 差异的**可能**原因（交付分册 5.2.3 的五种；按顺序试，最终由人工在报告里裁定）：
/// 1. 差额不超过 0.01 元 → 取整（历史表没取整、靠单元格格式显示两位小数）；
/// 2. J 的差等于当月的驻村补贴 → 驻村补贴没加进应发；
/// 3. R 列、又没有① → 个税断链；
/// 4. V 列 → 补差（历史表的实发含系统外发的补发补扣）；
/// 5. 其余 → 其他。
fn classify_diff(
    letter: char,
    diff_cents: i64,
    row: &history::HistoryRow,
    has_deductions: bool,
) -> &'static str {
    // 差额不超过 0.01 元才叫"取整"；差 0 是"有数和空格"的差别（比如历史表这格空着、
    // 系统算出了 0），不是取整的事
    if diff_cents != 0 && diff_cents.abs() <= 1 {
        return "取整";
    }
    if letter == 'J'
        && matches!(row.compare.get(&'I'), Some(Some(village)) if *village > 0 && *village == diff_cents)
    {
        return "驻村补贴没加进应发";
    }
    if letter == 'R' && !has_deductions {
        return "个税断链";
    }
    if letter == 'V' {
        return "补差";
    }
    "其他"
}
