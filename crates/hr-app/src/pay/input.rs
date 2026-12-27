//! 输入装配：把算一个工资月份要用的全部输入从库里取齐，装成 [`PeriodInput`]（存储与服务分册 3.3、3.4）。
//!
//! **只读**：不改任何库里的数、不读时钟、不补默认值（缺薪酬标准就是 `None`，缺参数留给整月计算去报"还没有设置"）。
//! 封账时每人一行的快照也从这里的结果拆出来，所以这里取错，页面上算错、快照复算也错。
//!
//! 最容易错的是个税的累计数（[`TaxLedger`]）。几条规矩：
//!
//! - 月份有两种：工资规则按工资月份取，个税参数按税款所属期取；累计数按税款所属期归期。比较"谁在前"比的是税款所属期，
//!   同一期之内再比工资月份；
//! - 累计只认**已封账**的月份；`history` 严格是"本期之前"的数，同一税款所属期里前几笔的收入、扣除、税额走 `sibling` 和
//!   `already_withheld_cents`，不往 `history` 里加；
//! - 其他扣除里来自扣除记录的部分按扣除记录**现在**的起止月份算"应扣"，不取已封账月份当时记的数（已封账的数不能改，
//!   少扣的只能靠累计数在编辑中的月份补回来）；手工填的"其他扣除"项仍取各份快照；
//! - 已预扣税额是实际扣缴的数：存下的 R 减去挂在那个月份上的税款差额；
//! - 从快照取回一笔的收入、专项扣除、手工的其他扣除，一律调 `payroll_run::tax_amounts`——和整月计算第 7 步用的是同一个定义。

use std::collections::{BTreeMap, BTreeSet, HashMap};

use hr_domain::civil::Date;
use hr_domain::dates::add_days;
use hr_domain::model::EmployeeId;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    EntryOrigin, PayAdjustment, PayEntry, PayItem, PayItemId, PayItemKind, PayMember, PayMemberId,
    PayMonth, PayPeriod, PayPeriodId, PayRule, PaySnapshot, PaySource, PeriodStatus,
    SalaryStandard, SocialBase, SocialEnrollment, SocialKind, TaxDeduction, TaxOpening, TaxPeriod,
};
use hr_domain::pay_rule::{self, RuleScope, keys};
use hr_domain::payroll;
use hr_domain::payroll_run::{
    AdjustmentInput, EmployeePayInput, EmployeeTaxContext, PayLineResult, PeriodInput,
    SocialContribution, StandardRef, tax_amounts,
};
use hr_domain::snapshot::{self, SnapshotDoc};
use hr_domain::tax::{TaxHistory, TaxPeriodAmounts};
use hr_storage::repo;
use rusqlite::Connection;

use crate::error::AppError;
use crate::pay::view::PayProblemView;
use crate::service::Context;

use super::{Timeline, add_cents, label_of};

/// 装配一个工资月份的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct Assembled {
    /// 交给 `hr_domain::payroll_run::calculate` 的输入。
    pub input: PeriodInput,
    /// 名单行和 `input.employees` 里那一行的对应：第 n 项是名单行的编号。
    pub member_ids: Vec<PayMemberId>,
    /// 不进输入的人（档案已作废、当月一天都不在职、名单口径和薪酬标准的发法不一致、期初累计数或快照有问题），
    /// 页面上当"算不出来"显示；文字能直接显示，前面带着"某（工号）："。
    pub skipped: Vec<PayProblemView>,
    /// 这个月里离开又复职（两段在职）的人：工资按第一段在职的日子算，页面要给一条提醒。
    pub split_employment: Vec<EmployeeId>,
}

/// 装配一个工资月份的输入，自己读环境（名称对照）。只读，不改任何数。
///
/// 给集成测试和只读的核对用。服务层的用例手里已经有读好的环境，用 [`assemble`]，不要在这里重复读一遍。
pub fn assemble_readonly(conn: &Connection, period: &PayPeriod) -> Result<Assembled, AppError> {
    let ctx = Context::load(conn)?;
    assemble(conn, &ctx, period)
}

/// 装配一个工资月份的输入：整月取一次（项目、参数版本、名单、格子、薪酬标准、扣除记录、补差、已封账月份的快照和
/// 期初累计数），再给名单里还在的每个人各装一项（存储与服务分册 3.3）。**只读**；在调用方的连接或事务上做。
pub(crate) fn assemble(
    conn: &Connection,
    ctx: &Context,
    period: &PayPeriod,
) -> Result<Assembled, AppError> {
    let items = repo::pay::pay_items(conn)?;
    let rules = calculation_rules(conn, period)?;
    let members: Vec<PayMember> = repo::pay::pay_members(conn, period.id)?
        .into_iter()
        .filter(|member| member.active)
        .collect();
    let entries = repo::pay::pay_entries(conn, period.id)?;
    let standards = group_by_employee(
        repo::pay::salary_standards(conn, None, false)?,
        |standard: &SalaryStandard| standard.employee_id,
    );
    let deductions = group_by_employee(
        repo::pay::tax_deductions(conn, None, false)?,
        |record: &TaxDeduction| record.employee_id,
    );
    let adjustments = group_by_employee(
        repo::pay::pay_adjustments(conn, Some(period.id), None, false)?,
        |record: &PayAdjustment| record.employee_id,
    );
    // 参保信息、缴费基数按缴费月份（= 工资月份）取现行一段用的；一次读出、按人在内存里查
    let enrollments = group_by_employee(
        repo::social::social_enrollments(conn, None, false)?,
        |row: &SocialEnrollment| row.employee_id,
    );
    let bases = group_by_employee(
        repo::social::social_bases(conn, None, false)?,
        |row: &SocialBase| row.employee_id,
    );
    let ledger = TaxLedger::load(conn, period)?;

    let assembly = Assembly {
        conn,
        ctx,
        period,
        items_by_id: items.iter().map(|item| (item.id, item)).collect(),
        entries_by_member: group_by_member(&entries),
        standards,
        deductions,
        adjustments,
        enrollments,
        bases,
        ledger,
    };

    let mut employees = Vec::with_capacity(members.len());
    let mut member_ids = Vec::with_capacity(members.len());
    let mut skipped = Vec::new();
    let mut split_employment = Vec::new();
    for member in &members {
        match assembly.build_person(member)? {
            Person::Built { input, split } => {
                if split {
                    split_employment.push(input.employee_id);
                }
                employees.push(*input);
                member_ids.push(member.id);
            }
            Person::Skipped(problem) => skipped.push(problem),
        }
    }
    Ok(Assembled {
        input: PeriodInput {
            month: period.month,
            tax_period: period.tax_period,
            items,
            rules,
            employees,
        },
        member_ids,
        skipped,
        split_employment,
    })
}

/// 某个月生效的那一段薪酬标准（不看发法）；没有返回 `None`。两段重叠是数据问题，报错让人去薪酬标准页检查
/// （判断用领域层的 `payroll::check_segments`，文字也是它的）。
fn effective_segment(
    segments: &[SalaryStandard],
    month: PayMonth,
) -> Result<Option<&SalaryStandard>, AppError> {
    payroll::check_segments(segments)?;
    Ok(segments.iter().find(|segment| {
        !segment.voided
            && segment.effective_from <= month.0
            && segment
                .effective_to
                .is_none_or(|effective_to| month.0 <= effective_to)
    }))
}

/// 一组日期段里某个缴费月份现行的一段：起始月 ≤ 月份 ≤ 截止（或没有截止）；
/// 段不该重叠（服务层拦），真碰上了取起始月最新的那段、同月取编号大的，结果才是确定的
/// ——判定和仓储里 `social_enrollment_in` / `social_base_in` 是同一条。作废的段装配时就不取。
fn current_segment<T>(
    segments: &[T],
    of_kind: impl Fn(&T) -> bool,
    month: PayMonth,
    starts: impl Fn(&T) -> hr_domain::dates::YearMonth,
    ends: impl Fn(&T) -> Option<hr_domain::dates::YearMonth>,
    id: impl Fn(&T) -> i64,
) -> Option<&T> {
    segments
        .iter()
        .filter(|segment| {
            of_kind(segment)
                && starts(segment) <= month.0
                && ends(segment).is_none_or(|end| month.0 <= end)
        })
        .max_by_key(|segment| (starts(segment), id(segment)))
}

/// 算这个月要用到的参数版本：对登记清单里计算要用到的每个键，按它的归期（工资规则比工资月份、个税参数比税款所属期）
/// 取"不晚于"的最新一版，取到的才放进输入。发薪日两项和专项附加扣除参考标准不参与计算，不进来。
/// 缺的键**不在这里报错**，留给整月计算报"还没有设置「××」，请到工资规则里填入并核对"。
///
/// 清单之外只多带一样：旧库（v0.1.0）的公积金上下限还是三个档位的那种时，同一个月的 `social.hpf_district`
/// 那一版（领域层 `social::legacy_district_version`）——它不再登记，不带上的话旧库整月算不出公积金。
fn calculation_rules(conn: &Connection, period: &PayPeriod) -> Result<Vec<PayRule>, AppError> {
    let all = repo::pay::pay_rules(conn)?;
    let mut rules = Vec::new();
    for spec in pay_rule::RULES {
        if matches!(
            spec.key,
            keys::PAY_DAY | keys::PAY_MONTH_LAG | keys::DEDUCTION_STANDARDS
        ) {
            continue;
        }
        let month = match spec.scope {
            RuleScope::PayMonth => period.month.0,
            RuleScope::TaxPeriod => period.tax_period.0,
            // 社保参数按缴费月份取，缴费月份默认等于工资月份（二期方案 5.8）
            RuleScope::Contribution => period.month.0,
        };
        if let Some(rule) = pay_rule::effective(&all, spec.key, month) {
            rules.push(rule.clone());
        }
    }
    if let Some(district) = hr_domain::social::legacy_district_version(&all, period.month.0)? {
        rules.push(district.clone());
    }
    Ok(rules)
}

/// 按员工编号分组，装配时按人在内存里查，不做"每个人查一遍"。
fn group_by_employee<T>(
    rows: Vec<T>,
    employee_of: impl Fn(&T) -> EmployeeId,
) -> HashMap<EmployeeId, Vec<T>> {
    let mut grouped: HashMap<EmployeeId, Vec<T>> = HashMap::new();
    for row in rows {
        grouped.entry(employee_of(&row)).or_default().push(row);
    }
    grouped
}

fn group_by_member(entries: &[PayEntry]) -> HashMap<PayMemberId, Vec<&PayEntry>> {
    let mut grouped: HashMap<PayMemberId, Vec<&PayEntry>> = HashMap::new();
    for entry in entries {
        grouped.entry(entry.member_id).or_default().push(entry);
    }
    grouped
}

/// 这个人在扣除记录里某一期的应扣月合计：没作废的记录里起始月不晚于这一期、而且没有截止或这一期不晚于截止月的，
/// 每月金额之和。
fn due_monthly(deductions: &[TaxDeduction], month: TaxPeriod) -> Result<i64, AppError> {
    let mut total = 0;
    for record in deductions {
        if record.start_month <= month
            && record.end_month.is_none_or(|end_month| month <= end_month)
        {
            total = add_cents(total, record.amount_cents)?;
        }
    }
    Ok(total)
}

fn month_out_of_range(month: PayMonth) -> String {
    format!(
        "工资月份 {} 超出了日期能表示的范围，无法计算在职天数",
        month.display()
    )
}

/// 一个人装配下来的两种结局：进了输入（附带"是不是同一个月两段在职"），或者被跳过（带着一条能直接显示的说明）。
enum Person {
    Built {
        input: Box<EmployeePayInput>,
        split: bool,
    },
    Skipped(PayProblemView),
}

/// 一次装配里整月取一次的那些数据，给名单里的每个人各装一项时用。
struct Assembly<'a> {
    conn: &'a Connection,
    ctx: &'a Context,
    period: &'a PayPeriod,
    items_by_id: HashMap<PayItemId, &'a PayItem>,
    entries_by_member: HashMap<PayMemberId, Vec<&'a PayEntry>>,
    standards: HashMap<EmployeeId, Vec<SalaryStandard>>,
    deductions: HashMap<EmployeeId, Vec<TaxDeduction>>,
    adjustments: HashMap<EmployeeId, Vec<PayAdjustment>>,
    /// 参保信息（没作废的全部段），给 [`Self::social_of`] 按缴费月份取现行一段用。
    enrollments: HashMap<EmployeeId, Vec<SocialEnrollment>>,
    /// 缴费基数（没作废的全部段），同上。
    bases: HashMap<EmployeeId, Vec<SocialBase>>,
    ledger: TaxLedger,
}

impl<'a> Assembly<'a> {
    /// 给名单里的人装一项。整月性的问题（仓储错误、薪酬标准两段重叠）返回 `Err`；只是这个人算不了的返回 [`Person::Skipped`]。
    fn build_person(&self, member: &PayMember) -> Result<Person, AppError> {
        // 1. 档案。已作废的不进输入
        let Some(employee) = repo::employee::employee(self.conn, member.employee_id)? else {
            return Ok(Person::Skipped(self.problem(
                member,
                "",
                "",
                "档案不存在，请重新取名单",
            )));
        };
        let employee_no = employee.input.employee_no.clone();
        let name = employee.input.name.clone();
        if employee.voided {
            return Ok(Person::Skipped(self.problem(
                member,
                &employee_no,
                &name,
                "档案已作废，请重新取名单",
            )));
        }

        // 4. 薪酬标准：取到的那一段的发法要和名单行上的口径一致
        let segments = self
            .standards
            .get(&member.employee_id)
            .map_or(&[][..], Vec::as_slice);
        let segment = effective_segment(segments, self.period.month)?;
        if let Some(segment) = segment
            && segment.method != member.pay_method
        {
            return Ok(Person::Skipped(self.problem(
                member,
                &employee_no,
                &name,
                &format!(
                    "名单口径（{}）和现行薪酬标准的发法（{}）不一致，请点「重新取名单」",
                    member.pay_method.label(),
                    segment.method.label()
                ),
            )));
        }
        let standard = segment.map(|segment| StandardRef {
            id: segment.id.0,
            effective_from: segment.effective_from,
            amount_cents: segment.amount_cents,
        });

        // 5. 在职起止日：从月初到月末逐天问"在不在职"。第一个在职的日子是起、第一个连续段的最后一天是止；
        // 后面还有在职的日子就是同一个月里两段在职（离开又复职），第 1 步按第一段算并给一条提醒
        let timeline = Timeline::load(self.conn, &employee)?;
        let first = self
            .period
            .month
            .first_day()
            .ok_or_else(|| AppError::message(month_out_of_range(self.period.month)))?;
        let last = self
            .period
            .month
            .last_day()
            .ok_or_else(|| AppError::message(month_out_of_range(self.period.month)))?;
        let mut runs: Vec<(Date, Date)> = Vec::new();
        let mut day = first;
        loop {
            if timeline.in_service(day) {
                match runs.last_mut() {
                    Some((_, to)) if add_days(*to, 1) == Some(day) => *to = day,
                    _ => runs.push((day, day)),
                }
            }
            if day == last {
                break;
            }
            day = add_days(day, 1)
                .ok_or_else(|| AppError::message(month_out_of_range(self.period.month)))?;
        }
        let Some(&(from, to)) = runs.first() else {
            return Ok(Person::Skipped(self.problem(
                member,
                &employee_no,
                &name,
                &format!(
                    "在 {} 没有一天处于在职状态（入职之前或已经离职），不计算；确实要发请检查档案里的日期或重新取名单",
                    self.period.month.display()
                ),
            )));
        };
        // 两头正好是整月就不折算
        let employed = (from != first || to != last).then_some((from, to));
        let split = runs.len() > 1;

        // 6、7. 这个人的格子：手工项、文字项、被改过的计算项
        let mut manual = Vec::new();
        let mut texts = Vec::new();
        let mut overrides = Vec::new();
        for entry in self
            .entries_by_member
            .get(&member.id)
            .map_or(&[][..], Vec::as_slice)
        {
            let Some(item) = self.items_by_id.get(&entry.item_id) else {
                continue;
            };
            if item.kind == PayItemKind::Text {
                texts.push((item.code.clone(), entry.text_value.clone()));
            } else if entry.origin == EntryOrigin::Override {
                // 被改成扣缴端数的 R：生效的数就是它
                if let Some(cents) = entry.amount_cents {
                    overrides.push((item.code.clone(), cents));
                }
            } else if entry.origin == EntryOrigin::Manual && item.source == PaySource::Manual {
                manual.push((item.code.clone(), entry.amount_cents));
            }
        }

        // 8. 本月落到他名下的一次性发放、补发补扣和税款差额
        let adjustments: Vec<AdjustmentInput> = self
            .adjustments
            .get(&member.employee_id)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|record| AdjustmentInput {
                id: record.id.0,
                kind: record.kind,
                amount_cents: record.amount_cents,
                tax_method: record.tax_method,
                category: record.category,
                in_gross: record.in_gross,
                in_union_base: record.in_union_base,
            })
            .collect();

        // 9. 个税的上下文。不计发的人整个装配成零，只有扣缴端税额照名单行
        let tax = if member.included {
            let deductions = self
                .deductions
                .get(&member.employee_id)
                .map_or(&[][..], Vec::as_slice);
            let label = label_of(&employee_no, &name);
            match self
                .ledger
                .context(self.period, member, &label, deductions)?
            {
                TaxOutcome::Context(tax) => tax,
                TaxOutcome::Skip(message) => {
                    return Ok(Person::Skipped(self.problem(
                        member,
                        &employee_no,
                        &name,
                        &message,
                    )));
                }
            }
        } else {
            EmployeeTaxContext {
                history: TaxHistory::default(),
                sibling: None,
                already_withheld_cents: 0,
                claims_month: true,
                extra_deduction_cents: 0,
                agent_tax_cents: member.agent_tax_cents,
            }
        };

        // 10. 参保与基数按缴费月份（= 工资月份）取好装进输入（二期第 2 步开发方案 1.4.2）。
        //     只装**有参保记录**的险种：一个险种都没有的人 `social` 是空清单（启用自动计算的库里
        //     由领域层记"没有参保信息"的问题；没启用的库里计算根本不读它）；
        //     "本单位缴"而缺基数不在这里拦——交给领域层记问题，问题进"算不出来"清单和 close_check
        let mut social = Vec::new();
        for kind in SocialKind::ALL {
            let Some(enrollment) = current_segment(
                self.enrollments
                    .get(&member.employee_id)
                    .map_or(&[][..], Vec::as_slice),
                |row| row.kind == kind,
                self.period.month,
                |row| row.start_month,
                |row| row.end_month,
                |row| row.id.0,
            ) else {
                continue;
            };
            let base = current_segment(
                self.bases
                    .get(&member.employee_id)
                    .map_or(&[][..], Vec::as_slice),
                |row| row.kind == kind,
                self.period.month,
                |row| row.start_month,
                |row| row.end_month,
                |row| row.id.0,
            );
            social.push(SocialContribution {
                kind: kind.as_str().to_string(),
                status: enrollment.status.as_str().to_string(),
                base_cents: base.map(|base| base.base_cents),
            });
        }

        Ok(Person::Built {
            input: Box::new(EmployeePayInput {
                employee_id: member.employee_id,
                employee_no,
                name,
                // 2. 冻结的文字：部门名称按名单行上取名单时算出的部门翻译
                department_name: self.ctx.names.department_name(member.department_id),
                // 3. 名单行上的口径、计发开关和编号
                member_id: Some(member.id),
                pay_method: member.pay_method,
                included: member.included,
                standard,
                employed,
                manual,
                texts,
                adjustments,
                overrides,
                social,
                tax,
            }),
            split,
        })
    }

    /// 被跳过的人的说明：前面带上"某（工号）："，页面上原样显示。
    fn problem(
        &self,
        member: &PayMember,
        employee_no: &str,
        name: &str,
        message: &str,
    ) -> PayProblemView {
        let label = if employee_no.is_empty() {
            format!("员工编号 {}", member.employee_id.0)
        } else {
            label_of(employee_no, name)
        };
        PayProblemView {
            employee: member.employee_id,
            employee_no: employee_no.to_string(),
            name: name.to_string(),
            message: format!("{label}：{message}"),
        }
    }
}

// ---------- 个税的累计数 ----------

/// 算个税累计数要用的已封账月份和期初累计数：整月读一次，按人在内存里查。
struct TaxLedger {
    /// 本期之前的月份：已封账、税款所属期在本纳税年度、排在本期之前，按（税款所属期，工资月份）从小到大。
    prior: Vec<PriorMonth>,
    /// 本纳税年度的期初累计数。
    openings: HashMap<EmployeeId, TaxOpening>,
}

/// 一个排在本期之前的已封账月份。
struct PriorMonth {
    period: PayPeriod,
    /// 还在名单里的人（不论计不计发）。
    members: HashMap<EmployeeId, PayMember>,
    /// 封账时的快照，按人。
    snapshots: HashMap<EmployeeId, PaySnapshot>,
    /// 挂在这个月份上的税款差额之和（没作废、所在月份没作废），按人。
    tax_differences: HashMap<EmployeeId, i64>,
}

/// 一个人算个税上下文的两种结局：算出来了，或者这个人不进输入（期初累计数填错、快照读不出来）。
enum TaxOutcome {
    Context(EmployeeTaxContext),
    Skip(String),
}

impl TaxLedger {
    /// 读出本期之前的已封账月份（各自的名单、快照、挂在它们上面的税款差额）和本纳税年度的期初累计数。
    ///
    /// "之前的月份"：已封账、税款所属期在本纳税年度、并且排在本期之前——税款所属期早于本期，或者税款所属期相同而工资月份
    /// 在前。没封账的月份不算（封账的先后由 `close_check` 拦），已作废的也不算。
    fn load(conn: &Connection, period: &PayPeriod) -> Result<Self, AppError> {
        let current = period.tax_period;
        let tax_year = current.tax_year();
        let mut prior_periods: Vec<PayPeriod> = repo::pay::pay_periods(conn)?
            .into_iter()
            .filter(|prior| {
                prior.status == PeriodStatus::Closed
                    && prior.tax_period.tax_year() == tax_year
                    && (prior.tax_period < current
                        || (prior.tax_period == current && prior.month < period.month))
            })
            .collect();
        prior_periods.sort_by(|left, right| {
            (left.tax_period, left.month).cmp(&(right.tax_period, right.month))
        });
        let ids: Vec<PayPeriodId> = prior_periods.iter().map(|prior| prior.id).collect();
        let differences = repo::pay::tax_differences_for_origins(conn, &ids)?;
        let mut differences_by_period: BTreeMap<PayPeriodId, Vec<&PayAdjustment>> = BTreeMap::new();
        for record in &differences {
            if let Some(origin) = record.origin_period_id {
                differences_by_period
                    .entry(origin)
                    .or_default()
                    .push(record);
            }
        }
        let mut prior = Vec::with_capacity(prior_periods.len());
        for prior_period in prior_periods {
            let members: HashMap<EmployeeId, PayMember> =
                repo::pay::pay_members(conn, prior_period.id)?
                    .into_iter()
                    .filter(|member| member.active)
                    .map(|member| (member.employee_id, member))
                    .collect();
            let snapshots: HashMap<EmployeeId, PaySnapshot> =
                repo::pay::pay_snapshots(conn, prior_period.id)?
                    .into_iter()
                    .map(|snapshot| (snapshot.employee_id, snapshot))
                    .collect();
            let mut tax_differences: HashMap<EmployeeId, i64> = HashMap::new();
            for record in differences_by_period
                .get(&prior_period.id)
                .map_or(&[][..], Vec::as_slice)
            {
                let total = tax_differences.entry(record.employee_id).or_default();
                *total = add_cents(*total, record.amount_cents)?;
            }
            prior.push(PriorMonth {
                period: prior_period,
                members,
                snapshots,
                tax_differences,
            });
        }
        let openings: HashMap<EmployeeId, TaxOpening> = repo::pay::tax_openings(conn, tax_year)?
            .into_iter()
            .map(|opening| (opening.employee_id, opening))
            .collect();
        Ok(Self { prior, openings })
    }

    /// 给一个计发的人装个税的上下文（存储与服务分册 3.4 的 7 步）。不计发的人不走这里，由调用方直接给零。
    fn context(
        &self,
        period: &PayPeriod,
        member: &PayMember,
        label: &str,
        deductions: &[TaxDeduction],
    ) -> Result<TaxOutcome, AppError> {
        let employee = member.employee_id;
        let current = period.tax_period;
        let tax_year = current.tax_year();
        let mut parts: Vec<TaxHistory> = Vec::new();

        // 1. 期初累计数：只在截至月份和本期同一年度、并且早于本期时采用，`floor` 是它覆盖到的那一期
        let floor: Option<TaxPeriod> = match self.openings.get(&employee) {
            Some(opening)
                if opening.as_of_month.tax_year() == tax_year && opening.as_of_month < current =>
            {
                parts.push(TaxHistory {
                    income_cents: opening.cumulative_income_cents,
                    special_deduction_cents: opening.cumulative_special_deduction_cents,
                    extra_deduction_cents: opening.cumulative_extra_deduction_cents,
                    tax_paid_cents: opening.cumulative_tax_cents,
                    months_employed: opening.months_employed,
                });
                Some(opening.as_of_month)
            }
            Some(opening) => {
                // 期初数是"截至上一期"的累计，截至月份不早于本期（或者不在这一年）是填错了
                let message = if opening.as_of_month.tax_year() == tax_year {
                    format!(
                        "期初累计数的截至月份（{}）不早于本期（{}），请到个税资料里检查",
                        opening.as_of_month.display(),
                        current.display()
                    )
                } else {
                    format!(
                        "期初累计数的截至月份（{}）不在 {} 纳税年度里，请到个税资料里检查",
                        opening.as_of_month.display(),
                        tax_year
                    )
                };
                return Ok(TaxOutcome::Skip(message));
            }
            None => None,
        };
        // 税款所属期是不是在期初数覆盖的范围之后
        let after_floor = |month: TaxPeriod| floor.is_none_or(|floor| floor < month);

        // 2. 任职受雇月份数：从期初数的月份数起算，之后每一个"E 在名单里"的已封账税款所属期加 1——
        //    一个税款所属期只算一个月（同期发两份也只加 1），不计发的月份也算（补充口径 A）。
        //    期初数的月份已经在第 1 步的那一份里，这里只数它之后新增的（`accumulated` 会把各份的月份逐份相加）
        let mut counted_months = 0u32;
        let mut counted: BTreeSet<TaxPeriod> = BTreeSet::new();
        for prior in &self.prior {
            if after_floor(prior.period.tax_period)
                && prior.members.contains_key(&employee)
                && counted.insert(prior.period.tax_period)
            {
                counted_months += 1;
            }
        }

        // 3. 收入、专项扣除、已预扣税额和手工的其他扣除：E 在 Q 里计发的每一个 Q，从快照取回这一笔的数
        let mut before = TaxHistory::default();
        let mut sibling = TaxPeriodAmounts::default();
        let mut has_sibling = false;
        let mut withheld = 0;
        let mut claimed_before = 0;
        for prior in &self.prior {
            if !after_floor(prior.period.tax_period) {
                continue;
            }
            let Some(prior_member) = prior.members.get(&employee) else {
                continue;
            };
            let same_period = prior.period.tax_period == current;
            if same_period {
                has_sibling = true;
            }
            if !prior_member.included {
                continue;
            }
            let (doc, line) = match prior.payment(employee, label) {
                Payment::Ready(doc, line) => (doc, line),
                Payment::Broken(message) => return Ok(TaxOutcome::Skip(message)),
            };
            let that = &doc.input.employees[0];
            let amounts = tax_amounts(&doc.input.items, &that.adjustments, &line.amounts)?;
            // 已预扣税额 = 存下的 R − 挂在 Q 上的税款差额之和（退还多扣的正数让它变小、补收少扣的负数让它变大）
            let stored_r = line.amounts.get(pay_item::INCOME_TAX).copied().unwrap_or(0);
            let paid = stored_r
                .checked_sub(prior.tax_differences.get(&employee).copied().unwrap_or(0))
                .ok_or_else(|| AppError::message("金额超出系统能计算的范围"))?;
            if same_period {
                // 同期的前一笔：三项进 sibling，税额进 already_withheld_cents；不往 history 里加
                sibling.income_cents = add_cents(sibling.income_cents, amounts.income_cents)?;
                sibling.special_deduction_cents = add_cents(
                    sibling.special_deduction_cents,
                    amounts.special_deduction_cents,
                )?;
                sibling.extra_deduction_cents = add_cents(
                    sibling.extra_deduction_cents,
                    add_cents(
                        amounts.extra_deduction_cents,
                        that.tax.extra_deduction_cents,
                    )?,
                )?;
                withheld = add_cents(withheld, paid)?;
                claimed_before = add_cents(claimed_before, that.tax.extra_deduction_cents)?;
            } else {
                before.income_cents = add_cents(before.income_cents, amounts.income_cents)?;
                before.special_deduction_cents = add_cents(
                    before.special_deduction_cents,
                    amounts.special_deduction_cents,
                )?;
                // 手工填的"其他扣除"项（企业年金之类）仍取快照里的数；来自扣除记录的部分在第 4 步按"应扣"另算
                before.extra_deduction_cents =
                    add_cents(before.extra_deduction_cents, amounts.extra_deduction_cents)?;
                before.tax_paid_cents = add_cents(before.tax_paid_cents, paid)?;
            }
        }
        before.months_employed = counted_months;
        parts.push(before);

        // 4. 其他扣除里来自扣除记录的部分：按"应扣"算。税款所属期 q 在期初数之后、本期之前，E 在 q 的某个已封账月份的
        //    名单里（不计发的月份也算，和第 2 步同一个条件），一个税款所属期只算一次
        let mut due_before = 0;
        let mut seen: BTreeSet<TaxPeriod> = BTreeSet::new();
        for prior in &self.prior {
            let month = prior.period.tax_period;
            if after_floor(month)
                && month < current
                && prior.members.contains_key(&employee)
                && seen.insert(month)
            {
                due_before = add_cents(due_before, due_monthly(deductions, month)?)?;
            }
        }
        parts.push(TaxHistory {
            extra_deduction_cents: due_before,
            ..TaxHistory::default()
        });

        let history = TaxHistory::accumulated(&parts)?;

        // 5、6. 同期的前几笔和本笔认领的扣除额
        let due_now = due_monthly(deductions, current)?;
        // 两个都是非负数（扣除记录的金额库里有检查，快照里的认领额是装配出来的），相减不会溢出
        let extra_deduction_cents = if has_sibling {
            // 前几笔里计发的那些笔已经认领的不重复认领；前几笔封账之后才登记、起始月落在本期的扣除由本笔补上。
            // 不计发的笔上面直接跳过了，没有算进 claimed_before
            (due_now - claimed_before).max(0)
        } else {
            due_now
        };

        Ok(TaxOutcome::Context(EmployeeTaxContext {
            history,
            // 前几笔里 E 在名单里（不论计不计发）就是 Some；不计发的笔三项是 0，免得整月计算误报"没有认领本期"
            sibling: has_sibling.then_some(sibling),
            already_withheld_cents: withheld,
            claims_month: !has_sibling,
            extra_deduction_cents,
            // 7. 扣缴端税额照名单行
            agent_tax_cents: member.agent_tax_cents,
        }))
    }
}

/// 从一个已封账月份的快照里取回的一笔：取到了，或者取不到（带着给使用者的说明）。
enum Payment {
    Ready(SnapshotDoc, PayLineResult),
    Broken(String),
}

impl PriorMonth {
    /// 这个已封账月份里某个人的那一笔：封账时的输入（`SnapshotDoc`）和封账那一刻的那一行（`PayLineResult`）。
    /// 快照不存在、读不出来、或者记的不是这个人的输入，都算取不到——已封账的月份本该一人一行快照，缺了是数据坏了，
    /// 这个人不进输入（不猜着累计）。
    fn payment(&self, employee: EmployeeId, label: &str) -> Payment {
        let month = self.period.month.display();
        let broken = |reason: String| {
            Payment::Broken(format!(
                "已封账月份 {month} 里 {label} 的快照{reason}，无法累计个税；请用备份恢复数据或联系维护人员"
            ))
        };
        let Some(snapshot) = self.snapshots.get(&employee) else {
            return broken("不存在".to_string());
        };
        let doc = match snapshot::decode(&snapshot.document_json) {
            Ok(doc) => doc,
            Err(error) => return broken(format!("读不出来（{}）", error.message)),
        };
        let line = match snapshot::decode_result(&snapshot.result_json) {
            Ok(line) => line,
            Err(error) => return broken(format!("读不出来（{}）", error.message)),
        };
        match doc.input.employees.first() {
            Some(that) if that.employee_id == employee => Payment::Ready(doc, line),
            _ => broken("里记的不是这个人的输入".to_string()),
        }
    }
}
