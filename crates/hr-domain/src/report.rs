//! 报表与图表共用的底座：工资社保的汇总、分月、按险种构成和人员统计的纯计算。
//!
//! 这里只定义"一条事实长什么样、怎么算"，不碰数据库也不碰界面（规范第 2 节）：服务层
//! （`hr-app`）负责把工资月份和社保参保记录装成一条条 [`MonthFacts`]，界面（`hr-ui`）和
//! Excel 导出都吃这里给出的 [`ReportTable`]。这样"工资及社保报表""分析图表""员工详情的
//! 年度明细"三处用的是同一套口径，不会各算各的。
//!
//! 几条口径（主会话 2026-12-26 定）：
//! - 取数范围是期间内所有**未作废**的工资月份（已封账 + 编辑中）；每个"月份 × 名单里的人"
//!   一条事实，不计发的人也有一条（[`MonthFacts::included`] = false，工资项目金额汇总按 0）；
//! - 工资项目的金额来自工资表存的格，只有计发行才有；社保的**单位部分**按缴费明细表同一套
//!   算法现算，计发与否都算——单位缴社保不跟着工资名单走（借调、待岗的人工资表不计发，
//!   社保照缴），这正好和"费用合计 = 应发工资 + 社保公积金（单位）"的本意一致；
//! - 金额一律整数"分"（红线 6），汇总相加溢出时报错，不悄悄饱和。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::civil::Date;
use crate::dates::YearMonth;
use crate::error::DomainError;
use crate::model::{DepartmentId, EmployeeId};
use crate::pay_model::codes::pay_item;

/// 汇总相加溢出时的说明（和 `payroll_run`、`social` 用同一句，金额超范围算不出来）。
const OUT_OF_RANGE: &str = "金额超出系统能计算的范围";
/// 字典、部门、学历这些信息没登记时的显示文字（图表和报表里同一处口径）。
pub const UNSET_LABEL: &str = "未登记";

// ---------- 事实 ----------

/// 一个人在一个参保险种上、一个缴费月份的事实（缴费明细表的算法，见 `hr-app` 的
/// `pay::report`）。比例或基数没设置齐时算不出来，个人 / 单位部分是 `None`——按空处理，
/// **不能当成 0**（0.2 第 11 条：当成 0 就是不声不响地漏算）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialFact {
    /// 险种编码（`SocialKind` 的存库文字，如 `pension`）。
    pub kind: String,
    /// 险种名称（"养老保险"），直接可显示。
    pub kind_name: String,
    /// 登记的缴费基数（截断上下限**之前**的值）；这个险种没有基数段时是 `None`。
    pub base_cents: Option<i64>,
    /// 个人部分（截断 → 精确乘 → 按项目取整后的"分"）。参保状态是"其他单位缴"、"不缴"，
    /// 或者比例 / 基数没设置齐时是 `None`。
    pub person_cents: Option<i64>,
    /// 单位部分（截断后的基数 × 单位比例，到分四舍五入）。"其他单位缴"、"不缴"或没设置齐
    /// 时是 `None`——本单位不为它出钱。医疗这一行带大病的单位固定金额（和缴费明细表一致）。
    pub unit_cents: Option<i64>,
    /// 大病医疗的个人固定加项；只有医疗、且本单位缴时才有数（和缴费明细表"大病固定加项"一列同源）。
    pub illness_cents: Option<i64>,
    /// 参保状态是"其他单位缴"：本单位对应的代扣格不出数，单位部分也不算进本单位。
    pub other_unit: bool,
}

/// 一条"工资月份 × 名单里的人"的事实记录：报表、图表、个人年度明细共用的最小单元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthFacts {
    /// 工资月份。
    pub month: YearMonth,
    /// 这个月已封账（编辑中的月份界面要标注、报表标题要提示）。
    pub closed: bool,
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    /// 该月月末所在部门的编号（口径 3）；名单行上没有、退回档案当前部门也没有时是 `None`。
    pub department_id: Option<DepartmentId>,
    /// 部门名称；查不到部门时是空串，界面按 [`UNSET_LABEL`] 显示。
    pub department: String,
    /// 人员类别名称（**当前**值，系统没有历史；没登记是空串）。
    pub category: String,
    /// 职级显示文字，如 `R7（管理）`（当前值；没登记是空串）。
    pub grade: String,
    /// 本月是否计发；不计发的人工资项目金额一律没有（汇总按 0），人数也不计入。
    pub included: bool,
    /// 不计发的原因名称（服务层已把字典编码翻译成名称）；计发的人是空串。
    pub off_reason: String,
    /// 工资项目编码 → 生效金额（"分"）。只放该月有数的格子，所以**只有计发行才有内容**；
    /// 这次算不出来的人，公式格同样缺（缺项按 0，见 [`MonthFacts::amount`]）。
    pub amounts: BTreeMap<String, i64>,
    /// 每个参保险种一条（含"不缴"以外的一切参保；参保状态"不缴"的险种没有事实）。
    pub social: Vec<SocialFact>,
}

impl MonthFacts {
    /// 某个工资项目编码的金额；没填的格、不计发的人按 0（口径 1）。
    pub fn amount(&self, code: &str) -> i64 {
        self.amounts.get(code).copied().unwrap_or(0)
    }

    /// 应发工资（口径 2）。
    pub fn gross_cents(&self) -> i64 {
        self.amount(pay_item::GROSS_PAY)
    }

    /// 实发工资。
    pub fn net_cents(&self) -> i64 {
        self.amount(pay_item::NET_PAY)
    }

    /// 个税。
    pub fn tax_cents(&self) -> i64 {
        self.amount(pay_item::INCOME_TAX)
    }

    /// 工会经费。
    pub fn union_cents(&self) -> i64 {
        self.amount(pay_item::UNION_FEE)
    }

    /// 社保公积金（个人）：工资表上的"代扣代缴合计"小计格。
    pub fn social_person_cents(&self) -> i64 {
        self.amount(pay_item::SOCIAL_TOTAL)
    }

    /// 社保公积金（单位）：各险种单位部分之和。参保与计发无关，所以不计发的行也算
    /// （见模块注释的口径）。
    pub fn social_unit_cents(&self) -> i64 {
        self.social.iter().fold(0i64, |sum, fact| {
            sum.saturating_add(fact.unit_cents.unwrap_or(0))
        })
    }

    /// 费用合计 = 应发工资 + 社保公积金（单位）。
    pub fn cost_cents(&self) -> i64 {
        self.gross_cents().saturating_add(self.social_unit_cents())
    }

    /// 这条事实的金额要不要进汇总（口径 1：只有计发行进）。
    pub fn counted(&self) -> bool {
        self.included
    }
}

// ---------- 维度、口径与筛选 ----------

/// 按什么维度汇总。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReportDimension {
    /// 按部门：用该月月末所在部门（口径 3）。
    Department,
    /// 按人员类别（当前值）。
    Category,
    /// 按职级（当前值）。
    Grade,
    /// 逐人（多一列"部门"）。
    Employee,
    /// 全体：汇总模式出一行合计、分月模式出"全体逐月"的序列。
    All,
}

impl ReportDimension {
    /// 结果表第一列的列名。
    pub fn column_label(self) -> &'static str {
        match self {
            ReportDimension::Department => "部门",
            ReportDimension::Category => "人员类别",
            ReportDimension::Grade => "职级",
            ReportDimension::Employee => "姓名",
            ReportDimension::All => "范围",
        }
    }

    /// 报表标题里的写法（"按部门"）。
    pub fn title_text(self) -> &'static str {
        match self {
            ReportDimension::Department => "按部门",
            ReportDimension::Category => "按人员类别",
            ReportDimension::Grade => "按职级",
            ReportDimension::Employee => "按人员",
            ReportDimension::All => "全体汇总",
        }
    }
}

/// 一个金额 / 人数口径（分月模式的列）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReportMeasure {
    /// 人数：某月是该月计发行数，合计是期间去重人数（口径 4）。
    Headcount,
    /// 计发人月数：各月计发行数之和，给图表算人均用。
    PersonMonths,
    /// 应发工资。
    Gross,
    /// 社保公积金（个人）：工资表"代扣代缴合计"，只有计发行有。
    SocialPerson,
    /// 个税。
    Tax,
    /// 工会经费。
    Union,
    /// 实发工资。
    Net,
    /// 社保公积金（单位）：按参保现算，计发与否都算。
    SocialUnit,
    /// 费用合计 = 应发工资 + 社保公积金（单位）。
    Cost,
}

impl ReportMeasure {
    /// 列名。
    pub fn label(self) -> &'static str {
        match self {
            ReportMeasure::Headcount => "人数",
            ReportMeasure::PersonMonths => "计发人月数",
            ReportMeasure::Gross => "应发工资",
            ReportMeasure::SocialPerson => "社保公积金（个人）",
            ReportMeasure::Tax => "个税",
            ReportMeasure::Union => "工会经费",
            ReportMeasure::Net => "实发工资",
            ReportMeasure::SocialUnit => "社保公积金（单位）",
            ReportMeasure::Cost => "费用合计",
        }
    }

    /// 这个口径是数人头还是金额（决定结果格的种类）。
    pub fn is_count(self) -> bool {
        matches!(self, ReportMeasure::Headcount | ReportMeasure::PersonMonths)
    }
}

/// 报表的取数范围。`from` / `to` 都给时是闭区间；`department_ids` 由调用方先把
/// "含下级"展开好（口径 5），这里只做集合过滤。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReportFilter {
    pub from: Option<YearMonth>,
    pub to: Option<YearMonth>,
    /// 只看已封账月份（口径 6）。
    pub closed_only: bool,
    /// 部门及其所有下级（已展开）；`None` 表示不限。
    pub department_ids: Option<HashSet<DepartmentId>>,
}

// ---------- 结果表（界面和 Excel 共用） ----------

/// 一列装的是什么，界面的表格和 Excel 导出按它选格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportCellKind {
    /// 文字（维度值、部门；空串画成空格）。
    Text,
    /// 金额，单位"分"（界面格式化、Excel 写 `#,##0.00` 的数值格）。
    Money,
    /// 人数、人月数这类整数。
    Count,
}

/// 一格内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportCell {
    Text(String),
    Money(i64),
    Count(u32),
}

/// 结果表的一列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportColumn {
    /// 列的编码（界面拿它做元素编号、Excel 导出按它选格式）。
    pub key: String,
    /// 列名（中文业务标签）。分月模式的月份列是 `2026-12`，编辑中的月份带"（编辑中）"。
    pub label: String,
    pub kind: ReportCellKind,
}

/// 结果表的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportRow {
    /// 行的编码：维度值加编码（如 `dept:3`、`emp:12`）、合计行是 `total`。
    pub key: String,
    /// 维度值（合计行是"合计"）。
    pub label: String,
    /// 每列一格，顺序与 [`ReportTable::columns`] 一致。
    pub cells: Vec<ReportCell>,
    /// 末尾的"合计"行。
    pub is_total: bool,
    /// 这行的计发人月数（口径 4）。汇总模式的表里没有这一列，但图表算人均要用它，
    /// 所以保留在行上。
    pub person_months: u32,
    /// 逐人维度时有值：界面用它跳到该员工的档案。
    pub employee: Option<EmployeeId>,
    /// 部门维度时有值：图表下钻用。
    pub department_id: Option<DepartmentId>,
}

/// 一张算好的报表：标题（含期间、维度、编辑中提示）、界面上的短标题、列、行（末行是合计）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportTable {
    /// 完整标题，Excel 的标题行和工作表名、操作日志用它。
    pub title: String,
    /// 界面上的短标题（“汇总（2026-08 至 2026-12，按部门）”），比 `title` 短。
    pub caption: String,
    /// 期间里有编辑中的月份、且没有只看已封账（界面据此画“含编辑中的月份”的标签）。
    pub has_open_months: bool,
    pub columns: Vec<ReportColumn>,
    pub rows: Vec<ReportRow>,
    /// 期间里整月没有工资表的月份（按先后）。筛选给了起止才算——没给区间时只摆事实里
    /// 出现过的月份，不会有空月；界面和 Excel 在表下注明，免得把"没有表"读成"当月为 0"。
    pub months_without_facts: Vec<YearMonth>,
}

// ---------- 结果表列的编码 ----------

/// 结果表各列的编码。列的先后见 [`summarize`] / [`by_month`] 的实现——
/// 界面和 Excel 都按 `columns` 摆，不按这里硬编码。
pub mod col {
    /// 维度值那一列（部门 / 人员类别 / 职级 / 姓名 / 范围）。
    pub const LABEL: &str = "label";
    /// 逐人维度多出来的"部门"列。
    pub const DEPARTMENT: &str = "department";
    /// 人数。
    pub const HEADCOUNT: &str = "headcount";
    /// 应发工资。
    pub const GROSS: &str = "gross";
    /// 社保公积金（个人）。
    pub const SOCIAL_PERSON: &str = "social_person";
    /// 个税。
    pub const TAX: &str = "tax";
    /// 工会经费。
    pub const UNION: &str = "union";
    /// 实发工资。
    pub const NET: &str = "net";
    /// 社保公积金（单位）。
    pub const SOCIAL_UNIT: &str = "social_unit";
    /// 费用合计。
    pub const COST: &str = "cost";
    /// 分月模式最后一列的"合计"。
    pub const TOTAL: &str = "total";
}

// ---------- 汇总与分月 ----------

/// 按筛选条件留下的事实。`from > to` 是调用方的错，在这里拦住（两处入口共用同一句提示）。
fn filter_facts<'a>(
    facts: &'a [MonthFacts],
    filter: &ReportFilter,
) -> Result<Vec<&'a MonthFacts>, DomainError> {
    if let (Some(from), Some(to)) = (filter.from, filter.to)
        && from > to
    {
        return Err(DomainError::general("起始月份不能晚于结束月份"));
    }
    Ok(facts
        .iter()
        .filter(|fact| {
            let in_range = filter.from.is_none_or(|from| fact.month >= from)
                && filter.to.is_none_or(|to| fact.month <= to);
            let open_ok = !filter.closed_only || fact.closed;
            let dept_ok = filter
                .department_ids
                .as_ref()
                .is_none_or(|ids| fact.department_id.is_some_and(|id| ids.contains(&id)));
            in_range && open_ok && dept_ok
        })
        .collect())
}

/// 汇总模式的分组键。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum GroupKey {
    /// 部门：按编号分组（同名的两个部门不会并成一行）；没查到部门归 `None`。
    Department(Option<i64>),
    /// 人员类别、职级这类文字值（空值归"未登记"）。
    Text(String),
    /// 逐人。
    Employee(i64),
    /// 全体，只有一行。
    All,
}

/// 一组事实的累加结果。
#[derive(Debug, Clone, Default)]
struct GroupTotals {
    /// 计发过的人（去重算人数，口径 4）。
    people: BTreeSet<EmployeeId>,
    /// 计发行数（= 人月数）。
    person_months: u32,
    gross: i64,
    social_person: i64,
    tax: i64,
    union: i64,
    net: i64,
    social_unit: i64,
}

impl GroupTotals {
    fn add(&mut self, fact: &MonthFacts) -> Result<(), DomainError> {
        // 工资金额只有计发行进（口径 1）；单位社保跟着参保走，计发与否都进
        if fact.counted() {
            self.people.insert(fact.employee);
            self.person_months += 1;
            self.gross = add_cents(self.gross, fact.gross_cents())?;
            self.social_person = add_cents(self.social_person, fact.social_person_cents())?;
            self.tax = add_cents(self.tax, fact.tax_cents())?;
            self.union = add_cents(self.union, fact.union_cents())?;
            self.net = add_cents(self.net, fact.net_cents())?;
        }
        self.social_unit = add_cents(self.social_unit, fact.social_unit_cents())?;
        Ok(())
    }
}

/// 整数"分"相加；溢出报错（宁可报错也不悄悄绕回一个错的数，红线 6 的同一道理）。
fn add_cents(left: i64, right: i64) -> Result<i64, DomainError> {
    left.checked_add(right)
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))
}

/// 汇总表里"人数 / 计发月数"那一列的格：逐人维度是计发月数（合计行是人月数），
/// 其余维度是期间内去重的人数（口径 4）。
fn count_of(totals: &GroupTotals, dimension: ReportDimension) -> u32 {
    if dimension == ReportDimension::Employee {
        totals.person_months
    } else {
        totals.people.len() as u32
    }
}

/// 一条事实归到哪个组。
fn group_key_of(fact: &MonthFacts, dimension: ReportDimension) -> GroupKey {
    match dimension {
        ReportDimension::Department => GroupKey::Department(fact.department_id.map(|id| id.0)),
        ReportDimension::Category => GroupKey::Text(unset_if_empty(&fact.category)),
        ReportDimension::Grade => GroupKey::Text(unset_if_empty(&fact.grade)),
        ReportDimension::Employee => GroupKey::Employee(fact.employee.0),
        ReportDimension::All => GroupKey::All,
    }
}

/// 空的文字按"未登记"显示（口径：没登记的归"未登记"）。
fn unset_if_empty(text: &str) -> String {
    if text.trim().is_empty() {
        UNSET_LABEL.to_string()
    } else {
        text.to_string()
    }
}

/// 期间文字："2026-08 至 2026-12"；一条事实都没有时照实说明。
fn period_text(picked: &[&MonthFacts], filter: &ReportFilter) -> String {
    if let (Some(from), Some(to)) = (filter.from, filter.to) {
        return format!("{} 至 {}", from.display(), to.display());
    }
    match (picked.first(), picked.last()) {
        (Some(first), Some(last)) => {
            // 事实不保证有序，取最小、最大月份
            let (min, max) = picked
                .iter()
                .fold((first.month, last.month), |(min, max), fact| {
                    (min.min(fact.month), max.max(fact.month))
                });
            format!("{} 至 {}", min.display(), max.display())
        }
        _ => "期间内没有工资数据".to_string(),
    }
}

/// 报表的标题（Excel 的标题行、操作日志用它）、界面上的短标题、有没有编辑中的月份。
struct TableHeading {
    title: String,
    /// 界面上的短标题："汇总（2026-08 至 2026-12，按部门）""分月 · 应发工资（2026-08 至 2026-12，按部门）"。
    /// 不带"工资及社保"（页面上已有大标题），编辑中的提醒在界面上是一个标签。
    caption: String,
    has_open_months: bool,
}

/// 报表标题：名字、（分月时的）口径、期间、维度，含编辑中的月份时提醒（Excel 和操作日志直接用它）。
/// 括号里各项用逗号隔开，例如“工资及社保分月表（应发工资，2026-08 至 2026-12，按部门，含编辑中的月份）”。
/// `short_kind` 是短标题开头的说法（"汇总""分月"）。
fn table_heading(
    kind: &str,
    short_kind: &str,
    measure: Option<ReportMeasure>,
    picked: &[&MonthFacts],
    dimension: ReportDimension,
    filter: &ReportFilter,
) -> TableHeading {
    let period = period_text(picked, filter);
    // 只看已封账时不用提醒；列表头同样只对编辑中的月份加注
    let has_open_months = !filter.closed_only && picked.iter().any(|fact| !fact.closed);
    let mut title = format!("{kind}（");
    if let Some(measure) = measure {
        title.push_str(measure.label());
        title.push('，');
    }
    title.push_str(&period);
    title.push_str(&format!("，{}", dimension.title_text()));
    if has_open_months {
        title.push_str("，含编辑中的月份");
    }
    title.push('）');
    let caption = match measure {
        Some(measure) => format!(
            "{short_kind} · {}（{period}，{}）",
            measure.label(),
            dimension.title_text()
        ),
        None => format!("{short_kind}（{period}，{}）", dimension.title_text()),
    };
    TableHeading {
        title,
        caption,
        has_open_months,
    }
}

/// 汇总模式：每个维度值一行，列为 人数、应发工资、社保公积金（个人）、个税、工会经费、
/// 实发工资、社保公积金（单位）、费用合计；逐人维度在维度值后面多一列"部门"；末行"合计"。
///
/// 不设"计发人月数"列（1366 × 768 下表格放不下），但每行的 [`ReportRow::person_months`]
/// 都带着，图表算人均直接读它。金额列没有数就是 0（显示 0.00），不留空格。
pub fn summarize(
    facts: &[MonthFacts],
    dimension: ReportDimension,
    filter: &ReportFilter,
) -> Result<ReportTable, DomainError> {
    let picked = filter_facts(facts, filter)?;
    let mut groups: BTreeMap<GroupKey, GroupTotals> = BTreeMap::new();
    // 逐人维度的"部门"列：取期间内**月份最大**的那条事实的部门——人调动过时显示最新去向
    let mut person_department: HashMap<i64, (YearMonth, String, Option<DepartmentId>)> =
        HashMap::new();
    for fact in &picked {
        let key = group_key_of(fact, dimension);
        groups.entry(key.clone()).or_default().add(fact)?;
        if dimension == ReportDimension::Employee {
            let entry = person_department.entry(fact.employee.0).or_insert((
                fact.month,
                String::new(),
                fact.department_id,
            ));
            if fact.month >= entry.0 {
                *entry = (fact.month, fact.department.clone(), fact.department_id);
            }
        }
    }

    // 列：维度值（+ 逐人的部门）+ 八个口径
    let mut columns = vec![ReportColumn {
        key: col::LABEL.to_string(),
        label: dimension.column_label().to_string(),
        kind: ReportCellKind::Text,
    }];
    if dimension == ReportDimension::Employee {
        columns.push(ReportColumn {
            key: col::DEPARTMENT.to_string(),
            label: "部门".to_string(),
            kind: ReportCellKind::Text,
        });
    }
    // 逐人维度里每个人的"人数"恒为 1，没有信息量；换成这个人期间内计发的月份数更有用
    // （中途入职、离职的人不满），合计行随之是人月数。
    let count_column = if dimension == ReportDimension::Employee {
        (col::HEADCOUNT, "计发月数")
    } else {
        (col::HEADCOUNT, "人数")
    };
    for (key, label) in [
        count_column,
        (col::GROSS, ReportMeasure::Gross.label()),
        (col::SOCIAL_PERSON, ReportMeasure::SocialPerson.label()),
        (col::TAX, ReportMeasure::Tax.label()),
        (col::UNION, ReportMeasure::Union.label()),
        (col::NET, ReportMeasure::Net.label()),
        (col::SOCIAL_UNIT, ReportMeasure::SocialUnit.label()),
        (col::COST, ReportMeasure::Cost.label()),
    ] {
        columns.push(ReportColumn {
            key: key.to_string(),
            label: label.to_string(),
            kind: if key == col::HEADCOUNT {
                ReportCellKind::Count
            } else {
                ReportCellKind::Money
            },
        });
    }

    // 行：部门按名称排，类别 / 职级按文字排，逐人按工号（姓名的字符编码排出来是乱序，
    // 2026-12-27 评审时看到的；同工号再按姓名）
    struct SummaryRow {
        label: String,
        employee_no: String,
        cells: Vec<ReportCell>,
        totals: GroupTotals,
        employee: Option<EmployeeId>,
        department_id: Option<DepartmentId>,
    }
    let mut rows: Vec<SummaryRow> = Vec::new();
    for (key, totals) in &groups {
        let mut employee_no = String::new();
        let (label, employee, department_id, department_cell) = match key {
            GroupKey::Department(id) => {
                let name = picked
                    .iter()
                    .find(|fact| fact.department_id.map(|found| found.0) == *id)
                    .map(|fact| unset_if_empty(&fact.department))
                    .unwrap_or_else(|| UNSET_LABEL.to_string());
                (name, None, id.map(DepartmentId), None)
            }
            GroupKey::Text(text) => (text.clone(), None, None, None),
            GroupKey::Employee(id) => {
                let fact = picked
                    .iter()
                    .find(|fact| fact.employee.0 == *id)
                    .expect("组键来自事实，必有对应事实");
                employee_no = fact.employee_no.clone();
                let department = person_department
                    .get(id)
                    .map(|(_, name, _)| unset_if_empty(name))
                    .unwrap_or_else(|| UNSET_LABEL.to_string());
                (
                    fact.name.clone(),
                    Some(fact.employee),
                    None,
                    Some(ReportCell::Text(department)),
                )
            }
            GroupKey::All => ("全体".to_string(), None, None, None),
        };
        let mut cells = vec![ReportCell::Text(label.clone())];
        if dimension == ReportDimension::Employee {
            cells
                .push(department_cell.unwrap_or_else(|| ReportCell::Text(UNSET_LABEL.to_string())));
        }
        cells.push(ReportCell::Count(count_of(totals, dimension)));
        cells.push(ReportCell::Money(totals.gross));
        cells.push(ReportCell::Money(totals.social_person));
        cells.push(ReportCell::Money(totals.tax));
        cells.push(ReportCell::Money(totals.union));
        cells.push(ReportCell::Money(totals.net));
        cells.push(ReportCell::Money(totals.social_unit));
        // 费用合计 = 应发 + 单位社保（口径 2）
        cells.push(ReportCell::Money(add_cents(
            totals.gross,
            totals.social_unit,
        )?));
        rows.push(SummaryRow {
            label,
            employee_no,
            cells,
            totals: totals.clone(),
            employee,
            department_id,
        });
    }
    // 部门按名称排（服务层拿到表之后会再按组织树的重排一次，见 `order_rows_by_department`）
    rows.sort_by(|left, right| match dimension {
        ReportDimension::Employee => {
            (&left.employee_no, &left.label).cmp(&(&right.employee_no, &right.label))
        }
        _ => left.label.cmp(&right.label),
    });

    // 合计行：金额全组相加、人数按人去重（口径 4）
    let mut all = GroupTotals::default();
    for fact in &picked {
        all.add(fact)?;
    }
    let mut total_cells = vec![ReportCell::Text("合计".to_string())];
    if dimension == ReportDimension::Employee {
        total_cells.push(ReportCell::Text(String::new()));
    }
    total_cells.push(ReportCell::Count(count_of(&all, dimension)));
    total_cells.push(ReportCell::Money(all.gross));
    total_cells.push(ReportCell::Money(all.social_person));
    total_cells.push(ReportCell::Money(all.tax));
    total_cells.push(ReportCell::Money(all.union));
    total_cells.push(ReportCell::Money(all.net));
    total_cells.push(ReportCell::Money(all.social_unit));
    total_cells.push(ReportCell::Money(add_cents(all.gross, all.social_unit)?));

    let report_rows = rows
        .into_iter()
        .map(|row| ReportRow {
            key: row_key(&row.label),
            label: row.label,
            cells: row.cells,
            is_total: false,
            person_months: row.totals.person_months,
            employee: row.employee,
            department_id: row.department_id,
        })
        .chain(std::iter::once(ReportRow {
            key: "total".to_string(),
            label: "合计".to_string(),
            cells: total_cells,
            is_total: true,
            person_months: all.person_months,
            employee: None,
            department_id: None,
        }))
        .collect();

    let heading = table_heading("工资及社保汇总", "汇总", None, &picked, dimension, filter);
    Ok(ReportTable {
        title: heading.title,
        caption: heading.caption,
        has_open_months: heading.has_open_months,
        columns,
        rows: report_rows,
        months_without_facts: months_without_facts(&picked, filter)?,
    })
}

/// 行编码：维度文字不是稳定的键（同名部门、重名的人），补一个序号保证唯一。
fn row_key(label: &str) -> String {
    // 界面只用它做元素编号；同名行极少见，序号靠渲染时的下标补（这里给不出，用文字本身 + 总数即可）
    format!("row:{label}")
}

/// 期间里整月没有工资表的月份（按先后）。筛选给了区间才可能有这种月份；区间反了沿用
/// 入口处的同一句报错。
fn months_without_facts(
    picked: &[&MonthFacts],
    filter: &ReportFilter,
) -> Result<Vec<YearMonth>, DomainError> {
    let Some(months) = months_of_range(filter)? else {
        return Ok(Vec::new());
    };
    Ok(months
        .into_iter()
        .filter(|month| !picked.iter().any(|fact| fact.month == *month))
        .collect())
}

/// 筛选区间里的每一个月（从起始到结束，月月都有）；筛选没给区间时是 `None`。
fn months_of_range(filter: &ReportFilter) -> Result<Option<Vec<YearMonth>>, DomainError> {
    let (Some(from), Some(to)) = (filter.from, filter.to) else {
        return Ok(None);
    };
    let months: Vec<YearMonth> = (from.index()..=to.index())
        .map(YearMonth::from_index)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
    Ok(Some(months))
}

// ---------- 点表头排序、按组织顺序、占比 ----------

/// 一格用来排序的值：金额、人数按数值（金额是"分"的整数，人数是小整数，都放进 i64），
/// 文字按字符。空串和类型对不上的格没有值（分月表里没有工资表的月份就是空串）。
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum CellRank {
    Number(i64),
    Text(String),
}

fn cell_rank(cell: Option<&ReportCell>) -> Option<CellRank> {
    match cell {
        Some(ReportCell::Money(cents)) => Some(CellRank::Number(*cents)),
        Some(ReportCell::Count(count)) => Some(CellRank::Number(i64::from(*count))),
        Some(ReportCell::Text(text)) if !text.is_empty() => Some(CellRank::Text(text.clone())),
        _ => None,
    }
}

/// 两格的先后（点表头排序的规则，界面表格的委托也直接调它）：金额、人数按数值，文字按字符；
/// `descending` 为真时从大到小；没有数的格（没有工资表的月份那种空串、类型对不上）始终排在后面。
pub fn cell_order(
    left: Option<&ReportCell>,
    right: Option<&ReportCell>,
    descending: bool,
) -> std::cmp::Ordering {
    match (cell_rank(left), cell_rank(right)) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(left), Some(right)) => {
            let order = left.cmp(&right);
            if descending { order.reverse() } else { order }
        }
    }
}

/// 点表头排序：数据行按第 `col_ix` 列排，`descending` 为真时从大到小；值相同的行保持原来的先后。
/// 没有数的格（没有工资表的月份那种空串）不论升序降序都排在最后，合计行始终留在末尾。
/// 列不存在时什么都不做。
pub fn sort_rows(table: &mut ReportTable, col_ix: usize, descending: bool) {
    if col_ix >= table.columns.len() {
        return;
    }
    let total = table.rows.pop().filter(|row| row.is_total);
    table.rows.sort_by(|left, right| {
        cell_order(left.cells.get(col_ix), right.cells.get(col_ix), descending)
    });
    if let Some(total) = total {
        table.rows.push(total);
    }
}

/// 部门维度的数据行按组织树的先后重排。部门在树里的顺序只有服务层知道，领域层拿到的是
/// 一张"按这个顺序"的清单（`order`）；不在清单里的部门排在最后、保持原有先后，合计行不动。
pub fn order_rows_by_department(table: &mut ReportTable, order: &[DepartmentId]) {
    let total = table.rows.pop().filter(|row| row.is_total);
    table.rows.sort_by_key(|row| {
        row.department_id
            .and_then(|id| order.iter().position(|known| *known == id))
            .unwrap_or(usize::MAX)
    });
    if let Some(total) = total {
        table.rows.push(total);
    }
}

/// 占比：部分占整体的百分之几，按 0.1% 取整（76.66% → 766）。整体为 0 时没有占比（`None`）。
/// 全程整数运算（i128 中间量防溢出），四舍五入；负数按绝对值算再取负。
pub fn share_tenths(part: i64, total: i64) -> Option<i64> {
    if total == 0 {
        return None;
    }
    let negative = (part < 0) != (total < 0);
    let part = part.unsigned_abs();
    let total = total.unsigned_abs();
    let tenths = (i128::from(part) * 1000 + i128::from(total) / 2) / i128::from(total);
    // part、total 都是 i64 的绝对值，商不超过 1000 × |part / total|，只有 total 很小时才会大；
    // 真超出 i64 时按饱和处理（显示层不会碰到）
    let tenths = i64::try_from(tenths).unwrap_or(i64::MAX);
    Some(if negative { -tenths } else { tenths })
}

/// 把 [`share_tenths`] 的结果写成百分数："76.7%"，负数带负号。
pub fn share_text(tenths: i64) -> String {
    let sign = if tenths < 0 { "-" } else { "" };
    let digits = tenths.unsigned_abs();
    format!("{sign}{}.{:01}%", digits / 10, digits % 10)
}

/// 分月模式：行 = 维度值，列 = 期间内每个月 + "合计"。期间内没有工资表的月份列画空格。
///
/// 人数口径（口径 4）：月份列是该月计发行数，"合计"列是期间去重人数；金额列按月相加。
/// `measure` 只摆一个口径（图表一次画一条线），要多个口径就对同一个事实集调多次。
pub fn by_month(
    facts: &[MonthFacts],
    dimension: ReportDimension,
    measure: ReportMeasure,
    filter: &ReportFilter,
) -> Result<ReportTable, DomainError> {
    let picked = filter_facts(facts, filter)?;
    // 月份清单：筛选给了区间就照区间摆（没有工资表的月份也要有列、画空格）；没给就摆事实里出现的月份
    let months: Vec<YearMonth> = match months_of_range(filter)? {
        Some(months) => months,
        None => {
            let mut months: Vec<YearMonth> = picked.iter().map(|fact| fact.month).collect();
            months.sort();
            months.dedup();
            months
        }
    };
    // 每个月有没有工资表（有事实），以及编辑中的月份（列表头加注）
    let mut month_closed: HashMap<YearMonth, bool> = HashMap::new();
    for fact in &picked {
        month_closed.insert(fact.month, fact.closed);
    }

    // (组键, 月份) → 累加；另备每组的期间合计
    let mut cells: BTreeMap<(GroupKey, YearMonth), GroupTotals> = BTreeMap::new();
    let mut groups: BTreeMap<GroupKey, GroupTotals> = BTreeMap::new();
    for fact in &picked {
        let key = group_key_of(fact, dimension);
        cells
            .entry((key.clone(), fact.month))
            .or_default()
            .add(fact)?;
        groups.entry(key.clone()).or_default().add(fact)?;
    }

    // 列：维度值 + 各月 + 合计
    let kind = if measure.is_count() {
        ReportCellKind::Count
    } else {
        ReportCellKind::Money
    };
    let mut columns = vec![ReportColumn {
        key: col::LABEL.to_string(),
        label: dimension.column_label().to_string(),
        kind: ReportCellKind::Text,
    }];
    for month in &months {
        let mut label = month.display();
        if month_closed.get(month) == Some(&false) {
            label.push_str("（编辑中）");
        }
        columns.push(ReportColumn {
            key: month.display(),
            label,
            kind,
        });
    }
    columns.push(ReportColumn {
        key: col::TOTAL.to_string(),
        label: "合计".to_string(),
        kind,
    });

    // 行：同汇总模式的分组与排序（逐人按工号，其余按名称）
    let mut labels: Vec<(GroupKey, String, String)> = Vec::new();
    for key in groups.keys() {
        let mut employee_no = String::new();
        let label = match key {
            GroupKey::Department(id) => picked
                .iter()
                .find(|fact| fact.department_id.map(|found| found.0) == *id)
                .map(|fact| unset_if_empty(&fact.department))
                .unwrap_or_else(|| UNSET_LABEL.to_string()),
            GroupKey::Text(text) => text.clone(),
            GroupKey::Employee(id) => picked
                .iter()
                .find(|fact| fact.employee.0 == *id)
                .map(|fact| {
                    employee_no = fact.employee_no.clone();
                    fact.name.clone()
                })
                .unwrap_or_else(|| UNSET_LABEL.to_string()),
            GroupKey::All => "全体".to_string(),
        };
        labels.push((key.clone(), label, employee_no));
    }

    labels.sort_by(|left, right| match dimension {
        ReportDimension::Employee => (&left.2, &left.1).cmp(&(&right.2, &right.1)),
        _ => left.1.cmp(&right.1),
    });

    let mut rows = Vec::new();
    for (key, label, _) in labels {
        let totals = &groups[&key];
        let mut cells_of_row = vec![ReportCell::Text(label.clone())];
        for month in &months {
            let month_has_facts = month_closed.contains_key(month);
            match cells.get(&(key.clone(), *month)) {
                // 这个月整月没有工资表：画空格（口径：没有表的月份不做 0）
                _ if !month_has_facts => cells_of_row.push(ReportCell::Text(String::new())),
                Some(totals) => cells_of_row.push(measure_cell(totals, measure)?),
                // 这个月有工资表、但这个组没有数：0（金额显示 0.00、人数显示 0）
                None => cells_of_row.push(zero_cell(measure)),
            }
        }
        // 合计列：人数按期间去重（口径 4），人月数与金额按月相加
        let total_cell = match measure {
            ReportMeasure::Headcount => ReportCell::Count(totals.people.len() as u32),
            _ => measure_cell(totals, measure)?,
        };
        cells_of_row.push(total_cell);
        rows.push(ReportRow {
            key: row_key(&label),
            label,
            cells: cells_of_row,
            is_total: false,
            person_months: totals.person_months,
            employee: match key {
                GroupKey::Employee(id) => picked
                    .iter()
                    .find(|fact| fact.employee.0 == id)
                    .map(|fact| fact.employee),
                _ => None,
            },
            department_id: match key {
                GroupKey::Department(id) => id.map(DepartmentId),
                _ => None,
            },
        });
    }

    // 合计行：各月全组相加；最右"合计"照口径 4（人数去重）
    let mut all = GroupTotals::default();
    for fact in &picked {
        all.add(fact)?;
    }
    let mut total_cells = vec![ReportCell::Text("合计".to_string())];
    for month in &months {
        let month_totals = picked.iter().filter(|fact| fact.month == *month).try_fold(
            GroupTotals::default(),
            |mut totals, fact| {
                totals.add(fact)?;
                Ok::<_, DomainError>(totals)
            },
        )?;
        if !month_closed.contains_key(month) {
            total_cells.push(ReportCell::Text(String::new()));
        } else {
            total_cells.push(measure_cell(&month_totals, measure)?);
        }
    }
    let grand_total = match measure {
        ReportMeasure::Headcount => ReportCell::Count(all.people.len() as u32),
        _ => measure_cell(&all, measure)?,
    };
    total_cells.push(grand_total);
    rows.push(ReportRow {
        key: "total".to_string(),
        label: "合计".to_string(),
        cells: total_cells,
        is_total: true,
        person_months: all.person_months,
        employee: None,
        department_id: None,
    });

    let heading = table_heading(
        "工资及社保分月表",
        "分月",
        Some(measure),
        &picked,
        dimension,
        filter,
    );
    Ok(ReportTable {
        title: heading.title,
        caption: heading.caption,
        has_open_months: heading.has_open_months,
        columns,
        rows,
        months_without_facts: months_without_facts(&picked, filter)?,
    })
}

/// 一组累加结果按口径取出的格。
fn measure_cell(totals: &GroupTotals, measure: ReportMeasure) -> Result<ReportCell, DomainError> {
    Ok(match measure {
        ReportMeasure::Headcount => ReportCell::Count(totals.people.len() as u32),
        ReportMeasure::PersonMonths => ReportCell::Count(totals.person_months),
        ReportMeasure::Gross => ReportCell::Money(totals.gross),
        ReportMeasure::SocialPerson => ReportCell::Money(totals.social_person),
        ReportMeasure::Tax => ReportCell::Money(totals.tax),
        ReportMeasure::Union => ReportCell::Money(totals.union),
        ReportMeasure::Net => ReportCell::Money(totals.net),
        ReportMeasure::SocialUnit => ReportCell::Money(totals.social_unit),
        ReportMeasure::Cost => ReportCell::Money(add_cents(totals.gross, totals.social_unit)?),
    })
}

/// 这一组在整月有工资表、但没有数时的格：0（金额显示 0.00，不是空格）。
fn zero_cell(measure: ReportMeasure) -> ReportCell {
    match measure {
        ReportMeasure::Headcount | ReportMeasure::PersonMonths => ReportCell::Count(0),
        _ => ReportCell::Money(0),
    }
}

// ---------- 给图表和个人年度明细的小函数 ----------

/// 事实里出现过的年份，新的在前（年度切换下拉的顺序）。
pub fn years_of(facts: &[MonthFacts]) -> Vec<i32> {
    let mut years: BTreeSet<i32> = BTreeSet::new();
    for fact in facts {
        years.insert(i32::from(fact.month.year));
    }
    years.into_iter().rev().collect()
}

/// 某一年里哪些月份有记录（个人年度明细的十二格里点亮哪几格），从小到大。
pub fn months_of(facts: &[MonthFacts], year: i32) -> Vec<YearMonth> {
    let mut months: Vec<YearMonth> = facts
        .iter()
        .filter(|fact| i32::from(fact.month.year) == year)
        .map(|fact| fact.month)
        .collect();
    months.sort();
    months.dedup();
    months
}

/// 按哪个侧面汇总险种金额。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocialSide {
    /// 个人部分（工资表代扣口径；"其他单位缴"的险种个人部分不在内）。
    Person,
    /// 单位部分（缴费明细表现算的口径）。
    Unit,
}

/// 按险种汇总一个侧面的金额：`(险种编码, 险种名称, 金额)`，金额为 0 的险种不返回
/// （图表上画不出来的扇形不给）。单位侧面跟着参保走，计发与否都算。
pub fn social_by_kind(
    facts: &[MonthFacts],
    filter: &ReportFilter,
    side: SocialSide,
) -> Result<Vec<(String, String, i64)>, DomainError> {
    let picked = filter_facts(facts, filter)?;
    // 金额累加要报溢出，所以不能边收集边显示——先按险种攒好
    let mut sums: BTreeMap<String, (String, i64)> = BTreeMap::new();
    for fact in &picked {
        for social in &fact.social {
            let cents = match side {
                SocialSide::Person => social.person_cents.unwrap_or(0),
                SocialSide::Unit => social.unit_cents.unwrap_or(0),
            };
            let entry = sums
                .entry(social.kind.clone())
                .or_insert((social.kind_name.clone(), 0i64));
            entry.1 = add_cents(entry.1, cents)?;
        }
    }
    Ok(sums
        .into_iter()
        .filter(|(_, (_, cents))| *cents != 0)
        .map(|(kind, (name, cents))| (kind, name, cents))
        .collect())
}

// ---------- 人员统计 ----------

/// 一个人的人员统计行（主数据只有当前值；年龄、学历由服务层算好带进来）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonStatRow {
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    /// 在岗状态的编码（筛选用）。
    pub status_code: String,
    /// 在岗状态的名称（显示用）。
    pub status: String,
    pub department_id: Option<DepartmentId>,
    pub department: String,
    /// 人员类别名称（没登记是空串）。
    pub category: String,
    /// 职级显示文字（没登记是空串）。
    pub grade: String,
    /// 性别名称（没登记是空串）。
    pub gender: String,
    /// 截至指定日期的周岁；没有出生日期是 `None`。
    pub age: Option<u8>,
    /// 最高学历的名称；一条教育记录都没有（或都没有学历层次）是 `None`。
    pub education: Option<String>,
    /// 进入本公司的日期（显示用）；没登记是 `None`。
    pub joined_on: Option<Date>,
}

/// 人员统计按什么维度分桶。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadcountDimension {
    Department,
    Category,
    Status,
    Gender,
    /// 按年龄段（[`age_band`] 的固定五档）。
    AgeBand,
    Education,
}

/// 年龄段的固定写法，从低到高（口径：30 及以下 / 31–40 / 41–50 / 51–60 / 61 及以上）。
pub const AGE_BAND_LABELS: [&str; 5] = [
    "30 岁及以下",
    "31-40 岁",
    "41-50 岁",
    "51-60 岁",
    "61 岁及以上",
];

/// 周岁落在哪个年龄段。
pub fn age_band(age: u8) -> &'static str {
    match age {
        0..=30 => AGE_BAND_LABELS[0],
        31..=40 => AGE_BAND_LABELS[1],
        41..=50 => AGE_BAND_LABELS[2],
        51..=60 => AGE_BAND_LABELS[3],
        _ => AGE_BAND_LABELS[4],
    }
}

/// 人数统计的一个桶。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bucket {
    pub label: String,
    pub count: u32,
}

/// 人员分桶统计。`statuses` 给了就只数这些状态编码里的人（例如只数在岗）；
/// 没登记的值统一归"未登记"。年龄段是固定五档，空档也返回（图表的横轴不跳格），
/// 其余维度只返回有人的桶，桶内人数为 0 的不返回。
pub fn count_by(
    rows: &[PersonStatRow],
    dimension: HeadcountDimension,
    statuses: Option<&[String]>,
) -> Vec<Bucket> {
    let picked = rows
        .iter()
        .filter(|row| statuses.is_none_or(|statuses| statuses.contains(&row.status_code)));
    let mut counts: BTreeMap<String, u32> = BTreeMap::new();
    for row in picked {
        let label = match dimension {
            HeadcountDimension::Department => unset_if_empty(&row.department),
            HeadcountDimension::Category => unset_if_empty(&row.category),
            HeadcountDimension::Status => unset_if_empty(&row.status),
            HeadcountDimension::Gender => unset_if_empty(&row.gender),
            HeadcountDimension::AgeBand => row
                .age
                .map_or_else(|| UNSET_LABEL.to_string(), |age| age_band(age).to_string()),
            HeadcountDimension::Education => row
                .education
                .as_deref()
                .map_or_else(|| UNSET_LABEL.to_string(), unset_if_empty),
        };
        *counts.entry(label).or_default() += 1;
    }
    // 年龄段按固定档位排（空档补 0）；其余按名称排
    match dimension {
        HeadcountDimension::AgeBand => {
            // 先把"未登记"单独取出，再按固定档位装配（一次可变借用，否则闭包里借两次编译不过）
            let unset = counts.remove(UNSET_LABEL).unwrap_or(0);
            AGE_BAND_LABELS
                .into_iter()
                .map(|band| Bucket {
                    label: band.to_string(),
                    count: counts.remove(band).unwrap_or(0),
                })
                .chain(std::iter::once(Bucket {
                    label: UNSET_LABEL.to_string(),
                    count: unset,
                }))
                .filter(|bucket| bucket.count > 0 || bucket.label != UNSET_LABEL)
                .collect()
        }
        _ => counts
            .into_iter()
            .map(|(label, count)| Bucket { label, count })
            .collect(),
    }
}

// ---------- 单元测试 ----------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DepartmentId;

    /// 造一条事实；金额按"分"直接给（测试关心的是汇总，不是公式）。
    fn fact(month: (i16, i8), employee: i64, dept: Option<i64>, included: bool) -> MonthFacts {
        MonthFacts {
            month: YearMonth::new(month.0, month.1).expect("测试月份有效"),
            closed: true,
            employee: EmployeeId(employee),
            employee_no: format!("T{employee:04}"),
            name: format!("测试{employee}"),
            department_id: dept.map(DepartmentId),
            department: dept.map_or_else(String::new, |id| format!("部门{id}")),
            category: String::new(),
            grade: String::new(),
            included,
            off_reason: String::new(),
            amounts: BTreeMap::new(),
            social: Vec::new(),
        }
    }

    /// 给一条事实填工资项目的金额（"分"）。
    fn with_amounts(mut fact: MonthFacts, gross: i64, net: i64, tax: i64) -> MonthFacts {
        fact.amounts.insert(pay_item::GROSS_PAY.to_string(), gross);
        fact.amounts.insert(pay_item::NET_PAY.to_string(), net);
        fact.amounts.insert(pay_item::INCOME_TAX.to_string(), tax);
        fact
    }

    /// 给一条事实填一条单位社保的险种事实。
    fn with_unit(mut fact: MonthFacts, kind: &str, unit: i64) -> MonthFacts {
        fact.social.push(SocialFact {
            kind: kind.to_string(),
            kind_name: kind.to_string(),
            base_cents: Some(yuan(1_000)),
            person_cents: None,
            unit_cents: Some(unit),
            illness_cents: None,
            other_unit: false,
        });
        fact
    }

    /// 元换成分（测试里的金额直接按元写，好读；乘 100 的换算只在这一处）。
    fn yuan(amount: i64) -> i64 {
        amount * 100
    }

    /// 全都不筛的默认筛选。
    fn no_filter() -> ReportFilter {
        ReportFilter::default()
    }

    #[test]
    fn empty_facts_give_a_zero_total_row() {
        let table = summarize(&[], ReportDimension::Department, &no_filter()).expect("汇总");
        assert_eq!(table.rows.len(), 1, "只有合计一行");
        let total = &table.rows[0];
        assert!(total.is_total);
        // 金额列没有数就是 0（显示 0.00），不留空格
        assert_eq!(total.cells[1], ReportCell::Count(0));
        assert_eq!(total.cells[2], ReportCell::Money(0));
        assert!(
            table.title.contains("期间内没有工资数据"),
            "{}",
            table.title
        );
    }

    #[test]
    fn one_person_one_month_sums_all_measures() {
        let mut jia = fact((2026, 11), 1, Some(1), true);
        jia = with_amounts(jia, yuan(1_000), yuan(800), yuan(30));
        jia = with_unit(jia, "pension", yuan(160));
        let table = summarize(&[jia], ReportDimension::All, &no_filter()).expect("汇总");
        assert_eq!(table.rows.len(), 2, "全体一行 + 合计");
        let row = &table.rows[0];
        // 列的顺序：维度值、人数、应发、个人社保、个税、工会、实发、单位社保、费用合计
        assert_eq!(row.cells[1], ReportCell::Count(1));
        assert_eq!(row.cells[2], ReportCell::Money(yuan(1_000)));
        assert_eq!(
            row.cells[8],
            ReportCell::Money(yuan(1_000) + yuan(160)),
            "费用合计"
        );
        let total = &table.rows[1];
        assert_eq!(total.cells[2], ReportCell::Money(yuan(1_000)));
        assert_eq!(total.person_months, 1);
    }

    #[test]
    fn excluded_rows_add_no_pay_but_their_unit_social_counts() {
        // 魏二十五式的借调人员：工资表不计发，社保照缴——单位部分要进费用合计
        let mut wei = fact((2026, 11), 2, Some(1), false);
        wei.off_reason = "借调".to_string();
        wei = with_unit(wei, "pension", yuan(160));
        let mut jia = fact((2026, 11), 1, Some(1), true);
        jia = with_amounts(jia, yuan(1_000), yuan(800), yuan(30));
        let table =
            summarize(&[wei, jia], ReportDimension::Department, &no_filter()).expect("汇总");
        let row = &table.rows[0];
        assert_eq!(row.cells[1], ReportCell::Count(1), "不计发的人不进人数");
        assert_eq!(
            row.cells[2],
            ReportCell::Money(yuan(1_000)),
            "不计发的行没有工资"
        );
        assert_eq!(
            row.cells[7],
            ReportCell::Money(yuan(160)),
            "单位社保跟着参保走，计发与否都算"
        );
        assert_eq!(row.person_months, 1, "只有计发的行算人月");
    }

    #[test]
    fn departments_split_and_the_total_dedups_people() {
        let mut rows = Vec::new();
        // 部门 1：甲两个月（去重 1 人、人月 2）
        for month in [(2026, 11), (2026, 12)] {
            rows.push(with_amounts(
                fact(month, 1, Some(1), true),
                yuan(100),
                yuan(80),
                yuan(3),
            ));
        }
        // 部门 2：乙一个月
        rows.push(with_amounts(
            fact((2026, 12), 2, Some(2), true),
            yuan(200),
            yuan(160),
            yuan(6),
        ));
        let table = summarize(&rows, ReportDimension::Department, &no_filter()).expect("汇总");
        assert_eq!(table.rows.len(), 3, "两个部门 + 合计");
        assert_eq!(table.rows[0].label, "部门1", "按名称排序");
        assert_eq!(table.rows[0].person_months, 2);
        let total = &table.rows[2];
        assert_eq!(total.cells[1], ReportCell::Count(2), "人数按人去重");
        assert_eq!(total.person_months, 3, "人月数是各月之和");
        assert_eq!(total.cells[2], ReportCell::Money(yuan(100) * 2 + yuan(200)));
    }

    #[test]
    fn department_filter_keeps_only_the_expanded_set() {
        let rows = vec![
            with_amounts(
                fact((2026, 11), 1, Some(1), true),
                yuan(100),
                yuan(80),
                yuan(3),
            ),
            with_amounts(
                fact((2026, 11), 2, Some(2), true),
                yuan(200),
                yuan(160),
                yuan(6),
            ),
            with_amounts(
                fact((2026, 11), 3, None, true),
                yuan(300),
                yuan(240),
                yuan(9),
            ),
        ];
        // 调用方已把"部门 1 及下级"展开成 {1, 3}（3 挂在 1 下面）；没部门的不在内
        let mut ids = HashSet::new();
        ids.insert(DepartmentId(1));
        ids.insert(DepartmentId(3));
        let filter = ReportFilter {
            department_ids: Some(ids),
            ..ReportFilter::default()
        };
        let table = summarize(&rows, ReportDimension::Department, &filter).expect("汇总");
        // 选了部门集合时，没有部门的事实不属于任何选中部门，整行出局（"未登记"只在不限部门时出现）
        assert_eq!(table.rows.len(), 2, "部门1 + 合计");
        let total = &table.rows[1];
        assert_eq!(
            total.cells[2],
            ReportCell::Money(yuan(100)),
            "部门 2 和没部门的不进合计"
        );
    }

    #[test]
    fn no_department_filter_keeps_the_unset_group() {
        let rows = vec![
            with_amounts(
                fact((2026, 11), 1, Some(1), true),
                yuan(100),
                yuan(80),
                yuan(3),
            ),
            with_amounts(
                fact((2026, 11), 3, None, true),
                yuan(300),
                yuan(240),
                yuan(9),
            ),
        ];
        let table = summarize(&rows, ReportDimension::Department, &no_filter()).expect("汇总");
        assert_eq!(table.rows.len(), 3, "部门1、未登记部门、合计");
        // 行按显示文字排序："未登记"排在"部门1"前面
        assert_eq!(table.rows[0].label, UNSET_LABEL, "没部门的归'未登记'");
    }

    #[test]
    fn month_columns_cover_the_whole_range_and_blank_the_missing_ones() {
        let rows = vec![with_amounts(
            fact((2026, 11), 1, Some(1), true),
            yuan(100),
            yuan(80),
            yuan(3),
        )];
        let filter = ReportFilter {
            from: Some(YearMonth::new(2026, 10).expect("测试月份有效")),
            to: Some(YearMonth::new(2026, 12).expect("测试月份有效")),
            ..ReportFilter::default()
        };
        let table =
            by_month(&rows, ReportDimension::All, ReportMeasure::Gross, &filter).expect("分月");
        assert_eq!(table.columns.len(), 5, "维度值 + 三个月 + 合计");
        // 10 月没有工资表：标签不带"（编辑中）"，格子是空文字；12 月在事实里不存在，但区间里有列
        assert_eq!(table.columns[1].label, "2026-10");
        assert_eq!(table.rows[0].cells[1], ReportCell::Text(String::new()));
        assert_eq!(table.rows[0].cells[2], ReportCell::Money(yuan(100)));
        assert_eq!(table.rows[0].cells[3], ReportCell::Text(String::new()));
        assert_eq!(
            table.rows[1].cells[3],
            ReportCell::Text(String::new()),
            "合计行同样空格"
        );
        assert_eq!(table.rows[1].cells[2], ReportCell::Money(yuan(100)));
    }

    #[test]
    fn open_months_are_marked_in_titles_and_headers() {
        let mut open = fact((2026, 12), 1, Some(1), true);
        open.closed = false;
        open = with_amounts(open, yuan(100), yuan(80), yuan(3));
        let closed = with_amounts(
            fact((2026, 11), 1, Some(1), true),
            yuan(90),
            yuan(70),
            yuan(3),
        );
        let table = summarize(
            &[closed.clone(), open.clone()],
            ReportDimension::All,
            &no_filter(),
        )
        .expect("汇总");
        assert!(table.title.contains("含编辑中的月份"), "{}", table.title);
        // 这两个事实后面还要用，先克隆一份给分月
        let monthly = by_month(
            &[closed.clone(), open.clone()],
            ReportDimension::All,
            ReportMeasure::Gross,
            &no_filter(),
        )
        .expect("分月");
        assert!(
            monthly
                .columns
                .iter()
                .any(|column| column.label == "2026-12（编辑中）"),
            "编辑中的月份列表头加注：{:?}",
            monthly.columns
        );
        // 只看已封账：12 月整体出局，标题不再带提示
        let closed_only = ReportFilter {
            closed_only: true,
            ..ReportFilter::default()
        };
        let filtered =
            summarize(&[closed, open], ReportDimension::All, &closed_only).expect("汇总");
        assert!(
            !filtered.title.contains("含编辑中的月份"),
            "{}",
            filtered.title
        );
        assert_eq!(filtered.rows[1].cells[2], ReportCell::Money(yuan(90)));
    }

    #[test]
    fn a_reversed_range_is_rejected() {
        let rows = vec![fact((2026, 11), 1, Some(1), true)];
        let filter = ReportFilter {
            from: Some(YearMonth::new(2026, 12).expect("测试月份有效")),
            to: Some(YearMonth::new(2026, 11).expect("测试月份有效")),
            ..ReportFilter::default()
        };
        let error = summarize(&rows, ReportDimension::Department, &filter).expect_err("要报错");
        assert!(error.message.contains("起始月份不能晚于结束月份"));
        let error = by_month(
            &rows,
            ReportDimension::Department,
            ReportMeasure::Gross,
            &filter,
        )
        .expect_err("要报错");
        assert!(error.message.contains("起始月份不能晚于结束月份"));
    }

    #[test]
    fn months_and_years_helpers_sort_for_the_year_picker() {
        let facts = vec![
            fact((2026, 12), 1, None, true),
            fact((2026, 8), 1, None, true),
            fact((2025, 11), 1, None, true),
        ];
        assert_eq!(years_of(&facts), vec![2026, 2025], "新的在前");
        let months = months_of(&facts, 2026);
        assert_eq!(
            months,
            vec![
                YearMonth::new(2026, 8).expect("测试月份有效"),
                YearMonth::new(2026, 12).expect("测试月份有效")
            ],
            "从小到大"
        );
        assert!(months_of(&facts, 2024).is_empty());
    }

    #[test]
    fn social_by_kind_skips_zero_and_sums_per_kind() {
        let mut jia = fact((2026, 11), 1, Some(1), true);
        jia = with_unit(jia, "pension", yuan(160));
        jia = with_unit(jia, "hpf", yuan(100));
        let mut yi = fact((2026, 11), 2, Some(1), false);
        yi = with_unit(yi, "pension", yuan(80));
        // 其他单位缴：单位部分是空，不算进本单位
        yi.social.push(SocialFact {
            kind: "medical".to_string(),
            kind_name: "医疗保险".to_string(),
            base_cents: Some(yuan(1_000)),
            person_cents: None,
            unit_cents: None,
            illness_cents: None,
            other_unit: true,
        });
        let kinds = social_by_kind(&[jia, yi], &no_filter(), SocialSide::Unit).expect("按险种");
        assert_eq!(
            kinds,
            vec![
                ("hpf".to_string(), "hpf".to_string(), yuan(100)),
                ("pension".to_string(), "pension".to_string(), yuan(240)),
            ],
            "金额为 0 的险种不返回（医疗只有其他单位缴，单位部分是空）"
        );
    }

    #[test]
    fn headcount_buckets_cover_every_dimension() {
        let rows = vec![
            PersonStatRow {
                employee: EmployeeId(1),
                employee_no: "T0001".to_string(),
                name: "测试甲".to_string(),
                status_code: "on_duty".to_string(),
                status: "在岗".to_string(),
                department_id: Some(DepartmentId(1)),
                department: "部门1".to_string(),
                category: String::new(),
                grade: "R7".to_string(),
                gender: "男".to_string(),
                age: Some(28),
                education: Some("大学本科".to_string()),
                joined_on: None,
            },
            PersonStatRow {
                employee: EmployeeId(2),
                employee_no: "T0002".to_string(),
                name: "测试乙".to_string(),
                status_code: "left".to_string(),
                status: "离职".to_string(),
                department_id: None,
                department: String::new(),
                category: "员工".to_string(),
                grade: String::new(),
                gender: "女".to_string(),
                age: Some(45),
                education: None,
                joined_on: None,
            },
        ];
        let sum = |buckets: &[Bucket]| buckets.iter().map(|bucket| bucket.count).sum::<u32>();
        let on_duty = vec!["on_duty".to_string()];
        assert_eq!(sum(&count_by(&rows, HeadcountDimension::Status, None)), 2);
        assert_eq!(
            sum(&count_by(&rows, HeadcountDimension::Status, Some(&on_duty))),
            1,
            "状态筛选只数在岗"
        );
        assert_eq!(
            sum(&count_by(&rows, HeadcountDimension::Department, None)),
            2,
            "没部门的归'未登记'"
        );
        assert_eq!(sum(&count_by(&rows, HeadcountDimension::Gender, None)), 2);
        assert_eq!(sum(&count_by(&rows, HeadcountDimension::Category, None)), 2);
        assert_eq!(
            sum(&count_by(&rows, HeadcountDimension::Education, None)),
            2
        );
        let bands = count_by(&rows, HeadcountDimension::AgeBand, None);
        assert_eq!(sum(&bands), 2);
        assert_eq!(bands[0].label, AGE_BAND_LABELS[0], "28 岁进第一档");
        assert_eq!(bands[0].count, 1);
        assert!(bands.iter().all(|bucket| bucket.count <= 1), "每人只进一档");
    }

    #[test]
    fn age_bands_cover_the_whole_range() {
        assert_eq!(age_band(0), AGE_BAND_LABELS[0]);
        assert_eq!(age_band(30), AGE_BAND_LABELS[0]);
        assert_eq!(age_band(31), AGE_BAND_LABELS[1]);
        assert_eq!(age_band(40), AGE_BAND_LABELS[1]);
        assert_eq!(age_band(41), AGE_BAND_LABELS[2]);
        assert_eq!(age_band(50), AGE_BAND_LABELS[2]);
        assert_eq!(age_band(51), AGE_BAND_LABELS[3]);
        assert_eq!(age_band(60), AGE_BAND_LABELS[3]);
        assert_eq!(age_band(61), AGE_BAND_LABELS[4]);
        assert_eq!(age_band(200), AGE_BAND_LABELS[4]);
    }

    #[test]
    fn cross_year_by_month_orders_columns_from_early_to_late() {
        let facts = vec![
            with_amounts(fact((2026, 1), 1, None, true), yuan(100), yuan(80), yuan(3)),
            with_amounts(fact((2025, 12), 1, None, true), yuan(90), yuan(70), yuan(3)),
        ];
        let table = by_month(
            &facts,
            ReportDimension::All,
            ReportMeasure::Gross,
            &no_filter(),
        )
        .expect("分月");
        assert_eq!(table.columns[1].label, "2025-12", "从早到晚");
        assert_eq!(table.columns[2].label, "2026-01");
        assert_eq!(
            table.rows[0].cells[3],
            ReportCell::Money(yuan(190)),
            "跨年照加"
        );
    }

    #[test]
    fn employee_dimension_adds_the_latest_department_column() {
        // 甲 11 月在部门 1、12 月调去部门 2：逐人行的"部门"取最新的（12 月）
        let mut nov = fact((2026, 11), 1, Some(1), true);
        nov = with_amounts(nov, yuan(100), yuan(80), yuan(3));
        let mut dec = fact((2026, 12), 1, Some(2), true);
        dec.department = "部门2".to_string();
        dec = with_amounts(dec, yuan(100), yuan(80), yuan(3));
        let table = summarize(&[nov, dec], ReportDimension::Employee, &no_filter()).expect("汇总");
        let columns: Vec<_> = table
            .columns
            .iter()
            .map(|column| column.key.as_str())
            .collect();
        assert_eq!(
            columns,
            vec![
                col::LABEL,
                col::DEPARTMENT,
                col::HEADCOUNT,
                col::GROSS,
                col::SOCIAL_PERSON,
                col::TAX,
                col::UNION,
                col::NET,
                col::SOCIAL_UNIT,
                col::COST
            ]
        );
        let row = &table.rows[0];
        assert_eq!(row.label, "测试1");
        assert_eq!(row.employee, Some(EmployeeId(1)));
        assert_eq!(
            row.cells[1],
            ReportCell::Text("部门2".to_string()),
            "取月份最大的部门"
        );
        assert_eq!(row.person_months, 2);
    }

    fn ym(year: i16, month: i8) -> YearMonth {
        YearMonth::new(year, month).expect("测试月份有效")
    }

    fn range(from: (i16, i8), to: (i16, i8)) -> ReportFilter {
        ReportFilter {
            from: Some(ym(from.0, from.1)),
            to: Some(ym(to.0, to.1)),
            ..ReportFilter::default()
        }
    }

    fn gross_of(table: &ReportTable) -> usize {
        table
            .columns
            .iter()
            .position(|column| column.key == col::GROSS)
            .expect("有应发工资列")
    }

    /// 逐人维度：行按工号排（姓名的字符编码排出来是乱序），"人数"列换成"计发月数"，
    /// 合计行是人月数。
    #[test]
    fn employee_rows_follow_employee_numbers_and_show_paid_months() {
        let m1 = (2026, 11);
        let facts = vec![
            with_amounts(fact(m1, 3, Some(1), true), 300, 280, 10),
            with_amounts(fact(m1, 1, Some(1), true), 100, 90, 5),
            with_amounts(fact((2026, 12), 2, Some(1), true), 200, 190, 8),
            with_amounts(fact(m1, 2, Some(1), true), 200, 190, 8),
        ];
        let table =
            summarize(&facts, ReportDimension::Employee, &range(m1, (2026, 12))).expect("汇总");
        let labels: Vec<&str> = table.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            labels,
            ["测试1", "测试2", "测试3", "合计"],
            "按工号排、合计在最后"
        );
        let count = table
            .columns
            .iter()
            .position(|column| column.key == col::HEADCOUNT)
            .expect("有计发月数列");
        assert_eq!(table.columns[count].label, "计发月数");
        assert_eq!(table.rows[0].cells[count], ReportCell::Count(1));
        assert_eq!(
            table.rows[1].cells[count],
            ReportCell::Count(2),
            "测试2 两个月都计发"
        );
        assert_eq!(
            table.rows[3].cells[count],
            ReportCell::Count(4),
            "合计行是人月数"
        );

        // 其他维度的这一列照旧是去重人数
        let by_dept =
            summarize(&facts, ReportDimension::Department, &range(m1, (2026, 12))).expect("汇总");
        let count = by_dept
            .columns
            .iter()
            .position(|column| column.key == col::HEADCOUNT)
            .expect("有人数列");
        assert_eq!(by_dept.columns[count].label, "人数");
        assert_eq!(
            by_dept.rows[count].cells[count],
            ReportCell::Count(3),
            "三个人去重"
        );
    }

    /// 点表头排序：合计行留在最后，没有数的格（没有工资表的月份）升降序都排在最后，
    /// 值相同的行保持原来的先后。
    #[test]
    fn sort_rows_keeps_the_total_last_and_blanks_last() {
        let m1 = (2026, 8);
        let facts = vec![
            with_amounts(fact(m1, 1, Some(1), true), 300, 280, 10),
            with_amounts(fact(m1, 2, Some(2), true), 100, 90, 5),
            with_amounts(fact(m1, 3, Some(3), true), 200, 190, 8),
            with_amounts(fact(m1, 4, Some(3), true), 50, 45, 3),
        ];
        let mut table =
            summarize(&facts, ReportDimension::Department, &range(m1, m1)).expect("汇总");
        let gross = gross_of(&table);
        fn labels(table: &ReportTable) -> Vec<&str> {
            table.rows.iter().map(|row| row.label.as_str()).collect()
        }
        assert_eq!(labels(&table), ["部门1", "部门2", "部门3", "合计"]);
        sort_rows(&mut table, gross, true);
        assert_eq!(
            labels(&table),
            ["部门1", "部门3", "部门2", "合计"],
            "从大到小"
        );
        sort_rows(&mut table, gross, false);
        assert_eq!(
            labels(&table),
            ["部门2", "部门3", "部门1", "合计"],
            "从小到大"
        );
        sort_rows(&mut table, usize::MAX, true);
        assert_eq!(
            labels(&table),
            ["部门2", "部门3", "部门1", "合计"],
            "列不存在不动"
        );

        // 分月表：2026-09 整月没有工资表（空格列），按它排序谁都不动；部门 2 在 2026-10
        // 这一组没有数（0.00），升序排最前、降序排最后
        let facts = vec![
            with_amounts(fact((2026, 8), 1, Some(1), true), 100, 90, 5),
            with_amounts(fact((2026, 10), 1, Some(1), true), 300, 290, 8),
            with_amounts(fact((2026, 8), 2, Some(2), true), 100, 90, 5),
            with_amounts(fact((2026, 10), 3, Some(3), true), 200, 190, 8),
        ];
        let mut table = by_month(
            &facts,
            ReportDimension::Department,
            ReportMeasure::Gross,
            &range((2026, 8), (2026, 10)),
        )
        .expect("分月");
        let column_of = |table: &ReportTable, key: &str| {
            table
                .columns
                .iter()
                .position(|column| column.key == key)
                .unwrap_or_else(|| panic!("有 {key} 列"))
        };
        let blank = column_of(&table, "2026-09");
        sort_rows(&mut table, blank, false);
        sort_rows(&mut table, blank, true);
        assert_eq!(
            labels(&table),
            ["部门1", "部门2", "部门3", "合计"],
            "空格列排序不动"
        );
        let october = column_of(&table, "2026-10");
        sort_rows(&mut table, october, false);
        assert_eq!(labels(&table), ["部门2", "部门3", "部门1", "合计"]);
        sort_rows(&mut table, october, true);
        assert_eq!(labels(&table), ["部门1", "部门3", "部门2", "合计"]);
    }

    fn facts_08(gross: i64) -> MonthFacts {
        with_amounts(fact((2026, 8), 1, Some(1), true), gross, gross - 10, 5)
    }

    /// 部门维度的行按给定的组织顺序重排；不在清单里的排在最后、保持原有先后，合计行不动。
    #[test]
    fn order_rows_by_department_follows_the_given_order() {
        let m1 = (2026, 8);
        let facts = vec![
            with_amounts(fact(m1, 1, Some(1), true), 100, 90, 5),
            with_amounts(fact(m1, 2, Some(2), true), 100, 90, 5),
            with_amounts(fact(m1, 3, Some(3), true), 100, 90, 5),
        ];
        let mut table =
            summarize(&facts, ReportDimension::Department, &range(m1, m1)).expect("汇总");
        order_rows_by_department(&mut table, &[DepartmentId(3), DepartmentId(1)]);
        let labels: Vec<&str> = table.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(labels, ["部门3", "部门1", "部门2", "合计"]);
    }

    /// 占比全程整数运算、四舍五入到 0.1%；整体为 0 时没有占比。
    #[test]
    fn share_is_rounded_with_integers_only() {
        assert_eq!(share_tenths(2, 3), Some(667));
        assert_eq!(share_tenths(1, 8), Some(125));
        assert_eq!(share_tenths(1, 3), Some(333));
        assert_eq!(share_tenths(0, 5), Some(0));
        assert_eq!(share_tenths(5, 5), Some(1000));
        assert_eq!(share_tenths(-1, 4), Some(-250));
        assert_eq!(share_tenths(1, 0), None, "整体为 0 没有占比");
        assert_eq!(share_tenths(0, 0), None);
        assert_eq!(share_text(767), "76.7%");
        assert_eq!(share_text(1000), "100.0%");
        assert_eq!(share_text(5), "0.5%");
        assert_eq!(share_text(-250), "-25.0%");
    }

    /// 期间里整月没有工资表的月份列在表上；筛选没给区间时是空的。
    #[test]
    fn tables_list_the_months_without_payroll() {
        let facts = vec![
            facts_08(100),
            with_amounts(fact((2026, 11), 1, Some(1), true), 100, 90, 5),
        ];
        let table = summarize(
            &facts,
            ReportDimension::Department,
            &range((2026, 8), (2026, 12)),
        )
        .expect("汇总");
        assert_eq!(
            table.months_without_facts,
            vec![ym(2026, 9), ym(2026, 10), ym(2026, 12)],
            "9、10、12 月没有工资表"
        );
        let table = summarize(
            &facts,
            ReportDimension::Department,
            &ReportFilter::default(),
        )
        .expect("汇总");
        assert!(table.months_without_facts.is_empty(), "没给区间就没有空月");
    }
}
