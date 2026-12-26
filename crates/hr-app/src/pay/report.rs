//! "工资及社保报表""分析图表""员工年度明细"三处共用的取数与导出（2026-12-26 登记）。
//!
//! 取数只有一条路：把期间内**未作废**的工资月份装成领域层的 [`MonthFacts`]（每条是
//! "月份 × 名单里的人"），汇总、分月、按险种构成、人员统计的算法全在 `hr-domain` 的
//! `report` 模块——界面和 Excel 都吃同一张 [`ReportTable`]，口径不会各算各的。
//!
//! 几条与别的用例共用的约定：
//! - 工资项目的金额取 [`payroll_view_in`]（和工资表页面同一套：已封账月份读存的格、
//!   编辑中月份现算），只有计发行的金额进汇总（口径 1）；
//! - 社保**单位部分**走缴费明细表导出的同一套算法（`export::kind_money`，从那里抽出来的
//!   共用函数），参保与计发无关，所以不计发的行也带社保事实——费用合计才对得上"单位实际
//!   出的钱"（借调、待岗的人工资表不计发、社保照缴）；
//! - 部门取名单行上的"月末所在部门"，缺失时退回档案当前部门（口径 3）；
//! - 导出写完文件才记操作日志（和名册、工资表导出同一顺序），摘要不含金额、不含路径。

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{Department, DepartmentId, Education, Employee, EmployeeId};
use hr_domain::pay_model::{
    EnrollStatus, PayMonth, PayPeriod, PeriodStatus, SocialBase, SocialEnrollment, SocialKind,
};
use hr_domain::report::{
    MonthFacts, PersonStatRow, ReportCell, ReportDimension, ReportFilter, ReportMeasure,
    ReportTable, SocialFact, by_month, col, order_rows_by_department, summarize,
};
use hr_domain::roster::RosterContext as _;
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rust_xlsxwriter::{Format, FormatAlign, FormatBorder, Workbook, XlsxError};

use crate::error::AppError;
use crate::pay::entries::payroll_view_in;
use crate::pay::export::{current_base, current_enrollment, kind_money, social_params_in};
use crate::rosters::{with_extension, yuan};
use crate::service::{Context, HrService};

/// 操作日志里"工资及社保报表"的对象种类（导出用例自记一笔；报表没有对应的表，用不上
/// `codes::entity` 里按表名起的常量）。
const ENTITY_PAY_REPORT: &str = "pay_report";

/// 部门下拉的一项（带层级缩进的显示文字，给"组织范围"筛选和图表下钻用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepartmentOption {
    pub id: DepartmentId,
    /// 下拉里显示的文字：全角空格按层级缩进 + 部门名。
    pub label: String,
    /// 层级深度（一级部门是 0）；界面要自己排样式时用它，不要数 `label` 里的空格。
    pub depth: usize,
}

// ---------- 事实的装配 ----------

/// 一个人在一个月里各险种的社保事实（参保信息、基数、参数都是整月各取一次后的分组结果）。
///
/// 参数没设置齐（`params` 是 `None`）时险种事实照出，个人 / 单位部分是空——参保是主数据，
/// 不因为算不出钱就当这个人没参保（口径同缴费明细表：算不出来留空，不能当 0）。
fn social_facts_of(
    employee: EmployeeId,
    month: PayMonth,
    params: Option<&hr_domain::social::SocialParams>,
    items: &[hr_domain::pay_model::PayItem],
    enrollments: &HashMap<EmployeeId, Vec<SocialEnrollment>>,
    bases: &HashMap<EmployeeId, Vec<SocialBase>>,
) -> Result<Vec<SocialFact>, AppError> {
    let mut facts = Vec::new();
    for kind in SocialKind::ALL {
        let Some(enrollment) = current_enrollment(enrollments.get(&employee), kind, month) else {
            continue;
        };
        // "不缴"的险种没有事实：两边都不缴，报表和图表上都不出现（口径同缴费明细表"不出行"）
        if enrollment.status == EnrollStatus::None {
            continue;
        }
        let base_cents =
            current_base(bases.get(&employee), kind, month).map(|base| base.base_cents);
        let (person_cents, unit_cents, illness_cents) = match params {
            Some(params) => {
                let money = kind_money(kind, enrollment.status, base_cents, params, items)?;
                (money.person_cents, money.unit_cents, money.illness_cents)
            }
            None => (None, None, None),
        };
        facts.push(SocialFact {
            kind: kind.as_str().to_string(),
            kind_name: kind.label().to_string(),
            base_cents,
            person_cents,
            unit_cents,
            illness_cents,
            other_unit: enrollment.status == EnrollStatus::OtherUnit,
        });
    }
    Ok(facts)
}

/// 一个月的名单行装成事实。整月各取一次的：档案（含已作废的——计发过后作废的人，
/// 行还要认得出是谁）、名单行的月末部门、工资项目、社保参数、参保、基数。
fn month_facts_in(
    conn: &rusqlite::Connection,
    ctx: &Context,
    period: &PayPeriod,
) -> Result<Vec<MonthFacts>, AppError> {
    let view = payroll_view_in(conn, ctx, period.month)?;
    let employees: HashMap<EmployeeId, Employee> = repo::employee::employees(
        conn,
        &EmployeeQuery {
            include_voided: true,
            ..EmployeeQuery::default()
        },
    )?
    .into_iter()
    .map(|employee| (employee.id, employee))
    .collect();
    // 名单行上的"月末所在部门"（口径 3）；`payroll_view_in` 给了名称没给编号，这里按人取一次
    let member_departments: HashMap<EmployeeId, Option<DepartmentId>> =
        repo::pay::pay_members(conn, period.id)?
            .into_iter()
            .filter(|member| member.active)
            .map(|member| (member.employee_id, member.department_id))
            .collect();
    let items = repo::pay::pay_items(conn)?;
    let params = social_params_in(conn, period.month)?;
    let mut enrollments: HashMap<EmployeeId, Vec<SocialEnrollment>> = HashMap::new();
    for row in repo::social::social_enrollments(conn, None, false)? {
        enrollments.entry(row.employee_id).or_default().push(row);
    }
    let mut bases: HashMap<EmployeeId, Vec<SocialBase>> = HashMap::new();
    for row in repo::social::social_bases(conn, None, false)? {
        bases.entry(row.employee_id).or_default().push(row);
    }

    let mut facts = Vec::with_capacity(view.lines.len());
    for line in &view.lines {
        let employee = employees.get(&line.employee_id);
        // 月末部门优先；名单行上没有（取名单时人还没分部门）退回档案当前部门
        let department_id = member_departments
            .get(&line.employee_id)
            .copied()
            .flatten()
            .or_else(|| employee.and_then(|employee| employee.input.department_id));
        let category = employee.map_or_else(String::new, |employee| {
            ctx.names.dict(
                codes::dict::PERSON_CATEGORY,
                employee.input.category_code.as_deref().unwrap_or_default(),
            )
        });
        let grade = employee.map_or_else(String::new, |employee| {
            ctx.names.grade_name(employee.input.job_grade_id)
        });
        // 工资金额只有计发行才有（口径 1）；`view` 的格是 `Option`，有数才进
        let amounts: BTreeMap<String, i64> = if line.included {
            line.amounts
                .iter()
                .filter_map(|(code, cents)| cents.map(|cents| (code.clone(), cents)))
                .collect()
        } else {
            BTreeMap::new()
        };
        facts.push(MonthFacts {
            month: period.month.0,
            closed: period.status == PeriodStatus::Closed,
            employee: line.employee_id,
            employee_no: line.employee_no.clone(),
            name: line.name.clone(),
            department_id,
            department: ctx.names.department_name(department_id),
            category,
            grade,
            included: line.included,
            off_reason: line.off_reason.clone(),
            amounts,
            social: social_facts_of(
                line.employee_id,
                period.month,
                params.as_ref(),
                &items,
                &enrollments,
                &bases,
            )?,
        });
    }
    Ok(facts)
}

// ---------- 服务方法 ----------

impl HrService {
    /// 期间（闭区间）内所有未作废工资月份的事实，按月份、工号排序。报表、图表、个人年度明细
    /// 都从这里取数。`from > to` 报"起始月份不能晚于结束月份"。只读，不写库、不记日志。
    pub fn pay_facts(&self, from: YearMonth, to: YearMonth) -> Result<Vec<MonthFacts>, AppError> {
        if from > to {
            return Err(AppError::message("起始月份不能晚于结束月份"));
        }
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            let mut facts = Vec::new();
            for period in repo::pay::pay_periods(conn)? {
                // 已作废的月份整体出局（口径 1）；编辑中、已封账的都进
                if period.status == PeriodStatus::Voided {
                    continue;
                }
                if period.month.0 < from || period.month.0 > to {
                    continue;
                }
                facts.extend(month_facts_in(conn, &ctx, &period)?);
            }
            facts.sort_by(|left, right| {
                left.month
                    .cmp(&right.month)
                    .then_with(|| left.employee_no.cmp(&right.employee_no))
            });
            Ok(facts)
        })
    }

    /// 一张报表。`measure` 是 `None` 时出汇总表，`Some(口径)` 时出该口径的分月表；
    /// 算法在 `hr-domain` 的 `report`，这里只管取事实和转错误。筛选里的部门集合要调用方
    /// 先用 [`Self::expand_department`] 把"含下级"展开好（口径 5）。
    ///
    /// 期间没给全时按库里最早的、最晚的工资月份取；一个工资月份都没有时报
    /// "还没有工资数据，不能生成报表"（界面据此显示引导）。
    pub fn pay_report(
        &self,
        filter: ReportFilter,
        dimension: ReportDimension,
        measure: Option<ReportMeasure>,
    ) -> Result<ReportTable, AppError> {
        let (from, to) = match (filter.from, filter.to) {
            (Some(from), Some(to)) => (from, to),
            _ => self
                .pay_month_span()
                .ok_or_else(|| AppError::message("还没有工资数据，不能生成报表"))?,
        };
        let facts = self.pay_facts(from, to)?;
        let mut table = match measure {
            Some(measure) => by_month(&facts, dimension, measure, &filter)?,
            None => summarize(&facts, dimension, &filter)?,
        };
        // 部门维度的行按组织树的先后排（重排的算法在领域层，树里的顺序只有这里知道）；
        // 读不到部门清单时保持按名称的顺序
        if dimension == ReportDimension::Department {
            let order: Vec<DepartmentId> = self
                .department_options()
                .into_iter()
                .map(|option| option.id)
                .collect();
            order_rows_by_department(&mut table, &order);
        }
        Ok(table)
    }

    /// 某个人某一年度（自然年）的逐月事实，月份从小到大。这一年没有工资表、这个人不在
    /// 名单里时返回空的列表——界面据此显示"这一年没有记录"。
    pub fn employee_pay_year(
        &self,
        employee: EmployeeId,
        year: i32,
    ) -> Result<Vec<MonthFacts>, AppError> {
        let year = i16::try_from(year)
            .map_err(|_| AppError::message("年份超出范围，请填 1–32767 之间的年份"))?;
        let from = YearMonth::new(year, 1).expect("一月是合法月份");
        let to = YearMonth::new(year, 12).expect("十二月是合法月份");
        let mut facts: Vec<MonthFacts> = self
            .pay_facts(from, to)?
            .into_iter()
            .filter(|fact| fact.employee == employee)
            .collect();
        facts.sort_by_key(|fact| fact.month);
        Ok(facts)
    }

    /// 有工资月份的年份，新的在前（年度切换下拉的顺序）。已作废的月份不算"有"。
    /// 读库出错时按没有工资数据处理（返回空列表）——它只用来摆下拉，界面随后取报表时
    /// 会得到真正的错误。
    pub fn pay_report_years(&self) -> Vec<i32> {
        self.read(|conn| {
            let mut years: Vec<i32> = repo::pay::pay_periods(conn)?
                .into_iter()
                .filter(|period| period.status != PeriodStatus::Voided)
                .map(|period| i32::from(period.month.0.year))
                .collect();
            years.sort_unstable();
            years.dedup();
            years.reverse();
            Ok(years)
        })
        .unwrap_or_default()
    }

    /// 库里最早、最晚的工资月份（都不算已作废的）；一个都没有时是 `None`。
    /// 读库出错按 `None` 处理，理由同 [`Self::pay_report_years`]。
    pub fn pay_month_span(&self) -> Option<(YearMonth, YearMonth)> {
        self.read(|conn| {
            let months: Vec<YearMonth> = repo::pay::pay_periods(conn)?
                .into_iter()
                .filter(|period| period.status != PeriodStatus::Voided)
                .map(|period| period.month.0)
                .collect();
            let from = months.iter().min().copied();
            let to = months.iter().max().copied();
            Ok(from.zip(to))
        })
        .unwrap_or(None)
    }

    /// 全部部门，按树的顺序（父在前、同级按排序值），显示文字带层级缩进。
    /// "组织范围"筛选和图表下钻的下拉都用它。读库出错按空列表处理（下拉摆不出选项，
    /// 报表本身照常能出全公司的数）。
    pub fn department_options(&self) -> Vec<DepartmentOption> {
        self.read(department_options_in).unwrap_or_default()
    }

    /// 一个部门及其所有下级（口径 5 的展开）。读库出错按只有它自己处理。
    pub fn expand_department(&self, id: DepartmentId) -> Vec<DepartmentId> {
        self.read(|conn| {
            let departments = repo::org::departments(conn, None)?;
            Ok(expand_department_in(&departments, id))
        })
        .unwrap_or_else(|_| vec![id])
    }

    /// 未作废员工的人员统计行（年龄按今天算、最高学历取教育记录里最高的一条）。
    /// 人员统计的页面和图表都从这里取数。
    pub fn person_stats(&self) -> Result<Vec<PersonStatRow>, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            let mut rows = Vec::new();
            for employee in repo::employee::employees(conn, &EmployeeQuery::default())? {
                let input = &employee.input;
                let educations = repo::records::educations(conn, employee.id, false)?;
                rows.push(PersonStatRow {
                    employee: employee.id,
                    employee_no: input.employee_no.clone(),
                    name: input.name.clone(),
                    status_code: input.employment_status.clone(),
                    status: ctx
                        .names
                        .dict(codes::dict::EMPLOYMENT_STATUS, &input.employment_status),
                    department_id: input.department_id,
                    department: ctx.names.department_name(input.department_id),
                    category: ctx.names.dict(
                        codes::dict::PERSON_CATEGORY,
                        input.category_code.as_deref().unwrap_or_default(),
                    ),
                    grade: ctx.names.grade_name(input.job_grade_id),
                    gender: ctx.names.dict(
                        codes::dict::GENDER,
                        input.gender.as_deref().unwrap_or_default(),
                    ),
                    age: input
                        .birth_date
                        .and_then(|birth| hr_domain::tenure::age_at(birth, ctx.today))
                        .and_then(|age| u8::try_from(age).ok()),
                    education: best_education(&educations, &ctx),
                    joined_on: input.company_entry_date,
                });
            }
            // 排序同员工列表：部门的排序值，再按工号
            rows.sort_by(|left, right| {
                ctx.names
                    .department_order(left.department_id)
                    .cmp(&ctx.names.department_order(right.department_id))
                    .then_with(|| left.employee_no.cmp(&right.employee_no))
            });
            Ok(rows)
        })
    }

    /// 把一张算好的报表写成 Excel：第一行标题（报表自带：名字 + 期间 + 维度）、第二行表头、
    /// 数字列 `#,##0.00`（人数整数），合计行加粗；工作表名用报表标题（Excel 最长 31 字符，
    /// 超出截断）。`path` 没带扩展名时补 `.xlsx`。写完文件记一条操作日志（谁、何时、导出了
    /// 哪张报表、多少行；不含金额、不含路径），写失败不记。文件名由界面给。
    pub fn export_report(&self, table: &ReportTable, path: &Path) -> Result<(), AppError> {
        let path = with_extension(path);
        write_report_workbook(table, &path)?;
        // 文件写成功之后才记日志（同一期名册、工资表导出的顺序）
        self.transaction(|tx| {
            self.audit(
                tx,
                codes::audit::EXPORT,
                ENTITY_PAY_REPORT,
                "",
                format!("导出「{}」：共 {} 行", table.title, table.rows.len()),
                "",
            )
        })?;
        Ok(())
    }

    // 某个人某一年度事实里出现过的年份、月份这类小问题，界面直接用领域层
    // `hr_domain::report` 的 `years_of` / `months_of` 对 `employee_pay_year` 的结果算
    // （纯函数，不算业务计算），不在这里再包一层。
}

// 领域层 `report` 的其余入口（按险种构成、分月序列、人员分桶）界面直接对
// [`Self::pay_facts`] / [`Self::person_stats`] 的结果调用，不在这里再包一层。

// ---------- 部门树 ----------

/// 全部部门按树的顺序（父在前、同级按排序值）摆成带缩进的下拉项。
fn department_options_in(conn: &rusqlite::Connection) -> Result<Vec<DepartmentOption>, AppError> {
    let departments = repo::org::departments(conn, None)?;
    let mut by_parent: BTreeMap<Option<i64>, Vec<&Department>> = BTreeMap::new();
    for department in &departments {
        by_parent
            .entry(department.parent_id.map(|id| id.0))
            .or_default()
            .push(department);
    }
    // 同级按排序值、再按编号（HashMap 没有稳定顺序，排一次；`department_order` 同一条）
    for children in by_parent.values_mut() {
        children.sort_by_key(|department| (department.sort_order, department.id.0));
    }
    let mut options = Vec::with_capacity(departments.len());
    // 递归深度受部门层数限制，真树不会深到栈爆；循环引用（数据坏了）用深度封顶兜住
    fn walk(
        by_parent: &BTreeMap<Option<i64>, Vec<&Department>>,
        parent: Option<i64>,
        depth: usize,
        options: &mut Vec<DepartmentOption>,
    ) {
        if depth > 32 {
            return;
        }
        for department in by_parent.get(&parent).map_or(&[][..], Vec::as_slice) {
            // 全角空格缩进：下拉里一级、二级一眼分得清
            options.push(DepartmentOption {
                id: department.id,
                label: format!("{}{}", "\u{3000}".repeat(depth), department.name),
                depth,
            });
            walk(by_parent, Some(department.id.0), depth + 1, options);
        }
    }
    walk(&by_parent, None, 0, &mut options);
    Ok(options)
}

/// 一个部门及其所有下级（口径 5）。孤儿节点（上级编号指向不存在的部门）不再往下展开。
fn expand_department_in(departments: &[Department], root: DepartmentId) -> Vec<DepartmentId> {
    let mut children: BTreeMap<Option<i64>, Vec<DepartmentId>> = BTreeMap::new();
    for department in departments {
        children
            .entry(department.parent_id.map(|id| id.0))
            .or_default()
            .push(department.id);
    }
    for list in children.values_mut() {
        list.sort();
    }
    let mut expanded = Vec::new();
    let mut queue = vec![root];
    // 防环：展开数不超过部门总数就一定停
    while let Some(id) = queue.pop() {
        if expanded.contains(&id) {
            continue;
        }
        expanded.push(id);
        for child in children.get(&Some(id.0)).map_or(&[][..], Vec::as_slice) {
            queue.push(*child);
        }
    }
    expanded
}

/// 教育记录里层次最高的一条的名称。学历的高低用它在「学历」字典里的排序值（越靠前越高，
/// 同名册导出的 `level_rank`）；没有登记学历层次的记录不参与；一条都没有时是 `None`。
fn best_education(educations: &[Education], ctx: &Context) -> Option<String> {
    educations
        .iter()
        .filter_map(|record| record.level.as_deref())
        .filter(|level| !level.trim().is_empty())
        .map(|level| (ctx.level_rank(level), level))
        .filter(|(rank, _)| rank.is_some())
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, level)| ctx.names.dict(codes::dict::EDUCATION_LEVEL, level))
}

// ---------- Excel 导出 ----------

/// 一套报表专用的格式。名册的 `Styles` 没有"合计行加粗"的变体，这里自己拼一份；
/// 颜色一律不写死，边框、加粗都和名册一致。
struct ReportFormats {
    title: Format,
    head: Format,
    text: Format,
    number: Format,
    money: Format,
    text_bold: Format,
    number_bold: Format,
    money_bold: Format,
}

impl ReportFormats {
    fn new() -> Self {
        let boxed = Format::new().set_border(FormatBorder::Thin);
        Self {
            title: Format::new()
                .set_bold()
                .set_font_size(16)
                .set_align(FormatAlign::Center),
            head: boxed.clone().set_bold().set_align(FormatAlign::Center),
            text: boxed.clone().set_align(FormatAlign::Center),
            number: boxed.clone().set_align(FormatAlign::Center),
            money: boxed.clone().set_num_format("#,##0.00"),
            text_bold: boxed.clone().set_bold().set_align(FormatAlign::Center),
            number_bold: boxed.clone().set_bold().set_align(FormatAlign::Center),
            money_bold: boxed.set_bold().set_num_format("#,##0.00"),
        }
    }
}

/// 写报表工作簿：标题行（合并整行）、表头行、数据行（合计行加粗）、冻结表头。
fn write_report_workbook(table: &ReportTable, path: &Path) -> Result<(), AppError> {
    // 列空了没法定合并范围——算好报表不可能没有列，这里只是兜底
    let last_col = u16::try_from(table.columns.len().saturating_sub(1))
        .map_err(|_| AppError::message("报表的列数超出 Excel 能放下的范围"))?;
    let formats = ReportFormats::new();
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    // 工作表名最长 31 个字符，完整标题放不下；取“模式 + 首列表头”的短名，完整标题仍在第 1 行
    sheet.set_name(sheet_name(table)).map_err(xlsx_error)?;
    sheet
        .merge_range(0, 0, 0, last_col, &table.title, &formats.title)
        .map_err(xlsx_error)?;
    sheet.set_row_height(0, 30).map_err(xlsx_error)?;

    // 列宽按表头和各行内容估（汉字按两个字符算），给报表的数字留足千分位的位置
    let mut widths = vec![0.0_f64; table.columns.len()];
    for (index, column) in table.columns.iter().enumerate() {
        widths[index] = display_width(&column.label);
    }
    for row in &table.rows {
        for (index, cell) in row.cells.iter().enumerate() {
            let text = match cell {
                ReportCell::Text(text) => display_width(text),
                ReportCell::Money(cents) => display_width(&hr_domain::money::format_cents(*cents)),
                ReportCell::Count(count) => count.to_string().len() as f64,
            };
            widths[index] = widths[index].max(text);
        }
    }
    for (index, width) in widths.iter().enumerate() {
        // 表头短、内容也短的列不至于挤成一条；备注类的长文字封顶
        let width = width.clamp(8.0, 40.0) + 2.0;
        sheet
            .set_column_width(index as u16, width)
            .map_err(xlsx_error)?;
        sheet
            .write_string_with_format(1, index as u16, &table.columns[index].label, &formats.head)
            .map_err(xlsx_error)?;
    }
    sheet.set_row_height(1, 26).map_err(xlsx_error)?;

    for (row_index, row) in table.rows.iter().enumerate() {
        let out_row = (row_index + 2) as u32;
        sheet.set_row_height(out_row, 22).map_err(xlsx_error)?;
        for (cell_index, cell) in row.cells.iter().enumerate() {
            let out_col = cell_index as u16;
            // 合计行加粗（交付口径），文字、数字、金额各有加粗版格式
            let bold = row.is_total;
            match cell {
                ReportCell::Text(text) => {
                    let format = if bold {
                        &formats.text_bold
                    } else {
                        &formats.text
                    };
                    if text.is_empty() {
                        sheet
                            .write_blank(out_row, out_col, format)
                            .map_err(xlsx_error)?;
                    } else {
                        sheet
                            .write_string_with_format(out_row, out_col, text, format)
                            .map_err(xlsx_error)?;
                    }
                }
                // "分"换算成元的数值格只在写进 Excel 这一步出现浮点（红线 6 的既定例外）
                ReportCell::Money(cents) => {
                    let format = if bold {
                        &formats.money_bold
                    } else {
                        &formats.money
                    };
                    sheet
                        .write_number_with_format(out_row, out_col, yuan(*cents), format)
                        .map_err(xlsx_error)?;
                }
                ReportCell::Count(count) => {
                    let format = if bold {
                        &formats.number_bold
                    } else {
                        &formats.number
                    };
                    sheet
                        .write_number_with_format(out_row, out_col, f64::from(*count), format)
                        .map_err(xlsx_error)?;
                }
            }
        }
    }
    // 表头行加自动筛选：拿到表的人要先按金额筛、排序。合计行不放进筛选范围，
    // 免得在 Excel 里排序时被卷进数据行中间
    let data_rows = table.rows.iter().filter(|row| !row.is_total).count();
    if data_rows > 0 {
        sheet
            .autofilter(1, 0, (data_rows + 1) as u32, last_col)
            .map_err(xlsx_error)?;
    }
    // 表下的脚注：编辑中的月份、没有工资表的月份、逐人表的"计发月数"
    let notes = report_notes(table);
    if !notes.is_empty() {
        // 数据之后空一行再写
        for (offset, note) in notes.iter().enumerate() {
            sheet
                .write_string((table.rows.len() + 3 + offset) as u32, 0, note)
                .map_err(xlsx_error)?;
        }
    }
    sheet.set_freeze_panes(2, 0).map_err(xlsx_error)?;
    workbook.save(path).map_err(|err| {
        AppError::message(format!("保存导出文件失败（{}）：{err}", path.display()))
    })?;
    Ok(())
}

/// 工作表名。Excel 限 31 个字符，完整标题截到第 31 个字正好停在半截话上
/// （“工资及社保汇总（2026-08 至 2026-12，按部门，含”），所以取“模式 + 首列表头”的短名：
/// “工资及社保汇总_部门”“工资及社保分月_姓名”。首列表头是维度名，没有 Excel 禁止的字符。
fn sheet_name(table: &ReportTable) -> String {
    // 分月表有“合计”列（各月之后），汇总表只有合计行、没有这一列
    let mode = if table
        .columns
        .iter()
        .any(|column| column.key == hr_domain::report::col::TOTAL)
    {
        "分月"
    } else {
        "汇总"
    };
    let first = table
        .columns
        .first()
        .map(|column| column.label.as_str())
        .unwrap_or("报表");
    format!("工资及社保{mode}_{first}")
}

/// 表下的脚注，各一句：有编辑中的月份、有整月没有工资表、逐人表的"计发月数"；都没有时是空的。
fn report_notes(table: &ReportTable) -> Vec<String> {
    let mut notes = Vec::new();
    if table.title.contains("含编辑中的月份") {
        notes.push("注：含编辑中的月份，这些月份的数字还会变。".to_string());
    }
    if !table.months_without_facts.is_empty() {
        let months: Vec<String> = table
            .months_without_facts
            .iter()
            .map(|month| month.display())
            .collect();
        notes.push(format!("注：{} 没有工资表，表里留空。", months.join("、")));
    }
    if table
        .columns
        .iter()
        .any(|column| column.key == col::HEADCOUNT && column.label == "计发月数")
    {
        notes.push(
            "注：“计发月数”是这个人在期间内计发工资的月份数；合计行是各月计发人数之和（人月数）。"
                .to_string(),
        );
    }
    notes
}

/// 文字的显示宽度：汉字和全角标点按 2、其余按 1（列宽估算法同名册导出）。
fn display_width(text: &str) -> f64 {
    text.chars()
        .map(|ch| {
            let code = u32::from(ch);
            // 常用的 CJK 汉字、全角标点、全角空格按两个字位算；其余按 1
            if (0x4E00..=0x9FFF).contains(&code)
                || (0x3000..=0x303F).contains(&code)
                || (0xFF00..=0xFFEF).contains(&code)
            {
                2.0
            } else {
                1.0
            }
        })
        .sum()
}

fn xlsx_error(err: XlsxError) -> AppError {
    AppError::message(format!("写出 Excel 文件失败：{err}"))
}
