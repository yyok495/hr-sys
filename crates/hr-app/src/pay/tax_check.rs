//! 和扣缴端核对税额的用例（WP16）：录入扣缴端税额、逐人比对、按扣缴端的数改个人所得税
//! （二期开发方案 3.6；存储与服务分册 4.7）。
//!
//! 每月的顺序（二期方案 5.4）：系统计算 → 在扣缴端算出本期税额并录进来 → 逐人比对 → 有差异的先补录扣除等输入、重算 →
//! 仍有差异的按扣缴端的数改 R → 封账 → 发放。这一组用例对应中间几步：
//!
//! | 步 | 用例 | 做完的样子 |
//! |---|---|---|
//! | 1 | [`HrService::set_agent_tax`] | 每人名单行上记下了扣缴端的数（不改金额、不重算） |
//! | 2 | [`HrService::tax_check`] | 逐人列出系统数、生效的 R、扣缴端数和差额，数出还有几处差异没处理 |
//! | 3 | 补录扣除等输入、重算（别的用例） | 差异消失的行从清单里去掉 |
//! | 4 | [`HrService::apply_agent_tax`] | R 改成扣缴端的数：格标成"改过的"，系统数留着，扣款合计、实发按它重算 |
//!
//! 几条规矩（各用例都照它做）：
//!
//! - **扣缴端的数属于税款所属期**：同一期有几份工资表时，扣缴端给的是这一期合起来的数，录在**后一笔**上（二期方案 7.3）；
//!   后一笔比对、按扣缴端的数改 R 时，用的也是这一期各笔合起来的数（已封账的前几笔 + 本月），不是本月自己的数；
//! - **前几笔"已经扣掉的" = 存下的 R − 挂在前几笔上的税款差额之和**（补充口径 C；总纲 3.1.7"同期的前几笔也照样更正
//!   `already_withheld_cents`"）：封账后才发现前几笔多扣、少扣的，登记成税款差额之后前几笔实际扣掉的数跟着变，后一笔的
//!   比对和改 R 才对得上。这和装配个税累计用的是同一个定义（`pay/input.rs`），两处只能有一处口径；
//! - **差额 = 扣缴端数 − 这一期实际扣掉的数**：有扣缴端数而差额不为 0，就是"未处理的差异"（`TaxCheckView.unresolved`），
//!   封账前的检查据此拦住（WP17）；
//! - **按扣缴端的数改 R 留痕**：那一格改成 `origin = override`，生效的数换成扣缴端的数，系统数（`system_cents`）留着；
//!   之后的重算保留改过的格、只刷新它的系统数；要恢复系统数走 `clear_override`（`pay/entries.rs`）。两步都记操作日志；
//! - **已封账月份的结果不能修改**（红线 4）：两个写用例在事务里第一件事调 [`ensure_editable`]，库里另有触发器作第二道；
//! - 每个写用例都记操作日志，摘要里不写金额（二期开发方案 1.5 第 6 条）：都记 `tax_check`——录入的对象是月份
//!   （`pay_period`），改 R 的对象是工资表（`pay_entry`，对象编号是月份）。
//!
//! 每个写用例拆成两层（存储与服务分册 3.1）：`HrService` 上的外壳只开事务、取环境、读一次时钟；`_in` 主体在调用方的事务里
//! 做事，时间和操作人由调用方用 `Actor`（`pay/periods.rs`）传进来、自己不读时钟（总纲 WP39），演示数据在自己的事务里直接调它，走的才是和
//! 服务层一模一样的写入路径。

use std::collections::HashMap;

use hr_domain::DomainError;
use hr_domain::Issues;
use hr_domain::clock;
use hr_domain::model::codes;
use hr_domain::model::{Employee, EmployeeId, ItemStatus};
use hr_domain::pay_model::{
    EntryOrigin, PayEntry, PayEntryId, PayFormula, PayItemId, PayMember, PayMemberId, PayMonth,
    PayPeriod, PayPeriodId, PeriodStatus,
};
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rusqlite::{Connection, Transaction};

use crate::HrService;
use crate::error::AppError;
use crate::pay::periods::Actor;
use crate::pay::view::{TaxCheckRow, TaxCheckView};
use crate::pay::{add_cents, audit_in, ensure_editable, label_of, period_by_month, recalculate_in};
use crate::service::Context;

// ---------- 常量 ----------

/// [`HrService::set_agent_tax`] 整批被拒时（[`AppError::Issues`]）每一条问题的 `field`：人员——这个人不在名单里，
/// 或本月不计发（录入表单的"人员"一栏）。
pub const FIELD_PERSON: &str = "person";
/// 同上：金额——税额是负数（录入表单的"扣缴端算出的本期税额"一栏）。
pub const FIELD_AMOUNT: &str = "amount";
/// [`HrService::apply_agent_tax`] 整批被拒时每一条问题的 `field`：人员（不在名单里、本月不计发、没录扣缴端税额、
/// 新的 R 算出来是负数）。每句话自带"某（工号）"，界面上原样显示。
pub const FIELD_EMPLOYEES: &str = "employees";

/// 扣缴端税额的来源：手工录入（名单行 `agent_tax_source` 里存的编码）。
const SOURCE_TYPED: &str = "typed";
/// 扣缴端税额的来源：从文件导入。
const SOURCE_IMPORTED: &str = "imported";

/// 改 R 的日志里全列姓名时最多列几个人；再多就只列前两个加"等"（和 `save_adjustments` 的日志同一个做法）。
const NAMED_IN_FULL: usize = 3;

/// 金额相减溢出时的提示（和 [`add_cents`] 加法溢出是同一句）。
const OUT_OF_RANGE: &str = "金额超出系统能计算的范围";

// ---------- 小件 ----------

/// 扣缴端税额从哪来；只用来记进名单行（`agent_tax_source`）和操作日志，不影响任何金额。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentTaxSource {
    /// 手工录入（税额核对面板的录入表单）。
    Typed,
    /// 从文件导入。
    Imported,
}

impl AgentTaxSource {
    /// 库里存的编码（`pay_member.agent_tax_source`）。
    fn code(self) -> &'static str {
        match self {
            Self::Typed => SOURCE_TYPED,
            Self::Imported => SOURCE_IMPORTED,
        }
    }

    /// 日志里的说法。
    fn label(self) -> &'static str {
        match self {
            Self::Typed => "手工录入",
            Self::Imported => "从文件导入",
        }
    }
}

/// 一个人在提示、日志里的写法：工号、姓名和"某（工号）"。
struct Person {
    /// 工号；档案找不到时是空串。
    employee_no: String,
    /// 姓名；档案找不到时和 `label` 相同（日志里不出现空名字）。
    name: String,
    /// `某（工号）`；档案找不到时是"员工编号 N（档案不存在）"。
    label: String,
}

/// 整月取一次档案（含已作废的：计发之后档案被作废的人，核对表里还要认得出是谁）。
fn employees_by_id(conn: &Connection) -> Result<HashMap<EmployeeId, Employee>, AppError> {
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

/// 档案（含已作废的）在内存里的对照表里指一个人的写法。
fn person_in(employees: &HashMap<EmployeeId, Employee>, employee_id: EmployeeId) -> Person {
    match employees.get(&employee_id) {
        Some(employee) => Person {
            employee_no: employee.input.employee_no.clone(),
            name: employee.input.name.clone(),
            label: label_of(&employee.input.employee_no, &employee.input.name),
        },
        // 名单行有外键指到员工，正常不会走到这里；真走到了也要让人认得出是哪一行
        None => {
            let label = format!("员工编号 {}（档案不存在）", employee_id.0);
            Person {
                employee_no: String::new(),
                name: label.clone(),
                label,
            }
        }
    }
}

/// 一份只有这几条问题的校验结果（没有提醒）。
fn issues_of(errors: Vec<DomainError>) -> AppError {
    AppError::Issues(Issues {
        errors,
        warnings: Vec::new(),
    })
}

/// 同一个税款所属期里、工资月份在本月之后、没作废的月份里最大的那一个；本月是这一期的最后一笔时是 `None`。
///
/// 扣缴端的数录在后一笔上（二期方案 7.3），录入和按扣缴端的数改 R 都只对最后一笔开放；已作废的月份不算。
/// 封账前的检查第 ⑤ 条（只查本期的最后一笔）也用它。
pub(crate) fn later_month_in_tax_period(
    conn: &Connection,
    period: &PayPeriod,
) -> Result<Option<PayMonth>, AppError> {
    Ok(
        repo::pay::pay_periods_in_tax_period(conn, period.tax_period)?
            .into_iter()
            .filter(|other| other.status != PeriodStatus::Voided && other.month > period.month)
            .map(|other| other.month)
            .max(),
    )
}

/// 同一个税款所属期里、工资月份在本月之前、还在编辑中的月份，从小到大。
fn open_earlier_months(conn: &Connection, period: &PayPeriod) -> Result<Vec<PayMonth>, AppError> {
    Ok(
        repo::pay::pay_periods_in_tax_period(conn, period.tax_period)?
            .into_iter()
            .filter(|other| other.status == PeriodStatus::Open && other.month < period.month)
            .map(|other| other.month)
            .collect(),
    )
}

/// 同一个税款所属期里、工资月份在本月之前、已封账的月份，从小到大。
fn closed_earlier_months(
    conn: &Connection,
    period: &PayPeriod,
) -> Result<Vec<PayPeriod>, AppError> {
    Ok(
        repo::pay::pay_periods_in_tax_period(conn, period.tax_period)?
            .into_iter()
            .filter(|other| other.status == PeriodStatus::Closed && other.month < period.month)
            .collect(),
    )
}

/// 「代扣个人所得税」那个工资项目的编号：按公式槽找启用的项目（预置项目，编码和公式槽都不能改，别的项目也占不了这个槽；
/// 整月计算采用改过的 R 时找的也是它）。
fn tax_item_id(conn: &Connection) -> Result<PayItemId, AppError> {
    repo::pay::pay_items(conn)?
        .into_iter()
        .find(|item| {
            item.status == ItemStatus::Active && item.formula == Some(PayFormula::IncomeTax)
        })
        .map(|item| item.id)
        .ok_or_else(|| {
            AppError::message("找不到「代扣个人所得税」这个工资项目，没法核对税额；请检查工资项目")
        })
}

/// 同一税款所属期里、工资月份在本月之前、已封账的月份（`months`，从小到大），连同其中每个计发的人那一笔 R 的两个数
/// （`cells`，第 n 项对应 `months` 的第 n 个）。
#[derive(Default)]
struct EarlierPayments {
    months: Vec<PayMonth>,
    cells: Vec<TaxCells>,
}

/// 一个月份里，每个计发的人那一笔 R 的两个数。不在那个月名单里、已经移出、或不计发的人不在里面（按 0 计）。
type TaxCells = HashMap<EmployeeId, TaxCell>;

/// 已封账月份里一笔 R 的两个数。
#[derive(Clone, Copy)]
struct TaxCell {
    /// 系统自己算出来的数（`pay_entry.system_cents`）；那一格没有时是 `None`。
    system_cents: Option<i64>,
    /// 这一笔实际扣掉的税 = 存下的 R − 挂在这个月份上的税款差额之和（退还多扣的正数让它变小、补收少扣的负数让它变大）。
    /// 和装配个税累计时同期的前几笔进 `already_withheld_cents` 的数是同一个定义（`pay/input.rs`），两处只能有一处口径。
    withheld_cents: i64,
}

/// 某个人在提示里的写法（`某（工号）`；档案找不到时是"员工编号 N（档案不存在）"）。只在报错的路径上用，单查一个人。
fn label_in(conn: &Connection, employee: EmployeeId) -> Result<String, AppError> {
    Ok(match repo::employee::employee(conn, employee)? {
        Some(who) => label_of(&who.input.employee_no, &who.input.name),
        None => format!("员工编号 {}（档案不存在）", employee.0),
    })
}

/// 同一个税款所属期里已封账的前几笔：每个月份的名单、格子各取一次，挂在这几个月上的税款差额一次取齐。
fn earlier_payments_in_tax_period(
    conn: &Connection,
    period: &PayPeriod,
    tax_item: PayItemId,
) -> Result<EarlierPayments, AppError> {
    let siblings = closed_earlier_months(conn, period)?;
    if siblings.is_empty() {
        return Ok(EarlierPayments::default());
    }
    let ids: Vec<PayPeriodId> = siblings.iter().map(|sibling| sibling.id).collect();
    // 挂在前几笔上的税款差额（没作废、所在月份没作废的），按（原月份，人）求和；带符号：退还多扣为正、补收少扣为负
    let mut differences: HashMap<(PayPeriodId, EmployeeId), i64> = HashMap::new();
    for record in repo::pay::tax_differences_for_origins(conn, &ids)? {
        let Some(origin) = record.origin_period_id else {
            continue;
        };
        let total = differences.entry((origin, record.employee_id)).or_default();
        *total = add_cents(*total, record.amount_cents)?;
    }
    let cells = siblings
        .iter()
        .map(|sibling| {
            tax_cells_of(conn, sibling, tax_item, |employee| {
                differences
                    .get(&(sibling.id, employee))
                    .copied()
                    .unwrap_or(0)
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(EarlierPayments {
        months: siblings.iter().map(|sibling| sibling.month).collect(),
        cells,
    })
}

/// 读出一个已封账月份里每个计发的人那一笔 R 的两个数。`difference_of` 给出挂在 `period` 上、某个人的税款差额之和。
fn tax_cells_of(
    conn: &Connection,
    period: &PayPeriod,
    tax_item: PayItemId,
    difference_of: impl Fn(EmployeeId) -> i64,
) -> Result<TaxCells, AppError> {
    // "这个人在那个月计发"按累计装配的同一种认法（`pay/input.rs` 的 `TaxLedger`）：名单行还在名单里，而且那个月计发。
    // 不这样的（没有名单行、已经移出、那个月不计发）不在里面，他名下的税款差额也不算——装配同样不算
    let paid: HashMap<PayMemberId, EmployeeId> = repo::pay::pay_members(conn, period.id)?
        .into_iter()
        .filter(|member| member.active && member.included)
        .map(|member| (member.id, member.employee_id))
        .collect();
    let mut cells: TaxCells = paid
        .values()
        .map(|employee| {
            (
                *employee,
                TaxCell {
                    system_cents: None,
                    withheld_cents: 0,
                },
            )
        })
        .collect();
    for entry in repo::pay::pay_entries(conn, period.id)? {
        if entry.item_id == tax_item
            && let Some(employee) = paid.get(&entry.member_id)
            && let Some(cell) = cells.get_mut(employee)
        {
            cell.system_cents = entry.system_cents;
            cell.withheld_cents = entry.amount_cents.unwrap_or(0);
        }
    }
    for (employee, cell) in &mut cells {
        cell.withheld_cents = withheld_after(
            conn,
            period,
            *employee,
            cell.withheld_cents,
            difference_of(*employee),
        )?;
    }
    Ok(cells)
}

/// 一笔 R 实际扣掉的数：存下的 R 减去挂在这个月份上的税款差额之和。
fn withheld_after(
    conn: &Connection,
    period: &PayPeriod,
    employee: EmployeeId,
    stored_cents: i64,
    difference_cents: i64,
) -> Result<i64, AppError> {
    let withheld = stored_cents
        .checked_sub(difference_cents)
        .ok_or_else(|| AppError::message(OUT_OF_RANGE))?;
    if withheld < 0 {
        // 服务层登记税款差额时就拦着（退还的不能超过那个月存下的 R − 已登记的税款差额，WP15），走到这里说明数据坏了：
        // 说清是谁、哪个月，不悄悄按 0 计
        let label = label_in(conn, employee)?;
        return Err(AppError::message(format!(
            "{label}挂在 {} 上的税款差额比那个月存下的代扣个人所得税还多，实际扣掉的税算出来是负数；\
             请到「一次性发放与补差」里检查关联 {} 的税款差额",
            period.month.display(),
            period.month.display()
        )));
    }
    Ok(withheld)
}

/// 前几笔合起来的数：（系统数之和，实际扣掉的数之和）。不在前几笔名单里的人按 0 计。
fn sums_of(earlier: &[TaxCells], employee: EmployeeId) -> Result<(i64, i64), AppError> {
    let mut system = 0;
    let mut withheld = 0;
    for cells in earlier {
        if let Some(cell) = cells.get(&employee) {
            system = add_cents(system, cell.system_cents.unwrap_or(0))?;
            withheld = add_cents(withheld, cell.withheld_cents)?;
        }
    }
    Ok((system, withheld))
}

/// 本月不是这一期的最后一笔时，录入被拒的那句话（存储与服务分册 4.7 的原句）。
fn figures_belong_to_the_later_month(later: PayMonth) -> String {
    format!(
        "这个税款所属期的扣缴端税额要录在后一笔 {} 上，扣缴端给的是这一期合起来的数",
        later.display()
    )
}

/// 本月不是这一期的最后一笔时，按扣缴端的数改 R 被拒的那句话。
fn overrides_belong_to_the_later_month(later: PayMonth) -> String {
    format!(
        "这个税款所属期里本月之后还有 {} 的工资表，扣缴端的数录在后一笔上；请到 {} 的税额核对里按扣缴端的数改 R",
        later.display(),
        later.display()
    )
}

/// 同一期排在前面的月份还没封账时，按扣缴端的数改 R 被拒的那句话（只有一个月时是存储与服务分册 4.7 的原句）。
fn earlier_months_still_open(open: &[PayMonth]) -> String {
    if let [only] = open {
        return format!(
            "同一税款所属期的 {} 还没有封账，先封账它，再按扣缴端的数改 R",
            only.display()
        );
    }
    let months = open
        .iter()
        .map(|month| month.display())
        .collect::<Vec<_>>()
        .join("、");
    format!("同一税款所属期的 {months} 还没有封账，先按月份先后封账，再按扣缴端的数改 R")
}

// ---------- 只读：税额核对 ----------

/// 税额核对面板的数据（存储与服务分册 4.7 `tax_check`）。只读，在调用方的连接或事务上做；已封账的月份也能看（事后查）。
///
/// 比对以税款所属期为单位：
/// - 每个还在名单里、本月计发的人一行，顺序同一期名册（部门的排序值，再按工号）；不计发的人没有税额，不列；
/// - **本月是这一期的最后一笔时**（后面没有同一期的月份），三列都是这一期合起来的数：`system_cents` 是各笔的系统数之和，
///   `stored_cents` 是这一期实际扣掉的数——本月取 `pay_entry` 里「代扣个人所得税」那一格的 `amount_cents`，已封账的前几笔取
///   它们自己那几个月的同一格（封账后写不进去，这个数不会再变；不取快照），**再减去挂在前几笔上的税款差额之和**（补充口径 C：
///   退还多扣的正数让它变小、补收少扣的负数让它变大，和装配 `already_withheld_cents` 是同一个定义，模块说明）；
///   `agent_cents` 是名单行上的扣缴端数；`diff_cents` = 扣缴端数 − 这一期实际扣掉的数。合进来的那几个月就是 `siblings`；
/// - 本月后面还有同一期的月份时，扣缴端的数录在后一笔上：`agent_cents` 全是空，三列只有本月自己的数，`siblings` 是空的
///   （`siblings` 只列真的合进了三列的月份，面板上"本月的三列是这几份合起来的数"这句话才总是对的）；
/// - 本月的 R 格还没有（没算过、算不出来）时，系统数、实际扣掉的数和差额都是空的，不计入 `unresolved`（封账另有"没算过"
///   "有人算不出来"两条拦着）；有扣缴端数而差额不为 0 的行数是 `unresolved`。
///
/// 前几笔上挂着比那个月存下的 R 还多的税款差额（服务层登记时就拦着，走到这里是数据坏了）时报错，说清是谁、哪个月。
pub(crate) fn tax_check_in(
    conn: &Connection,
    ctx: &Context,
    period: &PayPeriod,
) -> Result<TaxCheckView, AppError> {
    let tax_item = tax_item_id(conn)?;
    let is_last = later_month_in_tax_period(conn, period)?.is_none();
    // 只有本月是这一期的最后一笔时才把前几笔合进来比：数录在后一笔上，前几笔没封账时它的数还会变
    let earlier = if is_last {
        earlier_payments_in_tax_period(conn, period, tax_item)?
    } else {
        EarlierPayments::default()
    };

    // 整月取一次：名单、格子、档案
    let members: Vec<PayMember> = repo::pay::pay_members(conn, period.id)?
        .into_iter()
        .filter(|member| member.active && member.included)
        .collect();
    let cells: HashMap<PayMemberId, PayEntry> = repo::pay::pay_entries(conn, period.id)?
        .into_iter()
        .filter(|entry| entry.item_id == tax_item)
        .map(|entry| (entry.member_id, entry))
        .collect();
    let employees = employees_by_id(conn)?;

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

    let mut rows = Vec::with_capacity(ordered.len());
    for (_, _, member) in ordered {
        let person = person_in(&employees, member.employee_id);
        let cell = cells.get(&member.id);
        let (system_before, withheld_before) = sums_of(&earlier.cells, member.employee_id)?;
        // 本月的 R 格还没有时，合起来的数也就没有（不拿前几笔的和冒充这一期的数）
        let system_cents = cell
            .and_then(|cell| cell.system_cents)
            .map(|cents| add_cents(system_before, cents))
            .transpose()?;
        let stored_cents = cell
            .and_then(|cell| cell.amount_cents)
            .map(|cents| add_cents(withheld_before, cents))
            .transpose()?;
        let agent_cents = if is_last {
            member.agent_tax_cents
        } else {
            None
        };
        let diff_cents = match (agent_cents, stored_cents) {
            (Some(agent), Some(stored)) => Some(
                agent
                    .checked_sub(stored)
                    .ok_or_else(|| AppError::message(OUT_OF_RANGE))?,
            ),
            _ => None,
        };
        rows.push(TaxCheckRow {
            employee_id: member.employee_id,
            employee_no: match employees.get(&member.employee_id) {
                Some(employee) => employee.input.employee_no.clone(),
                None => String::new(),
            },
            name: person.name,
            system_cents,
            stored_cents,
            agent_cents,
            diff_cents,
            overridden: cell.is_some_and(|cell| cell.origin == EntryOrigin::Override),
        });
    }
    let unresolved = rows
        .iter()
        .filter(|row| row.diff_cents.is_some_and(|diff| diff != 0))
        .count();
    Ok(TaxCheckView {
        month: period.month,
        tax_period: period.tax_period,
        siblings: earlier.months,
        rows,
        unresolved,
    })
}

/// 没录扣缴端税额的人的数量：面板汇总行"已录入扣缴端税额 N 人"、封账前的检查第 ⑤ 条都从这里数。
impl TaxCheckView {
    /// 计发的人里没录扣缴端税额的人数。本月后面还有同一税款所属期的月份时，扣缴端的数录在后一笔上，这里每一行都算没录——
    /// 封账前的检查只在本月是这一期最后一笔时才看它（存储与服务分册 4.8 第 6 条）。
    pub fn without_agent_tax(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.agent_cents.is_none())
            .count()
    }
}

// ---------- 录入扣缴端税额 ----------

/// 一条校验通过的扣缴端税额：这个人本月的名单行和要写的数。[`check_agent_figures`] 交出来、[`write_agent_figures`] 写进去，
/// 文件导入（WP19）在自己的事务里把两步连起来用。
pub(crate) struct CheckedFigure {
    /// 这个人本月的名单行（还在名单里、本月计发）。
    pub(crate) member: PayMember,
    /// 扣缴端算出的本期税额，单位"分"，不为负。
    pub(crate) cents: i64,
}

/// 一条还没校验完的扣缴端税额。
struct DraftFigure {
    person: Person,
    /// 这个人本月的名单行；不在名单里（没有行，或者已经移出）时是 `None`。
    member: Option<PayMember>,
    cents: i64,
}

/// 校验要录入的扣缴端税额（`set_agent_tax` 和文件导入共用同一段；存储与服务分册 4.7）。只读，不写。
///
/// 校验的顺序：
/// 1. 同一个人出现两次时后者为准（先定下要写的那一份，再校验它）；
/// 2. 这个月必须是它的税款所属期里**最后一个**工资月份（不含已作废的）——否则一句话拒绝，别的都不查；
/// 3. 每个员工在名单里、还在名单上、本月计发（不计发的人没有税额）；
/// 4. 每个税额不为负。
///
/// 第 3、4 条互不相干，问题一起带回去（[`AppError::Issues`]，`field` 是 [`FIELD_PERSON`] 或 [`FIELD_AMOUNT`]）；
/// 有任何一条就整批不写。一个都没传时返回空清单（调用方什么都不做）。
pub(crate) fn check_agent_figures(
    conn: &Connection,
    period: &PayPeriod,
    figures: &[(EmployeeId, i64)],
) -> Result<Vec<CheckedFigure>, AppError> {
    // 1. 同一个人出现两次时后者为准
    let mut unique: Vec<(EmployeeId, i64)> = Vec::with_capacity(figures.len());
    for &(employee, cents) in figures {
        match unique.iter_mut().find(|(known, _)| *known == employee) {
            Some((_, stored)) => *stored = cents,
            None => unique.push((employee, cents)),
        }
    }
    if unique.is_empty() {
        return Ok(Vec::new());
    }

    // 2. 这个月必须是这一期的最后一笔
    if let Some(later) = later_month_in_tax_period(conn, period)? {
        return Err(AppError::message(figures_belong_to_the_later_month(later)));
    }

    // 整月取一次档案和名单，在内存里查
    let employees = employees_by_id(conn)?;
    let members: HashMap<EmployeeId, PayMember> = repo::pay::pay_members(conn, period.id)?
        .into_iter()
        .map(|member| (member.employee_id, member))
        .collect();

    // 3. 每个员工在名单里、还在名单上、本月计发
    let month = period.month.display();
    let mut drafts: Vec<DraftFigure> = Vec::with_capacity(unique.len());
    let mut errors = Vec::new();
    for (employee, cents) in unique {
        let person = person_in(&employees, employee);
        let member = members
            .get(&employee)
            .filter(|member| member.active)
            .cloned();
        match &member {
            Some(found) if found.included => {}
            Some(_) => errors.push(DomainError::new(
                FIELD_PERSON,
                format!("{}本月不计发，不会有扣缴端的税额", person.label),
            )),
            None => errors.push(DomainError::new(
                FIELD_PERSON,
                format!("{}不在 {month} 的名单里，不能录入扣缴端税额", person.label),
            )),
        }
        drafts.push(DraftFigure {
            person,
            member,
            cents,
        });
    }
    // 4. 每个税额不为负
    for draft in &drafts {
        if draft.cents < 0 {
            errors.push(DomainError::new(
                FIELD_AMOUNT,
                format!("{}的扣缴端税额不能是负数", draft.person.label),
            ));
        }
    }
    if !errors.is_empty() {
        return Err(issues_of(errors));
    }
    Ok(drafts
        .into_iter()
        .filter_map(|draft| {
            draft.member.map(|member| CheckedFigure {
                member,
                cents: draft.cents,
            })
        })
        .collect())
}

/// 把校验通过的扣缴端税额写到名单行上：金额、录入的时间、操作人、来源。**不重算**——录入扣缴端的数不改变任何金额。
pub(crate) fn write_agent_figures(
    tx: &Transaction<'_>,
    at: &str,
    operator: &str,
    checked: &[CheckedFigure],
    source: AgentTaxSource,
) -> Result<usize, AppError> {
    for figure in checked {
        let mut updated = figure.member.clone();
        updated.agent_tax_cents = Some(figure.cents);
        updated.agent_tax_at = at.to_string();
        updated.agent_tax_by = operator.to_string();
        updated.agent_tax_source = source.code().to_string();
        repo::pay::update_pay_member(tx, &updated, at, operator)?;
    }
    Ok(checked.len())
}

/// 录入扣缴端税额的主体（存储与服务分册 4.7 `set_agent_tax`）。返回写入的人数。
///
/// 封账的拦截在外壳里（事务里第一件事），这里拿到的是编辑中的月份 `period`。校验见 [`check_agent_figures`]；全部通过才写，
/// 有一个问题就整批不写。写入后记一条日志（`tax_check` / `pay_period` / 月份："录入 2027-01 的扣缴端税额：N 人（手工录入）"）。
/// 一个都没传时什么都不做（不写、不记日志），返回 0。
pub(crate) fn set_agent_tax_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    period: &PayPeriod,
    figures: &[(EmployeeId, i64)],
    source: AgentTaxSource,
) -> Result<usize, AppError> {
    let Actor { at, operator } = *actor;
    let checked = check_agent_figures(tx, period, figures)?;
    let written = write_agent_figures(tx, at, operator, &checked, source)?;
    if written == 0 {
        return Ok(0);
    }
    audit_in(
        tx,
        at,
        operator,
        codes::audit::TAX_CHECK,
        codes::entity::PAY_PERIOD,
        &period.month.display(),
        format!(
            "录入 {} 的扣缴端税额：{} 人（{}）",
            period.month.display(),
            written,
            source.label()
        ),
    )?;
    Ok(written)
}

// ---------- 按扣缴端的数改 R ----------

/// 一个校验通过、等着改 R 的人：他本月的名单行和新的 R。
struct PlannedOverride {
    person: Person,
    member: PayMember,
    /// 新的 R = 扣缴端的数 − 同期前几笔实际扣掉的数之和（存下的 R − 税款差额）。
    new_cents: i64,
}

/// 按扣缴端的数改 R 的主体（存储与服务分册 4.7 `apply_agent_tax`）。返回改了几人（界面确认框列出这些人）。
///
/// 封账的拦截在外壳里（事务里第一件事），这里拿到的是编辑中的月份 `period`。校验的顺序：
/// 1. 本月是这一期的最后一笔（同录入，不含已作废的月份）；
/// 2. 同一期排在前面的月份都已封账；
/// 3. 每个指定的员工在名单里、还在名单上、本月计发、录了扣缴端税额；
/// 4. 新的 R = 扣缴端的数 − 同期前几笔实际扣掉的数之和，不能是负数。"实际扣掉的数"是存下的 R 减去挂在前几笔上的
///    税款差额（模块说明；和装配 `already_withheld_cents` 是同一个定义）——前几笔多扣的登记成"退还多扣的税款"之后，
///    这里才减得动、后一笔的 R 才不会是负数；前几笔少扣的登记成"补收少扣的税款"之后，这里才不会多扣。
///
/// 第 1、2 条不成立时一句话拒绝；第 3、4 条按人查，问题一起带回去（[`AppError::Issues`]，`field` 都是 [`FIELD_EMPLOYEES`]）。
/// **有任何一人不过就整批不写**。全部通过才逐人把 R 那一格改成扣缴端的数（`system_cents` 不动，`origin = override`），
/// 然后在同一个事务里重算整月（扣款合计、税后工资、工会经费、实发按改过的 R 重算），记一条日志（`tax_check` / `pay_entry` /
/// 月份："2027-01 按扣缴端的数修改了 N 人的代扣个人所得税（某某、某某）"）。一个都没选时什么都不做，返回 0。
pub(crate) fn apply_agent_tax_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
    employees: &[EmployeeId],
) -> Result<usize, AppError> {
    let Actor { at, operator } = *actor;
    // 同一个人出现两次只改一次
    let mut unique: Vec<EmployeeId> = Vec::with_capacity(employees.len());
    for employee in employees {
        if !unique.contains(employee) {
            unique.push(*employee);
        }
    }
    if unique.is_empty() {
        return Ok(0);
    }

    // 1. 本月是这一期的最后一笔
    if let Some(later) = later_month_in_tax_period(tx, period)? {
        return Err(AppError::message(overrides_belong_to_the_later_month(
            later,
        )));
    }

    // 2. 同一期排在前面的月份都已封账
    let still_open = open_earlier_months(tx, period)?;
    if !still_open.is_empty() {
        return Err(AppError::message(earlier_months_still_open(&still_open)));
    }

    // 3、4. 逐人校验。有任何一人不过就整批不写（这里只是收集，还没有动库）
    let tax_item = tax_item_id(tx)?;
    let earlier = earlier_payments_in_tax_period(tx, period, tax_item)?;
    let employees_known = employees_by_id(tx)?;
    let roster: HashMap<EmployeeId, PayMember> = repo::pay::pay_members(tx, period.id)?
        .into_iter()
        .map(|member| (member.employee_id, member))
        .collect();
    let month = period.month.display();
    let mut plan: Vec<PlannedOverride> = Vec::with_capacity(unique.len());
    let mut errors = Vec::new();
    for employee in unique {
        let person = person_in(&employees_known, employee);
        let member = roster.get(&employee).filter(|member| member.active);
        let member = match member {
            Some(found) if found.included => found.clone(),
            Some(_) => {
                errors.push(DomainError::new(
                    FIELD_EMPLOYEES,
                    format!(
                        "{}本月不计发，不会有扣缴端的税额，也不能按扣缴端的数改 R",
                        person.label
                    ),
                ));
                continue;
            }
            None => {
                errors.push(DomainError::new(
                    FIELD_EMPLOYEES,
                    format!(
                        "{}不在 {month} 的名单里，不能按扣缴端的数改 R",
                        person.label
                    ),
                ));
                continue;
            }
        };
        let Some(agent_cents) = member.agent_tax_cents else {
            errors.push(DomainError::new(
                FIELD_EMPLOYEES,
                format!(
                    "{}还没有录入扣缴端税额，不能按扣缴端的数改 R；请先录入",
                    person.label
                ),
            ));
            continue;
        };
        let (_, withheld_before) = sums_of(&earlier.cells, employee)?;
        let Some(new_cents) = agent_cents.checked_sub(withheld_before) else {
            return Err(AppError::message(OUT_OF_RANGE));
        };
        if new_cents < 0 {
            // 已封账的前几笔改不了，多扣的只能从后一笔的 R 里减，减不动就是负数：出路是补充口径 C 的税款差额
            errors.push(DomainError::new(
                FIELD_EMPLOYEES,
                format!(
                    "{}：扣缴端的数比同一税款所属期前几笔已经扣掉的还少，不能用，请先核对录入的数；\
                     确实多扣了，多扣的部分到「一次性发放与补差」登记一笔税款差额（退还多扣的税款，原月份选前几笔），\
                     登记之后再按扣缴端的数改 R",
                    person.label
                ),
            ));
            continue;
        }
        plan.push(PlannedOverride {
            person,
            member,
            new_cents,
        });
    }
    if !errors.is_empty() {
        return Err(issues_of(errors));
    }
    // 按名单的顺序写、按名单的顺序列进日志（同一期名册：部门的排序值，再按工号），不看点选的先后
    plan.sort_by(|left, right| {
        ctx.names
            .department_order(left.member.department_id)
            .cmp(&ctx.names.department_order(right.member.department_id))
            .then_with(|| left.person.employee_no.cmp(&right.person.employee_no))
    });

    // 写入：每个人找他「代扣个人所得税」那一格（没有就新建），生效的数换成新的 R，系统数不动，来源标成"改过的"
    let mut stored: HashMap<PayMemberId, PayEntry> = repo::pay::pay_entries(tx, period.id)?
        .into_iter()
        .filter(|entry| entry.item_id == tax_item)
        .map(|entry| (entry.member_id, entry))
        .collect();
    for item in &plan {
        match stored.remove(&item.member.id) {
            Some(mut entry) => {
                entry.amount_cents = Some(item.new_cents);
                entry.origin = EntryOrigin::Override;
                repo::pay::update_pay_entry(tx, &entry, at, operator)?;
            }
            None => {
                let mut entry = PayEntry {
                    id: PayEntryId(0),
                    member_id: item.member.id,
                    item_id: tax_item,
                    amount_cents: Some(item.new_cents),
                    system_cents: None,
                    text_value: String::new(),
                    origin: EntryOrigin::Override,
                };
                repo::pay::insert_pay_entry(tx, &mut entry, at, operator)?;
            }
        }
    }

    // 重算：扣款合计、税后工资、工会经费、实发按改过的 R 重算；改过的格保留，只刷新它的系统数
    recalculate_in(tx, at, ctx, period, operator)?;

    // 日志（不写金额）：不超过 3 人全列姓名，多了列前两个加"等"
    let names = if plan.len() <= NAMED_IN_FULL {
        plan.iter()
            .map(|item| item.person.name.as_str())
            .collect::<Vec<_>>()
            .join("、")
    } else {
        format!("{}、{}等", plan[0].person.name, plan[1].person.name)
    };
    audit_in(
        tx,
        at,
        operator,
        codes::audit::TAX_CHECK,
        codes::entity::PAY_ENTRY,
        &period.month.display(),
        format!(
            "{} 按扣缴端的数修改了 {} 人的代扣个人所得税（{names}）",
            period.month.display(),
            plan.len()
        ),
    )?;
    Ok(plan.len())
}

// ---------- 用例的外壳 ----------

impl HrService {
    /// 税额核对面板的数据（只读）：逐人列出系统数、生效的 R、扣缴端数和差额，数出还有几处差异没处理。已封账的月份也能看
    /// （事后查）。这个月还没建时报"还没有建立"。
    pub fn tax_check(&self, month: PayMonth) -> Result<TaxCheckView, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            let period = period_by_month(conn, month)?;
            tax_check_in(conn, &ctx, &period)
        })
    }

    /// 录入扣缴端算出的本期税额（存储与服务分册 4.7）：写到名单行上，不改任何金额、不重算。`figures` 是（员工编号，税额，
    /// 单位"分"），同一个人出现两次时后者为准；`source` 只用来记进名单行和日志。返回写入的人数，一个都没传时是 0。
    ///
    /// 只能对编辑中的月份（已封账、已作废的报那句固定的话）；本月必须是它的税款所属期里**最后一个**工资月份——同一期有几份
    /// 工资表时扣缴端给的是这一期合起来的数，录在后一笔上。每个人都要在名单里、本月计发，税额不能是负数；有一个问题就整批不写
    /// （[`AppError::Issues`]）。文件导入（WP19）的预览和写入共用同一段校验（本模块的 `check_agent_figures`、`write_agent_figures`）。
    pub fn set_agent_tax(
        &self,
        month: PayMonth,
        figures: &[(EmployeeId, i64)],
        source: AgentTaxSource,
    ) -> Result<usize, AppError> {
        self.transaction(|tx| {
            let period = period_by_month(tx, month)?;
            // 针对月份的写用例：事务里第一件事是封账的拦截
            ensure_editable(tx, period.id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            set_agent_tax_in(tx, &actor, &period, figures, source)
        })
    }

    /// 按扣缴端的数改 R（存储与服务分册 4.7）：对指定的每个人把「代扣个人所得税」改成扣缴端的数，系统数留着、格标成
    /// "改过的"，然后重算整月（实发等按改过的 R 重算）。返回改了几人（界面确认框列出这些人），一个都没选时是 0。
    ///
    /// 只能对编辑中的月份；本月必须是它的税款所属期的最后一笔，同一期排在前面的月份都要已封账；每个人都要在名单里、本月计发、
    /// 录了扣缴端税额；新的 R（= 扣缴端的数 − 同期前几笔实际扣掉的数之和，前几笔按"存下的 R − 税款差额"计）不能是负数。
    /// 有一人不过就整批不写（[`AppError::Issues`]）。要恢复系统数用 [`Self::clear_override`]。
    pub fn apply_agent_tax(
        &self,
        month: PayMonth,
        employees: &[EmployeeId],
    ) -> Result<usize, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let period = period_by_month(tx, month)?;
            // 针对月份的写用例：事务里第一件事是封账的拦截
            ensure_editable(tx, period.id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            apply_agent_tax_in(tx, &ctx, &actor, &period, employees)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hr_domain::dates::{YearMonth, parse_day};
    use hr_domain::model::EmployeeInput;
    use hr_domain::pay_model::{
        PayPeriodId, PayRule, PayRuleId, SalaryStandard, SalaryStandardId, StandardSource,
    };
    use hr_domain::pay_rule;

    /// 某张表里各行的（创建时间，修改时间），按编号排。模型上没有这两列，所以直接查。
    fn stamps_of(conn: &Connection, table: &str) -> Vec<(String, String)> {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT created_at, updated_at FROM {table} ORDER BY id"
            ))
            .expect("准备查询");
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("查询");
        rows.collect::<rusqlite::Result<Vec<_>>>().expect("读时间")
    }

    /// 服务打开的数据文件里，某张表各行的（创建时间，修改时间），按编号排。
    fn stamps(service: &HrService, table: &str) -> Vec<(String, String)> {
        service
            .read(|conn| Ok(stamps_of(conn, table)))
            .expect("读时间")
    }

    /// 某种操作、某类对象的操作日志：（时间，操作人），新的在前。
    fn audits(service: &HrService, action: &str, entity_type: &str) -> Vec<(String, String)> {
        service
            .read(|conn| {
                Ok(repo::system::audit_log(conn, None, 1000)?
                    .into_iter()
                    .filter(|entry| entry.action == action && entry.entity_type == entity_type)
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

    /// 某个月里某人的名单行的现值。
    fn member_now(service: &HrService, period: PayPeriodId, employee: EmployeeId) -> PayMember {
        service
            .read(|conn| Ok(repo::pay::pay_member_of(conn, period, employee)?.expect("在名单里")))
            .expect("取名单行")
    }

    /// 主体不读时钟（总纲 WP39）：演示数据在自己的事务里直接调 `_in` 主体，写进库里的修改时间、操作日志的时间、
    /// 计算时间都是调用方传进来的 `at`。时间故意取和"现在"差得很远的值——读了时钟一眼就能看出来。
    /// 主体是 crate 私有的，集成测试够不着，所以放在这里测（同 `entries.rs`、`periods.rs` 的那一条）。数据全部编造。
    #[test]
    fn bodies_take_their_time_from_the_caller_instead_of_the_clock() {
        const CREATED_AT: &str = "2015-06-01 08:09:10";
        const CALCULATED_AT: &str = "2015-06-03 10:11:12";
        const ENTERED_AT: &str = "2015-06-04 11:12:13";
        const APPLIED_AT: &str = "2015-06-05 12:13:14";
        const DEMO_BY: &str = "演示数据";
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_tax_check_at_{}",
            std::process::id()
        ));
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
                let mut new_employee = Employee::new(EmployeeInput {
                    employee_no: "T0092".to_string(),
                    name: "测试戊".to_string(),
                    id_number: "000000201506010092".to_string(),
                    company_entry_date: Some(entry_date),
                    first_entry_date: Some(entry_date),
                    employment_status: codes::status::ON_DUTY.to_string(),
                    ..EmployeeInput::default()
                });
                repo::employee::insert_employee(tx, &mut new_employee, created.at, DEMO_BY)?;
                // 年薪制 180,000.00（说明用的数）
                let mut standard = SalaryStandard {
                    id: SalaryStandardId(0),
                    employee_id: new_employee.id,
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
                Ok((period, new_employee.id))
            })
            .expect("建月份");

        // 显式的"计算"
        let calculated = Actor {
            at: CALCULATED_AT,
            operator: DEMO_BY,
        };
        service
            .transaction(|tx| {
                let ctx = Context::load(tx)?;
                crate::pay::entries::calculate_in(tx, &ctx, &calculated, &period)
            })
            .expect("计算");

        // 录入扣缴端税额：名单行的修改时间、录入时间和操作人、日志的时间都是这一次传进来的
        let entered = Actor {
            at: ENTERED_AT,
            operator: DEMO_BY,
        };
        let written = service
            .transaction(|tx| {
                set_agent_tax_in(
                    tx,
                    &entered,
                    &period,
                    &[(employee, 12_345)],
                    AgentTaxSource::Typed,
                )
            })
            .expect("录入扣缴端税额");
        assert_eq!(written, 1);
        let member = member_now(&service, period.id, employee);
        assert_eq!(member.agent_tax_cents, Some(12_345));
        assert_eq!(member.agent_tax_at, ENTERED_AT);
        assert_eq!(member.agent_tax_by, DEMO_BY);
        assert_eq!(member.agent_tax_source, "typed");
        assert_eq!(
            stamps(&service, "pay_member"),
            [(CREATED_AT.to_string(), ENTERED_AT.to_string())]
        );
        assert_eq!(
            audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD),
            [(ENTERED_AT.to_string(), DEMO_BY.to_string())]
        );
        // 录入不重算：计算时间还是计算那一次的
        assert_eq!(
            period_now(&service, month).calculated_at,
            Some(CALCULATED_AT.to_string())
        );

        // 按扣缴端的数改 R：格的修改时间、计算时间、日志的时间都是这一次传进来的
        let applied = Actor {
            at: APPLIED_AT,
            operator: DEMO_BY,
        };
        let changed = service
            .transaction(|tx| {
                let ctx = Context::load(tx)?;
                apply_agent_tax_in(tx, &ctx, &applied, &period, &[employee])
            })
            .expect("按扣缴端的数改 R");
        assert_eq!(changed, 1);
        assert_eq!(
            period_now(&service, month).calculated_at,
            Some(APPLIED_AT.to_string())
        );
        assert_eq!(
            audits(&service, codes::audit::TAX_CHECK, codes::entity::PAY_ENTRY),
            [(APPLIED_AT.to_string(), DEMO_BY.to_string())]
        );
        // 每一格（重算写下的公式格也在内）的修改时间都是这一次传进来的
        assert!(
            stamps(&service, "pay_entry")
                .iter()
                .all(|(_, updated_at)| updated_at == APPLIED_AT),
            "{:?}",
            stamps(&service, "pay_entry")
        );

        drop(service);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
