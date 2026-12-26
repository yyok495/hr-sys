//! 工资表的社保接入（S4）：六项代扣接进算薪之后的欠款与垫付、手工覆盖（二期第 2 步开发方案
//! 1.4.3、1.4.4）。参保、基数、参数的主数据用例在 `pay/social.rs`（S3），这里只做两件事：
//!
//! - **手工覆盖**（[`override_social_in`]）：把某个社保槽的数改成手工数、留原因、可恢复——
//!   校验、写格、重算、日志的顺序照"按扣缴端的数改 R"（`pay/tax_check.rs`）。
//! - **欠款的自动记账**（[`reconcile_back_deducts_in`]、[`settle_auto_arrears_in`]，由
//!   [`super::recalculate_in`] 在重算的两遍之间和之后调用）：
//!   - **补扣**在第一遍计算之后生成：余额够、本月计发、第一遍实发为正的人，按
//!     `−min(余额, 实发)` 记一笔不计税的"补扣欠扣"（`pay_adjustment`，`auto = 1`）；
//!   - **欠款**在第二遍计算之后记账：计发而实发为负、扣掉社保个人部分之前不为负的人（差额
//!     就是社保压出来的），以及当月不计发但仍参保的人（应扣合计全额），写 `social_arrears`
//!     （`source = auto`）。
//!
//!   两类都是**逐人对账重写**：该有而没有就新增、该有而已有就更新金额和原因、不再需要的作废
//!   （固定原因），不写任何 DELETE（红线 2）；连算两次条数、金额、作废条数都不变。
//!
//! "扣掉社保个人部分之前的实发"的判定在领域层（`payroll_run::net_before_social`），
//! 这里只调用它；余额的算法在 `pay/social.rs`（S3 的占位，合并时整份替换）。
//!
//! 自动记账不逐人记日志：人数由 [`super::recalculate_in`] 写进 `calculate` 的既有日志摘要。

use std::collections::{HashMap, HashSet};

use hr_domain::clock;
use hr_domain::model::EmployeeId;
use hr_domain::model::codes;
use hr_domain::pay_model::{
    AdjustmentKind, ArrearsSource, EntryOrigin, NoTaxCategory, PayAdjustment, PayAdjustmentId,
    PayEntry, PayEntryId, PayFormula, PayItem, PayMonth, PayPeriod, PayPeriodId, PaySource,
    SocialArrears, SocialArrearsId, TaxMethod,
};
use hr_domain::payroll_run::{EmployeePayInput, PayLineResult};
use hr_storage::repo;
use rusqlite::{Connection, Transaction};

use crate::HrService;
use crate::error::AppError;
use crate::pay::entries::clear_override_in;
use crate::pay::periods::Actor;
use crate::pay::social::arrears_balance_in;
use crate::pay::{
    audit_in, ensure_editable, explain_write_error, label_of, period_by_month, recalculate_in,
};
use crate::service::Context;

// ---------- 给界面的提醒文字与自动记录的固定原因（都不带金额） ----------

/// 实发为负且已自动记欠款的行，提醒用这句话（`WarningKind::ArrearsCharged`）。
pub(crate) const ARREARS_CHARGED_HINT: &str = "实发为负是社保个人部分工资不够扣造成的：差额已自动记为他名下的社保欠款\
     （单位垫付中），之后月份的工资会自动补扣。这一行不用填处理说明，可以直接封账。";

/// 本月自动补扣了欠款的人，提醒用这句话（`WarningKind::ArrearsRecovered`）。
pub(crate) const ARREARS_RECOVERED_HINT: &str = "本月已按他名下的社保欠款余额自动补扣一笔（不计税）：金额见\
     「一次性发放与补差」清单，实发里已经扣掉。";

/// 自动记的欠款行的原因（计发的人）尾巴；月份前缀由调用方拼。
const CHARGED_REASON_TAIL: &str = " 社保个人部分工资不够扣";
/// 自动记的欠款行的原因（当月不计发但参保的人：社保照缴，个人部分全额由单位垫付）的尾巴。
const CHARGED_WITHOUT_PAY_TAIL: &str = " 当月没有工资可扣，社保个人部分由单位垫付";
/// 自动补扣记录的原因；起始月由调用方拼（最早一笔未还欠款所属月份）。
const BACK_DEDUCT_REASON_HEAD: &str = "补扣社保欠款";
/// 重算对账时作废自动欠款行的固定原因。
pub(crate) const ARREARS_VOID_REASON: &str = "重算后不再产生";
/// 重算对账时作废自动补扣的固定原因。
pub(crate) const BACK_DEDUCT_VOID_REASON: &str = "重算后不需要补扣";

/// 自动欠款行的完整原因。`month` 是工资月份的 `YYYY-MM`。
fn charged_reason(month: &str, without_pay: bool) -> String {
    if without_pay {
        format!("{month}{CHARGED_WITHOUT_PAY_TAIL}")
    } else {
        format!("{month}{CHARGED_REASON_TAIL}")
    }
}

/// 自动补扣记录的完整原因；`from` 是这个人最早一笔未还欠款所属月份的 `YYYY-MM`，
/// 查不到时只说"补扣社保欠款"。
fn back_deduct_reason(from: &str) -> String {
    if from.is_empty() {
        BACK_DEDUCT_REASON_HEAD.to_string()
    } else {
        format!("{BACK_DEDUCT_REASON_HEAD}（自 {from} 起）")
    }
}

/// 这一笔是不是程序自动生成的"补扣欠款"（重算整批重写的对象；使用者手工登记的同名目
/// "补扣欠扣"不算——那是使用者自己的动作，重算不碰）。
pub(crate) fn is_auto_back_deduct(record: &PayAdjustment) -> bool {
    record.auto
        && record.kind == AdjustmentKind::BackDeduct
        && record.category == Some(NoTaxCategory::Arrears)
}

/// 本月有未作废的自动欠款行的人（负实发的行要不要拦封账、提醒是哪一种，都按它判）。
pub(crate) fn auto_charged_employees(
    conn: &Connection,
    period_id: PayPeriodId,
) -> Result<HashSet<EmployeeId>, AppError> {
    Ok(
        repo::social::social_arrears_list(conn, Some(period_id), None, false)?
            .into_iter()
            .filter(|row| row.source == ArrearsSource::Auto)
            .map(|row| row.employee_id)
            .collect(),
    )
}

/// 本月有未作废的自动补扣记录的人（页面提醒 `WarningKind::ArrearsRecovered` 用）。
pub(crate) fn auto_recovered_employees(
    conn: &Connection,
    period_id: PayPeriodId,
) -> Result<HashSet<EmployeeId>, AppError> {
    Ok(
        repo::pay::pay_adjustments(conn, Some(period_id), None, false)?
            .into_iter()
            .filter(is_auto_back_deduct)
            .map(|record| record.employee_id)
            .collect(),
    )
}

// ---------- 补扣：第一遍计算之后生成（对账重写，幂等） ----------

/// 按"欠款余额 > 0 且本月计发、第一遍实发为正"逐人生成或重写本月的自动补扣记录
/// （二期第 2 步开发方案 1.4.4）。在调用方的事务里；第一遍的输入不含本月的 auto 补扣，
/// 所以第一遍的实发就是"补扣前实发"。返回本月补扣了欠款的人（页面提醒用它）。
///
/// 每人至多一笔：已有未作废的自动补扣就更新金额和原因（`updated_at` / `updated_by` 跟着走），
/// 多余的作废（防御，正常一人一笔）；不再需要的（余额用完、实发不够扣、本月不计发）把未作废的
/// 作废（原因 [`BACK_DEDUCT_VOID_REASON`]）。**已作废的不动**（不撤销使用者的作废）；
/// 需要补扣而只剩作废行时新增一行——作废过的行留着是为了查账，不是"这笔不再有效"。
///
/// 已不在输入里的人（移出名单、装配时被跳过、这个月根本没算工资的人）名下未作废的自动补扣
/// **也作废**：这个月没有给他算工资，那笔扣并没有真的扣，留在那里会让他的欠款余额被少算
/// （余额把没扣的补扣当成了已收回）。自动**欠款**行不这么办——不在输入里的人判不了该不该记，
/// 留着原样是保守的做法（[`settle_auto_arrears_in`]）。
pub(crate) fn reconcile_back_deducts_in(
    tx: &Transaction<'_>,
    period: &PayPeriod,
    employees: &[EmployeePayInput],
    first_lines: &[PayLineResult],
    at: &str,
    operator: &str,
) -> Result<HashSet<EmployeeId>, AppError> {
    // 本月已有的自动补扣，按人分组（只看没作废的）
    let mut existing: HashMap<EmployeeId, Vec<PayAdjustment>> = HashMap::new();
    for record in repo::pay::pay_adjustments(tx, Some(period.id), None, false)? {
        if is_auto_back_deduct(&record) {
            existing.entry(record.employee_id).or_default().push(record);
        }
    }
    // 各工资月份的月份值，给"自 YYYY-MM 起"用；一次读出，不做"每人查一遍"
    let months: HashMap<PayPeriodId, PayMonth> = repo::pay::pay_periods(tx)?
        .into_iter()
        .map(|period| (period.id, period.month))
        .collect();

    let mut recovered = HashSet::new();
    for (index, employee) in employees.iter().enumerate() {
        let balance = arrears_balance_in(tx, employee.employee_id, Some(period.id))?;
        // 补扣额：−min(余额, 补扣前实发)；实发不是正数（不够扣）或没有余额时本月不补扣
        let wanted = match first_lines.get(index).and_then(|line| line.net_cents) {
            Some(net) if net > 0 && balance > 0 => Some(-net.min(balance)),
            _ => None,
        };
        let mine = existing.remove(&employee.employee_id).unwrap_or_default();
        match wanted {
            Some(amount) => {
                let arrears_rows =
                    repo::social::social_arrears_list(tx, None, Some(employee.employee_id), false)?;
                let reason = back_deduct_reason(&earliest_arrears_month(&arrears_rows, &months));
                match mine.first() {
                    Some(stored) => {
                        let mut updated = stored.clone();
                        updated.amount_cents = amount;
                        updated.reason = reason;
                        repo::pay::update_pay_adjustment(tx, &updated, at, operator)
                            .map_err(|error| explain_write_error(tx, error, period.id))?;
                        for extra in mine.iter().skip(1) {
                            void_auto_back_deduct(tx, extra, at, operator)?;
                        }
                    }
                    None => {
                        let mut record = PayAdjustment {
                            id: PayAdjustmentId(0),
                            period_id: period.id,
                            employee_id: employee.employee_id,
                            kind: AdjustmentKind::BackDeduct,
                            amount_cents: amount,
                            tax_method: TaxMethod::None,
                            category: Some(NoTaxCategory::Arrears),
                            in_gross: false,
                            in_union_base: false,
                            reason,
                            // 欠款是多个月累积的，不对应单一原月份（保存校验允许为空）
                            origin_period_id: None,
                            auto: true,
                            voided: false,
                        };
                        repo::pay::insert_pay_adjustment(tx, &mut record, at, operator)
                            .map_err(|error| explain_write_error(tx, error, period.id))?;
                    }
                }
                recovered.insert(employee.employee_id);
            }
            None => {
                // 本月不需要补扣：未作废的自动补扣作废（不物理删除）
                for stored in &mine {
                    void_auto_back_deduct(tx, stored, at, operator)?;
                }
            }
        }
    }
    // 已不在输入里的人（移出名单、装配时被跳过、没算工资的人）名下还挂着的未作废自动补扣
    // 全部作废：这个月没有给他算工资，那笔扣并没有真的扣，留着会把他的余额少算。
    // （欠款行不这么办：不在输入里的人判不了该不该记，留着原样是保守的做法。）
    for leftover in existing.into_values().flatten() {
        void_auto_back_deduct(tx, &leftover, at, operator)?;
    }
    Ok(recovered)
}

/// 这个人最早一笔**产生**的欠款所属的工资月份（`YYYY-MM`；"自 YYYY-MM 起"用）。
/// 只看**正数**的行（`amount_cents > 0`）：台账里"手工收回"的行（`source = manual`）金额是负数，
/// 收回不是产生，不算"自哪月起"。`rows` 是这个人没作废的全部欠款行（调用方查好）。
/// 余额 > 0 才会走到这里，所以至少有一行正数；真一行都没有（并发的作废之类）返回空串。
fn earliest_arrears_month(
    rows: &[SocialArrears],
    months: &HashMap<PayPeriodId, PayMonth>,
) -> String {
    let earliest = rows
        .iter()
        .filter(|row| row.amount_cents > 0)
        .filter_map(|row| months.get(&row.period_id).copied())
        .min();
    earliest.map_or_else(String::new, |month| month.display())
}

/// 作废一笔自动补扣（`pay_adjustment` 没有"作废原因"一列，原因写进 `reason` 字段——
/// 查账时能看到这一笔是重算后不再需要的）。走 UPDATE，不写任何 DELETE（红线 2）。
fn void_auto_back_deduct(
    tx: &Transaction<'_>,
    record: &PayAdjustment,
    at: &str,
    operator: &str,
) -> Result<(), AppError> {
    let mut voided = record.clone();
    voided.voided = true;
    voided.reason = BACK_DEDUCT_VOID_REASON.to_string();
    repo::pay::update_pay_adjustment(tx, &voided, at, operator)?;
    Ok(())
}

// ---------- 欠款：第二遍计算之后记账（对账重写，幂等） ----------

/// 按第二遍的结果逐人判定要不要记欠款，并重写本月的自动欠款行（二期第 2 步开发方案 1.4.4）。
/// 在调用方的事务里。返回本月记了欠款的人（提醒和 `calculate` 日志的人数用它）。
///
/// 要记的两种人（金额都是正数，记的是"产生的欠款"）：
/// - 计发、实发 < 0、而扣掉社保个人部分之前实发 ≥ 0：金额 = −实发（社保压出来的差额）；
/// - 在名单但不计发、当月仍参保：金额 = 本月应扣合计（领域层的
///   `payroll_run::social_person_total`，与第 4.5 步同一套公式）。
///   他缺基数、比例没设置这类算不出来时**不记也不报**——不计发的人算薪本来就不走他，
///   不能为他不炸整月。
///
/// 其余的人本月不该有自动欠款行：有的作废（原因 [`ARREARS_VOID_REASON`]）。已作废的行不动；
/// 参数没设置齐（`params` 为 `None`，没启用自动计算的库）时两类都判不出来，一律不记。
pub(crate) fn settle_auto_arrears_in(
    tx: &Transaction<'_>,
    period: &PayPeriod,
    input: &hr_domain::payroll_run::PeriodInput,
    output: &hr_domain::payroll_run::PeriodOutput,
    params: Option<&hr_domain::social::SocialParams>,
    at: &str,
    operator: &str,
) -> Result<HashSet<EmployeeId>, AppError> {
    // 本月已有的自动欠款行，按人分组（只看没作废的）
    let mut existing: HashMap<EmployeeId, Vec<SocialArrears>> = HashMap::new();
    for row in repo::social::social_arrears_list(tx, Some(period.id), None, false)? {
        if row.source == ArrearsSource::Auto {
            existing.entry(row.employee_id).or_default().push(row);
        }
    }

    let mut charged = HashSet::new();
    for (index, employee) in input.employees.iter().enumerate() {
        let wanted = match (params, output.lines.get(index)) {
            (Some(params), Some(line)) => wanted_arrears(employee, line, &input.items, params)?,
            _ => None,
        };
        let mine = existing.remove(&employee.employee_id).unwrap_or_default();
        match wanted {
            Some(amount) => {
                let reason = charged_reason(&period.month.display(), !employee.included);
                match mine.first() {
                    Some(stored) => {
                        let mut updated = stored.clone();
                        updated.amount_cents = amount;
                        updated.reason = reason;
                        repo::social::update_social_arrears(tx, &updated, at, operator)
                            .map_err(|error| explain_write_error(tx, error, period.id))?;
                        for extra in mine.iter().skip(1) {
                            repo::social::void_social_arrears(
                                tx,
                                extra.id,
                                ARREARS_VOID_REASON,
                                at,
                                operator,
                            )
                            .map_err(|error| explain_write_error(tx, error, period.id))?;
                        }
                    }
                    None => {
                        let mut row = SocialArrears {
                            id: SocialArrearsId(0),
                            employee_id: employee.employee_id,
                            period_id: period.id,
                            amount_cents: amount,
                            source: ArrearsSource::Auto,
                            reason,
                            voided: false,
                            void_reason: String::new(),
                        };
                        repo::social::insert_social_arrears(tx, &mut row, at, operator)
                            .map_err(|error| explain_write_error(tx, error, period.id))?;
                    }
                }
                charged.insert(employee.employee_id);
            }
            None => {
                for stored in &mine {
                    repo::social::void_social_arrears(
                        tx,
                        stored.id,
                        ARREARS_VOID_REASON,
                        at,
                        operator,
                    )
                    .map_err(|error| explain_write_error(tx, error, period.id))?;
                }
            }
        }
    }
    Ok(charged)
}

/// 一个人这个月该记的欠款金额（正数）；不该记是 `None`。见 [`settle_auto_arrears_in`]。
fn wanted_arrears(
    employee: &EmployeePayInput,
    line: &PayLineResult,
    items: &[PayItem],
    params: &hr_domain::social::SocialParams,
) -> Result<Option<i64>, AppError> {
    if employee.included {
        // 计发：实发为负而扣掉社保个人部分之前不为负，差额是社保压出来的
        let Some(net) = line.net_cents else {
            return Ok(None);
        };
        let Some(before) =
            hr_domain::payroll_run::net_before_social(line, items).map_err(AppError::Domain)?
        else {
            return Ok(None);
        };
        return Ok((net < 0 && before >= 0).then_some(-net));
    }
    // 不计发但当月仍参保（有"本单位缴"的险种）：应扣合计全额记欠款；
    // 算不出来（缺基数、比例没设置）不记不报
    if employee.social.iter().any(|entry| entry.status == "own") {
        let total = hr_domain::payroll_run::social_person_total(employee, items, params)
            .map_err(AppError::Domain)?;
        return Ok((total > 0).then_some(total));
    }
    Ok(None)
}

// ---------- 手工覆盖（1.4.3） ----------

/// 手工覆盖的主体（二期第 2 步开发方案 1.4.3）。`cents` 是 `Some` 时把那一格写成
/// `origin = Override`（生效数是覆盖值，系统数由随后的重算刷进 `system_cents`）；
/// `None` 时恢复系统数（复用 [`clear_override_in`]）。返回改了几格（1）。
///
/// 封账的拦截在外壳里（事务里第一件事）。校验的顺序：
/// 1. 原因必填；
/// 2. 项目存在、启用、公式槽是五个社保槽之一、而且**当时的来源**是"公式"——没启用自动计算的
///    库里这五个项目还是手工项，直接在工资表里录，不走覆盖；
/// 3. 这个人在名单里、还在名单上、本月计发；
/// 4. 覆盖值不能是负数（这五项都是扣款项，和工资表录数的同一条规矩）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn override_social_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
    employee: EmployeeId,
    item_code: &str,
    cents: Option<i64>,
    reason: &str,
) -> Result<usize, AppError> {
    let Actor { at, operator } = *actor;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message("请填写原因，原因会记进操作日志"));
    }

    // 2. 项目：五个社保槽、当时的来源是公式
    let item = repo::pay::pay_items(tx)?
        .into_iter()
        .find(|item| item.code == item_code);
    let Some(item) = item else {
        return Err(AppError::message(format!(
            "没有「{item_code}」这个工资项目，或者它已经停用"
        )));
    };
    let is_social_slot = item
        .formula
        .is_some_and(|formula| PayFormula::SOCIAL_SLOTS.contains(&formula));
    if !is_social_slot && item.source == PaySource::Formula {
        // 有公式但不是社保槽（个税、应发工资这些），不走覆盖
        return Err(AppError::message(format!(
            "「{}」不是按基数和比例算的社保项目，不能在这里改为手工数",
            item.name
        )));
    }
    if !is_social_slot {
        // 没启用自动计算的库里这五个项目还是手工项：直接在工资表里录，不走覆盖
        return Err(AppError::message(format!(
            "「{}」还没有启用自动计算，仍然是手工项：请直接在工资表里录入",
            item.name
        )));
    }

    // 3. 名单
    let who = repo::employee::employee(tx, employee)?;
    let label = who.as_ref().map_or_else(
        || format!("员工编号 {}（档案不存在）", employee.0),
        |who| label_of(&who.input.employee_no, &who.input.name),
    );
    let employee_no = who.map_or_else(String::new, |who| who.input.employee_no);
    let member = repo::pay::pay_member_of(tx, period.id, employee)?.filter(|member| member.active);
    let Some(member) = member else {
        return Err(AppError::message(format!(
            "{label}不在 {} 的名单里，不能改社保计算项",
            period.month.display()
        )));
    };
    if !member.included {
        return Err(AppError::message(format!(
            "{label}本月不计发，社保个人部分走欠款台账，没有可改的计算项"
        )));
    }

    match cents {
        Some(cents) => {
            // 4. 扣款项不为负
            if cents < 0 {
                return Err(AppError::message(
                    "社保个人部分是扣款项，改的手工数请填 0 或正数",
                ));
            }
            // 写格：生效数换成覆盖值、来源标成"改过的"；系统数由随后的重算刷（没有这格就新建）
            let stored = repo::pay::pay_entries_of(tx, member.id)?
                .into_iter()
                .find(|entry| entry.item_id == item.id);
            match stored {
                Some(mut entry) => {
                    entry.amount_cents = Some(cents);
                    entry.origin = EntryOrigin::Override;
                    repo::pay::update_pay_entry(tx, &entry, at, operator)
                        .map_err(|error| explain_write_error(tx, error, period.id))?;
                }
                None => {
                    let mut entry = PayEntry {
                        id: PayEntryId(0),
                        member_id: member.id,
                        item_id: item.id,
                        amount_cents: Some(cents),
                        system_cents: None,
                        text_value: String::new(),
                        origin: EntryOrigin::Override,
                    };
                    repo::pay::insert_pay_entry(tx, &mut entry, at, operator)
                        .map_err(|error| explain_write_error(tx, error, period.id))?;
                }
            }
            // 重算：Q、个税、实发按覆盖值走；改过的格保留、系统数刷新
            recalculate_in(tx, at, ctx, period, operator)?;
            audit_in(
                tx,
                at,
                operator,
                codes::audit::MODIFY,
                codes::entity::PAY_ENTRY,
                &format!("{}:{employee_no}", period.month.display()),
                format!(
                    "{} 把 {label}的「{}」改为手工数；原因：{reason}",
                    period.month.display(),
                    item.name
                ),
            )?;
            Ok(1)
        }
        None => {
            // 恢复系统数：机制是通用的（按编码找格），原因带进日志
            clear_override_in(tx, ctx, actor, period, employee, &item.code, reason)?;
            Ok(1)
        }
    }
}

// ---------- 用例的外壳 ----------

impl HrService {
    /// 把某个社保计算项（K / M / O / 大病 / P）的数改为手工数，`cents` 是 `None` 时恢复系统算的数。
    /// 改完自动重算整月。只能对编辑中的月份、公式来源的社保项目、本月计发的人；原因必填，
    /// 记进操作日志（不写金额）。返回改了几格（1）。
    pub fn override_social(
        &self,
        month: PayMonth,
        employee: EmployeeId,
        item_code: &str,
        cents: Option<i64>,
        reason: &str,
    ) -> Result<usize, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let period = period_by_month(tx, month)?;
            ensure_editable(tx, period.id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            override_social_in(
                tx, &ctx, &actor, &period, employee, item_code, cents, reason,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "自 YYYY-MM 起"只看**正数**的欠款行：比正数行更早的"手工收回"（负数行）不算产生，
    /// 不能把起始月说成收回的那个月。数据在内存里编造，不碰数据库。
    #[test]
    fn earliest_arrears_month_only_counts_positive_rows() {
        let months: HashMap<PayPeriodId, PayMonth> = [
            (
                PayPeriodId(1),
                PayMonth::parse("2026-10").expect("测试月份"),
            ),
            (
                PayPeriodId(2),
                PayMonth::parse("2026-12").expect("测试月份"),
            ),
            (
                PayPeriodId(3),
                PayMonth::parse("2027-01").expect("测试月份"),
            ),
        ]
        .into_iter()
        .collect();
        let row = |period_id: i64, amount: i64| SocialArrears {
            id: SocialArrearsId(0),
            employee_id: EmployeeId(1),
            period_id: PayPeriodId(period_id),
            amount_cents: amount,
            source: if amount < 0 {
                ArrearsSource::Manual
            } else {
                ArrearsSource::Auto
            },
            reason: String::new(),
            voided: false,
            void_reason: String::new(),
        };
        // 最早的一行是 2026-10 的手工收回（负数）：起始月取最早的正数行 2026-12
        let rows = vec![row(1, -5_000), row(2, 57_151), row(3, -1_000)];
        assert_eq!(earliest_arrears_month(&rows, &months), "2026-12");
        // 全是负数（余额 > 0 时不会发生）：不猜，返回空串
        assert_eq!(earliest_arrears_month(&[row(1, -5_000)], &months), "");
    }
}
