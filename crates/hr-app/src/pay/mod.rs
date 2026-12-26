//! 二期工资模块的骨架：各用例共用的小件，和子模块的登记（存储与服务分册第三章）。
//!
//! 用例按业务分在子模块里，都是 `impl HrService`。每个写用例拆成两层：开事务、取环境的外壳，和在调用方的事务里
//! 做事的 `_in` 主体——演示数据在自己的事务里直接调主体，走的才是和服务层一模一样的写入路径。这里放各用例共用的东西：
//!
//! - 取月份、封账的第一道拦截（[`period_by_month`]、[`ensure_editable`]）：已封账月份的结果不能修改（红线 4）。
//!   库里另有触发器作第二道；被它拦下时用 [`explain_write_error`] 换成同一句提示；
//! - 记操作日志（[`audit_in`]）、日志里指人（[`label_of`]）；
//! - 一个人在职情况的时间线（[`Timeline`]）：装配输入时算这个月的在职起止日，取名单时算某一天的状态；
//! - 自动重算（[`recalculate_in`]）：装配 → 两遍计算（中间生成自动补扣，之后记自动欠款）→ 写公式格 →
//!   记计算时间，所有会改动金额的用例都调它。
//!
//! 输入装配在 [`input`]，界面用的展示结构在 [`view`]。

pub mod adjustments;
pub mod closing;
pub mod entries;
pub mod export;
pub mod input;
pub mod periods;
pub mod report;
pub mod rules;
pub mod sheet_import;
pub mod slips;
pub mod social;
pub mod social_payroll;
pub mod standards;
pub mod standards_import;
pub mod tax_check;
pub mod tax_data;
pub mod tax_import;
pub mod view;

use std::collections::HashMap;

use hr_domain::DomainError;
use hr_domain::civil::Date;
use hr_domain::employment;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, ChangeRef, Employee, EmploymentChange, ItemStatus};
use hr_domain::pay_model::{
    EntryOrigin, PayEntry, PayEntryId, PayItem, PayItemId, PayMemberId, PayMonth, PayPeriod,
    PayPeriodId, PaySource, PeriodStatus,
};
use hr_domain::pay_rule;
use hr_domain::payroll_run;
use hr_storage::StorageError;
use hr_storage::repo;
use rusqlite::{Connection, Transaction};

use crate::error::AppError;
use crate::pay::view::{PayProblemView, PayWarningView, RuleVersion, RuleVersions, WarningKind};
use crate::service::Context;

/// 同一个月里离开又复职（两段在职）时的提醒。第 1 步不支持两段在职，工资按第一段在职的日子折算。
pub const SPLIT_EMPLOYMENT_HINT: &str = "同一个月里离开又复职，有两段在职；这个月的工资按第一段在职的日子折算（第 1 步不支持\
     两段在职）。请核对这个月的数，不对照实际办法用手工项处理";

/// 整数"分"相加；溢出时报的话和领域层一样（金额在这里超范围同样算不出来）。
pub(crate) fn add_cents(left: i64, right: i64) -> Result<i64, AppError> {
    left.checked_add(right)
        .ok_or_else(|| AppError::message("金额超出系统能计算的范围"))
}

// ---------- 取月份、封账的拦截 ----------

/// 按月份取工资月份；库里没有就报"还没有建立"。
pub fn period_by_month(conn: &Connection, month: PayMonth) -> Result<PayPeriod, AppError> {
    repo::pay::pay_period_by_month(conn, month)?
        .ok_or_else(|| AppError::message(format!("还没有建立 {} 的工资表", month.display())))
}

/// 封账的第一道拦截（二期开发方案 2.7）：月份不是"编辑中"就报错，是的话把月份记录交给调用方。
///
/// 所有会写名单、工资表、补差记录、扣缴端税额的用例，在事务里第一件事就调它（例外只有作废月份、封账本身、
/// 更正发放日期三个）。已封账的提示文字固定为"YYYY-MM 已于某日封账，更正请在之后的月份做补发或补扣"
/// （二期开发方案 2.3），界面上原样显示。没有任何"解除封账"的办法：库里还有触发器作第二道。
pub fn ensure_editable(conn: &Connection, period_id: PayPeriodId) -> Result<PayPeriod, AppError> {
    let Some(period) = repo::pay::pay_period(conn, period_id)? else {
        return Err(AppError::message(
            "这个工资月份在数据文件里找不到了，请关掉工资表页面重新打开",
        ));
    };
    match period.status {
        PeriodStatus::Open => Ok(period),
        PeriodStatus::Closed | PeriodStatus::Voided => Err(locked_message(&period)),
    }
}

/// 已封账、已作废的月份被改时给使用者的那句话。两道拦截共用：第一道（[`ensure_editable`]）直接说，
/// 第二道被触发器拦下之后由 [`explain_write_error`] 按月份记录现读出同一句。
fn locked_message(period: &PayPeriod) -> AppError {
    match period.status {
        PeriodStatus::Closed => {
            // "某日"是封账时间的日期部分；封了账却没有封账时间是数据坏了，照实说"某日"
            let day = period.closed_at.split_whitespace().next().unwrap_or("某日");
            AppError::message(format!(
                "{} 已于{day}封账，更正请在之后的月份做补发或补扣",
                period.month.display()
            ))
        }
        PeriodStatus::Open | PeriodStatus::Voided => AppError::message(format!(
            "{} 的工资表已作废，不能再修改",
            period.month.display()
        )),
    }
}

/// 仓储的错误往上传之前过一遍：是封账触发器拒绝的，换成和第一道相同的提示（月份和封账日期从库里现读）；
/// 其余原样包成存储层的错误。"已经有一条一样的"（唯一约束）由各用例自己按情况转成看得懂的话，
/// 这个函数不替它猜。
pub fn explain_write_error(
    conn: &Connection,
    err: StorageError,
    period_id: PayPeriodId,
) -> AppError {
    if repo::pay::is_locked_period(&err)
        && let Ok(Some(period)) = repo::pay::pay_period(conn, period_id)
    {
        return locked_message(&period);
    }
    AppError::Storage(err)
}

// ---------- 日志 ----------

/// 在调用方的事务里记一条操作日志。它和 `HrService::audit` 做同一件事，只是拿 `&str` 当操作人和时间、
/// 改动字段固定为空：`_in` 主体只拿得到操作人的名字，演示数据在自己的事务里直接调主体时也用得上。
/// 时间取调用方传进来的 `at`、不读时钟（总纲 WP39：演示数据写进去的时间要跟着传进来的时间走）；
/// 界面上的操作由外层用例传 `clock::now_text()`。
/// 摘要里不写金额（二期开发方案 1.5 第 6 条）。
pub fn audit_in(
    conn: &Connection,
    at: &str,
    operator: &str,
    action: &str,
    entity_type: &str,
    entity_id: &str,
    summary: impl Into<String>,
) -> Result<(), AppError> {
    repo::system::add_audit(
        conn,
        &AuditEntry {
            id: 0,
            acted_at: at.to_string(),
            actor: operator.to_string(),
            action: action.to_string(),
            entity_type: entity_type.to_string(),
            entity_id: entity_id.to_string(),
            summary: summary.into(),
            changed_fields: String::new(),
        },
    )?;
    Ok(())
}

/// 日志和提示里指一个人的写法：`某（工号）`。
pub fn label_of(employee_no: &str, name: &str) -> String {
    format!("{name}（{employee_no}）")
}

// ---------- 一个人在职情况的时间线 ----------

/// 一个人在职情况的时间线：一次读出变动履历和各段离职，回答"某一天在不在职""某一天是什么在岗状态"。
///
/// 一期只存**现在**的状态，历史靠变动履历（生效日期、变动前后的状态）和离职记录重放出来。
/// "哪一天算在职"仍是一期的 `employment::employed_on`（离开当天不算在职）；这里不含业务公式。
pub struct Timeline {
    /// 最初进入本公司的日期；没有时用进入本公司时间（同一期人数快照的做法）。
    first_entry: Option<Date>,
    /// 各段离职（离职、退休）的日期。
    leaves: Vec<Date>,
    /// 历次复职的生效日期。
    rehires: Vec<Date>,
    /// 没撤销的变动履历，按生效日期、编号排列。
    changes: Vec<EmploymentChange>,
    /// 档案上现在的在岗状态编码；履历里的状态认不出来时按它算。
    current_status: String,
}

impl Timeline {
    /// 读出某人的履历和各段离职。
    pub fn load(conn: &Connection, employee: &Employee) -> Result<Self, AppError> {
        let changes = repo::records::changes(conn, employee.id)?;
        let leaves = repo::records::live_departures(conn, employee.id)?
            .into_iter()
            .map(|departure| departure.leave_date)
            .collect();
        // 复职日期和一期的 `repo::records::rehire_dates` 是同一批行（没撤销的"复职"履历），从已经读出的履历里挑，
        // 不再查一遍
        let rehires = changes
            .iter()
            .filter(|change| change.change_type == codes::change_type::REHIRE && !change.voided)
            .map(|change| change.effective_date)
            .collect();
        let live = changes
            .into_iter()
            .filter(|change| !change.voided)
            .collect();
        Ok(Self {
            first_entry: employee
                .input
                .first_entry_date
                .or(employee.input.company_entry_date),
            leaves,
            rehires,
            changes: live,
            current_status: employee.input.employment_status.clone(),
        })
    }

    /// 这个人某一天在不在职（一期的 `employment::employed_on`：进来之前不算，离开当天不算）。
    pub fn in_service(&self, day: Date) -> bool {
        employment::employed_on(day, self.first_entry, &self.leaves, &self.rehires)
    }

    /// 这个人某一天的「在岗状态」编码：把没撤销的变动履历按生效日期重放。
    ///
    /// 不带状态的变动（职务调整、部门调整，以及升级前登记的履历）不改变在岗状态，要跳过它们：
    /// 1. 先往前找——生效日期在那一天之前（含）的变动里，最后一条能得出「变动后状态」的，取它的变动后状态；
    /// 2. 都得不出，再往后找——生效日期在那一天之后的变动里，第一条能得出「变动前状态」的，取它的变动前状态
    ///    （中间的变动都不带状态，状态一直没变）；往后找先碰到"入职"，说明那一天还没正式入职；碰到一条改了状态
    ///    却没记变动前状态的，这一天的情况从履历里得不出来，按第 3 条；
    /// 3. 两样都没有，才用档案上现在的状态。
    ///
    /// 只看往前的最后一条是不够的：它若不带状态，先前的做法是退回档案上现在的状态，可档案上现在的状态是后来
    /// 才生效的（比如已经预先登记了下月离职），过去的月份就会算错——当月离职的人不进当月的名单。
    ///
    /// `code_of` 把状态名称（或编码）查成「在岗状态」字典里的编码，查不到返回 `None`；升级前登记的履历不带编号快照，
    /// 只有名称，靠它查回编码。服务层里传 `|name| ctx.names.code_of(codes::dict::EMPLOYMENT_STATUS, name)`。
    pub fn status(&self, day: Date, code_of: &dyn Fn(&str) -> Option<String>) -> String {
        // 1. 往前：最后一条带「变动后状态」的变动
        let after = self
            .changes
            .iter()
            .rev()
            .filter(|change| change.effective_date <= day)
            .find_map(|change| {
                known_status(
                    change.after_ref.as_ref(),
                    change.after.employment_status.as_deref(),
                    code_of,
                )
            });
        if let Some(code) = after {
            return code;
        }
        // 2. 往后：第一条带「变动前状态」的变动；先碰到"入职"就是还没正式入职
        for change in self
            .changes
            .iter()
            .filter(|change| change.effective_date > day)
        {
            if change.change_type == codes::change_type::ONBOARD {
                return codes::status::NOT_JOINED.to_string();
            }
            if let Some(code) = known_status(
                change.before_ref.as_ref(),
                change.before.employment_status.as_deref(),
                code_of,
            ) {
                return code;
            }
            // 往后碰到的变动改了状态、却没记变动前是什么：中间的状态已经变了，再往前的变动前状态不是这一天的情况
            if known_status(
                change.after_ref.as_ref(),
                change.after.employment_status.as_deref(),
                code_of,
            )
            .is_some()
            {
                break;
            }
        }
        // 3. 履历里得不出状态：按档案上现在的状态
        self.current_status.clone()
    }
}

/// 一条变动前（后）的状态编码：先看编号快照，没有快照按名称反查；两样都没有说明这条变动不带状态。
fn known_status(
    snapshot: Option<&ChangeRef>,
    name: Option<&str>,
    code_of: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    if let Some(code) = snapshot
        .map(|snapshot| snapshot.employment_status.as_str())
        .filter(|code| !code.is_empty())
    {
        return Some(code.to_string());
    }
    name.and_then(code_of)
}

// ---------- 自动重算 ----------

/// 一次重算的结果摘要。
pub struct CalcSummary {
    /// 进了输入的人数（含不计发的）。
    pub employees: usize,
    /// 其中计发的。
    pub included: usize,
    /// 算不出来的人：整月计算报的，加上装配时跳过的。每条前面带"某（工号）："。
    pub problems: Vec<PayProblemView>,
    /// 提醒：实发为负的行、已自动记欠款的行（[`WarningKind::ArrearsCharged`]）、自动补扣了
    /// 欠款的人（[`WarningKind::ArrearsRecovered`]）、同一月两段在职的人。
    pub warnings: Vec<PayWarningView>,
    /// 整月算不出来的原因（例如某个必需参数一版都不剩）。这时没有写公式格、没有记计算时间；
    /// 自动重算的用例不把它报给使用者（手工项照常保存，页面随后显示"结果不是最新的"），
    /// 显式的"计算"照常报错、什么都不写。
    pub failed: Option<DomainError>,
    /// 本月自动记了社保欠款的人数（实发不够扣的、当月不计发但参保的；二期第 2 步 1.4.4）。
    /// 没启用自动计算的库永远是 0。
    pub arrears_charged: usize,
    /// 本月自动补扣了欠款的人数。没启用自动计算的库永远是 0。
    pub arrears_recovered: usize,
}

/// 装配 → 计算 → 写公式格 → 记计算时间。在调用方的事务里（存储与服务分册 3.5）。
///
/// 1. [`input::assemble`] 装配这个月的输入（含参保与基数）；
/// 2. **第一遍计算**：把本月已有的自动补扣记录（`pay_adjustment` 里 `auto = 1` 的"补扣欠扣"）从输入里
///    拿掉再算——补扣的金额以这一遍的实发为上限（二期第 2 步开发方案 1.4.4）。返回 `Err` 是全月性的错
///    （缺参数），不写公式格、不记计算时间、不写自动记录，原因放在 `failed` 里带回去；逐人的错在
///    `problems` 里，不影响别人；
/// 3. 按第一遍的结果**对账重写本月的自动补扣**（[`social_payroll::reconcile_back_deducts_in`]）；
/// 4. **第二遍装配、计算**：带上刚写好的补扣，得到最终结果；
/// 5. 被按扣缴端的数改过的格：把每个人的 `overrides` 清掉再算一遍，只取那一遍里的数当"系统数"
///    写进 `system_cents`；
/// 6. 写公式格：来源是公式或薪酬标准的启用项目，计发的人取算出来的数，不计发的人或这一项没有数的写空
///    （不留上一次的旧数）。库里是 `override` 的格金额和来源保留，只换它的系统数；手工项、文字项不动；
/// 7. 写月份的计算时间、操作人和这次用到的参数版本（`rule_versions_json`）；
/// 8. 按第二遍的结果**对账重写本月的自动欠款行**（[`social_payroll::settle_auto_arrears_in`]）；
/// 9. 带回问题（每条前面加"某（工号）："）和提醒（实发为负、已记欠款、已补扣、同一月两段在职）。
///
/// 公式格的写入经过 UPDATE 触发器，所以已封账的月份连重算也写不进去（调用方不会对已封账的月份调它；
/// 自动欠款行的写入同样有触发器拦着）。两次计算和对账都在调用方的同一个事务里。
///
/// 时间取调用方传进来的 `at`、不读时钟（总纲 WP39：演示数据写进去的时间要跟着传进来的时间走）；
/// 界面上的操作由外层用例传 `clock::now_text()`。
pub(crate) fn recalculate_in(
    tx: &Transaction<'_>,
    at: &str,
    ctx: &Context,
    period: &PayPeriod,
    operator: &str,
) -> Result<CalcSummary, AppError> {
    let assembled = input::assemble(tx, ctx, period)?;

    // 第 2 步：第一遍计算——本月已有的自动补扣不进输入（补扣前实发从这一遍来）
    let auto_back_deduct_ids: std::collections::HashSet<i64> =
        repo::pay::pay_adjustments(tx, Some(period.id), None, false)?
            .into_iter()
            .filter(social_payroll::is_auto_back_deduct)
            .map(|record| record.id.0)
            .collect();
    let mut first_input = assembled.input.clone();
    for employee in &mut first_input.employees {
        employee
            .adjustments
            .retain(|adjustment| !auto_back_deduct_ids.contains(&adjustment.id));
    }
    let first_output = match payroll_run::calculate(&first_input) {
        Ok(output) => output,
        Err(error) => {
            // 全月算不出来：什么都不写（自动记录也不写），原因带回去
            let input = &assembled.input;
            return Ok(CalcSummary {
                employees: input.employees.len(),
                included: input
                    .employees
                    .iter()
                    .filter(|employee| employee.included)
                    .count(),
                problems: assembled.skipped.clone(),
                warnings: Vec::new(),
                failed: Some(error),
                arrears_charged: 0,
                arrears_recovered: 0,
            });
        }
    };

    // 第 3 步：对账重写本月的自动补扣（第一遍的实发为上限）
    let recovered = social_payroll::reconcile_back_deducts_in(
        tx,
        period,
        &first_input.employees,
        &first_output.lines,
        at,
        operator,
    )?;

    // 第 4 步：第二遍装配、计算——带上刚写好的补扣
    let assembled = input::assemble(tx, ctx, period)?;
    let input = &assembled.input;
    let mut summary = CalcSummary {
        employees: input.employees.len(),
        included: input
            .employees
            .iter()
            .filter(|employee| employee.included)
            .count(),
        problems: assembled.skipped.clone(),
        warnings: Vec::new(),
        failed: None,
        arrears_charged: 0,
        arrears_recovered: recovered.len(),
    };
    let output = match payroll_run::calculate(input) {
        Ok(output) => output,
        Err(error) => {
            summary.failed = Some(error);
            return Ok(summary);
        }
    };

    // 第 5 步：没有人被改过计算项时不算系统数那一遍
    let has_overrides = input
        .employees
        .iter()
        .any(|employee| !employee.overrides.is_empty());
    let system_lines = has_overrides
        .then(|| {
            let mut plain = input.clone();
            for employee in &mut plain.employees {
                employee.overrides.clear();
            }
            payroll_run::calculate(&plain)
                .ok()
                .map(|plain_output| plain_output.lines)
        })
        .flatten();

    // 第 6 步：写公式格
    let calculated_items: Vec<&PayItem> = input
        .items
        .iter()
        .filter(|item| {
            item.status == ItemStatus::Active
                && matches!(item.source, PaySource::Formula | PaySource::Standard)
        })
        .collect();
    let stored: HashMap<(PayMemberId, PayItemId), PayEntry> =
        repo::pay::pay_entries(tx, period.id)?
            .into_iter()
            .map(|entry| ((entry.member_id, entry.item_id), entry))
            .collect();
    let mut cells = Vec::new();
    let mut overridden = Vec::new();
    for (index, line) in output.lines.iter().enumerate() {
        let Some(member_id) = assembled.member_ids.get(index) else {
            continue;
        };
        // 没有系统数那一遍时系统数就是这一遍的数
        let system_line = system_lines
            .as_ref()
            .map_or(Some(line), |lines| lines.get(index));
        for item in &calculated_items {
            match stored.get(&(*member_id, item.id)) {
                // 被改过的格：金额和来源保留，只把系统数换成这一遍的
                Some(entry) if entry.origin == EntryOrigin::Override => {
                    let mut updated = entry.clone();
                    updated.system_cents = system_line
                        .and_then(|line| line.amounts.get(&item.code))
                        .copied();
                    overridden.push(updated);
                }
                _ => {
                    let cents = line.amounts.get(&item.code).copied();
                    cells.push(PayEntry {
                        id: PayEntryId(0),
                        member_id: *member_id,
                        item_id: item.id,
                        amount_cents: cents,
                        system_cents: cents,
                        text_value: String::new(),
                        origin: EntryOrigin::Calculated,
                    });
                }
            }
        }
    }
    repo::pay::upsert_pay_entries(tx, &cells, at, operator)?;
    for entry in &overridden {
        repo::pay::update_pay_entry(tx, entry, at, operator)?;
    }

    // 第 7 步：记计算时间和这次用到的参数版本
    let versions: RuleVersions =
        pay_rule::resolved_versions(&input.rules, input.month, input.tax_period)?
            .into_iter()
            .map(|(key, (month, value_text))| {
                (
                    key,
                    RuleVersion {
                        effective_from: month.display(),
                        value_text,
                    },
                )
            })
            .collect();
    let mut updated = period.clone();
    updated.calculated_at = Some(at.to_string());
    updated.calculated_by = operator.to_string();
    updated.rule_versions_json = serde_json::to_string(&versions).map_err(|error| {
        AppError::message(format!("参数版本写成文本失败（程序的问题）：{error}"))
    })?;
    repo::pay::update_pay_period(tx, &updated, at, operator)?;

    // 第 8 步：按第二遍的结果对账重写本月的自动欠款行。社保参数在这里取一遍
    // （calculate 刚用同一份 rules resolve 成功过，这里失败按没有参数处理：两类欠款都不记）
    let social_params = pay_rule::resolve(&input.rules, input.month, input.tax_period)
        .ok()
        .and_then(|rules| rules.social);
    let charged = social_payroll::settle_auto_arrears_in(
        tx,
        period,
        input,
        &output,
        social_params.as_ref(),
        at,
        operator,
    )?;
    summary.arrears_charged = charged.len();

    // 第 9 步：问题和提醒。负实发的行按"有没有自动记欠款"分成两种（已记欠款的不拦封账）
    let negative_notes: HashMap<_, String> = repo::pay::pay_members(tx, period.id)?
        .into_iter()
        .map(|member| (member.employee_id, member.negative_note))
        .collect();
    for (index, employee) in input.employees.iter().enumerate() {
        let line = &output.lines[index];
        if let Some(net_cents) = line.net_cents
            && net_cents < 0
        {
            let charged_this_month = charged.contains(&employee.employee_id);
            summary.warnings.push(PayWarningView {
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
                negative_note: negative_notes
                    .get(&employee.employee_id)
                    .cloned()
                    .unwrap_or_default(),
            });
        }
    }
    for employee in input
        .employees
        .iter()
        .filter(|employee| recovered.contains(&employee.employee_id))
    {
        summary.warnings.push(PayWarningView {
            employee: employee.employee_id,
            employee_no: employee.employee_no.clone(),
            name: employee.name.clone(),
            kind: WarningKind::ArrearsRecovered,
            message: social_payroll::ARREARS_RECOVERED_HINT.to_string(),
            net_cents: None,
            negative_note: String::new(),
        });
    }
    for employee in input
        .employees
        .iter()
        .filter(|employee| assembled.split_employment.contains(&employee.employee_id))
    {
        summary.warnings.push(PayWarningView {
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
    for problem in output.problems {
        let Some(employee) = input
            .employees
            .iter()
            .find(|employee| employee.employee_id == problem.employee_id)
        else {
            continue;
        };
        summary.problems.push(PayProblemView {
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
    Ok(summary)
}

// ---------- 单元测试：自动重算 ----------
//
// `recalculate_in` 是 `pub(crate)`、要拿 `Context`，集成测试够不着，所以放在这里测。数据全部编造；
// 每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属目录），测完清理。

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HrService;
    use hr_domain::dates::{YearMonth, add_days};
    use hr_domain::model::{Employee, EmployeeId, EmployeeInput};
    use hr_domain::pay_model::codes::pay_item;
    use hr_domain::pay_model::{
        JoinSource, PayMember, PayMethod, PayRule, PayRuleId, SalaryStandard, SalaryStandardId,
        StandardSource, TaxPeriod,
    };
    use hr_storage::{OpenOptions, Storage};
    use std::path::{Path, PathBuf};

    /// 测试里所有写入用同一个固定的时间。
    const AT: &str = "2027-03-01 09:00:00";
    const BY: &str = "测试用户";
    /// 甲：年薪制 180,000.00，固定工资 6,000.00、预发绩效 2,700.00、应发 8,700.00。
    const JIA_GROSS: i64 = 870_000;
    /// 甲每月的税：(8,700 − 2,000 − 5,000) × 3% = 51.00。
    const JIA_TAX: i64 = 5_100;

    /// 测试专用的临时数据目录，测完整个删掉。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("hr_sys_app_recalc_{}_{tag}", std::process::id()));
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

    /// 一个带预置工资项目的数据文件：参数按参考值（`with_rules` 为假时一条都不登，用来试缺参数）、
    /// 甲（年薪制、2027-01 的名单里计发、代扣养老 2,000.00 手工填）、乙（同在名单里但不计发）。
    // 字段按这个顺序声明：数据文件（连同打开的连接）先释放，临时目录才删得掉（Windows 上文件被占用着删不了）。
    struct Scenario {
        storage: Storage,
        period: PayPeriod,
        jia_member: PayMemberId,
        yi_member: PayMemberId,
        _dir: TempDir,
    }

    impl Scenario {
        fn new(tag: &str, with_rules: bool) -> Self {
            let dir = TempDir::new(tag);
            let (service, _) = HrService::open(dir.path(), BY).expect("打开数据文件");
            drop(service);
            let (storage, _) =
                Storage::open(&OpenOptions::new(dir.path(), AT)).expect("直接打开数据文件");
            let mut scenario = Self {
                storage,
                period: PayPeriod {
                    id: PayPeriodId(0),
                    month: PayMonth::parse("2027-01").expect("测试月份有效"),
                    planned_pay_date: add_days(
                        TaxPeriod::parse("2027-01")
                            .expect("测试税款所属期有效")
                            .first_day()
                            .expect("月初"),
                        9,
                    )
                    .expect("发放日期"),
                    actual_pay_date: None,
                    tax_period: TaxPeriod::parse("2027-01").expect("测试税款所属期有效"),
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
                },
                jia_member: PayMemberId(0),
                yi_member: PayMemberId(0),
                _dir: dir,
            };
            let conn = scenario.storage.connection();
            if with_rules {
                for spec in pay_rule::RULES {
                    if let Some(value) = pay_rule::default_value(spec.key)
                        && !value.is_empty()
                    {
                        let mut rule = PayRule {
                            id: PayRuleId(0),
                            rule_key: spec.key.to_string(),
                            effective_from: YearMonth::parse("2026-01").expect("测试月份有效"),
                            value_text: value.to_string(),
                            note: String::new(),
                            voided: false,
                        };
                        repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写参数");
                    }
                }
            }
            let jia = scenario.employee("T0001", "测试甲");
            let yi = scenario.employee("T0002", "测试乙");
            for employee in [jia, yi] {
                let mut standard = SalaryStandard {
                    id: SalaryStandardId(0),
                    employee_id: employee,
                    method: PayMethod::Annual,
                    effective_from: YearMonth::parse("2026-01").expect("测试月份有效"),
                    effective_to: None,
                    amount_cents: 18_000_000,
                    source: StandardSource::Manual,
                    note: String::new(),
                    voided: false,
                };
                repo::pay::insert_salary_standard(conn, &mut standard, AT, BY).expect("写薪酬标准");
            }
            repo::pay::insert_pay_period(conn, &mut scenario.period, AT, BY).expect("写工资月份");
            scenario.jia_member = scenario.member(jia, true);
            scenario.yi_member = scenario.member(yi, false);
            scenario.manual(scenario.jia_member, pay_item::SOCIAL_PENSION, 200_000);
            scenario
        }

        /// 登记一个人（2015 年入职、在岗），身份证号用不存在的地址码，全部编造。
        fn employee(&self, employee_no: &str, name: &str) -> EmployeeId {
            let sequence: u32 = employee_no[1..].parse().expect("工号是 T 加数字");
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: format!("00000020150701{sequence:04}"),
                company_entry_date: Some(
                    hr_domain::dates::parse_day("2015-07-01", "date").expect("测试日期有效"),
                ),
                first_entry_date: Some(
                    hr_domain::dates::parse_day("2015-07-01", "date").expect("测试日期有效"),
                ),
                employment_status: codes::status::ON_DUTY.to_string(),
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(self.storage.connection(), &mut employee, AT, BY)
                .expect("写员工");
            employee.id
        }

        /// 加一名名单成员；不计发的写原因"借调"。
        fn member(&self, employee: EmployeeId, included: bool) -> PayMemberId {
            let mut member = PayMember {
                id: PayMemberId(0),
                period_id: self.period.id,
                employee_id: employee,
                pay_method: PayMethod::Annual,
                included,
                off_reason: if included {
                    String::new()
                } else {
                    "secondment".to_string()
                },
                off_note: String::new(),
                joined_by: JoinSource::Rule,
                active: true,
                department_id: None,
                agent_tax_cents: None,
                agent_tax_at: String::new(),
                agent_tax_by: String::new(),
                agent_tax_source: String::new(),
                negative_note: String::new(),
            };
            repo::pay::insert_pay_member(self.storage.connection(), &mut member, AT, BY)
                .expect("写名单");
            member.id
        }

        /// 给名单成员写一格（金额单位"分"）。
        fn entry(&self, member: PayMemberId, code: &str, cents: Option<i64>, origin: EntryOrigin) {
            let item_id = repo::pay::pay_items(self.storage.connection())
                .expect("读工资项目")
                .into_iter()
                .find(|item| item.code == code)
                .unwrap_or_else(|| panic!("没有工资项目 {code}"))
                .id;
            let mut entry = PayEntry {
                id: PayEntryId(0),
                member_id: member,
                item_id,
                amount_cents: cents,
                system_cents: None,
                text_value: String::new(),
                origin,
            };
            repo::pay::insert_pay_entry(self.storage.connection(), &mut entry, AT, BY)
                .expect("写格子");
        }

        /// 手工项（金额单位"分"）。
        fn manual(&self, member: PayMemberId, code: &str, cents: i64) {
            self.entry(member, code, Some(cents), EntryOrigin::Manual);
        }

        /// 调一次自动重算并提交。
        fn recalculate(&mut self) -> CalcSummary {
            let tx = self.storage.transaction().expect("事务");
            let ctx = Context::load(&tx).expect("取环境");
            let summary = recalculate_in(&tx, AT, &ctx, &self.period, BY).expect("重算");
            tx.commit().expect("提交");
            summary
        }

        /// 某人格子里某一项目的数：（金额，系统数，来源）；没有这一格返回 None。
        fn cell(
            &self,
            member: PayMemberId,
            code: &str,
        ) -> Option<(Option<i64>, Option<i64>, EntryOrigin)> {
            let item_id = self.item_id(code);
            repo::pay::pay_entries_of(self.storage.connection(), member)
                .expect("读格子")
                .into_iter()
                .find(|entry| entry.item_id == item_id)
                .map(|entry| (entry.amount_cents, entry.system_cents, entry.origin))
        }

        fn item_id(&self, code: &str) -> PayItemId {
            repo::pay::pay_items(self.storage.connection())
                .expect("读工资项目")
                .into_iter()
                .find(|item| item.code == code)
                .unwrap_or_else(|| panic!("没有工资项目 {code}"))
                .id
        }

        /// 月份记录的现值。
        fn period_now(&self) -> PayPeriod {
            period_by_month(self.storage.connection(), self.period.month).expect("取月份")
        }
    }

    /// 自动重算：公式格按算出来的数写进去、手工格不动、不计发的人公式格写空、月份记下计算时间和参数版本；
    /// 没有问题也没有提醒。
    #[test]
    fn recalculate_writes_formula_cells_and_marks_the_period_calculated() {
        let mut scenario = Scenario::new("ok", true);
        let summary = scenario.recalculate();
        assert_eq!(summary.employees, 2);
        assert_eq!(summary.included, 1);
        assert!(summary.problems.is_empty(), "{:?}", summary.problems);
        assert!(summary.warnings.is_empty(), "{:?}", summary.warnings);
        assert!(summary.failed.is_none());

        // 甲：固定工资 6,000.00、应发 8,700.00、税 51.00 都是公式算的；手工填的养老 2,000.00 原样不动
        let fixed = scenario
            .cell(scenario.jia_member, pay_item::FIXED_WAGE)
            .expect("有固定工资格");
        assert_eq!(
            fixed,
            (Some(600_000), Some(600_000), EntryOrigin::Calculated)
        );
        let gross = scenario
            .cell(scenario.jia_member, pay_item::GROSS_PAY)
            .expect("有应发格");
        assert_eq!(gross.0, Some(JIA_GROSS));
        let tax = scenario
            .cell(scenario.jia_member, pay_item::INCOME_TAX)
            .expect("有税格");
        assert_eq!(tax.0, Some(JIA_TAX));
        let pension = scenario
            .cell(scenario.jia_member, pay_item::SOCIAL_PENSION)
            .expect("有养老格");
        assert_eq!(pension, (Some(200_000), None, EntryOrigin::Manual));
        // 乙不计发：公式格写空（金额和系统数都是 None），不留上一次的旧数
        let yi_fixed = scenario
            .cell(scenario.yi_member, pay_item::FIXED_WAGE)
            .expect("有固定工资格");
        assert_eq!(yi_fixed, (None, None, EntryOrigin::Calculated));

        let period = scenario.period_now();
        assert!(period.calculated_at.is_some(), "记下计算时间");
        assert_eq!(period.calculated_by, BY);
        assert!(
            period.rule_versions_json.contains(r#""pay.fixed_ratio""#),
            "{}",
            period.rule_versions_json
        );
        assert!(
            period.rule_versions_json.contains(r#""0.40""#),
            "{}",
            period.rule_versions_json
        );
        assert_eq!(period.status, PeriodStatus::Open, "重算不改状态");
    }

    /// 甲的税被改成扣缴端的数 45.00：重算后那一格还是改过的数和来源，只把系统数换成 51.00；
    /// 别的公式格照常写。
    #[test]
    fn recalculate_keeps_an_overridden_tax_and_refreshes_its_system_value() {
        let mut scenario = Scenario::new("override", true);
        scenario.entry(
            scenario.jia_member,
            pay_item::INCOME_TAX,
            Some(4_500),
            EntryOrigin::Override,
        );
        let summary = scenario.recalculate();
        assert!(summary.failed.is_none());
        assert!(summary.problems.is_empty(), "{:?}", summary.problems);
        let tax = scenario
            .cell(scenario.jia_member, pay_item::INCOME_TAX)
            .expect("有税格");
        assert_eq!(tax, (Some(4_500), Some(JIA_TAX), EntryOrigin::Override));
        let fixed = scenario
            .cell(scenario.jia_member, pay_item::FIXED_WAGE)
            .expect("有固定工资格");
        assert_eq!(fixed.0, Some(600_000));
    }

    /// 缺参数是全月性的错：`failed` 带着领域层的原因回来，公式格一个都不写、计算时间不记。
    #[test]
    fn a_missing_rule_fails_the_whole_month_without_writing_anything() {
        let mut scenario = Scenario::new("missing", false);
        let summary = scenario.recalculate();
        let failed = summary.failed.expect("缺参数时算不出来");
        assert!(
            failed.message.contains("还没有设置"),
            "文字来自领域层：{}",
            failed.message
        );
        assert!(
            scenario
                .cell(scenario.jia_member, pay_item::FIXED_WAGE)
                .is_none(),
            "缺参数时不写公式格"
        );
        let period = scenario.period_now();
        assert!(period.calculated_at.is_none(), "缺参数时不记计算时间");
        assert!(period.rule_versions_json.is_empty());
    }
}
