//! 封账、发放日期更正、快照复算的用例（WP17）：封账前逐条检查该做完的事做完没有，确认框要的本月 / 上个月的人数、
//! 合计和变化都由这里算；封账时一人一行写快照；封账之后只能更正实际发放日期；任何时候都能拿快照复算核对
//! （二期开发方案 2.6、2.7、3.6；存储与服务分册 4.8）。
//!
//! | 用例 | 做完的样子 |
//! |---|---|
//! | [`HrService::close_check`] | 只读。拦住封账的原因每条一句能直接显示的话（`field` 都是 `close`），加上确认框要的汇总 |
//! | [`HrService::close_period`] | 再查一遍 → 最后写一遍公式格 → 写快照（一人一行，含不计发的人）→ 状态改成已封账 → 记日志，一个事务 |
//! | [`HrService::correct_pay_date`] | 只对已封账的月份：写实际发放日期、按新日期重算税款所属期、往每行快照的附录追加一条；不改任何金额 |
//! | [`HrService::replay_period`] | 只读：每行快照解回来、交给同一个 `calculate` 再算一遍，和存的逐项比，报告一致与否 |
//!
//! 几条规矩（各用例都照它做）：
//!
//! - **封账前的检查和封账本身用同一段代码**（[`close_check_in`]）：`close_check` 传空的封账说明，`close_period` 传使用者填的
//!   说明——"没有扣缴端税额"那一条在说明非空时不算拦住的原因（存储与服务分册 0.2 第 10 条）；
//! - **已封账月份的结果不能修改**（红线 4）：没有任何"解除封账"的用例；封账之后 `planned_pay_date` 不再改，改的是
//!   `actual_pay_date`；
//! - **快照自包含**：`document_json` 是算这个人这个月工资用到的全部输入，复算不查库里的薪酬标准、扣除记录和参数——
//!   封账以后这些怎么改都不影响复算；
//! - **变化的比例全用 `Decimal`**，不碰浮点（红线 6）：比例 = |变化| ÷ |上个月的合计|，换成百分数、四舍五入到一位小数
//!   （"五也进位"，和金额取整同一个策略）；"变化大"拿这个取整之后的数和阈值比，界面显示多少就按多少判；
//! - 每个写用例都记操作日志，摘要里不写金额（二期开发方案 1.5 第 6 条）：封账记 `close_period` / `pay_period` / 月份，
//!   更正发放日期记 `modify` / `pay_period` / 月份，复算记 `replay` / `pay_snapshot` / 月份。
//!
//! 写用例拆成两层（存储与服务分册 3.1）：`HrService` 上的外壳只开事务、取环境、读一次时钟；`_in` 主体在调用方的事务里
//! 做事，时间和操作人由调用方用 `Actor`（`pay/periods.rs`）传进来、自己不读时钟（总纲 WP39），演示数据在自己的事务里
//! 直接调它，走的才是和服务层一模一样的写入路径。

use std::collections::{BTreeMap, HashMap, HashSet};

use hr_domain::civil::Date;
use hr_domain::clock;
use hr_domain::model::codes;
use hr_domain::model::{Employee, EmployeeId, ItemStatus};
use hr_domain::money;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    EntryOrigin, PayEntry, PayFormula, PayItem, PayItemId, PayItemKind, PayMember, PayMemberId,
    PayMonth, PayPeriod, PayPeriodId, PaySnapshot, PaySource, PeriodStatus, SnapshotId, TaxPeriod,
};
use hr_domain::pay_rule;
use hr_domain::payroll_run::{self, PayLineResult, PeriodInput};
use hr_domain::snapshot::{self, SnapshotDoc};
use hr_domain::{DomainError, Issues};
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rusqlite::{Connection, Transaction};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};

use crate::HrService;
use crate::error::AppError;
use crate::pay::entries;
use crate::pay::input;
use crate::pay::periods::Actor;
use crate::pay::social_payroll;
use crate::pay::tax_check::{later_month_in_tax_period, tax_check_in};
use crate::pay::view::{
    CloseCheck, CloseReport, MonthTotals, PayDateCorrection, PayWarningView, ReplayMismatch,
    ReplayReport, TaxCheckRow, TotalChangeRow, WarningKind,
};
use crate::pay::{
    add_cents, audit_in, explain_write_error, label_of, period_by_month, recalculate_in,
};
use crate::service::Context;

// ---------- 常量 ----------

/// 拦住封账的每一条原因的 `field`（二期开发方案 2.3）：封账确认框把原因整句显示，不针对哪个输入框。
pub const FIELD_CLOSE: &str = "close";

/// 快照附录里"更正了实际发放日期"这一条的 `kind`（[`AppendixEntry::kind`]）。
pub const APPENDIX_PAY_DATE_CORRECTED: &str = "pay_date_corrected";
/// 快照附录里"更正发放日期"那一条的 `detail`：原日期（`YYYY-MM-DD`）。
pub const APPENDIX_FROM: &str = "from";
/// 快照附录里"更正发放日期"那一条的 `detail`：新日期（`YYYY-MM-DD`）。
pub const APPENDIX_TO: &str = "to";
/// 快照附录里"更正发放日期"那一条的 `detail`：原税款所属期（`YYYY-MM`）。
pub const APPENDIX_TAX_PERIOD_FROM: &str = "tax_period_from";
/// 快照附录里"更正发放日期"那一条的 `detail`：新税款所属期（`YYYY-MM`）。
pub const APPENDIX_TAX_PERIOD_TO: &str = "tax_period_to";

/// 拦住的原因 ①：没算过。
const NOT_CALCULATED: &str = "还没有计算过，请先点「计算」";
/// 拦住的原因 ②：算完之后又改了输入。
const STALE_RESULT: &str = "计算之后又改了薪酬标准、扣除记录或参数，结果不是最新的，请重新计算";
/// 整数"分"相加减溢出时的说明（和 [`add_cents`] 是同一句）。
const OUT_OF_RANGE: &str = "金额超出系统能计算的范围";

// ---------- 快照附录 ----------

/// 快照附录（`pay_snapshot.appendix_json`）里的一条：封账以后往这一行快照上追加的记录。
///
/// 以后追加别的记录只多一个 `kind`，`detail` 里放什么按 `kind` 定（存储与服务分册 4.8）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppendixEntry {
    /// 记录的种类，例如 [`APPENDIX_PAY_DATE_CORRECTED`]。
    pub kind: String,
    /// 追加的时间，`YYYY-MM-DD HH:MM:SS`。
    pub at: String,
    /// 操作人。
    pub by: String,
    /// 这一条的内容：键是固定的几个（见本模块的 `APPENDIX_*`），值是文字。
    pub detail: BTreeMap<String, String>,
}

// ---------- 封账前的检查 ----------

/// 第 ③ 条干跑的结局：整月算不出来（带着领域层那一句），或者算出来了（带着阈值）。① 没算过时不干跑
/// （第 3～5、7 条都要有计算结果才有意义），所以没有这一种。
enum Probe {
    Failed(DomainError),
    Ran(Decimal),
}

/// 封账说明去掉两头空白：记在月份上、写进日志、判断"填没填"都用这一份。
fn trimmed(note: &str) -> &str {
    note.trim()
}

impl HrService {
    /// 封账前的检查和确认框要的数据（只读；存储与服务分册 4.8 `close_check`）。按固定的顺序查九条，每一条成立就是
    /// 一条能直接显示的原因（[`CloseCheck::blockers`]，`field` 都是 [`FIELD_CLOSE`]）：没算过、算完又改了输入、有人算不出来
    /// （含整月算不出来）、税额核对有未处理的差异、本期的最后一笔里没有扣缴端税额、实发为负又没填说明、同一税款所属期里
    /// 工资月份在前的月份还没封账、本纳税年度里税款所属期在前的月份还在编辑中。另外给出本月和上个月的人数、各项合计、
    /// 每一项的变化和"变化大"的标记。
    ///
    /// 这里当没有封账说明看："没有扣缴端税额"那一条照样列出来（[`HrService::close_period`] 的说明非空时不算拦住）。
    /// 月份不是编辑中时报错：已封账、已作废的月份不能再封。
    pub fn close_check(&self, month: PayMonth) -> Result<CloseCheck, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            let period = period_by_month(conn, month)?;
            close_check_in(conn, &ctx, &period, "")
        })
    }
}

/// [`HrService::close_check`] 的主体，也是 [`close_period_in`] 第 1 步"再查一遍"用的同一段代码（存储与服务分册 4.8）。
/// 只读；在调用方的连接或事务上做。`note` 是封账说明，非空时第 ⑤ 条不算拦住的原因。
pub(crate) fn close_check_in(
    conn: &Connection,
    ctx: &Context,
    period: &PayPeriod,
    note: &str,
) -> Result<CloseCheck, AppError> {
    // 1. 状态不是编辑中：已封账、已作废的月份不能再封
    ensure_open_for_closing(period)?;

    // 税额核对整月算一次：第 ④ 条（差额不为 0 的行）和第 ⑤ 条（没录扣缴端税额的人数）都从它来
    let tax_check = tax_check_in(conn, ctx, period)?;
    let items = repo::pay::pay_items(conn)?;
    let members = active_members(conn, period.id)?;
    let entries = repo::pay::pay_entries(conn, period.id)?;
    // 本月已自动记欠款的人（二期第 2 步 1.4.4）：他们的负实发行不拦封账，提醒是"已记欠款"那一种
    let charged = social_payroll::auto_charged_employees(conn, period.id)?;

    // 2、3. 没算过 → 拦住，后面的干跑不做；算过 → 装配一遍、计算一遍
    let mut blockers: Vec<DomainError> = Vec::new();
    let mut needs_recalc = false;
    let mut tax_diffs: Vec<TaxCheckRow> = Vec::new();
    // 三种结局各给一次：没算过、整月算不出来看库里存的实发格；干跑出来了取干跑的提醒
    let negative_rows: Vec<PayWarningView>;
    let mut threshold: Option<Decimal> = None;
    if period.calculated_at.is_none() {
        blockers.push(close_error(NOT_CALCULATED));
        needs_recalc = true;
        negative_rows = negative_rows_from_cells(conn, &items, &members, &entries, &charged)?;
    } else {
        // 页面那一份干跑（装配、计算、和库里存的公式格逐项比，不含被改过的格）：结果是不是最新的、算不出来的人、
        // 实发为负的提醒都从它来，封账确认框和工资表页面看到的是同一份
        let view = entries::payroll_view_in(conn, ctx, period.month)?;
        // 阈值取自同一个月 resolve 的结果：和 calculate 里那一次是同样的三个参数，封账确认框和计算看到的是同一份规则
        let assembled = input::assemble(conn, ctx, period)?;
        let probe = match pay_rule::resolve(
            &assembled.input.rules,
            assembled.input.month,
            assembled.input.tax_period,
        ) {
            Err(error) => Probe::Failed(error),
            Ok(rules) => match payroll_run::calculate(&assembled.input) {
                Err(error) => Probe::Failed(error),
                Ok(_) => Probe::Ran(rules.close_change_ratio),
            },
        };
        match probe {
            // 整月算不出来（某个必需参数一版都不剩、工资项目坏了）：文字就是领域层那一句，field 换成 close。
            // 这时没有干跑的结果：第 ③ 条不查；实发为负看库里存的格
            Probe::Failed(error) => {
                blockers.push(DomainError::new(FIELD_CLOSE, error.message));
                needs_recalc = true;
                negative_rows =
                    negative_rows_from_cells(conn, &items, &members, &entries, &charged)?;
            }
            Probe::Ran(close_change_ratio) => {
                if view.needs_recalc {
                    blockers.push(close_error(STALE_RESULT));
                    needs_recalc = true;
                }
                for problem in &view.problems {
                    blockers.push(DomainError::new(FIELD_CLOSE, problem.message.clone()));
                }
                negative_rows = view
                    .warnings
                    .iter()
                    .filter(|warning| {
                        matches!(
                            warning.kind,
                            WarningKind::NegativeNet | WarningKind::ArrearsCharged
                        )
                    })
                    .cloned()
                    .collect();
                // 4. 税额核对里差额不为 0 的行，每人一条
                for row in &tax_check.rows {
                    if let Some(diff) = row.diff_cents.filter(|diff| *diff != 0) {
                        tax_diffs.push(row.clone());
                        blockers.push(tax_diff_error(row, diff));
                    }
                }
                threshold = Some(close_change_ratio);
            }
        }
    }

    // 5. 没有扣缴端税额：只查本期的最后一笔（扣缴端的数录在后一笔上）；说明非空时不算拦住
    let is_last = later_month_in_tax_period(conn, period)?.is_none();
    let without_agent_tax = if is_last {
        tax_check.without_agent_tax()
    } else {
        0
    };
    if without_agent_tax > 0 && trimmed(note).is_empty() {
        blockers.push(close_error(format!(
            "有 {without_agent_tax} 人没有录入扣缴端税额；确实拿不到的，封账时在说明里写明原因"
        )));
    }

    // 6. 实发为负又没填说明的行，每人一条（填没填说明的行都在 negative_rows 里，供确认框显示）。
    //    已自动记欠款的行（二期第 2 步 1.4.4）不再拦：差额单位垫付中、之后月份自动补扣，
    //    确认框里照列（提醒文字说明"已记欠款，单位垫付中"）
    for row in negative_rows
        .iter()
        .filter(|row| row.negative_note.trim().is_empty() && row.kind == WarningKind::NegativeNet)
    {
        // negative_rows 里的行都是实发小于 0 的，金额一定有
        if let Some(net_cents) = row.net_cents {
            blockers.push(close_error(format!(
                "{}的实发工资为负（−{} 元）：请填手工处理的说明，或记成欠扣、下个月做一笔不计税的补扣，之后再封账",
                label_of(&row.employee_no, &row.name),
                money::format_cents(magnitude(net_cents))
            )));
        }
    }

    // 7、8. 封账的先后（补充口径 D）。两条都查完再给 must_close_first 排序、去重
    let mut must_close_first: Vec<PayMonth> = Vec::new();
    for other in repo::pay::pay_periods_in_tax_period(conn, period.tax_period)? {
        if other.status == PeriodStatus::Open && other.month < period.month {
            blockers.push(close_error(format!(
                "和本月同一个税款所属期的 {} 还没有封账，同期的几笔要合并计算，请先封账它",
                other.month.display()
            )));
            must_close_first.push(other.month);
        }
    }
    let tax_year = period.tax_period.tax_year();
    // 第 8 条只查编辑中的，不查已封账的——这是有意的对称缺口。已封账月份的税款所属期晚于本期，只可能是它封账之后更正了
    // 实际发放日期（新建月份时 `create_period_in` 不许把税款所属期填在没更正过的已封账月份之前；更正过的在这里、在建月份时
    // 都不拦，两边对称）。那时期照自己这一期算本来就是对的：个税按税款所属期归期，排在它后面的那一笔不该进本期的累计；
    // 挪过去的那个月份存下的数不动，差额按二期方案 5.6 登记税款差额处理。在这里拦住，"上个月的工资推迟到下下个月才发"
    // 就没有出路——那个月份改不回真实的日期，本月份作废了又不能重建；而且它已经封了账，也进不了 must_close_first
    // （界面的"去封 ×× 月"没有可去的）。
    // 回归测试：tests/pay_closing.rs 的 a_closed_month_corrected_past_this_tax_period_does_not_block_closing；建月份那一半是
    // 同一个文件里的 a_month_created_after_the_correction_computes_and_closes_without_the_corrected_month
    for other in repo::pay::pay_periods(conn)? {
        if other.status == PeriodStatus::Open
            && other.tax_period.tax_year() == tax_year
            && other.tax_period < period.tax_period
        {
            blockers.push(close_error(format!(
                "{}还没有封账，个税按税款所属期先后累计，请先封账它",
                month_in_chinese(other.month, other.tax_period)
            )));
            must_close_first.push(other.month);
        }
    }
    must_close_first.sort_unstable();
    must_close_first.dedup();

    // 9. 给确认框的汇总：本月、上个月、每一项的变化
    let this_month = month_totals_of(conn, period)?;
    let previous = match period.month.previous() {
        Some(last_month) => match repo::pay::pay_period_by_month(conn, last_month)? {
            // 已作废的上个月不算"上个月"（没有对比）；还在编辑中的照样给，是不是拦由第 8 条管
            Some(last) if last.status != PeriodStatus::Voided => {
                Some(month_totals_of(conn, &last)?)
            }
            _ => None,
        },
        // 本月已经是年月能表示的最早一个月
        None => None,
    };
    let labels: Vec<(&str, &str)> = items
        .iter()
        .map(|item| (item.code.as_str(), item.name.as_str()))
        .collect();
    let changes = change_rows(
        &labels,
        previous.as_ref().map(|last| &last.totals),
        &this_month.totals,
        threshold,
    )?;
    // 阈值的文字和 change_ratio 用同一个格式化函数：界面的说明文字直接用它，不自己从 pay_rules() 再推一遍
    let change_threshold = match threshold {
        Some(ratio) => Some(percent_text(tenths_of_percent(
            ratio * Decimal::from(100u64),
        )?)),
        None => None,
    };

    Ok(CloseCheck {
        month: period.month,
        blockers,
        needs_recalc,
        tax_diffs,
        without_agent_tax,
        negative_rows,
        this_month,
        previous,
        changes,
        must_close_first,
        change_threshold,
    })
}

/// 金额的幅度（不带符号）："相差 ×× 元""实发为负（−×× 元）"这类话里用。
fn magnitude(cents: i64) -> i64 {
    cents.saturating_abs()
}

/// 月份不是编辑中：已封账的不能再封一次，已作废的不能封。
fn ensure_open_for_closing(period: &PayPeriod) -> Result<(), AppError> {
    match period.status {
        PeriodStatus::Open => Ok(()),
        PeriodStatus::Closed => Err(AppError::message(format!(
            "{} 已经封账，不能再封一次；发放日期填错了请用「更正实际发放日期」",
            period.month.display()
        ))),
        PeriodStatus::Voided => Err(AppError::message(format!(
            "{} 的工资表已作废，不能封账",
            period.month.display()
        ))),
    }
}

/// 一条拦住封账的原因：文字直接显示，`field` 固定是 [`FIELD_CLOSE`]。
fn close_error(message: impl Into<String>) -> DomainError {
    DomainError::new(FIELD_CLOSE, message)
}

/// 拦住的原因 ④："某（工号）的个税和扣缴端相差 ××.×× 元（系统 ××.××，扣缴端 ××.××）：……"。
/// "相差"说幅度（不带符号），方向看括号里的两个数；`diff` 是这一行的差额（不为 0）。
fn tax_diff_error(row: &TaxCheckRow, diff: i64) -> DomainError {
    let system = row
        .system_cents
        .map_or("—".to_string(), money::format_cents);
    let agent = row.agent_cents.map_or("—".to_string(), money::format_cents);
    close_error(format!(
        "{}的个税和扣缴端相差 {} 元（系统 {system}，扣缴端 {agent}）：先补录扣除等输入并重算，仍有差异的用「按扣缴端的数改 R」",
        label_of(&row.employee_no, &row.name),
        money::format_cents(magnitude(diff))
    ))
}

/// 还在名单里的名单行。
fn active_members(conn: &Connection, period_id: PayPeriodId) -> Result<Vec<PayMember>, AppError> {
    Ok(repo::pay::pay_members(conn, period_id)?
        .into_iter()
        .filter(|member| member.active)
        .collect())
}

/// 整月取一次档案（含已作废的：计发过后档案被作废的人，提示里还要认得出是谁）。
fn people(conn: &Connection) -> Result<HashMap<EmployeeId, Employee>, AppError> {
    Ok(repo::employee::employees(
        conn,
        &EmployeeQuery {
            include_voided: true,
            ..EmployeeQuery::default()
        },
    )?
    .into_iter()
    .map(|employee| (employee.id, employee))
    .collect())
}

/// 没有干跑的结果时（没算过、整月算不出来），实发为负的行看库里存的实发格：计发的人里实发小于 0 的，带着已填的说明。
/// `charged` 是本月已自动记欠款的人——他们的行是"已记欠款"那一种提醒（不拦封账）。
fn negative_rows_from_cells(
    conn: &Connection,
    items: &[PayItem],
    members: &[PayMember],
    entries: &[PayEntry],
    charged: &HashSet<EmployeeId>,
) -> Result<Vec<PayWarningView>, AppError> {
    let Some(net_item) = items
        .iter()
        .find(|item| item.status == ItemStatus::Active && item.formula == Some(PayFormula::NetPay))
    else {
        return Ok(Vec::new());
    };
    let employees = people(conn)?;
    Ok(members
        .iter()
        .filter(|member| member.included)
        .filter_map(|member| {
            let net_cents = entries
                .iter()
                .find(|entry| entry.member_id == member.id && entry.item_id == net_item.id)?
                .amount_cents?;
            (net_cents < 0).then(|| {
                let (employee_no, name) = match employees.get(&member.employee_id) {
                    Some(employee) => (
                        employee.input.employee_no.clone(),
                        employee.input.name.clone(),
                    ),
                    None => (
                        String::new(),
                        format!("（员工编号 {} 的档案不存在）", member.employee_id.0),
                    ),
                };
                let charged_this_month = charged.contains(&member.employee_id);
                PayWarningView {
                    employee: member.employee_id,
                    employee_no,
                    name,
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
                    negative_note: member.negative_note.clone(),
                }
            })
        })
        .collect())
}

/// `× 年 × 月（税款所属期 ××××-××）`：拦住的原因 ⑧ 里指一个月份的写法。
fn month_in_chinese(month: PayMonth, tax_period: TaxPeriod) -> String {
    format!(
        "{} 年 {} 月（税款所属期 {}）",
        month.0.year,
        month.0.month,
        tax_period.display()
    )
}

// ---------- 给确认框的汇总 ----------

/// 一个月的人数和各项合计：名单人数是还在名单里的行数（含不计发的），计发人数另算，合计只加计发的人存的格
/// （只是求和，不是公式）。已封账、编辑中的月份都按库里存的格算，两个月的数才是同一种口径。
fn month_totals_of(conn: &Connection, period: &PayPeriod) -> Result<MonthTotals, AppError> {
    let items = repo::pay::pay_items(conn)?;
    let by_id: HashMap<PayItemId, &PayItem> = items.iter().map(|item| (item.id, item)).collect();
    let members = active_members(conn, period.id)?;
    let included: Vec<PayMemberId> = members
        .iter()
        .filter(|member| member.included)
        .map(|member| member.id)
        .collect();
    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    for entry in repo::pay::pay_entries(conn, period.id)? {
        if !included.contains(&entry.member_id) {
            continue;
        }
        // 格对不上任何工资项目（项目被删了才会这样）：加不进去，也不猜它是什么
        let (Some(item), Some(cents)) = (by_id.get(&entry.item_id), entry.amount_cents) else {
            continue;
        };
        let total = totals.entry(item.code.clone()).or_default();
        *total = add_cents(*total, cents)?;
    }
    Ok(MonthTotals {
        month: period.month,
        status: period.status,
        member_count: members.len(),
        included_count: included.len(),
        totals,
    })
}

/// 每一项的本月、上个月合计和变化（存储与服务分册 4.8 第 10 条）。`labels` 是工资项目的编码和名称，按它们的顺序列；
/// 只列本月或上个月的合计里有的项目。`threshold` 是 `pay.close_change_ratio`（同一个月 `resolve` 的结果）；
/// 没有时（没算过、整月算不出来）`notable` 全是 `false`——没有阈值可比，不猜。
fn change_rows(
    labels: &[(&str, &str)],
    last: Option<&BTreeMap<String, i64>>,
    this: &BTreeMap<String, i64>,
    threshold: Option<Decimal>,
) -> Result<Vec<TotalChangeRow>, AppError> {
    let threshold_tenths = threshold
        .map(|ratio| tenths_of_percent(ratio * Decimal::from(100u64)))
        .transpose()?;
    let mut rows = Vec::new();
    for (code, name) in labels {
        let this_cents = this.get(*code).copied().unwrap_or(0);
        let last_cents = last.and_then(|totals| totals.get(*code)).copied();
        if last_cents.is_none() && !this.contains_key(*code) {
            continue;
        }
        rows.push(change_row(
            code,
            name,
            last_cents,
            this_cents,
            threshold_tenths,
        )?);
    }
    // 合计里出现了、工资项目里却没有的编码（项目被删了才会这样）：排在最后，名称就用编码
    let known: HashSet<&str> = labels.iter().map(|(code, _)| *code).collect();
    let mut extra: Vec<String> = this
        .keys()
        .chain(last.into_iter().flat_map(|totals| totals.keys()))
        .filter(|code| !known.contains(code.as_str()))
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    extra.sort();
    for code in extra {
        let this_cents = this.get(&code).copied().unwrap_or(0);
        let last_cents = last.and_then(|totals| totals.get(&code)).copied();
        rows.push(change_row(
            &code,
            &code,
            last_cents,
            this_cents,
            threshold_tenths,
        )?);
    }
    Ok(rows)
}

/// 一项的对比。上个月没有这一项（或者没有上个月）：`last`、`change`、`ratio` 都是 `None`。上个月是 0：
/// 不算比例，本月不是 0 就算"变化大"。否则比例 = |变化| ÷ |上个月|，换成百分数、四舍五入到一位小数，
/// 取整之后的数不小于阈值就是"变化大"（取绝对值：补发补扣这类合计可能是负数，比例只说幅度，方向看 `change` 的正负）。
fn change_row(
    code: &str,
    name: &str,
    last_cents: Option<i64>,
    this_cents: i64,
    threshold_tenths: Option<i64>,
) -> Result<TotalChangeRow, AppError> {
    let (change_cents, ratio_tenths, notable) = match last_cents {
        Some(0) => (
            Some(this_cents),
            None,
            this_cents != 0 && threshold_tenths.is_some(),
        ),
        Some(last) => {
            let change = this_cents
                .checked_sub(last)
                .ok_or_else(|| AppError::message(OUT_OF_RANGE))?;
            let percent = Decimal::from(change.unsigned_abs()) * Decimal::from(100u64)
                / Decimal::from(last.unsigned_abs());
            let tenths = tenths_of_percent(percent)?;
            (
                Some(change),
                Some(tenths),
                // 没有变化就不是"变化大"（阈值填 0 时才用得着这一句）
                change != 0 && threshold_tenths.is_some_and(|threshold| tenths >= threshold),
            )
        }
        None => (None, None, false),
    };
    Ok(TotalChangeRow {
        item_code: code.to_string(),
        item_label: name.to_string(),
        last_cents,
        this_cents,
        change_cents,
        change_ratio: ratio_tenths.map(percent_text),
        notable,
    })
}

/// 百分比（`Decimal`，12.345 表示 12.345%）四舍五入到一位小数之后是多少个"十分之一个百分点"：12.3% → 123、
/// 10% → 100、0.5% → 5。四舍五入是"五也进位"（远离零），和金额取整是同一个策略（`hr_domain::money`）。
fn tenths_of_percent(percent: Decimal) -> Result<i64, AppError> {
    let rounded = percent.round_dp_with_strategy(1, RoundingStrategy::MidpointAwayFromZero);
    // 取整之后小数位最多一位：没有小数位的是整的百分点，乘 10；有一位的就是它本身
    let tenths = if rounded.scale() == 0 {
        rounded.mantissa().checked_mul(10)
    } else {
        Some(rounded.mantissa())
    }
    .ok_or_else(|| AppError::message(OUT_OF_RANGE))?;
    i64::try_from(tenths).map_err(|_| AppError::message(OUT_OF_RANGE))
}

/// 十分之一个百分点写成百分数的文字：123 → `12.3%`、100 → `10.0%`、5 → `0.5%`。`change_ratio` 和 `change_threshold`
/// 都用它，界面上两个数是同一种写法。
fn percent_text(tenths: i64) -> String {
    format!("{}.{}%", tenths / 10, tenths % 10)
}

// ---------- 封账、更正发放日期、复算 ----------

impl HrService {
    /// 封账（存储与服务分册 4.8 `close_period`）：再查一遍 [`HrService::close_check`] 那九条（`note` 非空时"没有扣缴端税额"
    /// 不算拦住的原因），有拦住的原因就返回 [`AppError::Issues`]、什么都不写；否则在同一个事务里按"最后写一遍公式格 →
    /// 写快照（一人一行，含不计发的人）→ 状态改成已封账"的顺序做，`planned_pay_date` 写成传入的 `pay_date`（之后不再改），
    /// 记封账的时间、操作人、说明，记日志。只能对编辑中的月份；封账之后没有任何办法解除。
    pub fn close_period(
        &self,
        month: PayMonth,
        pay_date: Date,
        note: &str,
    ) -> Result<CloseReport, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let period = period_by_month(tx, month)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            close_period_in(tx, &ctx, &actor, &period, pay_date, note)
        })
    }

    /// 更正实际发放日期（存储与服务分册 4.8 `correct_pay_date`）：只能对已封账的月份。写 `actual_pay_date`，按新日期
    /// 重算税款所属期并写回，往这个月份每一行快照的附录追加一条记录，记日志。**不重算、不改任何金额。**
    /// 税款所属期变了时返回的 `note` 说明影响（归期变了会影响个税的累计）。
    pub fn correct_pay_date(
        &self,
        month: PayMonth,
        actual: Date,
    ) -> Result<PayDateCorrection, AppError> {
        self.transaction(|tx| {
            let period = period_by_month(tx, month)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            correct_pay_date_in(tx, &actor, &period, actual)
        })
    }

    /// 用快照复算一个月份（存储与服务分册 4.8 `replay_period`）：每一行快照的输入解回来、原样交给和算薪同一个
    /// `calculate`，和封账时存的逐项比。只读；之后开一个小事务记日志。复算不查库里的薪酬标准、扣除记录和参数——
    /// 封账以后这些怎么改都不影响。这个月份还没有快照（没封账）时报错。
    pub fn replay_period(&self, month: PayMonth) -> Result<ReplayReport, AppError> {
        let report = self.read(|conn| replay_in(conn, month))?;
        let unmatched = report.rows - report.matched;
        let summary = if unmatched == 0 {
            format!("复算 {}：{} 人全部一致", month.display(), report.rows)
        } else {
            format!(
                "复算 {}：{} 人里有 {} 人不一致",
                month.display(),
                report.rows,
                unmatched
            )
        };
        self.transaction(|tx| {
            self.audit(
                tx,
                codes::audit::REPLAY,
                codes::entity::PAY_SNAPSHOT,
                &month.display(),
                summary,
                "",
            )
        })?;
        Ok(report)
    }
}

/// [`HrService::close_period`] 的主体（存储与服务分册 4.8）。在调用方的事务里；任何一步出错全部撤销。
pub(crate) fn close_period_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
    pay_date: Date,
    note: &str,
) -> Result<CloseReport, AppError> {
    let Actor { at, operator } = *actor;
    // 1. 再查一遍：和 close_check 同一段代码，说明非空时去掉"没有扣缴端税额"那一条
    let check = close_check_in(tx, ctx, period, note)?;
    if !check.blockers.is_empty() {
        return Err(AppError::Issues(Issues {
            errors: check.blockers,
            warnings: Vec::new(),
        }));
    }

    // 2. 写结果：最后写一遍公式格，保证库里存的格就是下面快照里那份输入算出来的（第 1 步已确认一致，这一遍不改变任何数）
    let summary = recalculate_in(tx, at, ctx, period, operator)?;
    if let Some(error) = summary.failed {
        return Err(AppError::Domain(error));
    }

    // 3. 写快照：一人一行，含不计发的人。这时状态还是编辑中，触发器放行
    let assembled = input::assemble(tx, ctx, period)?;
    let members: HashMap<PayMemberId, PayMember> = repo::pay::pay_members(tx, period.id)?
        .into_iter()
        .map(|member| (member.id, member))
        .collect();
    let entries = repo::pay::pay_entries(tx, period.id)?;
    let mut entries_by_member: HashMap<PayMemberId, Vec<&PayEntry>> = HashMap::new();
    for entry in &entries {
        entries_by_member
            .entry(entry.member_id)
            .or_default()
            .push(entry);
    }
    let output = payroll_run::calculate(&assembled.input)?;
    for (index, employee) in assembled.input.employees.iter().enumerate() {
        let (Some(member_id), Some(line)) =
            (assembled.member_ids.get(index), output.lines.get(index))
        else {
            continue;
        };
        let Some(member) = members.get(member_id) else {
            continue;
        };
        // result_json 从库里存的格拼出来；它必须和这份输入现在算出来的那一行一样，否则复算会对不上——那就什么都不写
        let cells = entries_by_member
            .get(member_id)
            .map_or(&[][..], Vec::as_slice);
        let stored = stored_line(member, &assembled.input.items, cells);
        if &stored != line {
            return Err(AppError::message(format!(
                "{} 的工资表和现在的输入算出来的对不上，快照会和库里存的格不一致，没有封账；请先点「计算」再封账，\
                 仍然不行请联系维护人员",
                label_of(&employee.employee_no, &employee.name)
            )));
        }
        let document = SnapshotDoc {
            format: snapshot::SNAPSHOT_FORMAT,
            input: PeriodInput {
                month: assembled.input.month,
                tax_period: assembled.input.tax_period,
                items: assembled.input.items.clone(),
                rules: assembled.input.rules.clone(),
                employees: vec![employee.clone()],
            },
        };
        let mut row = PaySnapshot {
            id: SnapshotId(0),
            period_id: period.id,
            employee_id: member.employee_id,
            document_json: snapshot::encode(&document)?,
            result_json: serde_json::to_string(&stored).map_err(|error| {
                AppError::message(format!(
                    "封账时存的那一行结果写不成文本（程序的问题）：{error}"
                ))
            })?,
            appendix_json: "[]".to_string(),
            taken_at: at.to_string(),
            taken_by: operator.to_string(),
        };
        repo::pay::insert_pay_snapshot(tx, &mut row)
            .map_err(|error| explain_write_error(tx, error, period.id))?;
    }

    // 4. 锁定：状态改成已封账，计划发放日期写成封账时填的日期（之后不再改），记封账的时间、操作人、说明
    //    （`rule_versions_json` 保持第 2 步写的那份，从此定稿）
    let mut closed = period_by_month(tx, period.month)?;
    closed.status = PeriodStatus::Closed;
    closed.planned_pay_date = pay_date;
    closed.closed_at = at.to_string();
    closed.closed_by = operator.to_string();
    closed.close_note = trimmed(note).to_string();
    repo::pay::update_pay_period(tx, &closed, at, operator)
        .map_err(|error| explain_write_error(tx, error, period.id))?;

    // 5. 记日志（摘要里不写金额）。N 是名单人数（含不计发的），M 是计发的人数
    let report = CloseReport {
        month: period.month,
        member_count: check.this_month.member_count,
        included_count: check.this_month.included_count,
        totals: check.this_month.totals,
        planned_pay_date: pay_date,
        tax_period: period.tax_period,
        tax_period_matches_pay_date: TaxPeriod::of(pay_date) == period.tax_period,
        closed_at: at.to_string(),
    };
    let note_part = if trimmed(note).is_empty() {
        String::new()
    } else {
        format!("；封账说明：{}", trimmed(note))
    };
    audit_in(
        tx,
        at,
        operator,
        codes::audit::CLOSE_PERIOD,
        codes::entity::PAY_PERIOD,
        &period.month.display(),
        format!(
            "封账 {}：共 {} 人（计发 {} 人）；计划发放日期 {}{}",
            period.month.display(),
            report.member_count,
            report.included_count,
            hr_domain::dates::format_day(pay_date),
            note_part
        ),
    )?;
    Ok(report)
}

/// 这个项目在算出来的一行里有没有金额：公式项（十个槽）、年度薪酬、手工的发放项和扣款项。领域层的 `calculate`
/// 只给这些项目金额（停用的不算），从库里存的格拼那一行时照它的口径，复算才对得上。
fn carries_amount(item: &PayItem) -> bool {
    item.status == ItemStatus::Active
        && (item.formula.is_some()
            || item.code == pay_item::ANNUAL_SALARY
            || (item.source == PaySource::Manual
                && matches!(item.kind, PayItemKind::Earning | PayItemKind::Deduction)))
}

/// 从库里存的格拼出一个人的那一行（`pay_snapshot.result_json`）：有数的格按项目编码、文字项的内容、被改过的 R 的编码、
/// 实发那一格。不计发的人金额为空，文字原样带上。
///
/// 口径和领域层算出来的那一行完全一样，复算才对得上：计发的人只带启用的文字项；手工项只认启用的发放项和扣款项
/// （停用的项目后来留下的格不算，`calculate` 也不算它）。
fn stored_line(member: &PayMember, items: &[PayItem], entries: &[&PayEntry]) -> PayLineResult {
    let by_id: HashMap<PayItemId, &PayItem> = items.iter().map(|item| (item.id, item)).collect();
    let net_item = items
        .iter()
        .find(|item| item.status == ItemStatus::Active && item.formula == Some(PayFormula::NetPay));
    let tax_item = items.iter().find(|item| {
        item.status == ItemStatus::Active && item.formula == Some(PayFormula::IncomeTax)
    });
    let mut amounts: BTreeMap<String, i64> = BTreeMap::new();
    let mut texts: BTreeMap<String, String> = BTreeMap::new();
    let mut overrides = Vec::new();
    let mut net_cents = None;
    for entry in entries {
        let Some(item) = by_id.get(&entry.item_id) else {
            continue;
        };
        if item.kind == PayItemKind::Text {
            // 计发的人只带回启用的文字项；不计发的人领域层原样带回全部文字项（`PayLineResult::not_included`）
            if !member.included || item.status == ItemStatus::Active {
                texts.insert(item.code.clone(), entry.text_value.clone());
            }
            continue;
        }
        if !member.included {
            continue;
        }
        if entry.origin == EntryOrigin::Override
            && tax_item.is_some_and(|tax| tax.id == item.id)
            && entry.amount_cents.is_some()
        {
            overrides.push(item.code.clone());
        }
        if net_item.is_some_and(|net| net.id == item.id) {
            net_cents = entry.amount_cents;
        }
        if carries_amount(item)
            && let Some(cents) = entry.amount_cents
        {
            amounts.insert(item.code.clone(), cents);
        }
    }
    PayLineResult {
        employee_id: member.employee_id,
        included: member.included,
        amounts,
        texts,
        overrides,
        net_cents: if member.included { net_cents } else { None },
    }
}

/// [`HrService::correct_pay_date`] 的主体（存储与服务分册 4.8）。在调用方的事务里。
pub(crate) fn correct_pay_date_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    period: &PayPeriod,
    actual: Date,
) -> Result<PayDateCorrection, AppError> {
    let Actor { at, operator } = *actor;
    match period.status {
        PeriodStatus::Closed => {}
        // 编辑中的月份不改计划发放日期（总纲 1.2 定了不做）
        PeriodStatus::Open => {
            return Err(AppError::message(
                "这个月份还没有封账，没有实际发放日期可以更正",
            ));
        }
        PeriodStatus::Voided => {
            return Err(AppError::message(format!(
                "{} 的工资表已作废，没有实际发放日期可以更正",
                period.month.display()
            )));
        }
    }
    let before = period.tax_period;
    let after = TaxPeriod::of(actual);
    let previous_actual = period.actual_pay_date;
    // 日志和附录里的"从几号"：更正过就是上一次的实际发放日期，没更正过就是计划发放日期
    let from_date = period.actual_pay_date.unwrap_or(period.planned_pay_date);

    // 1. 写实际发放日期和按新日期重算的税款所属期（原来手工改过的税款所属期会被覆盖，界面确认框要写明）
    let mut updated = period.clone();
    updated.actual_pay_date = Some(actual);
    updated.tax_period = after;
    repo::pay::update_pay_period(tx, &updated, at, operator)
        .map_err(|error| explain_write_error(tx, error, period.id))?;

    // 2. 往每一行快照的附录末尾追加一条；document_json、result_json 不动
    let mut detail: BTreeMap<String, String> = BTreeMap::new();
    detail.insert(
        APPENDIX_FROM.to_string(),
        hr_domain::dates::format_day(from_date),
    );
    detail.insert(
        APPENDIX_TO.to_string(),
        hr_domain::dates::format_day(actual),
    );
    detail.insert(APPENDIX_TAX_PERIOD_FROM.to_string(), before.display());
    detail.insert(APPENDIX_TAX_PERIOD_TO.to_string(), after.display());
    for snapshot in repo::pay::pay_snapshots(tx, period.id)? {
        let mut appendix: Vec<AppendixEntry> =
            serde_json::from_str(&snapshot.appendix_json).map_err(|error| {
                AppError::message(format!(
                    "{} 里员工编号 {} 的快照附录读不出来，没有更正；请用备份恢复数据或联系维护人员（{error}）",
                    period.month.display(),
                    snapshot.employee_id.0
                ))
            })?;
        appendix.push(AppendixEntry {
            kind: APPENDIX_PAY_DATE_CORRECTED.to_string(),
            at: at.to_string(),
            by: operator.to_string(),
            detail: detail.clone(),
        });
        let text = serde_json::to_string(&appendix).map_err(|error| {
            AppError::message(format!("快照附录写不成文本（程序的问题）：{error}"))
        })?;
        repo::pay::update_snapshot_appendix(tx, snapshot.id, &text)?;
    }

    // 给界面的提示：归期变了才说；新的税款所属期和别的月份相同时各提醒一句（服务层都不拦）
    let tax_period_changed = before != after;
    let mut note = String::new();
    if tax_period_changed {
        note.push_str(&format!(
            "税款所属期从 {} 变成 {}，归期变了会影响个税的累计，差额在之后的月份做不计税的补发或补扣处理",
            before.display(),
            after.display()
        ));
        let others: Vec<PayPeriod> = repo::pay::pay_periods_in_tax_period(tx, after)?
            .into_iter()
            .filter(|other| other.month != period.month)
            .collect();
        let months_of = |status: PeriodStatus| -> String {
            others
                .iter()
                .filter(|other| other.status == status)
                .map(|other| other.month.display())
                .collect::<Vec<_>>()
                .join("、")
        };
        let closed_months = months_of(PeriodStatus::Closed);
        if !closed_months.is_empty() {
            note.push_str(&format!(
                "。注意：它和已封账的 {closed_months} 是同一个税款所属期（两个已封账的月份落在同一期），请核对这几月的个税"
            ));
        }
        let open_months = months_of(PeriodStatus::Open);
        if !open_months.is_empty() {
            note.push_str(&format!(
                "。注意：它和还在编辑中的 {open_months} 是同一个税款所属期：那些月份重算时按同期的几笔合并计算——\
                 排在本月之后，本月就是它的同期的前一笔；排在本月之前，它封账时没有前一笔、会自己认领月份，\
                 和本月重复算一个月的减除费用，差额只能在之后的月份补发或补扣"
            ));
        }
    }

    // 3. 记日志
    audit_in(
        tx,
        at,
        operator,
        codes::audit::MODIFY,
        codes::entity::PAY_PERIOD,
        &period.month.display(),
        format!(
            "更正 {} 的实际发放日期：从 {} 到 {}，税款所属期从 {} 到 {}",
            period.month.display(),
            hr_domain::dates::format_day(from_date),
            hr_domain::dates::format_day(actual),
            before.display(),
            after.display()
        ),
    )?;

    Ok(PayDateCorrection {
        month: period.month,
        planned_pay_date: period.planned_pay_date,
        previous_actual,
        actual_pay_date: actual,
        tax_period_before: before,
        tax_period_after: after,
        tax_period_changed,
        note,
    })
}

/// 不晚于 `upto` 的最近一期已封账工资表里，这个人**计发**时的实发（WP33：内退名册的"税后金额"、
/// 员工详情的"最近一期实发"都从这里取）；没有这样的月份就是 `None`。
///
/// 读的是那个月快照的 `result_json`（已封账月份以快照为准），不看 `pay_entry`。从最晚的月份往回找：
/// 那个月有快照、这一行是计发的、实发算出来了，就是它；这个月没他的行、不计发或算不出来，再往前找——
/// 要的是"最近一次真正发到手的那个数"。
pub(crate) fn latest_closed_net_in(
    conn: &Connection,
    employee: EmployeeId,
    upto: PayMonth,
) -> Result<Option<i64>, AppError> {
    // pay_periods 按月份从新到旧排好，从前往后找就是"不晚于 upto 的最近一期"
    for period in repo::pay::pay_periods(conn)? {
        if period.status != PeriodStatus::Closed || period.month > upto {
            continue;
        }
        let Some(snapshot) = repo::pay::pay_snapshot(conn, period.id, employee)? else {
            continue;
        };
        let line =
            hr_domain::snapshot::decode_result(&snapshot.result_json).map_err(AppError::Domain)?;
        if line.included
            && let Some(net_cents) = line.net_cents
        {
            return Ok(Some(net_cents));
        }
    }
    Ok(None)
}

/// [`HrService::replay_period`] 的只读部分：对着库里存的快照复算、比对。在调用方的连接上做。
fn replay_in(conn: &Connection, month: PayMonth) -> Result<ReplayReport, AppError> {
    let period = period_by_month(conn, month)?;
    let snapshots = repo::pay::pay_snapshots(conn, period.id)?;
    if snapshots.is_empty() {
        return Err(AppError::message(format!(
            "{} 还没有封账，没有快照可以复算",
            month.display()
        )));
    }
    // 快照本身读不出来时，拿档案上的工号和姓名指人
    let employees = people(conn)?;
    let mut report = ReplayReport {
        month,
        rows: snapshots.len(),
        matched: 0,
        mismatches: Vec::new(),
        notes: Vec::new(),
    };
    for snapshot in &snapshots {
        let stored = match snapshot::decode_result(&snapshot.result_json) {
            Ok(stored) => stored,
            Err(error) => {
                report.notes.push(format!(
                    "{}：{error}",
                    person_label(&employees, snapshot.employee_id)
                ));
                continue;
            }
        };
        let document = match snapshot::decode(&snapshot.document_json) {
            Ok(document) => document,
            Err(error) => {
                report.notes.push(format!(
                    "{}：{error}",
                    person_label(&employees, snapshot.employee_id)
                ));
                continue;
            }
        };
        // decode 保证恰好一个人
        let Some(who) = document.input.employees.first() else {
            continue;
        };
        let label = label_of(&who.employee_no, &who.name);
        let diff = match snapshot::replay(&snapshot.document_json, &stored) {
            Ok(diff) => diff,
            Err(error) => {
                report.notes.push(format!("{label}：{error}"));
                continue;
            }
        };
        if diff.matched {
            report.matched += 1;
        } else if diff.differences.is_empty() {
            // 计不计发、改过的 R、备注的文字不一样：表达不成金额差异，只说对不上
            report.notes.push(format!(
                "{label}：计不计发、被改过的计算项或备注的文字和封账时存的不一样（金额都相同）"
            ));
        } else {
            for difference in diff.differences {
                // 项目的名称取快照里当时的工资项目（以后改名了也按当时的显示）
                let item_label = document
                    .input
                    .items
                    .iter()
                    .find(|item| item.code == difference.item_code)
                    .map_or_else(|| difference.item_code.clone(), |item| item.name.clone());
                report.mismatches.push(ReplayMismatch {
                    employee_no: who.employee_no.clone(),
                    name: who.name.clone(),
                    item_label,
                    stored_cents: difference.stored_cents,
                    replayed_cents: difference.replayed_cents,
                });
            }
        }
    }
    Ok(report)
}

/// 快照读不出来时指一个人的写法：档案上的"某（工号）"；档案也没有就只剩员工编号。
fn person_label(employees: &HashMap<EmployeeId, Employee>, employee: EmployeeId) -> String {
    match employees.get(&employee) {
        Some(employee) => label_of(&employee.input.employee_no, &employee.input.name),
        None => format!("员工编号 {}", employee.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用的小数（比例全用 `Decimal`，不用浮点）。
    fn dec(text: &str) -> Decimal {
        text.parse().expect("测试用的小数")
    }

    fn totals(rows: &[(&str, i64)]) -> BTreeMap<String, i64> {
        rows.iter()
            .map(|(code, cents)| (code.to_string(), *cents))
            .collect()
    }

    /// 工资项目的编码和名称（模拟 `pay_item` 的顺序）。
    const LABELS: &[(&str, &str)] = &[
        ("a", "甲项"),
        ("b", "乙项"),
        ("c", "丙项"),
        ("d", "丁项"),
        ("e", "戊项"),
        ("f", "己项"),
        ("g", "庚项"),
    ];

    fn change<'a>(rows: &'a [TotalChangeRow], code: &str) -> &'a TotalChangeRow {
        rows.iter()
            .find(|row| row.item_code == code)
            .unwrap_or_else(|| panic!("没有 {code} 这一行"))
    }

    #[test]
    fn percent_rounds_to_one_decimal_with_halves_away_from_zero() {
        for (percent, tenths) in [
            ("12.34", 123),
            ("12.35", 124),
            ("10.05", 101),
            ("10", 100),
            ("0.5", 5),
            ("9.96", 100),
            ("9.94", 99),
            ("0", 0),
            ("123.45", 1235),
        ] {
            assert_eq!(
                tenths_of_percent(dec(percent)).expect("算得出"),
                tenths,
                "{percent}"
            );
        }
        assert_eq!(percent_text(123), "12.3%");
        assert_eq!(percent_text(100), "10.0%");
        assert_eq!(percent_text(5), "0.5%");
        assert_eq!(percent_text(0), "0.0%");
        assert_eq!(percent_text(1235), "123.5%");
    }

    #[test]
    fn ratio_is_a_one_decimal_percent_and_notable_compares_the_rounded_value() {
        let last = totals(&[
            ("a", 100_000),
            ("b", 1_000_000),
            ("c", 1_000_000),
            ("d", 0),
            ("e", 0),
            ("g", 1_000),
        ]);
        let this = totals(&[
            ("a", 112_300),
            ("b", 1_099_600),
            ("c", 1_099_400),
            ("d", 500),
            ("e", 0),
            ("f", 300),
        ]);
        let rows = change_rows(LABELS, Some(&last), &this, Some(dec("0.10"))).expect("算得出");
        // 1,000.00 → 1,123.00：12.3%，标黄
        let a = change(&rows, "a");
        assert_eq!(a.item_label, "甲项");
        assert_eq!(a.last_cents, Some(100_000));
        assert_eq!(a.this_cents, 112_300);
        assert_eq!(a.change_cents, Some(12_300));
        assert_eq!(a.change_ratio.as_deref(), Some("12.3%"));
        assert!(a.notable);
        // 10,000.00 → 10,996.00：9.96% 显示成 10.0%，显示多少按多少判 → 标黄
        assert_eq!(change(&rows, "b").change_ratio.as_deref(), Some("10.0%"));
        assert!(change(&rows, "b").notable);
        // 9.94% → 9.9%，不标
        assert_eq!(change(&rows, "c").change_ratio.as_deref(), Some("9.9%"));
        assert!(!change(&rows, "c").notable);
        // 上个月是 0：不算比例，本月不是 0 就标
        let d = change(&rows, "d");
        assert_eq!((d.last_cents, d.change_cents), (Some(0), Some(500)));
        assert_eq!(d.change_ratio, None);
        assert!(d.notable);
        // 上个月是 0、本月也是 0：不标
        assert!(!change(&rows, "e").notable);
        // 上个月没有这一项：三个都是 None
        let f = change(&rows, "f");
        assert_eq!(
            (
                f.last_cents,
                f.change_cents,
                f.change_ratio.clone(),
                f.notable
            ),
            (None, None, None, false)
        );
        // 本月没有这一项、上个月有：本月按 0，变化 −10.00 → 100.0%
        let g = change(&rows, "g");
        assert_eq!(g.this_cents, 0);
        assert_eq!(
            (g.change_cents, g.change_ratio.as_deref()),
            (Some(-1_000), Some("100.0%"))
        );
        assert!(g.notable);
        assert_eq!(rows.len(), 7);
    }

    #[test]
    fn halves_round_away_from_zero_and_the_threshold_is_compared_after_rounding() {
        // 上个月 20.00、本月 22.01：10.05% → 10.1%
        let last = totals(&[("a", 2_000)]);
        let this = totals(&[("a", 2_201)]);
        for (threshold, notable) in [("0.10", true), ("0.101", true), ("0.102", false)] {
            let rows =
                change_rows(LABELS, Some(&last), &this, Some(dec(threshold))).expect("算得出");
            assert_eq!(change(&rows, "a").change_ratio.as_deref(), Some("10.1%"));
            assert_eq!(change(&rows, "a").notable, notable, "阈值 {threshold}");
        }
        // 变小也算幅度：20.00 → 17.99 同样是 10.1%
        let this = totals(&[("a", 1_799)]);
        let rows = change_rows(LABELS, Some(&last), &this, Some(dec("0.10"))).expect("算得出");
        assert_eq!(
            (
                change(&rows, "a").change_cents,
                change(&rows, "a").change_ratio.as_deref()
            ),
            (Some(-201), Some("10.1%"))
        );
        // 阈值本身也取整到一位小数（和 change_threshold 的文字是同一个数）：10.15% 显示成 10.2%，10.1% 不标
        let this = totals(&[("a", 2_201)]);
        let rows = change_rows(LABELS, Some(&last), &this, Some(dec("0.1015"))).expect("算得出");
        assert!(!change(&rows, "a").notable);
    }

    #[test]
    fn without_a_threshold_nothing_is_flagged_but_ratios_are_still_given() {
        let last = totals(&[("a", 100_000)]);
        let this = totals(&[("a", 112_300), ("d", 500)]);
        let rows = change_rows(LABELS, Some(&last), &this, None).expect("算得出");
        assert_eq!(change(&rows, "a").change_ratio.as_deref(), Some("12.3%"));
        assert!(!change(&rows, "a").notable);
        assert!(!change(&rows, "d").notable);
    }

    #[test]
    fn without_a_previous_month_no_row_has_a_comparison() {
        let this = totals(&[("a", 112_300)]);
        let rows = change_rows(LABELS, None, &this, Some(dec("0.10"))).expect("算得出");
        assert_eq!(rows.len(), 1);
        let a = change(&rows, "a");
        assert_eq!(
            (
                a.last_cents,
                a.change_cents,
                a.change_ratio.clone(),
                a.notable
            ),
            (None, None, None, false)
        );
    }

    #[test]
    fn a_zero_change_is_never_notable_even_with_a_zero_threshold() {
        let last = totals(&[("a", 1000)]);
        let this = totals(&[("a", 1000)]);
        let rows = change_rows(LABELS, Some(&last), &this, Some(dec("0"))).expect("算得出");
        assert_eq!(change(&rows, "a").change_ratio.as_deref(), Some("0.0%"));
        assert!(!change(&rows, "a").notable);
    }

    #[test]
    fn codes_missing_from_the_items_are_listed_last_under_their_code() {
        let this = totals(&[("zzz", 100), ("a", 5)]);
        let last = totals(&[("mmm", 7)]);
        let rows = change_rows(LABELS, Some(&last), &this, None).expect("算得出");
        let codes: Vec<&str> = rows.iter().map(|row| row.item_code.as_str()).collect();
        assert_eq!(codes, ["a", "mmm", "zzz"]);
        assert_eq!(rows[1].item_label, "mmm");
    }
}
