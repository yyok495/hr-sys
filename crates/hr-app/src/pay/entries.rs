//! 工资表的用例（WP11）：取数、计算、预览与写入手工项（单格 / 粘贴 / 导入）、恢复被改过的个税
//! （二期开发方案 3.6、3.7；存储与服务分册 3.5、4.2）。
//!
//! 页面显示一律来自 `payroll(month)`（[`PayrollView`]），界面不自己算任何一格。数据进工资表有三条路——改一格、
//! 从 Excel 整块粘贴、按模板导入——最后都走 `set_entries`；粘贴和导入先看 `preview_entries` 的预览，确认后才写。
//!
//! 几条规矩（各用例都照它做）：
//! - **预览和写入用同一段校验**（`check_entry_changes`）：预览只校验不写；写入在事务里把同一段校验再跑一遍，
//!   有一格有问题就整批不写（同一期导入的做法，`crates/hr-app/src/import/mod.rs`）；
//! - **公式格改不了**：只接受来源是"手工"的项目；代扣个人所得税只能经税额核对按扣缴端的数改。改过的格
//!   （`origin = override`）重算后保留、只刷新它的系统数，用 `clear_override` 单独恢复；
//! - **已封账月份的结果不能修改**（红线 4）：针对月份的写用例在事务里第一件事调 [`ensure_editable`]，预览读到
//!   已封账的月份也报同一句话；已封账、已作废的月份页面只读存的格，不装配、不干跑（已封账的月份不重算）；
//! - **保存后自动重算**：改手工项、恢复系统数都在同一个事务里调 [`recalculate_in`]。缺参数时手工项照常保存、
//!   公式格不写，页面随后显示"结果不是最新的"；
//! - 不物理删除（红线 2）：清空一格是把金额写成空，行还在；
//! - 每个写用例都记操作日志，摘要里不写金额：计算记 `calculate` / `pay_period` / 月份；改格、恢复系统数记
//!   `modify` / `pay_entry`，对象编号是月份或 `YYYY-MM:<工号>`。
//!
//! 每个写用例拆成两层（存储与服务分册 3.1）：`HrService` 上的外壳只开事务、取环境、读一次时钟；`_in` 主体在
//! 调用方的事务里做事，时间和操作人由调用方用 [`Actor`] 传进来、自己不读时钟（总纲 WP39），演示数据在自己的
//! 事务里直接调它，走的才是和服务层一模一样的写入路径。

use std::collections::{BTreeMap, HashMap, HashSet};

use hr_domain::Issues;
use hr_domain::clock;
use hr_domain::model::codes;
use hr_domain::model::{Employee, EmployeeId, ItemStatus};
use hr_domain::money::{self, MoneyError};
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    EntryOrigin, PayEntry, PayEntryId, PayFormula, PayItem, PayItemId, PayItemKind, PayMember,
    PayMemberId, PayMonth, PayPeriod, PaySource, PeriodStatus,
};
use hr_domain::payroll;
use hr_domain::payroll_run::{self, PeriodOutput};
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rusqlite::{Connection, Transaction};

use crate::HrService;
use crate::error::AppError;
use crate::pay::input::{self, Assembled};
use crate::pay::periods::Actor;
use crate::pay::view::{
    CalcReport, EntryChange, EntryEditPreview, EntryEditReport, EntrySource, PayLineView,
    PayPeriodView, PayProblemView, PayWarningView, PayrollView, PreviewCell, WarningKind,
};
use crate::pay::{
    SPLIT_EMPLOYMENT_HINT, add_cents, audit_in, ensure_editable, label_of, period_by_month,
    recalculate_in, social_payroll,
};
use crate::service::Context;

/// `set_entries` 整批被拒时每一条问题的 `field`（界面据此把提示放到工资表上，存储与服务分册 4.11）。
const FIELD_CELLS: &str = "cells";

// ---------- 页面的数据 ----------

/// 编辑中的月份干跑一遍的结果：现在装配、计算会得到的问题和提醒，库里的结果是不是最新的，以及哪些人现在算不出来。
struct DryRun {
    problems: Vec<PayProblemView>,
    warnings: Vec<PayWarningView>,
    needs_recalc: bool,
    /// 还在名单里、这次却没进输入的人（装配时跳过：名单口径和薪酬标准的发法不一致、当月一天都不在职、档案已作废……）。
    /// 页面上他们的公式格按空的显示、合计不加：库里可能还留着上一次算出来的旧数。
    uncalculable: HashSet<PayMemberId>,
}

/// 来源是公式或薪酬标准的启用项目：重算时写进 `pay_entry` 的就是这些项目（`recalculate_in` 第 4 步），
/// 干跑比较"结果是不是最新的"也只比它们。
fn is_calculated_item(item: &PayItem) -> bool {
    item.status == ItemStatus::Active
        && matches!(item.source, PaySource::Formula | PaySource::Standard)
}

/// 编辑中的月份装配、计算一遍（只算不写），和库里存的公式格逐项比，得出"结果是不是最新的"（存储与服务分册 3.5）。
///
/// - 不含 `override` 的格：它们生效的数就是改过的数，干跑时被采用，比不出什么；
/// - 计发的人比金额，不计发的人（和算不出来的人）公式格应当为空；
/// - 还在名单里、这次没进输入的人，手里还留着非空的公式格（上一次算的旧数）也算"不是最新的"——重算要把它们写空，
///   不留上一次的旧数（存储与服务分册 3.5 第 4 步）；
/// - `calculated_at` 为空、有任何一处不同、或者整月算不出来（缺参数），都是"不是最新的"。
///
/// 它不写库。每次打开页面都要装配和计算一遍，几百人的量级耗时未量过（存储与服务分册第八节 B1）。
fn dry_run(
    conn: &Connection,
    ctx: &Context,
    period: &PayPeriod,
    items: &[PayItem],
    entries: &[PayEntry],
    members: &[PayMember],
) -> Result<DryRun, AppError> {
    let assembled = input::assemble(conn, ctx, period)?;
    let output = match payroll_run::calculate(&assembled.input) {
        Ok(output) => output,
        Err(_) => {
            // 全月算不出来（缺参数）：上一次重算没有写公式格，结果不是最新的；没有干跑的结果，提醒无从谈起，
            // 也说不出谁被跳过了
            return Ok(DryRun {
                problems: assembled.skipped,
                warnings: Vec::new(),
                needs_recalc: true,
                uncalculable: HashSet::new(),
            });
        }
    };
    // 已自动记欠款、已自动补扣的人：负实发的行按它分两种提醒
    let charged = social_payroll::auto_charged_employees(conn, period.id)?;
    let recovered = social_payroll::auto_recovered_employees(conn, period.id)?;

    let stored: HashMap<(PayMemberId, PayItemId), &PayEntry> = entries
        .iter()
        .map(|entry| ((entry.member_id, entry.item_id), entry))
        .collect();
    let mut stale = period.calculated_at.is_none();
    for (index, line) in output.lines.iter().enumerate() {
        let Some(member_id) = assembled.member_ids.get(index) else {
            continue;
        };
        for item in items.iter().filter(|item| is_calculated_item(item)) {
            let cell = stored.get(&(*member_id, item.id));
            if cell.is_some_and(|cell| cell.origin == EntryOrigin::Override) {
                continue;
            }
            let wanted = line.amounts.get(&item.code).copied();
            if wanted != cell.and_then(|cell| cell.amount_cents) {
                stale = true;
            }
        }
    }

    // 还在名单里、这次没进输入的人：他们手里非空的公式格是上一次算的旧数，留着就是"不是最新的"
    // （被改过的 R 留不留由 `recalculate_in` 那边定口径，这里和上面一样不比它）
    let calculated: HashSet<PayMemberId> = assembled.member_ids.iter().copied().collect();
    let uncalculable: HashSet<PayMemberId> = members
        .iter()
        .map(|member| member.id)
        .filter(|member_id| !calculated.contains(member_id))
        .collect();
    for member_id in &uncalculable {
        for item in items.iter().filter(|item| is_calculated_item(item)) {
            let cell = stored.get(&(*member_id, item.id));
            let leftover = cell.is_some_and(|cell| {
                cell.amount_cents.is_some() && cell.origin != EntryOrigin::Override
            });
            if leftover {
                stale = true;
            }
        }
    }

    Ok(DryRun {
        problems: problems_of(&assembled, &output),
        warnings: warnings_of(&assembled, &output, members, &charged, &recovered),
        needs_recalc: stale,
        uncalculable,
    })
}

/// 整月计算报的"算不出来的人"，每条前面带上"某（工号）："，排在装配时跳过的人后面（和 `recalculate_in` 带回的
/// `problems` 是同一份口径）。文字本身就是给使用者看的。
fn problems_of(assembled: &Assembled, output: &PeriodOutput) -> Vec<PayProblemView> {
    let mut problems = assembled.skipped.clone();
    for problem in &output.problems {
        let Some(employee) = assembled
            .input
            .employees
            .iter()
            .find(|employee| employee.employee_id == problem.employee_id)
        else {
            continue;
        };
        problems.push(PayProblemView {
            employee: problem.employee_id,
            employee_no: employee.employee_no.clone(),
            name: employee.name.clone(),
            message: format!(
                "{}：{}",
                label_of(&employee.employee_no, &employee.name),
                problem.error.message
            ),
        });
    }
    problems
}

/// 页面的提醒：实发为负的行（带已填的手工处理说明；已自动记欠款的行是"已记欠款"那一种）、
/// 本月自动补扣了欠款的人、同一月两段在职的人（和 `recalculate_in` 带回的提醒是同一份口径；
/// 提醒的文字来自领域层和服务层）。`charged`、`recovered` 是本月已自动记欠款 / 补扣的人
/// （`social_payroll::auto_*_employees`），实发为负的行按它分两种。
fn warnings_of(
    assembled: &Assembled,
    output: &PeriodOutput,
    members: &[PayMember],
    charged: &HashSet<EmployeeId>,
    recovered: &HashSet<EmployeeId>,
) -> Vec<PayWarningView> {
    let note_of = |employee: EmployeeId| {
        members
            .iter()
            .find(|member| member.employee_id == employee)
            .map_or_else(String::new, |member| member.negative_note.clone())
    };
    let mut warnings = Vec::new();
    for (index, employee) in assembled.input.employees.iter().enumerate() {
        let Some(net_cents) = output.lines[index].net_cents.filter(|net| *net < 0) else {
            continue;
        };
        let charged_this_month = charged.contains(&employee.employee_id);
        warnings.push(PayWarningView {
            employee: employee.employee_id,
            employee_no: employee.employee_no.clone(),
            name: employee.name.clone(),
            kind: if charged_this_month {
                WarningKind::ArrearsCharged
            } else {
                WarningKind::NegativeNet
            },
            message: if charged_this_month {
                social_payroll::ARREARS_CHARGED_HINT.to_string()
            } else {
                payroll_run::NEGATIVE_NET_HINT.to_string()
            },
            net_cents: Some(net_cents),
            negative_note: note_of(employee.employee_id),
        });
    }
    for employee in assembled
        .input
        .employees
        .iter()
        .filter(|employee| recovered.contains(&employee.employee_id))
    {
        warnings.push(PayWarningView {
            employee: employee.employee_id,
            employee_no: employee.employee_no.clone(),
            name: employee.name.clone(),
            kind: WarningKind::ArrearsRecovered,
            message: social_payroll::ARREARS_RECOVERED_HINT.to_string(),
            net_cents: None,
            negative_note: String::new(),
        });
    }
    for employee in assembled
        .input
        .employees
        .iter()
        .filter(|employee| assembled.split_employment.contains(&employee.employee_id))
    {
        warnings.push(PayWarningView {
            employee: employee.employee_id,
            employee_no: employee.employee_no.clone(),
            name: employee.name.clone(),
            kind: WarningKind::SplitEmployment,
            message: format!(
                "{} {SPLIT_EMPLOYMENT_HINT}",
                label_of(&employee.employee_no, &employee.name)
            ),
            net_cents: None,
            negative_note: String::new(),
        });
    }
    warnings
}

/// 界面用的月份信息；名单人数是还在名单里的行数（含不计发的）。
fn period_view(period: &PayPeriod, member_count: usize) -> PayPeriodView {
    PayPeriodView {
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
    }
}

/// 工资表页面的全部数据（存储与服务分册 4.2 `payroll`）。只读；`set_entries` 在自己的事务里也调它来返回新的视图。
///
/// - 已封账、已作废的月份只读存的格：不装配、不干跑，`needs_recalc = false`，`problems`、`warnings` 为空
///   （封账时已经拦住过）；
/// - 编辑中的月份干跑一遍，得到 `needs_recalc`、`problems`、`warnings`；
/// - 行：每个还在名单里的名单行，排序同一期名册（部门的排序值，再按工号）；工号、姓名取档案现值，部门按名单行上的
///   月末部门翻译，身份证号只有掩码，不计发原因是名称；`amounts`、`system`、`texts`、`overrides` 取存的格——
///   只有一处不照存的格：这次算不出来的人（还在名单里、却没进输入），公式格按空的显示，见 [`dry_run`]；
/// - `totals`：计发的人存的格按项目编码求和（只是求和，不是公式）；
/// - `shared_tax_periods`：和本月同一个税款所属期、编辑中的其他月份；`adjustment_net`：本月没作废的补差按人求和。
pub(crate) fn payroll_view_in(
    conn: &Connection,
    ctx: &Context,
    month: PayMonth,
) -> Result<PayrollView, AppError> {
    let period = period_by_month(conn, month)?;
    payroll_view_of(conn, ctx, &period)
}

fn payroll_view_of(
    conn: &Connection,
    ctx: &Context,
    period: &PayPeriod,
) -> Result<PayrollView, AppError> {
    let items = repo::pay::pay_items(conn)?;
    let items_by_id: HashMap<PayItemId, &PayItem> =
        items.iter().map(|item| (item.id, item)).collect();
    let members: Vec<PayMember> = repo::pay::pay_members(conn, period.id)?
        .into_iter()
        .filter(|member| member.active)
        .collect();
    let entries = repo::pay::pay_entries(conn, period.id)?;

    let dry = match period.status {
        PeriodStatus::Open => dry_run(conn, ctx, period, &items, &entries, &members)?,
        PeriodStatus::Closed | PeriodStatus::Voided => DryRun {
            problems: Vec::new(),
            warnings: Vec::new(),
            needs_recalc: false,
            uncalculable: HashSet::new(),
        },
    };

    // 整月取一次档案（含已作废的：计发过后档案被作废的人，行还要认得出是谁）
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
    let entries_by_member: HashMap<PayMemberId, Vec<&PayEntry>> =
        entries.iter().fold(HashMap::new(), |mut grouped, entry| {
            grouped.entry(entry.member_id).or_default().push(entry);
            grouped
        });

    // 行的顺序同一期名册：部门的排序值（月末所在的部门），再按工号
    let mut ordered: Vec<(u32, String, PayMember)> = members
        .iter()
        .map(|member| {
            let number = employees
                .get(&member.employee_id)
                .map_or_else(String::new, |employee| employee.input.employee_no.clone());
            (
                ctx.names.department_order(member.department_id),
                number,
                member.clone(),
            )
        })
        .collect();
    ordered.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));

    let mut lines = Vec::with_capacity(ordered.len());
    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    for (_, _, member) in ordered {
        let employee = employees.get(&member.employee_id);
        let (employee_no, name) = match employee {
            Some(employee) => (
                employee.input.employee_no.clone(),
                employee.input.name.clone(),
            ),
            // 名单行有外键指到员工，正常不会走到这里；真走到了也要让人在界面上认得出是哪一行
            None => (
                String::new(),
                format!("（员工编号 {} 的档案不存在）", member.employee_id.0),
            ),
        };
        // 存的格：金额是空的格（没填、不计发的人、这个人没有的项目）不进 `amounts`；系统数只带着有数的格。
        // 这次算不出来的人（还在名单里、却没进输入）：公式格按空的显示——库里可能还留着上一次算的旧数，
        // 那不是现在的输入算得出来的；手工项、文字项照存的格显示。合计随 `amounts` 走，自然不加他们
        let uncalculable = dry.uncalculable.contains(&member.id);
        let mut amounts: BTreeMap<String, i64> = BTreeMap::new();
        let mut system: BTreeMap<String, i64> = BTreeMap::new();
        let mut texts: BTreeMap<String, String> = BTreeMap::new();
        let mut overrides = Vec::new();
        for entry in entries_by_member
            .get(&member.id)
            .map_or(&[][..], Vec::as_slice)
        {
            let Some(item) = items_by_id.get(&entry.item_id) else {
                continue;
            };
            if uncalculable && is_calculated_item(item) {
                continue;
            }
            let code = item.code.clone();
            if let Some(cents) = entry.amount_cents {
                amounts.insert(code.clone(), cents);
            }
            if let Some(cents) = entry.system_cents {
                system.insert(code.clone(), cents);
            }
            if item.kind == PayItemKind::Text && !entry.text_value.is_empty() {
                texts.insert(code.clone(), entry.text_value.clone());
            }
            if entry.origin == EntryOrigin::Override {
                overrides.push(code);
            }
        }
        // 合计只加计发的人
        if member.included {
            for (code, cents) in &amounts {
                let total = totals.entry(code.clone()).or_default();
                *total = add_cents(*total, *cents)?;
            }
        }
        lines.push(PayLineView {
            employee_id: member.employee_id,
            employee_no,
            name,
            department: ctx.names.department_name(member.department_id),
            id_number_masked: employee.map_or_else(String::new, |employee| {
                ctx.mask.mask_id(&employee.input.id_number)
            }),
            included: member.included,
            off_reason: ctx
                .names
                .dict(codes::dict::PAY_OFF_REASON, &member.off_reason),
            off_note: member.off_note.clone(),
            pay_method: member.pay_method,
            joined_by: member.joined_by,
            amounts: amounts
                .into_iter()
                .map(|(code, cents)| (code, Some(cents)))
                .collect(),
            system: system
                .into_iter()
                .map(|(code, cents)| (code, Some(cents)))
                .collect(),
            texts,
            overrides,
        });
    }

    Ok(PayrollView {
        period: period_view(period, members.len()),
        items,
        lines,
        totals,
        problems: dry.problems,
        warnings: dry.warnings,
        needs_recalc: dry.needs_recalc,
        shared_tax_periods: shared_tax_periods(conn, period)?,
        adjustment_net: adjustment_net(conn, period)?,
    })
}

/// 和本月落在同一个税款所属期、还在编辑中的其他工资月份，从小到大。
fn shared_tax_periods(conn: &Connection, period: &PayPeriod) -> Result<Vec<PayMonth>, AppError> {
    Ok(
        repo::pay::pay_periods_in_tax_period(conn, period.tax_period)?
            .into_iter()
            .filter(|other| other.status == PeriodStatus::Open && other.month != period.month)
            .map(|other| other.month)
            .collect(),
    )
}

/// 本月没作废的一次性发放、补发补扣、税款差额按人求和（单位"分"）。
fn adjustment_net(
    conn: &Connection,
    period: &PayPeriod,
) -> Result<BTreeMap<EmployeeId, i64>, AppError> {
    let mut net: BTreeMap<EmployeeId, i64> = BTreeMap::new();
    for record in repo::pay::pay_adjustments(conn, Some(period.id), None, false)? {
        let total = net.entry(record.employee_id).or_default();
        *total = add_cents(*total, record.amount_cents)?;
    }
    Ok(net)
}

// ---------- 计算 ----------

/// "计算"按钮的主体（存储与服务分册 4.2 `calculate_payroll`）：重算整月并记日志。
///
/// 全月性的错（某个必需参数一版都不剩）照常报错——文字来自领域层，事务撤销，什么都不写。逐人的错在返回的
/// `problems` 里，不影响别人。
pub(crate) fn calculate_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
) -> Result<CalcReport, AppError> {
    let Actor { at, operator } = *actor;
    let summary = recalculate_in(tx, at, ctx, period, operator)?;
    if let Some(error) = summary.failed {
        return Err(AppError::Domain(error));
    }
    // 自动记账的人数写在摘要末尾（二期第 2 步开发方案 1.4.4）：不逐人记日志、不写金额
    let arrears_part = match (summary.arrears_charged, summary.arrears_recovered) {
        (0, 0) => String::new(),
        (charged, 0) => format!("，{charged} 人社保个人部分工资不够扣已记欠款"),
        (0, recovered) => format!("，{recovered} 人补扣欠款"),
        (charged, recovered) => {
            format!("，{charged} 人社保个人部分工资不够扣已记欠款、{recovered} 人补扣欠款")
        }
    };
    audit_in(
        tx,
        at,
        operator,
        codes::audit::CALCULATE,
        codes::entity::PAY_PERIOD,
        &period.month.display(),
        format!(
            "计算 {}：{} 人，{} 人有问题{arrears_part}",
            period.month.display(),
            summary.employees,
            summary.problems.len()
        ),
    )?;
    Ok(CalcReport {
        calculated_at: at.to_string(),
        employees: summary.employees,
        included: summary.included,
        problems: summary.problems.len(),
        warnings: summary.warnings.len(),
    })
}

// ---------- 改手工项：校验（预览和写入共用） ----------

/// 一格改动校验之后的结论：可以写（带着解析、取整之后要写的值），或者有问题（原因说清"哪一项、为什么、怎么改"）。
struct CheckedChange {
    /// 这个人在这个月的名单行；不在名单里、本月不计发时是 `None`。
    member_id: Option<PayMemberId>,
    /// 工资项目；没有这个项目、已停用时是 `None`。
    item_id: Option<PayItemId>,
    /// 取整之后要写的金额（单位"分"）；清空、文字项、有问题是 `None`。
    amount: Option<i64>,
    /// 要写的文字；金额项、有问题是 `None`。
    text: Option<String>,
    /// 预览里的一格。
    cell: PreviewCell,
}

impl CheckedChange {
    /// 预览里的一格（旧值、新值先空着，由校验逐步填）。
    fn empty(change: &EntryChange, employee_no: String, name: String, item_label: String) -> Self {
        Self {
            member_id: None,
            item_id: None,
            amount: None,
            text: None,
            cell: PreviewCell {
                employee: change.employee,
                employee_no,
                name,
                item_code: change.item_code.clone(),
                item_label,
                old_cents: None,
                new_cents: None,
                old_text: None,
                new_text: None,
                rounded: false,
                problem: None,
            },
        }
    }

    /// 这一格有问题：记下原因，不写。
    fn refused(mut self, reason: String) -> Self {
        self.member_id = None;
        self.item_id = None;
        self.amount = None;
        self.text = None;
        self.cell.problem = Some(reason);
        self
    }
}

/// 一批改动校验的结果：每一格的结论，和给界面的预览。
struct CheckedEntries {
    /// 和 `preview.changes` 一一对应。
    changes: Vec<CheckedChange>,
    preview: EntryEditPreview,
}

/// 提示里指一个人的写法：有工号是 `某（工号）`；档案找不到时只写占位的名称（里面已经带着员工编号）。
fn person_label(employee_no: &str, name: &str) -> String {
    if employee_no.is_empty() {
        name.to_string()
    } else {
        label_of(employee_no, name)
    }
}

/// 改手工项的预览的主体（存储与服务分册 4.2 `preview_entries`）：只校验、不写。粘贴和按模板导入（`sheet_import.rs`）
/// 都拿它——同一个格式、同一段校验；预览里的 `changes` 确认后原样交给 [`set_entries_in`]。
pub(crate) fn preview_in(
    conn: &Connection,
    period: &PayPeriod,
    changes: &[EntryChange],
) -> Result<EntryEditPreview, AppError> {
    Ok(check_entry_changes(conn, period, changes)?.preview)
}

/// 校验一批改动（预览和写入共用这一段）。只读，不写库。
///
/// 同一个人同一项目出现多次时后者为准。每一格按顺序校验，前一条不过就不再查后面的：
/// 1. 员工在这个月还在名单里——否则"不在 YYYY-MM 的名单里"；
/// 2. 这个人本月计发——否则"本月不计发的人不能编辑"；
/// 3. 项目存在而且启用——否则"没有这个工资项目"；
/// 4. 项目的来源是手工——否则按来源说清去哪里改：公式项"是按公式算的，不能直接修改"，代扣个人所得税
///    "只能在税额核对里按扣缴端的数修改"，薪酬标准、档案来的各自指回各自的页面；
/// 5. 文字项看 `text`（没给时把 `amount_text` 当内容，都没有是清空）；金额项用 [`money::parse_cents`] 解析 `amount_text`，
///    `None` 和空白表示清空，解析不了记"不是金额，请写成 1234.56 这样的数字"；
/// 6. 扣款项不能为负："扣款项请填正数，系统当扣款项处理"；发放项同样不能是负数（领域层的同一句话）；
/// 7. 按项目的取整方式取整（[`payroll::round_item`]），取整后变了把这一格的 `rounded` 记成真，写入的是取整后的数。
///
/// 返回的预览里 `cells` 每一格一行，带工号、姓名、项目名称，金额项给旧值、新值，文字项给旧文、新文，有问题的带着原因；
/// `changes` 是去重之后的那一份（**连同有问题的格一起**，确认后原样交给 `set_entries`——它再校验一遍，有问题整批不写）。
fn check_entry_changes(
    conn: &Connection,
    period: &PayPeriod,
    changes: &[EntryChange],
) -> Result<CheckedEntries, AppError> {
    // 同一个人同一项目出现多次时后者为准：位置留在第一次出现的地方，内容换成最后那一次的
    let mut deduped: Vec<EntryChange> = Vec::with_capacity(changes.len());
    let mut positions: HashMap<(EmployeeId, String), usize> = HashMap::new();
    for change in changes {
        let key = (change.employee, change.item_code.clone());
        match positions.get(&key) {
            Some(&index) => deduped[index] = change.clone(),
            None => {
                positions.insert(key, deduped.len());
                deduped.push(change.clone());
            }
        }
    }

    // 整批取一次，按人在内存里查，不做"每一格查一遍"
    let items = repo::pay::pay_items(conn)?;
    let items_by_code: HashMap<&str, &PayItem> = items
        .iter()
        .map(|item| (item.code.as_str(), item))
        .collect();
    let members: HashMap<EmployeeId, PayMember> = repo::pay::pay_members(conn, period.id)?
        .into_iter()
        .filter(|member| member.active)
        .map(|member| (member.employee_id, member))
        .collect();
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
    let all_entries = repo::pay::pay_entries(conn, period.id)?;
    let stored: HashMap<(PayMemberId, PayItemId), &PayEntry> = all_entries
        .iter()
        .map(|entry| ((entry.member_id, entry.item_id), entry))
        .collect();

    let mut checked = Vec::with_capacity(deduped.len());
    for change in &deduped {
        checked.push(check_one(
            period,
            change,
            &items_by_code,
            &members,
            &employees,
            &stored,
        ));
    }

    let cells: Vec<PreviewCell> = checked.iter().map(|change| change.cell.clone()).collect();
    let employees_count = deduped
        .iter()
        .map(|change| change.employee)
        .collect::<HashSet<_>>()
        .len();
    Ok(CheckedEntries {
        preview: EntryEditPreview {
            error_cells: cells.iter().filter(|cell| cell.problem.is_some()).count(),
            rounded_cells: cells.iter().filter(|cell| cell.rounded).count(),
            employees: employees_count,
            changes: deduped,
            cells,
        },
        changes: checked,
    })
}

/// 校验一格（[`check_entry_changes`] 的第 1～7 步）。
fn check_one(
    period: &PayPeriod,
    change: &EntryChange,
    items_by_code: &HashMap<&str, &PayItem>,
    members: &HashMap<EmployeeId, PayMember>,
    employees: &HashMap<EmployeeId, Employee>,
    stored: &HashMap<(PayMemberId, PayItemId), &PayEntry>,
) -> CheckedChange {
    let employee = employees.get(&change.employee);
    let (employee_no, name) = match employee {
        Some(employee) => (
            employee.input.employee_no.clone(),
            employee.input.name.clone(),
        ),
        // 正常不会走到这里（改动所指的员工编号来自名单或档案）；真走到了也要让人认得出是哪一格
        None => (
            String::new(),
            format!("（员工编号 {} 的档案不存在）", change.employee.0),
        ),
    };
    let member = members.get(&change.employee);
    let item = items_by_code
        .get(change.item_code.as_str())
        .copied()
        .filter(|item| item.status == ItemStatus::Active);
    let item_label = item.map_or_else(|| change.item_code.clone(), |item| item.name.clone());
    let stored_cell = member
        .zip(item)
        .and_then(|(member, item)| stored.get(&(member.id, item.id)))
        .copied();
    let is_text = item.is_some_and(|item| item.kind == PayItemKind::Text);
    // 金额项给旧值，文字项给旧文
    let (old_cents, old_text) = if is_text {
        (None, stored_cell.map(|cell| cell.text_value.clone()))
    } else {
        (stored_cell.and_then(|cell| cell.amount_cents), None)
    };
    let mut result = CheckedChange::empty(change, employee_no, name, item_label);
    result.cell.old_cents = old_cents;
    result.cell.old_text = old_text;

    // 1. 在名单里
    let Some(member) = member else {
        return result.refused(format!("不在 {} 的名单里", period.month.display()));
    };
    result.member_id = Some(member.id);
    // 2. 本月计发
    if !member.included {
        return result.refused("本月不计发的人不能编辑".to_string());
    }
    // 3. 项目存在而且启用
    let Some(item) = item else {
        return result.refused(format!(
            "没有「{}」这个工资项目，或者它已经停用",
            change.item_code
        ));
    };
    result.item_id = Some(item.id);
    // 4. 来源是手工
    match item.source {
        PaySource::Manual => {}
        PaySource::Formula if item.code == pay_item::INCOME_TAX => {
            return result.refused(format!("「{}」只能在税额核对里按扣缴端的数修改", item.name));
        }
        // 五个社保槽是"计算列"（二期第 2 步 1.4.3）：启用自动计算之后按基数和比例算，
        // 预览照方案的说法指出去路——逐格用覆盖录入；别的公式项说原来的那一句
        PaySource::Formula
            if item
                .formula
                .is_some_and(|formula| PayFormula::SOCIAL_SLOTS.contains(&formula)) =>
        {
            return result.refused(format!(
                "「{}」是计算列（按缴费基数和比例算），不能直接修改；请逐格用「改为手工数」覆盖录入",
                item.name
            ));
        }
        PaySource::Formula => {
            return result.refused(format!("「{}」是按公式算的，不能直接修改", item.name));
        }
        PaySource::Standard => {
            return result.refused(format!(
                "「{}」来自薪酬标准，请到「薪酬标准」里修改",
                item.name
            ));
        }
        PaySource::Employee => {
            return result.refused(format!("「{}」来自员工档案，请到员工档案里修改", item.name));
        }
    }

    // 5. 文字项
    if item.kind == PayItemKind::Text {
        // 界面把每一格都当"格"提交时，文字项的内容也可能放在 amount_text 里；两处都没有才是清空
        let text = change
            .text
            .as_deref()
            .or(change.amount_text.as_deref())
            .unwrap_or("")
            .trim()
            .to_string();
        result.text = Some(text.clone());
        result.cell.new_text = Some(text);
        return result;
    }
    // 5. 金额项：None 和空白表示清空
    let cents = match change.amount_text.as_deref().map(money::parse_cents) {
        None => None,
        Some(Ok(cents)) => cents,
        Some(Err(MoneyError::NotANumber(_))) => {
            return result.refused("不是金额，请写成 1234.56 这样的数字".to_string());
        }
        Some(Err(MoneyError::OutOfRange(_))) => {
            return result.refused("金额超出系统能保存的范围".to_string());
        }
    };
    let Some(cents) = cents else {
        return result;
    };
    // 6. 符号：扣款项填正数，系统从应发里减；发放项不能是负数（和领域层第 4 步的同两条规则、同一句话）
    match item.kind {
        PayItemKind::Deduction if cents < 0 => {
            return result.refused("扣款项请填正数，系统当扣款项处理".to_string());
        }
        PayItemKind::Earning if cents < 0 => {
            return result.refused(format!(
                "「{}」是发放项，请填 0 或正数；要扣钱请用扣款项",
                item.name
            ));
        }
        _ => {}
    }
    // 7. 取整
    let rounded = payroll::round_item(cents, item.rounding);
    result.amount = Some(rounded);
    result.cell.new_cents = Some(rounded);
    result.cell.rounded = rounded != cents;
    result
}

// ---------- 改手工项：写入 ----------

/// 写入一批手工项之后的结果（给日志和报告用）。
struct Written {
    /// 写了几格。
    cells: usize,
    /// 涉及几个人。
    employees: usize,
    /// 涉及的项目名称，按出现的先后、不重复。
    item_labels: Vec<String>,
}

/// 把校验通过的一批手工项写进 `pay_entry`（在调用方的事务里）。金额项写 `amount_cents`（清空写空）、`system_cents` 置空、
/// `origin = manual`；文字项写 `text_value`。有问题的格不在这里（调用方已经拦住，这里再防一道）；
/// 清空一格本来就没有的格，什么都不写、不计入格数。
fn write_manual_entries(
    tx: &Transaction<'_>,
    at: &str,
    operator: &str,
    period: &PayPeriod,
    checked: &[CheckedChange],
) -> Result<Written, AppError> {
    let all_entries = repo::pay::pay_entries(tx, period.id)?;
    let stored: HashMap<(PayMemberId, PayItemId), PayEntry> = all_entries
        .into_iter()
        .map(|entry| ((entry.member_id, entry.item_id), entry))
        .collect();
    let mut written = Written {
        cells: 0,
        employees: 0,
        item_labels: Vec::new(),
    };
    let mut people: HashSet<EmployeeId> = HashSet::new();
    for change in checked {
        let (Some(member_id), Some(item_id)) = (change.member_id, change.item_id) else {
            continue;
        };
        let existing = stored.get(&(member_id, item_id));
        let saved = match (&change.text, existing) {
            // 文字项
            (Some(text), Some(entry)) => {
                let mut updated = entry.clone();
                updated.text_value = text.clone();
                updated.origin = EntryOrigin::Manual;
                repo::pay::update_pay_entry(tx, &updated, at, operator)?;
                true
            }
            (Some(text), None) if !text.is_empty() => {
                repo::pay::insert_pay_entry(
                    tx,
                    &mut PayEntry {
                        id: PayEntryId(0),
                        member_id,
                        item_id,
                        amount_cents: None,
                        system_cents: None,
                        text_value: text.clone(),
                        origin: EntryOrigin::Manual,
                    },
                    at,
                    operator,
                )?;
                true
            }
            // 清空一格本来就没有的文字格：什么都不写
            (Some(_), None) => false,
            // 金额项
            (None, Some(entry)) => {
                let mut updated = entry.clone();
                updated.amount_cents = change.amount;
                updated.system_cents = None;
                updated.text_value = String::new();
                updated.origin = EntryOrigin::Manual;
                repo::pay::update_pay_entry(tx, &updated, at, operator)?;
                true
            }
            (None, None) if change.amount.is_some() => {
                repo::pay::insert_pay_entry(
                    tx,
                    &mut PayEntry {
                        id: PayEntryId(0),
                        member_id,
                        item_id,
                        amount_cents: change.amount,
                        system_cents: None,
                        text_value: String::new(),
                        origin: EntryOrigin::Manual,
                    },
                    at,
                    operator,
                )?;
                true
            }
            // 清空一格本来就没有的金额格：什么都不写
            (None, None) => false,
        };
        if saved {
            written.cells += 1;
            people.insert(change.cell.employee);
            // 校验通过时预览里的项目名称就是工资项目的名称
            if !written.item_labels.contains(&change.cell.item_label) {
                written.item_labels.push(change.cell.item_label.clone());
            }
        }
    }
    written.employees = people.len();
    Ok(written)
}

/// 日志里"来自哪里"的说法。
fn source_label(source: EntrySource) -> &'static str {
    match source {
        EntrySource::Single => "单格",
        EntrySource::Pasted => "粘贴",
        EntrySource::Imported => "导入",
    }
}

/// 改手工项的主体（存储与服务分册 4.2 `set_entries`）：同一段校验再跑一遍，有一格有问题就整批不写；全部通过才写入，
/// 然后在同一个事务里重算整月（缺参数时手工项照常保存、公式格不写），记日志，带回新的页面数据。
///
/// `source` 只用来记日志。
pub(crate) fn set_entries_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
    changes: &[EntryChange],
    source: EntrySource,
) -> Result<EntryEditReport, AppError> {
    let Actor { at, operator } = *actor;
    let checked = check_entry_changes(tx, period, changes)?;
    if checked.preview.error_cells > 0 {
        let mut issues = Issues::new();
        for (cell, problem) in checked
            .preview
            .cells
            .iter()
            .filter_map(|cell| cell.problem.as_ref().map(|problem| (cell, problem)))
        {
            issues.error(
                FIELD_CELLS,
                format!(
                    "{}的「{}」：{problem}",
                    person_label(&cell.employee_no, &cell.name),
                    cell.item_label
                ),
            );
        }
        return Err(AppError::Issues(issues));
    }

    let written = write_manual_entries(tx, at, operator, period, &checked.changes)?;
    recalculate_in(tx, at, ctx, period, operator)?;
    audit_in(
        tx,
        at,
        operator,
        codes::audit::MODIFY,
        codes::entity::PAY_ENTRY,
        &period.month.display(),
        format!(
            "修改 {} 工资表：{} 人 {} 格（{}）；来自{}",
            period.month.display(),
            written.employees,
            written.cells,
            written.item_labels.join("、"),
            source_label(source)
        ),
    )?;
    // 重算刚改过月份记录（计算时间、操作人、参数版本）：重新读一次再拼页面数据。
    // 拿重算之前读出的那份去拼，没算过的月份第一次改格会带回 `needs_recalc = true`、计算时间是空的，金额却已经是新的
    let period = period_by_month(tx, period.month)?;
    Ok(EntryEditReport {
        view: payroll_view_of(tx, ctx, &period)?,
        written: written.cells,
        rounded_cells: checked.preview.rounded_cells,
        source,
    })
}

// ---------- 恢复被改过的个税 ----------

/// 恢复系统数的主体（存储与服务分册 4.2 `clear_override`）：这一格必须存在而且是被改成扣缴端数的
/// （`origin = override`），改回系统数、来源改回系统写入，然后在同一个事务里重算整月。
/// `reason` 是恢复的原因：社保计算项的恢复必填（二期第 2 步 1.4.3，带进日志）；
/// 按扣缴端的数改过的 R 恢复时没有原因输入，传空串，日志里也不提原因。
pub(crate) fn clear_override_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
    employee: EmployeeId,
    item_code: &str,
    reason: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let reason = reason.trim();
    let who = repo::employee::employee(tx, employee)?;
    let label = who.as_ref().map_or_else(
        || format!("员工编号 {}（档案不存在）", employee.0),
        |who| label_of(&who.input.employee_no, &who.input.name),
    );
    let employee_no = who.map_or_else(String::new, |who| who.input.employee_no);
    let item = repo::pay::pay_items(tx)?
        .into_iter()
        .find(|item| item.code == item_code);
    let Some(item) = item else {
        return Err(AppError::message(format!(
            "没有「{item_code}」这个工资项目"
        )));
    };
    // 名单行在、这一格在、来源是改过的，三者缺一都算"这一格没有被改成扣缴端的数"
    let member = repo::pay::pay_member_of(tx, period.id, employee)?.filter(|member| member.active);
    let overridden = match member {
        Some(member) => repo::pay::pay_entries_of(tx, member.id)?
            .into_iter()
            .find(|entry| entry.item_id == item.id && entry.origin == EntryOrigin::Override),
        None => None,
    };
    let Some(mut entry) = overridden else {
        return Err(AppError::message("这一格没有被改成扣缴端的数"));
    };
    entry.amount_cents = entry.system_cents;
    entry.origin = EntryOrigin::Calculated;
    repo::pay::update_pay_entry(tx, &entry, at, operator)?;
    recalculate_in(tx, at, ctx, period, operator)?;
    let reason_part = if reason.is_empty() {
        String::new()
    } else {
        format!("；原因：{reason}")
    };
    audit_in(
        tx,
        at,
        operator,
        codes::audit::MODIFY,
        codes::entity::PAY_ENTRY,
        &format!("{}:{employee_no}", period.month.display()),
        format!(
            "{} 把 {label}的「{}」恢复成系统计算的数{reason_part}",
            period.month.display(),
            item.name
        ),
    )
}

// ---------- 用例的外壳 ----------

impl HrService {
    /// 工资表页面的全部数据（只读）。库里没有这个月份报"还没有建立 YYYY-MM 的工资表"。
    pub fn payroll(&self, month: PayMonth) -> Result<PayrollView, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            payroll_view_in(conn, &ctx, month)
        })
    }

    /// 重算整月："计算"按钮。已封账、已作废的月份被拒；缺参数时照常报错、什么都不写。
    pub fn calculate_payroll(&self, month: PayMonth) -> Result<CalcReport, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let period = period_by_month(tx, month)?;
            ensure_editable(tx, period.id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            calculate_in(tx, &ctx, &actor, &period)
        })
    }

    /// 改手工项的预览（只校验、不写）：粘贴、导入先看它再确认。已封账的月份报和写入时同一句话。
    pub fn preview_entries(
        &self,
        month: PayMonth,
        changes: &[EntryChange],
    ) -> Result<EntryEditPreview, AppError> {
        self.read(|conn| {
            let period = period_by_month(conn, month)?;
            ensure_editable(conn, period.id)?;
            preview_in(conn, &period, changes)
        })
    }

    /// 写入手工项并自动重算整月。单格编辑、整块粘贴、按模板导入最后都走它；`source` 只用来记日志。
    /// 有一格有问题就整批不写（[`AppError::Issues`]，每条的 `field` 是 `cells`）。
    pub fn set_entries(
        &self,
        month: PayMonth,
        changes: &[EntryChange],
        source: EntrySource,
    ) -> Result<EntryEditReport, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let period = period_by_month(tx, month)?;
            ensure_editable(tx, period.id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            set_entries_in(tx, &ctx, &actor, &period, changes, source)
        })
    }

    /// 把被按扣缴端的数改过的某一格恢复成系统计算的数，然后重算整月。
    pub fn clear_override(
        &self,
        month: PayMonth,
        employee: EmployeeId,
        item_code: &str,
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
            clear_override_in(tx, &ctx, &actor, &period, employee, item_code, "")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hr_domain::dates::{YearMonth, parse_day};
    use hr_domain::model::EmployeeInput;
    use hr_domain::pay_model::{
        PayRule, PayRuleId, SalaryStandard, SalaryStandardId, StandardSource,
    };
    use hr_domain::pay_rule;

    /// 某张表里各行的（创建时间，修改时间），按编号排。模型上没有这两列，所以直接查。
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

    /// 某种对象的操作日志：（时间，操作人），新的在前。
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

    /// 某个月份记录的现值。
    fn period_now(service: &HrService, month: PayMonth) -> PayPeriod {
        service
            .read(|conn| period_by_month(conn, month))
            .expect("取月份")
    }

    /// 主体不读时钟（总纲 WP39）：演示数据在自己的事务里直接调 `_in` 主体，写进库里的创建、修改时间，操作日志的时间，
    /// 计算时间都是调用方传进来的 `at`。时间故意取和"现在"差得很远的值——读了时钟一眼就能看出来。
    /// 主体是 crate 私有的，集成测试够不着，所以放在这里测（同 `periods.rs` 的那一条）。数据全部编造。
    #[test]
    fn bodies_take_their_time_from_the_caller_instead_of_the_clock() {
        const CREATED_AT: &str = "2015-06-01 08:09:10";
        const CHANGED_AT: &str = "2015-06-02 09:10:11";
        const CALCULATED_AT: &str = "2015-06-03 10:11:12";
        const RESTORED_AT: &str = "2015-06-04 11:12:13";
        const DEMO_BY: &str = "演示数据";
        let dir =
            std::env::temp_dir().join(format!("hr_sys_app_pay_entries_at_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (service, _report) = HrService::open(&dir, "测试用户").expect("打开数据文件");

        let month = PayMonth::parse("2027-01").expect("测试月份有效");
        let entry_date = parse_day("2015-06-01", "date").expect("测试日期有效");
        let created = Actor {
            at: CREATED_AT,
            operator: DEMO_BY,
        };
        let (period, employee) = service
            .transaction(|tx| {
                let ctx = Context::load(tx)?;
                // 算得出来要的参数：有参考值的各登一版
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
                let mut employee = Employee::new(EmployeeInput {
                    employee_no: "T0091".to_string(),
                    name: "测试丁".to_string(),
                    id_number: "000000201506010091".to_string(),
                    company_entry_date: Some(entry_date),
                    first_entry_date: Some(entry_date),
                    employment_status: codes::status::ON_DUTY.to_string(),
                    ..EmployeeInput::default()
                });
                repo::employee::insert_employee(tx, &mut employee, created.at, DEMO_BY)?;
                // 年薪制 180,000.00（说明用的数）
                let mut standard = SalaryStandard {
                    id: SalaryStandardId(0),
                    employee_id: employee.id,
                    method: hr_domain::pay_model::PayMethod::Annual,
                    effective_from: YearMonth::parse("2015-07").expect("测试年月有效"),
                    effective_to: None,
                    amount_cents: 18_000_000,
                    source: StandardSource::Manual,
                    note: String::new(),
                    voided: false,
                };
                repo::pay::insert_salary_standard(tx, &mut standard, created.at, DEMO_BY)?;
                let period = crate::pay::periods::create_period_in(
                    tx,
                    &ctx,
                    &created,
                    month,
                    parse_day("2027-02-10", "date")?,
                    None,
                )?;
                Ok((period, employee.id))
            })
            .expect("建月份");

        // 录一格手工项（随后自动重算）：格子、月份的计算时间、日志的时间都是这一次传进来的
        let changed = Actor {
            at: CHANGED_AT,
            operator: DEMO_BY,
        };
        let change = EntryChange {
            employee,
            item_code: pay_item::ATTENDANCE_DEDUCTION.to_string(),
            amount_text: Some("100.00".to_string()),
            text: None,
        };
        service
            .transaction(|tx| {
                let ctx = Context::load(tx)?;
                set_entries_in(tx, &ctx, &changed, &period, &[change], EntrySource::Pasted)
            })
            .expect("录手工项");
        // 录手工项时重算写下的公式格也在内：每一格的创建、修改时间都是这一次传进来的
        assert!(
            stamps(&service, "pay_entry")
                .iter()
                .all(
                    |(created_at, updated_at)| created_at == CHANGED_AT && updated_at == CHANGED_AT
                ),
            "{:?}",
            stamps(&service, "pay_entry")
        );
        assert_eq!(
            period_now(&service, month).calculated_at,
            Some(CHANGED_AT.to_string())
        );
        assert_eq!(
            audits(&service, codes::entity::PAY_ENTRY),
            [(CHANGED_AT.to_string(), DEMO_BY.to_string())]
        );

        // 显式的"计算"
        let calculated = Actor {
            at: CALCULATED_AT,
            operator: DEMO_BY,
        };
        service
            .transaction(|tx| {
                let ctx = Context::load(tx)?;
                calculate_in(tx, &ctx, &calculated, &period)
            })
            .expect("计算");
        assert_eq!(
            period_now(&service, month).calculated_at,
            Some(CALCULATED_AT.to_string())
        );
        assert_eq!(
            audits(&service, codes::entity::PAY_PERIOD)[0],
            (CALCULATED_AT.to_string(), DEMO_BY.to_string())
        );

        // 按扣缴端的数改 R（税额核对的用例在 WP16，这里直接写库做出同样的格），再恢复成系统数
        service
            .transaction(|tx| {
                let member = repo::pay::pay_member_of(tx, period.id, employee)?.expect("在名单里");
                let item = repo::pay::pay_items(tx)?
                    .into_iter()
                    .find(|item| item.code == pay_item::INCOME_TAX)
                    .expect("有税这一项");
                let mut entry = repo::pay::pay_entries_of(tx, member.id)?
                    .into_iter()
                    .find(|entry| entry.item_id == item.id)
                    .expect("有税这一格");
                entry.origin = EntryOrigin::Override;
                Ok(repo::pay::update_pay_entry(
                    tx, &entry, CHANGED_AT, DEMO_BY,
                )?)
            })
            .expect("改成扣缴端的数");
        let restored = Actor {
            at: RESTORED_AT,
            operator: DEMO_BY,
        };
        service
            .transaction(|tx| {
                let ctx = Context::load(tx)?;
                clear_override_in(
                    tx,
                    &ctx,
                    &restored,
                    &period,
                    employee,
                    pay_item::INCOME_TAX,
                    "",
                )
            })
            .expect("恢复系统数");
        assert_eq!(
            period_now(&service, month).calculated_at,
            Some(RESTORED_AT.to_string())
        );
        assert_eq!(
            audits(&service, codes::entity::PAY_ENTRY)[0],
            (RESTORED_AT.to_string(), DEMO_BY.to_string())
        );

        drop(service);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
