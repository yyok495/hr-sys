//! 工资月份与名单的用例（WP10）：新建月份、作废、重新取名单、计发开关、手工加入与移出、名单差异、实发为负的处理说明
//! （二期开发方案 3.6；存储与服务分册 4.1、5.1、5.2）。
//!
//! 名单不是"把花名册导进工资表"：新建月份和"重新取名单"时，服务层按一条规则从一期的员工主数据算出名单，存进
//! `pay_member`——一个没作废的员工进工资月份 M 的名单，当且仅当 M 里至少有一天他在职（一期的
//! `employment::employed_on`，离开当天不算），而且他这一天的「在岗状态」的工资口径不是"不进工资表"。名单在新建时
//! 生成并存下，之后档案有变动不会自动改，要点"重新取名单"；已封账的月份不能重取。
//!
//! 几条规矩（各用例都照它做）：
//! - 已封账月份的结果不能修改（红线 4）：针对月份的写用例在事务里第一件事调 [`super::ensure_editable`]，
//!   库里另有触发器作第二道；
//! - 不物理删除（红线 2）：误建的月份只标"已作废"；"重新取名单"移出的人、手工移出的人只是置 `active = 0`，手工项留着；
//! - 不计发不改档案里的状态（二期方案 6.3）：关掉计发只是名单行上的开关，要选原因、记日志；
//! - 每个写用例都记操作日志，摘要里不写金额（二期开发方案 1.5 第 6 条）：月份的日志用月份文字当对象编号，
//!   名单的日志用 `YYYY-MM:<工号>`。
//!
//! 每个写用例拆成两层（存储与服务分册 3.1）：`HrService` 上的外壳只开事务、取环境、读一次时钟；`_in` 主体在调用方的事务里
//! 做事，时间和操作人由调用方用 [`Actor`] 传进来、自己不读时钟（总纲 WP39），演示数据在自己的事务里直接调它，走的才是和
//! 服务层一模一样的写入路径。

use std::collections::{HashMap, HashSet};

use hr_domain::civil::Date;
use hr_domain::clock;
use hr_domain::dates::{self, add_days};
use hr_domain::model::codes;
use hr_domain::model::{
    ChangeRef, DepartmentId, DictItem, Employee, EmployeeId, EmploymentChange, RosterKind,
};
use hr_domain::pay_model::{
    JoinSource, PayMember, PayMemberId, PayMethod, PayMonth, PayPeriod, PayPeriodId, PayPolicy,
    PeriodStatus, SalaryStandard, TaxPeriod, default_policy,
};
use hr_domain::pay_rule;
use hr_domain::payroll;
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rusqlite::{Connection, Transaction};

use crate::HrService;
use crate::error::AppError;
use crate::pay::view::{
    DiffRow, MemberDiff, MemberLabel, MemberRefresh, PayPeriodView, PeriodDefaults,
};
use crate::pay::{Timeline, audit_in, label_of, recalculate_in};
use crate::service::Context;

use super::{ensure_editable, period_by_month};

// ---------- 小件 ----------

/// 工资月份超出日期能表示的范围时的提示（取名单要从月初数到月末）。
fn month_out_of_range(month: PayMonth) -> AppError {
    AppError::message(format!(
        "工资月份 {} 超出了日期能表示的范围，无法取名单",
        month.display()
    ))
}

/// 工资月份的 1 日。
fn first_day_of(month: PayMonth) -> Result<Date, AppError> {
    month.first_day().ok_or_else(|| month_out_of_range(month))
}

/// 工资月份的最后一天。
fn last_day_of(month: PayMonth) -> Result<Date, AppError> {
    month.last_day().ok_or_else(|| month_out_of_range(month))
}

/// 某个在岗状态的工资口径：字典取值上挂了 `ItemAttrs.pay` 就用它；没挂——升级前存下的属性里只有名册口径——按状态编码的
/// 默认口径兜底（二期开发方案 2.5；写法同一期名册口径，`crates/hr-domain/src/roster.rs` 的 `RosterRules::from_dict_items`）。
fn pay_policy_of(ctx: &Context, status_code: &str) -> PayPolicy {
    employment_status_item(ctx, status_code)
        .and_then(|item| item.attrs.pay)
        .unwrap_or_else(|| default_policy(status_code))
}

/// 「在岗状态」字典里的一个取值。
fn employment_status_item<'a>(ctx: &'a Context, code: &str) -> Option<&'a DictItem> {
    ctx.names
        .items(codes::dict::EMPLOYMENT_STATUS)
        .into_iter()
        .find(|item| item.code == code)
}

/// 工资口径对应的发法；"不进工资表"是 `None`。
fn pay_method_of(policy: PayPolicy) -> Option<PayMethod> {
    match policy {
        PayPolicy::Annual => Some(PayMethod::Annual),
        PayPolicy::Monthly => Some(PayMethod::Monthly),
        PayPolicy::Excluded => None,
    }
}

/// 某个月生效的那一段薪酬标准（不看发法）；没有返回 `None`。两段重叠是数据问题，报错让人去薪酬标准页检查
/// （判断用领域层的 `payroll::check_segments`，文字也是它的）。
///
/// 输入装配（`input.rs`）里有一段同样的判断，那是它的私有函数；这里取名单另写一份，两处应当保持一致。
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

/// 某人没作废的各段薪酬标准。
fn standards_of(conn: &Connection, employee: EmployeeId) -> Result<Vec<SalaryStandard>, AppError> {
    Ok(repo::pay::salary_standards(conn, Some(employee), false)?)
}

/// 这个月月末所在的部门（存储与服务分册 5.1 第 5 步）：最后一条生效日期不晚于月末、带编号快照的变动之后的部门；
/// 没有这样的变动就是档案上现在的部门。已撤销的变动不算（档案已经恢复到变动前）。
///
/// 一处补足：变动都登记在月末**之后**生效时（比如 1 月底就登记了 2 月 5 日的调动），"档案上现在的部门"已经是调动之后的了，
/// 月末的部门其实还在最早那条往后的变动的"变动前"快照里——有快照就从那里取，才真是"这个月月末所在的部门"。
fn department_at_month_end(
    conn: &Connection,
    employee: &Employee,
    month: PayMonth,
) -> Result<Option<DepartmentId>, AppError> {
    let last = last_day_of(month)?;
    let mut latest_before: Option<EmploymentChange> = None;
    let mut earliest_after: Option<EmploymentChange> = None;
    for change in repo::records::changes(conn, employee.id)? {
        if change.voided || change.after_ref.is_none() {
            continue;
        }
        if change.effective_date <= last {
            latest_before = Some(change);
        } else if earliest_after.is_none() {
            earliest_after = Some(change);
        }
    }
    let department = |snapshot: Option<ChangeRef>| {
        snapshot.and_then(|snapshot| snapshot.department_id.map(DepartmentId))
    };
    Ok(match latest_before {
        Some(change) => department(change.after_ref),
        None => match earliest_after {
            Some(change) if change.before_ref.is_some() => department(change.before_ref),
            _ => employee.input.department_id,
        },
    })
}

/// 一行名单里指人的工号和姓名。
fn member_label(employee: Option<&Employee>, employee_id: EmployeeId) -> MemberLabel {
    match employee {
        Some(employee) => MemberLabel {
            employee: employee_id,
            employee_no: employee.input.employee_no.clone(),
            name: employee.input.name.clone(),
        },
        // 名单行有外键指到员工，正常不会走到这里；真走到了也要让人在界面上认得出是哪一行
        None => MemberLabel {
            employee: employee_id,
            employee_no: String::new(),
            name: format!("（员工编号 {} 的档案不存在）", employee_id.0),
        },
    }
}

/// 提示和日志里指一个人的写法：`某（工号）`；档案找不到时是"员工编号 N（档案不存在）"。
fn person_label(employee: Option<&Employee>, employee_id: EmployeeId) -> String {
    employee.map_or_else(
        || format!("员工编号 {}（档案不存在）", employee_id.0),
        |employee| label_of(&employee.input.employee_no, &employee.input.name),
    )
}

/// 某个人现在的档案（含已作废的）；不存在时是 `None`。
fn employee_of(conn: &Connection, employee: EmployeeId) -> Result<Option<Employee>, AppError> {
    Ok(repo::employee::employee(conn, employee)?)
}

/// 名单上的日志的对象编号：`YYYY-MM:<工号>`。
fn member_entity(month: PayMonth, employee_no: &str) -> String {
    format!("{}:{employee_no}", month.display())
}

/// 某个月里某个人的名单行（连同他现在的档案）；不在名单里（没有行，或者已经移出）时报"某（工号）不在 YYYY-MM 的名单里"。
fn active_member(
    conn: &Connection,
    period: &PayPeriod,
    employee: EmployeeId,
) -> Result<(PayMember, Option<Employee>), AppError> {
    let found = repo::pay::pay_member_of(conn, period.id, employee)?;
    let Some(member) = found.filter(|member| member.active) else {
        let who = person_label(employee_of(conn, employee)?.as_ref(), employee);
        return Err(AppError::message(format!(
            "{who}不在 {} 的名单里",
            period.month.display()
        )));
    };
    Ok((member, employee_of(conn, employee)?))
}

/// 一行新的名单记录：计发、没有原因、在名单里。
fn new_member(period_id: PayPeriodId, entry: &RosterEntry, joined_by: JoinSource) -> PayMember {
    PayMember {
        id: PayMemberId(0),
        period_id,
        employee_id: entry.employee_id,
        pay_method: entry.pay_method,
        included: true,
        off_reason: String::new(),
        off_note: String::new(),
        joined_by,
        active: true,
        department_id: entry.department_id,
        agent_tax_cents: None,
        agent_tax_at: String::new(),
        agent_tax_by: String::new(),
        agent_tax_source: String::new(),
        negative_note: String::new(),
    }
}

/// 一个空白的、编辑中的工资月份。
fn open_period(month: PayMonth, pay_date: Date, tax_period: TaxPeriod) -> PayPeriod {
    PayPeriod {
        id: PayPeriodId(0),
        month,
        planned_pay_date: pay_date,
        actual_pay_date: None,
        tax_period,
        status: PeriodStatus::Open,
        void_reason: String::new(),
        voided_at: String::new(),
        voided_by: String::new(),
        calculated_at: None,
        calculated_by: String::new(),
        rule_versions_json: String::new(),
        closed_at: String::new(),
        closed_by: String::new(),
        close_note: String::new(),
    }
}

/// 界面用的月份信息（`pay_periods`）；名单人数是还在名单里的行数（含不计发的）。
fn period_view(conn: &Connection, period: &PayPeriod) -> Result<PayPeriodView, AppError> {
    let member_count = repo::pay::pay_members(conn, period.id)?
        .iter()
        .filter(|member| member.active)
        .count();
    Ok(PayPeriodView {
        month: period.month,
        planned_pay_date: period.planned_pay_date,
        actual_pay_date: period.actual_pay_date,
        tax_period: period.tax_period,
        status: period.status,
        calculated_at: period.calculated_at.clone(),
        closed_at: period.closed_at.clone(),
        closed_by: period.closed_by.clone(),
        member_count,
        void_reason: period.void_reason.clone(),
        voided_at: period.voided_at.clone(),
        voided_by: period.voided_by.clone(),
    })
}

// ---------- 取名单的规则 ----------
// 新建月份、"重新取名单"共用；名单差异（member_diff）也靠同一套逐天的判断来说明"为什么这个人不在名单里"。

/// 取名单规则算出的一个人：这个月该进名单的员工、名单口径（按哪一种发法）、月末部门。
#[derive(Clone)]
pub(crate) struct RosterEntry {
    pub employee_id: EmployeeId,
    pub pay_method: PayMethod,
    pub department_id: Option<DepartmentId>,
}

/// 一个人在某个月里，从月初到月末逐天数出来的结果（存储与服务分册 5.1 第 2～4 步）。
struct DaysOnDuty {
    /// 这个月里一天都不在职。
    never_in_service: bool,
    /// 最后一个在职日子的在岗状态编码；一天都不在职时是空串。
    last_status: String,
    /// 没有薪酬标准时的名单口径：最后一个"在职、而且那天的工资口径不是不进工资表"的日子按状态该用的发法。
    /// 一天都没有（这个人按规则不进这个月的名单）时是 `None`——所以它同时就是"进不进名单"的判断。
    fallback_method: Option<PayMethod>,
}

impl DaysOnDuty {
    /// 把没撤销的变动履历按天重放：每一天问"在不在职""这一天是什么在岗状态""这个状态的工资口径进不进工资表"。
    fn of(timeline: &Timeline, ctx: &Context, month: PayMonth) -> Result<Self, AppError> {
        let first = first_day_of(month)?;
        let last = last_day_of(month)?;
        let code_of = |name: &str| ctx.names.code_of(codes::dict::EMPLOYMENT_STATUS, name);
        let mut days = Self {
            never_in_service: true,
            last_status: String::new(),
            fallback_method: None,
        };
        let mut day = first;
        loop {
            if timeline.in_service(day) {
                let status = timeline.status(day, &code_of);
                days.never_in_service = false;
                if let Some(method) = pay_method_of(pay_policy_of(ctx, &status)) {
                    days.fallback_method = Some(method);
                }
                days.last_status = status;
            }
            if day == last {
                break;
            }
            day = add_days(day, 1).ok_or_else(|| month_out_of_range(month))?;
        }
        Ok(days)
    }
}

/// 按规则算出某个月该进名单的人，按部门的排序值、再按工号排（存储与服务分册 5.1）。新建月份和"重新取名单"共用。
fn roster_for(
    conn: &Connection,
    ctx: &Context,
    month: PayMonth,
) -> Result<Vec<RosterEntry>, AppError> {
    roster_from(
        conn,
        ctx,
        month,
        &repo::employee::employees(conn, &EmployeeQuery::default())?,
    )
}

/// 同 [`roster_for`]，员工清单由调用方给（可以含作废的，这里只看没作废的）。
fn roster_from(
    conn: &Connection,
    ctx: &Context,
    month: PayMonth,
    employees: &[Employee],
) -> Result<Vec<RosterEntry>, AppError> {
    // 整月取一次薪酬标准，按人在内存里查，不做"每个人查一遍"
    let mut standards: HashMap<EmployeeId, Vec<SalaryStandard>> = HashMap::new();
    for standard in repo::pay::salary_standards(conn, None, false)? {
        standards
            .entry(standard.employee_id)
            .or_default()
            .push(standard);
    }
    // (部门的排序值, 工号, 名单项)：没有部门的排最后
    let mut keyed: Vec<(u32, String, RosterEntry)> = Vec::new();
    for employee in employees.iter().filter(|employee| !employee.voided) {
        let timeline = Timeline::load(conn, employee)?;
        let days = DaysOnDuty::of(&timeline, ctx, month)?;
        // 2、3. 一天都不在职，或者在职的日子工资口径全是"不进"：不进名单
        let Some(fallback) = days.fallback_method else {
            continue;
        };
        // 4. 名单口径：本月生效的那一段薪酬标准的发法；没有一段时按状态的口径
        let segments = standards.get(&employee.id).map_or(&[][..], Vec::as_slice);
        let pay_method = match effective_segment(segments, month)? {
            Some(segment) => segment.method,
            None => fallback,
        };
        // 5. 月末部门
        let department_id = department_at_month_end(conn, employee, month)?;
        keyed.push((
            ctx.names.department_order(department_id),
            employee.input.employee_no.clone(),
            RosterEntry {
                employee_id: employee.id,
                pay_method,
                department_id,
            },
        ));
    }
    keyed.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    Ok(keyed.into_iter().map(|(_, _, entry)| entry).collect())
}

/// 下一个工资月份：最后一个月份（**含已作废的**）的下一个月；库里一个月份都没有时是"今天"所在的月。
///
/// 含已作废的，是因为误建的月份作废之后同一个月不能再建（`pay_period.month` 唯一）：按"最后一个没作废的"算的话，
/// 预填的正好是那个作废月份，一点保存就被拒（二期开发方案 3.6 第 2 轮修订）。
fn next_month(conn: &Connection, today: Date) -> Result<PayMonth, AppError> {
    match repo::pay::last_pay_period(conn)? {
        Some(last) => last.month.next().ok_or_else(|| {
            AppError::message(format!(
                "{} 之后没有月份了（超出了日期能表示的范围）",
                last.month.display()
            ))
        }),
        None => Ok(PayMonth::of(today)),
    }
}

// ---------- 用例：只读 ----------

/// 名单差异里"当月一天都不在职"的说明：入职日期在这个月之后，或者离职日期不晚于这个月的月末；都看不出时只说"当月不在职"。
fn not_in_service_explanation(
    conn: &Connection,
    employee: &Employee,
    month: PayMonth,
) -> Result<String, AppError> {
    let last = last_day_of(month)?;
    let entry = employee
        .input
        .first_entry_date
        .or(employee.input.company_entry_date);
    if let Some(entry) = entry.filter(|entry| *entry > last) {
        return Ok(format!(
            "当月不在职（入职日期 {}）",
            dates::format_day(entry)
        ));
    }
    let leaves = repo::records::live_departures(conn, employee.id)?;
    if let Some(leave) = leaves
        .iter()
        .map(|departure| departure.leave_date)
        .filter(|leave| *leave <= last)
        .max()
    {
        return Ok(format!(
            "当月不在职（离职日期 {}）",
            dates::format_day(leave)
        ));
    }
    Ok("当月不在职".to_string())
}

/// 名单差异的主体（存储与服务分册 4.1 `member_diff`、5.2"差异核对"）：在职名册和这个月名单的两份差异，每一处都带解释。
///
/// - **在职名册里有、这个月没计发的人**（在职名册的口径同一期：档案现在的状态归不归「在职人员名册」）：在名单里关着计发的，
///   解释是不计发原因的名称；当月一天都不在职的，解释是"当月不在职（入职日期 ×× 或 离职日期 ××）"；按规则该进名单、
///   名单里却没有他的，解释是"请点重新取名单"（手工加入后又移出的另有说明）；在职的日子状态都是"不进工资表"的，说明是哪个状态。
/// - **计发了、但不在在职名册里的人**：内退的，解释"内退（固定月金额）"；当月离职的，解释"当月离职"；预先登记、之后的
///   月份才离开（退休、离职）或才内退的，解释"已预先登记 ××，本月还在岗"——档案上现在的状态已经是变动后的了，可这个月
///   的人还在岗；手工加入的，解释"手工加入"。
/// - 以上都说不通的进 `unexplained`（档案的状态或日期有问题），带着一句"看到了什么"，界面照常显示，不拦任何操作。
fn member_diff_in(
    conn: &Connection,
    ctx: &Context,
    month: PayMonth,
) -> Result<MemberDiff, AppError> {
    let period = period_by_month(conn, month)?;
    let month_end = last_day_of(month)?;
    let members: HashMap<EmployeeId, PayMember> = repo::pay::pay_members(conn, period.id)?
        .into_iter()
        .map(|member| (member.employee_id, member))
        .collect();
    let employees = repo::employee::employees(conn, &EmployeeQuery::default())?;
    let live: HashSet<EmployeeId> = employees.iter().map(|employee| employee.id).collect();
    // 在职名册的口径同一期：档案现在的状态算不算在职
    let roster_rules = ctx.roster_rules();
    let active_roster = roster_rules.statuses_for(RosterKind::Active);
    let status_name = |employee: &Employee| {
        ctx.names.dict(
            codes::dict::EMPLOYMENT_STATUS,
            &employee.input.employment_status,
        )
    };
    let row_of = |employee: &Employee, explanation: String| DiffRow {
        employee: employee.id,
        employee_no: employee.input.employee_no.clone(),
        name: employee.input.name.clone(),
        status: status_name(employee),
        explanation,
    };

    let mut diff = MemberDiff {
        month,
        in_roster_not_paid: Vec::new(),
        paid_not_in_roster: Vec::new(),
        unexplained: Vec::new(),
    };

    // 计发了、档案却已作废（或找不到）的人：取名单之后档案被作废了
    for member in members
        .values()
        .filter(|member| member.active && member.included)
    {
        if !live.contains(&member.employee_id) {
            diff.paid_not_in_roster.push(DiffRow {
                employee: member.employee_id,
                employee_no: String::new(),
                name: format!("（员工编号 {} 的档案已作废或不存在）", member.employee_id.0),
                status: String::new(),
                explanation: "档案已作废，请重新取名单".to_string(),
            });
        }
    }

    for employee in &employees {
        let member = members.get(&employee.id).filter(|member| member.active);
        let in_roster = active_roster.contains(&employee.input.employment_status);
        let paid = member.is_some_and(|member| member.included);
        // 两边一致：都在，或者都不在
        if in_roster == paid {
            continue;
        }
        if let Some(member) = member.filter(|member| member.included) {
            // 计发了、但不在在职名册里
            let departures = repo::records::live_departures(conn, employee.id)?;
            let left_this_month = departures
                .iter()
                .any(|departure| PayMonth::of(departure.leave_date) == month);
            // 预先登记、这个月之后才离开的：档案上现在的状态已经是"离职 / 退休"，可这个月的人还在岗
            let leaving_later = departures
                .iter()
                .map(|departure| departure.leave_date)
                .filter(|leave| *leave > month_end)
                .min();
            let mut explained: Option<String> = None;
            if roster_rules.roster_of(&employee.input.employment_status)
                == Some(RosterKind::EarlyRetired)
            {
                // 内退也是预先登记的：生效日期在月末之后，这个月的人就还在岗
                match repo::records::early_retirement(conn, employee.id, false)?
                    .filter(|record| record.start_date > month_end)
                {
                    Some(record) => {
                        explained = Some(format!(
                            "已预先登记自 {} 起内退，本月还在岗",
                            dates::format_day(record.start_date)
                        ));
                    }
                    None => explained = Some("内退（固定月金额）".to_string()),
                }
            } else if left_this_month {
                explained = Some("当月离职".to_string());
            } else if let Some(leave) = leaving_later {
                let what = if employee.input.employment_status == codes::status::RETIRED {
                    "退休"
                } else {
                    "离职"
                };
                explained = Some(format!(
                    "已预先登记 {} 的{what}，本月还在岗",
                    dates::format_day(leave)
                ));
            } else if member.joined_by == JoinSource::Manual {
                explained = Some("手工加入".to_string());
            } else {
                // 没有离职记录、也不是内退和手工加入，档案上却是不在职的状态：逐天数一遍，看这个月在职日子的状态
                let days = DaysOnDuty::of(&Timeline::load(conn, employee)?, ctx, month)?;
                if !days.never_in_service && active_roster.contains(&days.last_status) {
                    explained = Some(format!(
                        "档案现在是「{}」，这个月还在岗（变动在之后的月份生效）",
                        status_name(employee)
                    ));
                }
            }
            let explained_now = explained.is_some();
            let explanation = explained.unwrap_or_else(|| {
                format!(
                    "档案现在的状态是「{}」，不在在职名册里；这个月没有离职日期，也不是内退或手工加入，说不清为什么在计发。\
                     请检查档案的状态和日期，或点「重新取名单」",
                    status_name(employee)
                )
            });
            if explained_now {
                diff.paid_not_in_roster.push(row_of(employee, explanation));
            } else {
                diff.unexplained.push(row_of(employee, explanation));
            }
            continue;
        }
        if let Some(member) = member {
            // 在名单里、关着计发：原因的名称就是解释
            let reason = ctx
                .names
                .dict(codes::dict::PAY_OFF_REASON, &member.off_reason);
            let explanation = if reason.is_empty() {
                "不计发（没有填原因）".to_string()
            } else {
                reason
            };
            diff.in_roster_not_paid.push(row_of(employee, explanation));
            continue;
        }
        // 在职名册里有、名单里没有他（或者他的行已经移出）：逐天数一遍，看他为什么不进名单
        let timeline = Timeline::load(conn, employee)?;
        let days = DaysOnDuty::of(&timeline, ctx, month)?;
        // 手工加入后又移出的行：这是使用者的明确动作，原因在操作日志里
        let removed_manually = members
            .get(&employee.id)
            .is_some_and(|old| !old.active && old.joined_by == JoinSource::Manual);
        let explanation = if days.never_in_service {
            not_in_service_explanation(conn, employee, month)?
        } else if removed_manually {
            "手工加入后又移出了名单（原因记在操作日志里）".to_string()
        } else if days.fallback_method.is_some() {
            // 按规则该进名单、名单里却没有他：名单是档案变动之前取的
            "按档案应当在名单里，但名单里还没有他：请点「重新取名单」".to_string()
        } else {
            // 在职，可那些日子的状态都是"不进工资表"的
            format!(
                "当月在职的日子状态是「{}」，不进工资表",
                ctx.names
                    .dict(codes::dict::EMPLOYMENT_STATUS, &days.last_status)
            )
        };
        diff.in_roster_not_paid.push(row_of(employee, explanation));
    }
    Ok(diff)
}

// ---------- 用例的主体（在调用方的事务里；演示数据在自己的事务里直接调） ----------

/// 谁在什么时候做的这次操作：记录的创建人、修改人、作废人，操作日志的时间，计算时间都从这里来。
///
/// `_in` 主体不读时钟（总纲 WP39：演示数据在自己的事务里直接调主体时，写进去的时间要跟着传进来的时间走）；
/// 界面上的操作由外层用例传 `clock::now_text()`。
pub(crate) struct Actor<'a> {
    /// 操作时间，`YYYY-MM-DD HH:MM:SS`。
    pub at: &'a str,
    /// 操作人的名字。
    pub operator: &'a str,
}

/// 新建月份的税款所属期不能往回填：库里已经有发过工资（已封账）、**又没有更正过实际发放日期**的月份落在更晚的
/// 税款所属期时拒绝。
///
/// 个税按税款所属期先后累计。一个已封账月份存下的数是它封账那一刻的累计：同一纳税年度里税款所属期排在它之前的月份，
/// 那时都已经封了账（封账前检查的第 ⑧ 条）、都进了它的累计。新建的月份工资月份一定在它之后，税款所属期却填在它之前——
/// 它存下的累计里就没有新月份这一笔工资，而它已经封账、改不回来（红线 4），事后只能靠补差改。通常是填错：发放日期
/// 不早于新月份自己的 1 日，它的工资一般不会申报在已经发出去的工资之前。
///
/// 更正过实际发放日期的已封账月份不算（看 `actual_pay_date` 有没有值：目前只有 `closing.rs` 的 `correct_pay_date_in`
/// 写它，同一个事务里也往快照附录追加了记录，所以不用再去读附录）。这种月份的税款所属期排在后面，是封账之后被
/// 「更正实际发放日期」挪过去的，封账前检查的第 ⑧ 条对它同样不拦（`close_check_in`），理由在那里：排在它前面的月份，
/// 累计里本来就不该有它；挪过去的那个月份存下的数不动，差额按二期方案 5.6 登记税款差额处理。建月份时要是拿它挡，
/// 更正返回的说明里"差额在之后的月份做不计税的补发或补扣处理"就没有了出路——之后的月份建不出来，只能先把日期改回去、
/// 建完月份再改过来。
///
/// 只看已封账的月份。编辑中的月份还没有存下结果，先后由封账前的检查按税款所属期管（`closing.rs` 的 `close_check_in`
/// 第 ⑧ 条，不论工资月份谁先谁后）；把它们也算上，"上个月的工资计划推迟到下下个月发"这种排法就建不出来，而作废的月份
/// 又不能重建。已作废的月份不算。不看纳税年度：填回上一年同样是往回填，而且那一笔的收入会记到错误的纳税年度里，
/// 以后各期装配本年度的累计时再也带不上它。
///
/// 文字里点出最早的那个更晚的税款所属期（更正过的不在其中）。
fn ensure_not_before_closed_tax_periods(
    conn: &Connection,
    tax_period: TaxPeriod,
) -> Result<(), AppError> {
    let Some(earliest_later) = repo::pay::pay_periods(conn)?
        .into_iter()
        .filter(|other| {
            other.status == PeriodStatus::Closed
                && other.actual_pay_date.is_none()
                && other.tax_period > tax_period
        })
        .map(|other| other.tax_period)
        .min()
    else {
        return Ok(());
    };
    Err(AppError::message(format!(
        "税款所属期 {} 早于已经发过工资的 {}，个税按税款所属期先后累计，不能往回填；少发的在下个月做补发",
        tax_period.display(),
        earliest_later.display()
    )))
}

/// 新建一个工资月份（存储与服务分册 4.1 `create_period`）：按规则取名单存进 `pay_member`，不自动计算。返回新建的月份记录。
///
/// 校验的顺序：同一个月只能建一次（含已作废的）→ 只能建在最后一个月份之后（不补建过去的月份）→ 计划发放日期不早于
/// 本月 1 日 → 税款所属期不早于任何一个没更正过实际发放日期的已封账月份的税款所属期
/// （[`ensure_not_before_closed_tax_periods`]）。
/// 税款所属期没给时按计划发放日期所在的月带出，给了就用给的（允许和发放日期所在的月不同）。
pub(crate) fn create_period_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    month: PayMonth,
    pay_date: Date,
    tax_period: Option<TaxPeriod>,
) -> Result<PayPeriod, AppError> {
    let Actor { at, operator } = *actor;
    if repo::pay::pay_period_by_month(tx, month)?.is_some() {
        return Err(AppError::message(format!(
            "{} 的工资表已经建过，不能重复建",
            month.display()
        )));
    }
    if let Some(last) = repo::pay::last_pay_period(tx)?
        && last.month >= month
    {
        return Err(AppError::message(format!(
            "新建的月份要在 {} 之后，过去的月份不补建",
            last.month.display()
        )));
    }
    if pay_date < first_day_of(month)? {
        return Err(AppError::message("计划发放日期不能在这个月之前"));
    }
    let tax_period = tax_period.unwrap_or_else(|| TaxPeriod::of(pay_date));
    ensure_not_before_closed_tax_periods(tx, tax_period)?;

    let roster = roster_for(tx, ctx, month)?;
    let mut period = open_period(month, pay_date, tax_period);
    repo::pay::insert_pay_period(tx, &mut period, at, operator)?;
    for entry in &roster {
        repo::pay::insert_pay_member(
            tx,
            &mut new_member(period.id, entry, JoinSource::Rule),
            at,
            operator,
        )?;
    }
    audit_in(
        tx,
        at,
        operator,
        codes::audit::REGISTER,
        codes::entity::PAY_PERIOD,
        &month.display(),
        format!(
            "新建 {} 工资表：计划 {} 发放，税款所属期 {}，名单 {} 人",
            month.display(),
            dates::format_day(pay_date),
            tax_period.display(),
            roster.len()
        ),
    )?;
    Ok(period)
}

/// 作废一个误建的月份（存储与服务分册 4.1 `void_period`）：只对编辑中的月份；名单、手工项、补差记录都留着不删（红线 2）。
/// 作废之后同一个月不能再建（`pay_period.month` 唯一，含已作废的）。
fn void_period_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    period: &PayPeriod,
    reason: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message("作废月份要填写原因，原因会记进操作日志"));
    }
    match period.status {
        PeriodStatus::Open => {}
        PeriodStatus::Closed => {
            return Err(AppError::message("已封账的月份不能作废"));
        }
        PeriodStatus::Voided => {
            return Err(AppError::message("这个月份已经作废"));
        }
    }
    let mut voided = period.clone();
    voided.status = PeriodStatus::Voided;
    voided.void_reason = reason.to_string();
    voided.voided_at = at.to_string();
    voided.voided_by = operator.to_string();
    repo::pay::update_pay_period(tx, &voided, at, operator)?;
    let member_count = repo::pay::pay_members(tx, period.id)?
        .iter()
        .filter(|member| member.active)
        .count();
    audit_in(
        tx,
        at,
        operator,
        codes::audit::VOID,
        codes::entity::PAY_PERIOD,
        &period.month.display(),
        format!(
            "作废 {} 工资表（{member_count} 人）；原因：{reason}",
            period.month.display()
        ),
    )
}

/// 重新取名单（存储与服务分册 4.1 `refresh_members`）。和库里的名单行（含已移出的）比：
/// - 规则里有、库里没有的 → 新增一行；
/// - 规则里有、库里已移出的 → 重新激活，**保留**它原来的计发开关、原因和加入方式；
/// - 库里还在、按规则带进来的、规则里没有的 → 置成"不在名单里"（不删除，手工项留着）；
/// - 两边都有的 → 更新名单口径和月末部门，计发开关、原因、说明一律保留；
/// - 手工加入的行永远不因为"规则里没有"被移出（移出只能用 `remove_member`）。
///
/// 然后在同一个事务里重算一遍。
fn refresh_members_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
) -> Result<MemberRefresh, AppError> {
    let Actor { at, operator } = *actor;
    // 含作废的：已移出的行可能属于后来被作废的人，报告里也要写得出行是谁
    let employees: Vec<Employee> = repo::employee::employees(
        tx,
        &EmployeeQuery {
            include_voided: true,
            ..EmployeeQuery::default()
        },
    )?;
    let known: HashMap<EmployeeId, Employee> = employees
        .iter()
        .cloned()
        .map(|employee| (employee.id, employee))
        .collect();
    let roster = roster_from(tx, ctx, period.month, &employees)?;
    let mut wanted: HashMap<EmployeeId, RosterEntry> = roster
        .iter()
        .cloned()
        .map(|entry| (entry.employee_id, entry))
        .collect();
    let mut report = MemberRefresh::default();
    for member in repo::pay::pay_members(tx, period.id)? {
        let label = || member_label(known.get(&member.employee_id), member.employee_id);
        match wanted.remove(&member.employee_id) {
            Some(entry) if !member.active => {
                // 重新进入名单：开关、原因、加入方式都保留
                let mut updated = member.clone();
                updated.active = true;
                updated.pay_method = entry.pay_method;
                updated.department_id = entry.department_id;
                repo::pay::update_pay_member(tx, &updated, at, operator)?;
                report.kept_off += usize::from(!updated.included);
                report.reactivated.push(label());
            }
            Some(entry) => {
                let mut updated = member.clone();
                if updated.pay_method != entry.pay_method
                    || updated.department_id != entry.department_id
                {
                    updated.pay_method = entry.pay_method;
                    updated.department_id = entry.department_id;
                    repo::pay::update_pay_member(tx, &updated, at, operator)?;
                }
                report.kept_off += usize::from(!updated.included);
            }
            // 已经移出的行不动；手工加入的行不会因为"规则里没有"被移出
            None if !member.active || member.joined_by == JoinSource::Manual => {}
            None => {
                let mut updated = member.clone();
                updated.active = false;
                repo::pay::update_pay_member(tx, &updated, at, operator)?;
                report.removed.push(label());
            }
        }
    }
    for entry in roster
        .iter()
        .filter(|entry| wanted.contains_key(&entry.employee_id))
    {
        // 规则里有、库里一行都没有的
        repo::pay::insert_pay_member(
            tx,
            &mut new_member(period.id, entry, JoinSource::Rule),
            at,
            operator,
        )?;
        report.added.push(member_label(
            known.get(&entry.employee_id),
            entry.employee_id,
        ));
    }
    report.deactivated = report.removed.len();
    recalculate_in(tx, at, ctx, period, operator)?;
    audit_in(
        tx,
        at,
        operator,
        codes::audit::MODIFY,
        codes::entity::PAY_PERIOD,
        &period.month.display(),
        format!(
            "重新取名单 {}：新增 {} 人、移出 {} 人、重新进入 {} 人；已关掉的计发开关 {} 个保留",
            period.month.display(),
            report.added.len(),
            report.removed.len(),
            report.reactivated.len(),
            report.kept_off
        ),
    )?;
    Ok(report)
}

/// 关掉或恢复某人的本月计发（存储与服务分册 4.1 `set_included`）。关掉必须选「不计发原因」字典里启用的取值；
/// 恢复时原因和说明清空。**不动档案里的状态**（二期方案 6.3）。然后在同一个事务里重算一遍。
///
/// `reason_and_note` 是（原因的编码，补充说明）。
pub(crate) fn set_included_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
    employee: EmployeeId,
    included: bool,
    reason_and_note: (&str, &str),
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let (member, who) = active_member(tx, period, employee)?;
    let (reason, note) = reason_and_note;
    let mut updated = member.clone();
    if included {
        updated.included = true;
        updated.off_reason = String::new();
        updated.off_note = String::new();
    } else {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(AppError::message("关掉本月计发要选原因"));
        }
        // 必须是「不计发原因」字典里启用的取值：原因要能翻译成名称给界面和日志用
        match ctx
            .names
            .items(codes::dict::PAY_OFF_REASON)
            .into_iter()
            .find(|item| item.code == reason)
        {
            Some(item) if item.enabled => {}
            Some(item) => {
                return Err(AppError::message(format!(
                    "不计发原因「{}」已经停用，请重新选择",
                    item.name
                )));
            }
            None => {
                return Err(AppError::message(format!(
                    "「{reason}」不在{}里，请重新选择",
                    ctx.names.type_name(codes::dict::PAY_OFF_REASON)
                )));
            }
        }
        updated.included = false;
        updated.off_reason = reason.to_string();
        updated.off_note = note.trim().to_string();
    }
    let label = person_label(who.as_ref(), employee);
    let employee_no = who.map_or_else(String::new, |who| who.input.employee_no);
    repo::pay::update_pay_member(tx, &updated, at, operator)?;
    recalculate_in(tx, at, ctx, period, operator)?;
    let summary = if included {
        format!("{} {label}恢复本月计发", period.month.display())
    } else {
        format!(
            "{} {label}本月不计发（{}）；说明：{}",
            period.month.display(),
            ctx.names
                .dict(codes::dict::PAY_OFF_REASON, &updated.off_reason),
            updated.off_note
        )
    };
    audit_in(
        tx,
        at,
        operator,
        codes::audit::MODIFY,
        codes::entity::PAY_MEMBER,
        &member_entity(period.month, &employee_no),
        summary,
    )
}

/// 手工把一个人加进编辑中的月份（存储与服务分册 4.1 `add_member`）：`joined_by = manual`、计发、没有原因。
/// 名单口径取本月生效的那一段薪酬标准的发法；没有一段时按月末那天状态的工资口径（字典上挂了的按字典，没挂按默认口径）——
/// 按状态"不进工资表"的，没有薪酬标准就不加（发法定不下来）。然后在同一个事务里重算一遍。
fn add_member_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
    employee: EmployeeId,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let Some(employee) = crate::employees::live_employee(tx, employee)? else {
        return Err(AppError::message("这名员工不存在，或者已经被作废"));
    };
    let label = label_of(&employee.input.employee_no, &employee.input.name);
    if repo::pay::pay_member_of(tx, period.id, employee.id)?.is_some_and(|member| member.active) {
        return Err(AppError::message(format!(
            "{label}已经在 {} 的名单里",
            period.month.display()
        )));
    }
    let timeline = Timeline::load(tx, &employee)?;
    let code_of = |name: &str| ctx.names.code_of(codes::dict::EMPLOYMENT_STATUS, name);
    let method = match effective_segment(&standards_of(tx, employee.id)?, period.month)? {
        Some(segment) => Some(segment.method),
        None => pay_method_of(pay_policy_of(
            ctx,
            &timeline.status(last_day_of(period.month)?, &code_of),
        )),
    };
    let Some(pay_method) = method else {
        return Err(AppError::message(
            "这个人按状态不进工资表，也没有现行有效的薪酬标准；确实要发请先到薪酬标准里登记",
        ));
    };
    let department_id = department_at_month_end(tx, &employee, period.month)?;
    match repo::pay::pay_member_of(tx, period.id, employee.id)? {
        // 之前移出过的旧行：拿它回来，不另起一行
        Some(old) => {
            let mut updated = old;
            updated.active = true;
            updated.joined_by = JoinSource::Manual;
            updated.included = true;
            updated.off_reason = String::new();
            updated.off_note = String::new();
            updated.pay_method = pay_method;
            updated.department_id = department_id;
            repo::pay::update_pay_member(tx, &updated, at, operator)?;
        }
        None => {
            let mut member = new_member(
                period.id,
                &RosterEntry {
                    employee_id: employee.id,
                    pay_method,
                    department_id,
                },
                JoinSource::Manual,
            );
            repo::pay::insert_pay_member(tx, &mut member, at, operator)?;
        }
    }
    recalculate_in(tx, at, ctx, period, operator)?;
    audit_in(
        tx,
        at,
        operator,
        codes::audit::REGISTER,
        codes::entity::PAY_MEMBER,
        &member_entity(period.month, &employee.input.employee_no),
        format!("{} 手工加入 {label}", period.month.display()),
    )
}

/// 把手工加入的人移出名单（存储与服务分册 4.1 `remove_member`）：只对手工加入的行；置 `active = 0`，不删除，
/// 手工项留着；要原因。然后在同一个事务里重算一遍。
fn remove_member_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
    employee: EmployeeId,
    reason: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message("移出名单要填写原因，原因会记进操作日志"));
    }
    let (member, who) = active_member(tx, period, employee)?;
    if member.joined_by != JoinSource::Manual {
        let name = who.map_or_else(String::new, |who| who.input.name);
        return Err(AppError::message(format!(
            "{name} 是按规则进名单的，不能手工移出；这个月确实不该发，请关掉本月计发并选原因"
        )));
    }
    let mut updated = member.clone();
    updated.active = false;
    repo::pay::update_pay_member(tx, &updated, at, operator)?;
    recalculate_in(tx, at, ctx, period, operator)?;
    let label = person_label(who.as_ref(), employee);
    let employee_no = who.map_or_else(String::new, |who| who.input.employee_no);
    audit_in(
        tx,
        at,
        operator,
        codes::audit::VOID,
        codes::entity::PAY_MEMBER,
        &member_entity(period.month, &employee_no),
        format!(
            "{} 把手工加入的 {label}移出名单；原因：{reason}",
            period.month.display()
        ),
    )
}

/// 填实发为负的手工处理说明（存储与服务分册 4.1 `set_negative_note`）：只写名单行上的说明，不改金额，所以不重算。
fn set_negative_note_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    period: &PayPeriod,
    employee: EmployeeId,
    note: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let (member, who) = active_member(tx, period, employee)?;
    let note = note.trim();
    if note.is_empty() {
        return Err(AppError::message("请填写处理说明，说明会记进操作日志"));
    }
    let mut updated = member.clone();
    updated.negative_note = note.to_string();
    repo::pay::update_pay_member(tx, &updated, at, operator)?;
    let label = person_label(who.as_ref(), employee);
    let employee_no = who.map_or_else(String::new, |who| who.input.employee_no);
    audit_in(
        tx,
        at,
        operator,
        codes::audit::MODIFY,
        codes::entity::PAY_MEMBER,
        &member_entity(period.month, &employee_no),
        format!(
            "{} {label}实发为负的处理说明：{note}",
            period.month.display()
        ),
    )
}

// ---------- 用例的外壳 ----------

impl HrService {
    /// 全部工资月份（含已作废的），新的在前。`member_count` 是还在名单里的行数（含不计发的）。
    pub fn pay_periods(&self) -> Result<Vec<PayPeriodView>, AppError> {
        self.read(|conn| {
            let mut views = Vec::new();
            for period in repo::pay::pay_periods(conn)? {
                views.push(period_view(conn, &period)?);
            }
            Ok(views)
        })
    }

    /// 每个工资月份和它的记录编号（含已作废的），新的在前。只读：不写库、不记日志。
    ///
    /// 给界面登记一次性发放与补差时用（二期 WP26）：补差记录和它的原月份在契约里记的是 `PayPeriodId`
    /// （二期开发方案 3.1.7、3.6 的 `PayAdjustment` / `AdjustmentTemplate`），而 [`Self::pay_periods`] 给的视图里
    /// 没有编号，界面上选的又是月份。界面把"原月份"下拉里选中的月份换成编号靠它，清单里把记录上的编号翻回月份也靠它。
    ///
    /// 含已作废的月份：已作废月份里登记过的补差记录还留在库里（不物理删除），别的记录也可能以它为原月份，
    /// 翻不回月份清单里就显示不出"原月份"是几月。
    pub fn pay_period_ids(&self) -> Result<Vec<(PayMonth, PayPeriodId)>, AppError> {
        self.read(|conn| {
            Ok(repo::pay::pay_periods(conn)?
                .into_iter()
                .map(|period| (period.month, period.id))
                .collect())
        })
    }

    /// "新建月份"对话框的预填值（二期开发方案 3.6，修订版加）：下一个工资月份、按发薪日带出的计划发放日期、税款所属期。
    ///
    /// 下一个月份是最后一个月份（**含已作废的**）的下一个月；库里一个月份都没有时是"今天"所在的月。发薪日的两项参数
    /// 都没设置时日期为空（界面上让使用者直接填日期）、税款所属期跟着为空；只设了一项时报错（文字来自领域层），
    /// 对话框据此提示去工资规则里补。只读，不写库、不记日志。
    pub fn next_period_defaults(&self) -> Result<PeriodDefaults, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            let month = next_month(conn, ctx.today)?;
            let rules = repo::pay::pay_rules(conn)?;
            let payday = pay_rule::resolve_payday(&rules, month)?;
            let pay_date = pay_rule::default_pay_date(payday.as_ref(), month);
            Ok(PeriodDefaults {
                month,
                tax_period: pay_date.map(TaxPeriod::of),
                pay_date,
            })
        })
    }

    /// 新建一个工资月份并按规则取名单（名单在新建时生成，之后要点"重新取名单"才会变）。不自动计算。
    /// `tax_period` 为空时按 `pay_date` 所在的月带出。
    pub fn create_period(
        &self,
        month: PayMonth,
        pay_date: Date,
        tax_period: Option<TaxPeriod>,
    ) -> Result<PayPeriod, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            create_period_in(tx, &ctx, &actor, month, pay_date, tax_period)
        })
    }

    /// 作废一个误建的工资月份（只有编辑中的月份能作废）。名单、手工项、补差记录都留着；同一个月不能再建。
    pub fn void_period(&self, month: PayMonth, reason: &str) -> Result<(), AppError> {
        self.transaction(|tx| {
            let period = period_by_month(tx, month)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            void_period_in(tx, &actor, &period, reason)
        })
    }

    /// 重新取名单：按档案现在的状态和日期重算名单，已关掉的计发开关保留，移出的人只是置成"不在名单里"。
    /// 返回这次新增、移出、重新进入各是谁。
    pub fn refresh_members(&self, month: PayMonth) -> Result<MemberRefresh, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let period = period_by_month(tx, month)?;
            ensure_editable(tx, period.id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            refresh_members_in(tx, &ctx, &actor, &period)
        })
    }

    /// 关掉（`included = false`，必须选原因）或恢复某人本月的计发。不改档案里的状态；保存后自动重算整月。
    pub fn set_included(
        &self,
        month: PayMonth,
        employee: EmployeeId,
        included: bool,
        reason: &str,
        note: &str,
    ) -> Result<(), AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let period = period_by_month(tx, month)?;
            ensure_editable(tx, period.id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            set_included_in(
                tx,
                &ctx,
                &actor,
                &period,
                employee,
                included,
                (reason, note),
            )
        })
    }

    /// 手工把一个人加进编辑中的月份（规则没带出来、确实要发的人）。保存后自动重算整月。
    pub fn add_member(&self, month: PayMonth, employee: EmployeeId) -> Result<(), AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let period = period_by_month(tx, month)?;
            ensure_editable(tx, period.id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            add_member_in(tx, &ctx, &actor, &period, employee)
        })
    }

    /// 把手工加入的人移出名单（只对手工加入的行；要原因；行不删除，手工项留着）。保存后自动重算整月。
    pub fn remove_member(
        &self,
        month: PayMonth,
        employee: EmployeeId,
        reason: &str,
    ) -> Result<(), AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let period = period_by_month(tx, month)?;
            ensure_editable(tx, period.id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            remove_member_in(tx, &ctx, &actor, &period, employee, reason)
        })
    }

    /// 在职名册和这个月名单的两份差异，每一处都带着解释（解释不了的单独列出）。只读。
    pub fn member_diff(&self, month: PayMonth) -> Result<MemberDiff, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            member_diff_in(conn, &ctx, month)
        })
    }

    /// 填某人实发为负的手工处理说明（二期方案 5.6 的第二种办法）。不改金额，不重算。
    pub fn set_negative_note(
        &self,
        month: PayMonth,
        employee: EmployeeId,
        note: &str,
    ) -> Result<(), AppError> {
        self.transaction(|tx| {
            let period = period_by_month(tx, month)?;
            ensure_editable(tx, period.id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            set_negative_note_in(tx, &actor, &period, employee, note)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hr_domain::dates::YearMonth;
    use hr_domain::model::EmployeeInput;
    use hr_domain::pay_model::{PayRule, PayRuleId, SalaryStandardId, StandardSource};

    /// 某张表里各行的（创建时间、修改时间），按编号排。模型上没有这两列，所以直接查。
    fn stamps(service: &HrService, table: &str) -> Vec<(String, String)> {
        service
            .read(|conn| {
                let mut stmt = conn.prepare(&format!(
                    "SELECT created_at, updated_at FROM {table} ORDER BY id"
                ))?;
                let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .expect("读时间")
    }

    /// 某种对象的操作日志：（时间、操作人）。
    fn audits(service: &HrService, entity_type: &str) -> Vec<(String, String)> {
        service
            .read(|conn| {
                Ok(repo::system::audit_log(conn, None, 1000)?
                    .into_iter()
                    .filter(|entry| entry.entity_type == entity_type)
                    .map(|entry| (entry.acted_at, entry.actor))
                    .collect())
            })
            .expect("读操作日志")
    }

    /// 主体不读时钟（总纲 WP39）：演示数据在自己的事务里直接调 `_in` 主体，写进库里的创建、修改时间，操作日志的时间，
    /// 计算时间都是调用方传进来的 `at`。时间故意取一个和"现在"差得很远的值——读了时钟一眼就能看出来。
    /// 主体是 crate 私有的，集成测试够不着，所以放在这里测（同 `mod.rs` 里 `recalculate_in` 的测试）。数据全部编造。
    #[test]
    fn bodies_take_their_time_from_the_caller_instead_of_the_clock() {
        const CREATED_AT: &str = "2015-06-01 08:09:10";
        const CHANGED_AT: &str = "2015-06-02 09:10:11";
        const DEMO_BY: &str = "演示数据";
        let dir =
            std::env::temp_dir().join(format!("hr_sys_app_pay_periods_at_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (service, _report) = HrService::open(&dir, "测试用户").expect("打开数据文件");

        let month = PayMonth::parse("2027-01").expect("测试月份有效");
        let entry_date = dates::parse_day("2015-06-01", "date").expect("测试日期有效");
        let created = Actor {
            at: CREATED_AT,
            operator: DEMO_BY,
        };
        let (period, employee) = service
            .transaction(|tx| {
                let ctx = Context::load(tx)?;
                // 算得出来要的参数：有参考值的各登一版（发薪日的两项不在其内，装配时另算）
                for spec in pay_rule::RULES {
                    if let Some(value) = pay_rule::default_value(spec.key)
                        && !value.is_empty()
                    {
                        let mut rule = PayRule {
                            id: PayRuleId(0),
                            rule_key: spec.key.to_string(),
                            effective_from: YearMonth::parse("2015-01").expect("测试年月有效"),
                            value_text: value.to_string(),
                            note: String::new(),
                            voided: false,
                        };
                        repo::pay::insert_pay_rule(tx, &mut rule, created.at, DEMO_BY)?;
                    }
                }
                let input = EmployeeInput {
                    employee_no: "T0091".to_string(),
                    name: "测试丁".to_string(),
                    id_number: "000000201506010001".to_string(),
                    company_entry_date: Some(entry_date),
                    first_entry_date: Some(entry_date),
                    employment_status: codes::status::ON_DUTY.to_string(),
                    ..EmployeeInput::default()
                };
                let mut employee = Employee::new(input);
                repo::employee::insert_employee(tx, &mut employee, created.at, DEMO_BY)?;
                // 年薪制 180,000.00（说明用的数）
                let mut standard = SalaryStandard {
                    id: SalaryStandardId(0),
                    employee_id: employee.id,
                    method: PayMethod::Annual,
                    effective_from: YearMonth::parse("2015-07").expect("测试年月有效"),
                    effective_to: None,
                    amount_cents: 18_000_000,
                    source: StandardSource::Manual,
                    note: String::new(),
                    voided: false,
                };
                repo::pay::insert_salary_standard(tx, &mut standard, created.at, DEMO_BY)?;
                let period = create_period_in(
                    tx,
                    &ctx,
                    &created,
                    month,
                    dates::parse_day("2027-02-10", "date")?,
                    None,
                )?;
                Ok((period, employee.id))
            })
            .expect("新建月份");
        assert_eq!(period.calculated_at, None, "新建月份不自动计算");
        let both = |at: &str| [(at.to_string(), at.to_string())];
        assert_eq!(stamps(&service, "pay_period"), both(CREATED_AT));
        assert_eq!(stamps(&service, "pay_member"), both(CREATED_AT));
        assert_eq!(
            audits(&service, codes::entity::PAY_PERIOD),
            [(CREATED_AT.to_string(), DEMO_BY.to_string())]
        );

        // 关掉计发（随后重算）：名单行的修改时间、月份的计算时间、日志的时间都是这一次传进来的
        let changed = Actor {
            at: CHANGED_AT,
            operator: DEMO_BY,
        };
        service
            .transaction(|tx| {
                let ctx = Context::load(tx)?;
                set_included_in(
                    tx,
                    &ctx,
                    &changed,
                    &period,
                    employee,
                    false,
                    ("long_sick", ""),
                )
            })
            .expect("关掉计发");
        assert_eq!(
            stamps(&service, "pay_member"),
            [(CREATED_AT.to_string(), CHANGED_AT.to_string())]
        );
        assert_eq!(
            stamps(&service, "pay_period"),
            [(CREATED_AT.to_string(), CHANGED_AT.to_string())]
        );
        let calculated_at = service
            .read(|conn| {
                Ok(repo::pay::pay_period_by_month(conn, month)?
                    .expect("月份在")
                    .calculated_at)
            })
            .expect("读月份");
        assert_eq!(
            calculated_at,
            Some(CHANGED_AT.to_string()),
            "计算时间也取传进来的时间"
        );
        assert_eq!(
            audits(&service, codes::entity::PAY_MEMBER),
            [(CHANGED_AT.to_string(), DEMO_BY.to_string())]
        );

        drop(service);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// [`HrService::pay_period_ids`]（界面登记补差时把"原月份"换成编号用，二期 WP26）：返回库里全部月份——含已作废的——
    /// 和各自的记录编号，新的在前，先后和 `pay_periods()` 一致、编号和 `create_period` 回填的一致；只读，不记日志。
    /// 数据全部编造。
    #[test]
    fn pay_period_ids_list_every_month_newest_first_and_write_nothing() {
        let dir =
            std::env::temp_dir().join(format!("hr_sys_app_pay_period_ids_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (service, _report) = HrService::open(&dir, "测试用户").expect("打开数据文件");
        let audit_count = |service: &HrService| {
            service
                .read(|conn| Ok(repo::system::audit_log(conn, None, 1000)?.len()))
                .expect("读操作日志")
        };

        // 一个月份都没有：空的
        assert!(
            service.pay_period_ids().expect("月份编号").is_empty(),
            "还没有月份时是空的"
        );

        // 取名单要的参数：有参考值的各登一版（发薪日的两项没有参考值，新建月份时日期由调用方给）
        let from = YearMonth::parse("2015-01").expect("生效月份");
        for spec in pay_rule::RULES {
            if let Some(value) = pay_rule::default_value(spec.key)
                && !value.is_empty()
            {
                service
                    .save_pay_rule(spec.key, from, value, "测试：按参考值填入")
                    .expect("保存工资规则");
            }
        }
        let first = service
            .create_period(
                PayMonth::parse("2027-01").expect("测试月份有效"),
                dates::parse_day("2027-02-10", "date").expect("测试日期有效"),
                None,
            )
            .expect("新建 1 月");
        let second = service
            .create_period(
                PayMonth::parse("2027-02").expect("测试月份有效"),
                dates::parse_day("2027-03-10", "date").expect("测试日期有效"),
                None,
            )
            .expect("新建 2 月");
        let third = service
            .create_period(
                PayMonth::parse("2027-03").expect("测试月份有效"),
                dates::parse_day("2027-04-10", "date").expect("测试日期有效"),
                None,
            )
            .expect("新建 3 月");
        service
            .void_period(second.month, "测试：误建（编造）")
            .expect("作废 2 月");
        let before = audit_count(&service);

        let ids = service.pay_period_ids().expect("月份编号");
        assert_eq!(
            ids,
            vec![
                (third.month, third.id),
                (second.month, second.id),
                (first.month, first.id),
            ],
            "全部月份、新的在前、编号是各自的记录编号；已作废的 2 月也在"
        );
        // 先后和月份清单一致
        let listed: Vec<PayMonth> = service
            .pay_periods()
            .expect("月份清单")
            .into_iter()
            .map(|view| view.month)
            .collect();
        assert_eq!(
            ids.iter().map(|(month, _)| *month).collect::<Vec<_>>(),
            listed
        );
        assert_eq!(
            service
                .pay_periods()
                .expect("月份清单")
                .iter()
                .map(|view| view.status)
                .collect::<Vec<_>>(),
            vec![PeriodStatus::Open, PeriodStatus::Voided, PeriodStatus::Open],
            "场景本身：2 月已作废"
        );
        // 每个编号翻回去正是那个月份（清单里把记录上的编号翻回月份靠它）
        for (month, id) in &ids {
            let stored = service
                .read(|conn| Ok(repo::pay::pay_period(conn, *id)?.map(|period| period.month)))
                .expect("读月份")
                .expect("月份在");
            assert_eq!(stored, *month);
        }
        // 只读：操作日志一条没多
        assert_eq!(audit_count(&service), before, "读月份编号不记日志");

        drop(service);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
