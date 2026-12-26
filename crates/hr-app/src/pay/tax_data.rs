//! 个税资料的用例（WP13）：专项附加扣除和其他扣除的记录（登记、修改、作废，日期段落在已封账月份时的提示），
//! 个税期初累计数（小向导的默认值、按年一次保存、保存后的提醒）（二期开发方案 3.1.8、3.1.9、3.6；存储与服务分册 4.4）。
//!
//! 一条扣除记录是"某人某一种扣除、每月扣多少、从哪一期扣到哪一期"，一个人同一种扣除的各段在时间上不能重叠；
//! 一条期初累计数是"某人某一年截至某一期的累计数"，一人一年一条。几条规矩：
//!
//! - **起止月份都是税款所属期**，不是工资月份（二期方案 5.4）：员工 6 月才报 3 月起的扣除，起始月就填 3 月，
//!   编辑中的月份按累计数自动少扣，不用改以前的月份。所以这里比的都是 [`TaxPeriod`]，不碰 `PayMonth`；
//! - **不锁输入的日期段**（二期方案 5.6，默认口径问题 28）：扣除记录的日期段可以落在已封账的月份——已封账月份存的金额
//!   不变、不重算，只有编辑中的月份按新的数据算。保存后这段日期落在某个已封账的税款所属期（那个月这个人在名单里，
//!   不计发也算——补扣本身不看计发），
//!   就返回"这段日期落在已封账的月份：……"（[`TRACEBACK_HINT`]），只提示、不拦。所以这里的写用例都不调封账拦截
//!   `ensure_editable`（它们不针对某个工资月份）；
//! - 不物理删除（红线 2）：扣除记录作废只标 `voided`，要原因。期初累计数没有作废——它不是流水，录错了直接改这一条；
//! - **期初累计数的每一行都过领域层的 [`tax::check_opening`]**：它返回的 `Err` 是不能保存的错误（有任何一行就是整批不写），
//!   `Ok(Some(..))` 是提醒、跟着 [`TaxOpeningReport`] 带给界面显示，不拦。它要的个税参数按"税款所属期 = 这一行截至的那一期"
//!   取，只取两个个税键、不走要取齐全部参数的 `pay_rule::resolve`（期初数是截至那一期的累计，核对税额要用那一期的税率表，
//!   不是现行的）；那一期取不到时用参考值拼参数照样调它——不调的话连"累计金额是负数"这三条也一并放过了
//!   （[`tax_params_for`]，总纲 3.6 第 3 轮修订）；
//! - 期初累计数的文件导入第 1 步不做（总纲 1.2）：`source` 一律写 `typed`；
//! - 每个写用例都记操作日志，摘要里不写金额（二期开发方案 1.5 第 6 条），扣除记录的对象编号是记录编号、期初累计数的是年度；
//! - 调用方提交上来的作废标记一律不采信（作废只走 `void_tax_deduction`），在校验之前就定好、校验和写入查的都是要存的那一份。
//!
//! 每个写用例拆成两层（存储与服务分册 3.1）：`HrService` 上的外壳只开事务、读一次时钟；`_in` 主体在调用方的事务里做事，
//! 时间和操作人由调用方用 [`Actor`] 传进来、自己不读时钟（总纲 WP39），演示数据在自己的事务里直接调它，走的才是和服务层
//! 一模一样的写入路径。

use std::collections::{HashMap, HashSet};

use hr_domain::DomainError;
use hr_domain::Issues;
use hr_domain::clock;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{Employee, EmployeeId};
use hr_domain::money;
use hr_domain::pay_model::{
    PayPeriodId, PayRule, PeriodStatus, TaxDeduction, TaxDeductionId, TaxOpening, TaxPeriod,
};
use hr_domain::pay_rule::{self, TaxParams, keys};
use hr_domain::tax;
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rusqlite::{Connection, Transaction};

use crate::HrService;
use crate::error::AppError;
use crate::pay::periods::Actor;
use crate::pay::view::{TaxDeductionRow, TaxOpeningDraft, TaxOpeningReport, TaxOpeningWarning};
use crate::pay::{audit_in, label_of};
use crate::service::{Context, check_dict};

// ---------- 常量 ----------

/// 扣除记录的日期段落在已封账的税款所属期时的追溯提示：二期方案 5.6 的原句。只提示、不拦（默认口径问题 28）。
pub const TRACEBACK_HINT: &str =
    "这段日期落在已封账的月份：已封账月份的工资不变，从当前编辑中的月份起按累计数补扣回来。";

/// 期初累计数的"累计已预扣税额比按累计收入算出来的还多"那条提醒是按参考值算出来的时候，文字后面加的一句
/// （总纲 3.6 第 3 轮修订）：工资规则里还没有设置截至那一期的个税参数，提醒对不对得上由使用者自己判断。
pub const REFERENCE_PARAMS_NOTE: &str =
    "（按参考的个税参数算的，工资规则里还没有设置截至那一期的个税参数）";

/// [`HrService::save_tax_deduction`] 被拒时（[`AppError::Issues`]）每一条问题的 `field`：表单上的人员一栏。
pub const FIELD_EMPLOYEE: &str = "employee";
/// 同上：扣除项目一栏。
pub const FIELD_KIND: &str = "kind";
/// 同上：每月金额一栏。
pub const FIELD_AMOUNT: &str = "amount";
/// 同上：起始的税款所属期一栏。
pub const FIELD_START_MONTH: &str = "start_month";
/// 同上：结束的税款所属期一栏。
pub const FIELD_END_MONTH: &str = "end_month";
/// [`HrService::save_tax_openings`] 被拒时，指不到具体哪一个人的那一条的 `field`（清单里的人不在档案里）。
/// 能指到人的每一条，`field` 是那个人的工号（总纲 3.6 第 2 轮修订，界面据此在人员表里选中他）。
pub const FIELD_TAX_OPENING: &str = "tax_opening";

/// 期初累计数的来源：手工录入。第 1 步只有这一种（文件导入不做，总纲 1.2）。
const OPENING_SOURCE_TYPED: &str = "typed";

/// 领域层"累计已预扣税额比按累计收入算出来的还多"那条提醒的文字里特有的几个字。只有这一条提醒依赖个税参数，
/// 参数取的是参考值时要注明；另一条（月份数是 0 而累计收入不为 0）和参数无关，不注明。
const TAX_COMPARISON_WARNING_MARK: &str = "还多";

/// 追溯提示后面多的一句：这一段的起始月不晚于期初累计数截至的那一期，那一段期初数里已经算过、不会再补扣
/// （存储与服务分册 3.4 第 4 步、第八节 C18）。`as_of_month` 是期初累计数截至的税款所属期。
pub fn inside_opening_hint(as_of_month: TaxPeriod) -> String {
    format!(
        "起始月不晚于 {} 的那一段期初数里已经算过，以扣缴端的数为准；要补请修改期初累计数",
        as_of_month.display()
    )
}

// ---------- 小件 ----------

/// 某个税款所属期是否落在这一条扣除记录的日期段里：起始不晚于这一期、截止（有的话）不早于这一期。不看作废标记。
fn range_contains(record: &TaxDeduction, month: TaxPeriod) -> bool {
    record.start_month <= month && record.end_month.is_none_or(|end_month| month <= end_month)
}

/// 这一条扣除记录在某个税款所属期是否生效：没作废，而且日期段覆盖这一期。
fn covers(record: &TaxDeduction, month: TaxPeriod) -> bool {
    !record.voided && range_contains(record, month)
}

/// 两条扣除记录的日期段是否重叠：一段的起始落在另一段的范围里，就是重叠。首尾相接（一条截止在 3 月、
/// 另一条自 4 月起）不算。截止为空表示一直有效，和后面任何一段都重叠。只比日期段、不看作废标记——
/// 调用方只把没作废的各段交给它。
fn overlaps(left: &TaxDeduction, right: &TaxDeduction) -> bool {
    range_contains(left, right.start_month) || range_contains(right, left.start_month)
}

/// 日志和提示里的一条日期段：`税款所属期 2026-03 至 2026-12`；只有一期时是 `税款所属期 2026-03`；
/// 没有截止时是 `税款所属期 2026-03 起一直有效`。不写金额。
fn describe_range(record: &TaxDeduction) -> String {
    let start = record.start_month.display();
    match record.end_month {
        Some(end_month) if end_month == record.start_month => format!("税款所属期 {start}"),
        Some(end_month) => format!("税款所属期 {start} 至 {}", end_month.display()),
        None => format!("税款所属期 {start} 起一直有效"),
    }
}

/// 重叠的那句话里说已有的一条：`在 2026-03 到 2026-12 已经有一条`；只有一期时是 `在 2026-03 已经有一条`；
/// 一直有效时是 `自 2026-03 起一直有效，已经有一条`。
fn existing_phrase(record: &TaxDeduction) -> String {
    let start = record.start_month.display();
    match record.end_month {
        Some(end_month) if end_month == record.start_month => format!("在 {start} 已经有一条"),
        Some(end_month) => format!("在 {start} 到 {} 已经有一条", end_month.display()),
        None => format!("自 {start} 起一直有效，已经有一条"),
    }
}

/// 重叠的那句话里说这次的这一段：`和这次的 2026-06 到 2027-05 重叠`；只有一期时是 `和这次的 2026-06 重叠`；
/// 一直有效时是 `和这次的自 2026-06 起一直有效的重叠`。
fn new_phrase(record: &TaxDeduction) -> String {
    let start = record.start_month.display();
    match record.end_month {
        Some(end_month) if end_month == record.start_month => format!("和这次的 {start} 重叠"),
        Some(end_month) => format!("和这次的 {start} 到 {} 重叠", end_month.display()),
        None => format!("和这次的自 {start} 起一直有效的重叠"),
    }
}

/// 服务层按入职日期估的任职受雇月份数（存储与服务分册 4.4 `tax_opening_drafts`，技术上的默认做法）：
/// 从"本纳税年度 1 月"和"最初入职月份"里晚的那个数到 `as_of_month`，入职晚于截至月份的是 0，
/// 不超过截至月份当年已经过的月份数。它只是小向导里的起点，保存时同样过领域层的 [`tax::check_opening`]。
///
/// 复职、中途离开过的人只能估个大概，以录入的数为准（存储与服务分册第八节 C19）。
pub(crate) fn estimated_months_employed(
    tax_year: i16,
    entry_month: Option<YearMonth>,
    as_of_month: TaxPeriod,
) -> u32 {
    // 1 月总是合法的月份，年份又只在 i16 里；真到了这里也按"估不出"给 0，不惊动使用者
    let Some(january) = YearMonth::new(tax_year, 1) else {
        return 0;
    };
    let as_of = as_of_month.0;
    let start = entry_month.map_or(january, |entry_month| entry_month.max(january));
    if start > as_of {
        return 0;
    }
    let counted = start.months_until(as_of) + 1;
    // 不超过截至月份当年已经过的月份数：截至月份不在这一年度时（向导里年份和截至月份还没对上）也不多估，
    // 对不上的事由保存时领域层的 `check_opening` 去报
    let cap = i32::from(as_of.month);
    counted.min(cap).max(0) as u32
}

/// 日志和提示里指这个人：`某（工号）`；档案找不到时是"员工编号 N（档案不存在）"。
fn person_label(employee: Option<&Employee>, employee_id: EmployeeId) -> String {
    employee.map_or_else(
        || format!("员工编号 {}（档案不存在）", employee_id.0),
        |employee| label_of(&employee.input.employee_no, &employee.input.name),
    )
}

/// 一份只有一条问题的校验结果。
fn one_issue(error: DomainError) -> AppError {
    let mut issues = Issues::new();
    issues.errors.push(error);
    AppError::Issues(issues)
}

/// 期初累计数被拒时按人报的一条问题：`field` 是这个人的工号、文字前面带"某（工号）："（总纲 3.6 第 2 轮修订，
/// 界面据此在人员表里选中他）。文字来自领域层的 [`tax::check_opening`]，这里不另拼一句。
///
/// `DomainError.field` 的类型是 `&'static str`，而工号是库里的数据，只能让它活得和程序一样久（`String::leak`）：
/// 一次被拒的保存最多漏掉"出错的人数"个工号那么长的几十个字节，不在任何循环里，可以接受。
fn issue_of(employee: &Employee, message: impl std::fmt::Display) -> DomainError {
    DomainError {
        field: Some(employee.input.employee_no.clone().leak()),
        message: format!(
            "{}：{message}",
            label_of(&employee.input.employee_no, &employee.input.name)
        ),
    }
}

/// 期初累计数保存后带给界面的一条提醒：文字前面带"某（工号）："（界面逐条原样显示，界面分册 2.3.2）。
/// "比按累计收入算出来的还多"那条是按参考值算的时候，后面注明（[`REFERENCE_PARAMS_NOTE`]）。
fn opening_warning_of(
    employee: &Employee,
    warning: &DomainError,
    by_reference: bool,
) -> TaxOpeningWarning {
    let note = if by_reference && warning.message.contains(TAX_COMPARISON_WARNING_MARK) {
        REFERENCE_PARAMS_NOTE
    } else {
        ""
    };
    TaxOpeningWarning {
        employee: employee.id,
        employee_no: employee.input.employee_no.clone(),
        name: employee.input.name.clone(),
        message: format!(
            "{}：{}{note}",
            label_of(&employee.input.employee_no, &employee.input.name),
            warning.message
        ),
    }
}

// ---------- 期初累计数用的个税参数 ----------

/// 某一期之后（含）的一版参数的值文本：那一期取得到、校验也过得去就用库里的那一版；取不到（没有版本，或者版本解析不出来）
/// 就用参考值（"按现行……填入"用的那一个）。返回值文本和"是不是参考值"。
///
/// 取到的版本再校验一遍，是因为库里存的值可能是没校验就存进去的（或者被改过）；参考值和 `pay_rule::resolve` 取的是同一个
/// `default_value`，正式库里使用者没点"填入"之前也有参考值可用。
fn value_at<'a>(
    rules: &'a [PayRule],
    key: &'static str,
    month: TaxPeriod,
) -> Result<(&'a str, bool), AppError> {
    if let Some(rule) = pay_rule::effective(rules, key, month.0)
        && pay_rule::validate_rule(key, rule.value_text.trim()).is_ok()
    {
        return Ok((rule.value_text.trim(), false));
    }
    pay_rule::default_value(key)
        .map(|value| (value, true))
        .ok_or_else(|| AppError::message(format!("参数「{key}」没有参考值（程序的问题）")))
}

/// 核对一期期初累计数要用的个税参数（总纲 3.6 `save_tax_openings`）：按税款所属期 = `month` 只取 `tax.basic_deduction`、
/// `tax.withholding_table` 两个键，各过 [`pay_rule::validate_rule`] 再解析；**不走**要取齐全部参数的 [`pay_rule::resolve`]——
/// 它要十几个键齐全，缺一个无关的工资规则也会让期初累计数录不进去。返回参数和"是不是有哪一个键用了参考值"。
///
/// 有一个键用了参考值时，"比按累计算的还多"那条提醒就是按参考值算的，文字后面要注明（存储与服务分册 4.4 第 3 条）。
fn tax_params_for(rules: &[PayRule], month: TaxPeriod) -> Result<(TaxParams, bool), AppError> {
    let (basic_text, basic_by_reference) = value_at(rules, keys::BASIC_DEDUCTION, month)?;
    let (table_text, table_by_reference) = value_at(rules, keys::WITHHOLDING_TABLE, month)?;
    // 上面校验过，这里的解析只是把文本变成数；真解析不了也是程序的问题（参考值自己就不过校验）
    let basic_deduction_cents = money::parse_cents(basic_text)
        .ok()
        .flatten()
        .ok_or_else(|| AppError::message("减除费用标准的值读不出来（程序的问题）"))?;
    let table = pay_rule::parse_withholding_table(table_text)?;
    Ok((
        TaxParams {
            basic_deduction_cents,
            table,
        },
        basic_by_reference || table_by_reference,
    ))
}

// ---------- 扣除记录的提示 ----------

/// 某个月这个人还在不在名单里（"重新取名单"后移出的不算），**不计发也算在**。
///
/// 和装配个税累计数时的条件是同一个：`input.rs` 的 3.4 第 2、4 步用的名单只滤掉已移出的，不计发的月份照样数任职月份、
/// 累计应扣的扣除。两处要一起改；那个文件不归本包，所以这里先各写一份、互相指着。
fn in_roster_of(
    conn: &Connection,
    period_id: PayPeriodId,
    employee: EmployeeId,
) -> Result<bool, AppError> {
    Ok(repo::pay::pay_member_of(conn, period_id, employee)?.is_some_and(|member| member.active))
}

/// 这条扣除记录的日期段落在已封账的月份里时给出的追溯提示（只提示、不拦，二期方案 5.6）。
///
/// 只看已封账、这个人在名单里的月份——**不计发也算**（存储与服务分册 4.4 的条件只有"已封账的工资月份""税款所属期落在这一段里"
/// "晚于期初累计数的截至月份"，没有"计发"）。补扣本身就不看计发：装配个税累计数时，人在名单里的已封账月份——不论计不计发——
/// 都把那一期应扣的月合计累计进去（`input.rs` 的 3.4 第 4 步，"不计发的月份也算"），编辑中的月份照样补扣；借调、停薪留职、
/// 长期病假期间补报扣除的人就是这种情形，提示不能缺（[`in_roster_of`] 和那里是同一个条件）。
/// 落在已封账月份的税款所属期晚于这个人那一年期初累计数的截至月份时，那几个月少扣的靠编辑中的月份按累计数补回来——
/// 给二期方案 5.6 的那句；不晚于截至月份的那一段期初数里已经算过、不会补扣（存储与服务分册 3.4 第 4 步），这一段的起始月
/// 又落在截至月份之前（含）时，再多一句 [`inside_opening_hint`]，免得使用者以为那几个月也会补。
fn deduction_traceback_hints(
    conn: &Connection,
    record: &TaxDeduction,
) -> Result<Vec<String>, AppError> {
    let mut caught_up = false;
    let mut opening_as_of: Option<TaxPeriod> = None;
    for period in repo::pay::pay_periods(conn)? {
        if period.status != PeriodStatus::Closed
            || !covers(record, period.tax_period)
            || !in_roster_of(conn, period.id, record.employee_id)?
        {
            continue;
        }
        let year = period.tax_period.tax_year();
        let as_of = repo::pay::tax_opening(conn, record.employee_id, year)?
            .map(|opening| opening.as_of_month)
            // 期初数的截至月份不在它自己的年度里是填错了（保存时被拦，这里是坏数据），不拿它当"已经算到的那一期"
            .filter(|as_of_month| as_of_month.tax_year() == year);
        if let Some(as_of_month) = as_of {
            // 这一段的起始月落在期初数覆盖的范围里：那一段期初数里已经算过。几年度都有期初数时取最晚的一期
            if record.start_month <= as_of_month {
                opening_as_of =
                    Some(opening_as_of.map_or(as_of_month, |latest| latest.max(as_of_month)));
            }
            // 这一期期初数里已经算过，不靠编辑中的月份补
            if period.tax_period <= as_of_month {
                continue;
            }
        }
        caught_up = true;
    }
    if !caught_up {
        return Ok(Vec::new());
    }
    let mut hints = vec![TRACEBACK_HINT.to_string()];
    if let Some(as_of_month) = opening_as_of {
        hints.push(inside_opening_hint(as_of_month));
    }
    Ok(hints)
}

/// 每月金额超过这一种扣除的参考标准时的提醒（只提醒、不拦）：标准只是录入时的参考、不是上限（大病医疗据实扣除、租金分城市），
/// 所以由服务层在保存时对照 [`keys::DEDUCTION_STANDARDS`] 里这一种的数，超了就带一句回去。
///
/// 标准按这条记录**起始的税款所属期**取那一期有效的一版；那一期没有版本、版本读不出来、或者这一种没有每月的标准
/// （`monthly` 是空的）时不比、不提醒——它只是提示，不能因为参考标准没填就说人家填错了。
fn reference_standard_hints(
    conn: &Connection,
    record: &TaxDeduction,
    kind_name: &str,
) -> Result<Vec<String>, AppError> {
    let rules = repo::pay::pay_rules(conn)?;
    let Some(rule) = pay_rule::effective(&rules, keys::DEDUCTION_STANDARDS, record.start_month.0)
    else {
        return Ok(Vec::new());
    };
    let Ok(standards) = pay_rule::parse_deduction_standards(rule.value_text.trim()) else {
        return Ok(Vec::new());
    };
    let Some(standard_cents) = standards
        .iter()
        .find(|standard| standard.kind == record.kind)
        .and_then(|standard| standard.monthly_cents)
    else {
        return Ok(Vec::new());
    };
    if record.amount_cents <= standard_cents {
        return Ok(Vec::new());
    }
    Ok(vec![format!(
        "「{kind_name}」的现行参考标准是每月 {} 元，你填的是 {} 元，请核对",
        money::format_cents(standard_cents),
        money::format_cents(record.amount_cents)
    )])
}

// ---------- 用例的主体（在调用方的事务里；演示数据在自己的事务里直接调） ----------

/// 登记或修改一条扣除记录的主体（存储与服务分册 4.4 `save_tax_deduction`）。`record.id` 是 0 就是新增，
/// 保存后编号回填；被拒时什么都不写，传进来的 `record` 也不变。返回保存后的提示（可空）：追溯提示在前、超过参考标准的提醒在后。
///
/// 校验的顺序：
/// 1. 员工存在而且没作废（[`FIELD_EMPLOYEE`]）；修改时这一条要在库里、没作废、还是同一个人的；
/// 2. 扣除项目是「扣除项目」字典里启用的取值（[`FIELD_KIND`]）；
/// 3. 每月金额不为负（[`FIELD_AMOUNT`]）；
/// 4. 有截止时截止不早于起始（[`FIELD_END_MONTH`]，都是税款所属期）；
/// 5. 和这个人同一种扣除的其余各段（没作废的）不重叠——新的这一段从中间伸进已有的一段时问题记在起始月份上
///    （[`FIELD_START_MONTH`]），从前面伸进去时记在结束月份上（[`FIELD_END_MONTH`]）；首尾相接不算重叠。
///
/// 第 1～5 条都报 [`AppError::Issues`]，界面按字段就地提示。
pub(crate) fn save_tax_deduction_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    record: &mut TaxDeduction,
) -> Result<Vec<String>, AppError> {
    let Actor { at, operator } = *actor;

    // 1. 员工
    let employee = repo::employee::employee(tx, record.employee_id)?;
    let Some(employee) = employee.filter(|employee| !employee.voided) else {
        return Err(one_issue(DomainError::new(
            FIELD_EMPLOYEE,
            "请选择一名没有作废的员工",
        )));
    };

    // 修改：这一条要在库里、没作废、还是同一个人的（所属员工不改）
    let stored = if record.id.0 == 0 {
        None
    } else {
        match repo::pay::tax_deduction(tx, record.id)? {
            None => {
                return Err(AppError::message(
                    "要修改的这条扣除记录在数据文件里找不到了，请关掉对话框重新打开",
                ));
            }
            Some(stored) if stored.voided => {
                return Err(AppError::message("这条扣除记录已经作废，不能再修改"));
            }
            Some(stored) if stored.employee_id != employee.id => {
                return Err(AppError::message(
                    "修改时不能把扣除记录换成另一个人；要给别人登记请用「新增」",
                ));
            }
            Some(stored) => Some(stored),
        }
    };

    // 规范化：先造好要存的那一份，后面的校验和写入都查它。作废标记一律不采信（作废只走 `void_tax_deduction`）：
    // 重叠只和没作废的各段比，拿 `voided = true` 的那一份去存，等于把一条作废的记录当现行留着
    let mut saved = record.clone();
    saved.employee_id = employee.id;
    saved.voided = false;
    saved.kind = saved.kind.trim().to_string();

    // 2. 扣除项目
    if saved.kind.is_empty() {
        return Err(one_issue(DomainError::new(FIELD_KIND, "请选择扣除项目")));
    }
    let mut issues = Issues::new();
    check_dict(
        ctx,
        &mut issues,
        FIELD_KIND,
        codes::dict::DEDUCTION_KIND,
        Some(&saved.kind),
    );
    if !issues.errors.is_empty() {
        return Err(AppError::Issues(issues));
    }
    // 光在字典里还不够，还要是启用的：停用了的取值下拉框里选不到，新的记录不该再用它（已有的记录照旧显示）
    let Some(kind_item) = ctx
        .names
        .items(codes::dict::DEDUCTION_KIND)
        .into_iter()
        .find(|item| item.code == saved.kind)
    else {
        // 上面 `check_dict` 刚查过它在字典里；真走到这里只能是没有取值的空字典（程序的问题）
        return Err(AppError::message(
            "扣除项目的字典读不出来，请关掉对话框重新打开",
        ));
    };
    if !kind_item.enabled {
        return Err(one_issue(DomainError::new(
            FIELD_KIND,
            format!("「{}」已经停用，请重新选择", kind_item.name),
        )));
    }

    // 3. 每月金额
    if saved.amount_cents < 0 {
        return Err(one_issue(DomainError::new(
            FIELD_AMOUNT,
            "每月金额不能是负数",
        )));
    }

    // 4. 截止不早于起始
    if saved
        .end_month
        .is_some_and(|end_month| end_month < saved.start_month)
    {
        return Err(one_issue(DomainError::new(
            FIELD_END_MONTH,
            "结束月份不能早于起始月份",
        )));
    }

    // 5. 和这个人同一种扣除的其余各段不重叠
    let mut others = repo::pay::tax_deductions(tx, Some(employee.id), false)?;
    others.retain(|other| other.id != saved.id && other.kind == saved.kind);
    if let Some(existing) = others.iter().find(|other| overlaps(other, &saved)) {
        // 新的一段从前面伸进已有的一段（它的起始在已有那一段之前）时，要改的通常是这次的截止月份
        let reaches_in_from_before = saved.start_month < existing.start_month;
        return Err(one_issue(DomainError::new(
            if reaches_in_from_before {
                FIELD_END_MONTH
            } else {
                FIELD_START_MONTH
            },
            format!(
                "{}的「{}」{}，{}；请把这次的起止月份改到空着的月份，或者先作废原来那一条",
                label_of(&employee.input.employee_no, &employee.input.name),
                kind_item.name,
                existing_phrase(existing),
                new_phrase(&saved)
            ),
        )));
    }

    // 6. 写入
    let is_new = stored.is_none();
    if is_new {
        // 不重叠查过之后同一个人同一种扣除同一个月起始不会再有第二条，这里只是把"已经有一条一样的"翻译出来
        repo::pay::insert_tax_deduction(tx, &mut saved, at, operator).map_err(|error| {
            if error.is_unique_violation() {
                AppError::message(format!(
                    "{}的「{}」在 {} 已经有一条",
                    label_of(&employee.input.employee_no, &employee.input.name),
                    kind_item.name,
                    saved.start_month.display()
                ))
            } else {
                AppError::Storage(error)
            }
        })?;
    } else {
        repo::pay::update_tax_deduction(tx, &saved, at, operator)?;
    }
    *record = saved;

    // 7. 日志（不写金额）
    audit_in(
        tx,
        at,
        operator,
        if is_new {
            codes::audit::REGISTER
        } else {
            codes::audit::MODIFY
        },
        codes::entity::TAX_DEDUCTION,
        &record.id.to_string(),
        format!(
            "{} {}的扣除：{}，{}",
            if is_new { "登记" } else { "修改" },
            label_of(&employee.input.employee_no, &employee.input.name),
            kind_item.name,
            describe_range(record)
        ),
    )?;

    // 8. 提示：追溯在前、参考标准在后
    let mut hints = deduction_traceback_hints(tx, record)?;
    hints.extend(reference_standard_hints(tx, record, &kind_item.name)?);
    Ok(hints)
}

/// 作废一条扣除记录的主体（存储与服务分册 4.4 `void_tax_deduction`）：只标 `voided`，不删除。
///
/// 校验的顺序：原因非空 → 这一条存在而且没作废。
pub(crate) fn void_tax_deduction_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    id: TaxDeductionId,
    reason: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message(
            "作废扣除记录要填写原因，原因会记进操作日志",
        ));
    }
    let Some(target) = repo::pay::tax_deduction(tx, id)? else {
        return Err(AppError::message(
            "要作废的这条扣除记录在数据文件里找不到了，请关掉对话框重新打开",
        ));
    };
    if target.voided {
        return Err(AppError::message("这条扣除记录已经作废"));
    }
    repo::pay::void_tax_deduction(tx, id, at, operator)?;

    let who = repo::employee::employee(tx, target.employee_id)?;
    let label = person_label(who.as_ref(), target.employee_id);
    audit_in(
        tx,
        at,
        operator,
        codes::audit::VOID,
        codes::entity::TAX_DEDUCTION,
        &id.to_string(),
        format!(
            "作废 {label}的扣除：{}，{}；原因：{reason}",
            ctx.names.dict(codes::dict::DEDUCTION_KIND, &target.kind),
            describe_range(&target)
        ),
    )
}

// ---------- 只读 ----------

/// 扣除记录列表的行（`tax_deductions`）：含作废的，按员工、起始月份排列。工号、姓名、部门在这里翻译好，
/// 部门取档案上现在的；档案已作废的人也在清单里（他的记录还要能看）。
fn tax_deduction_rows_in(
    conn: &Connection,
    ctx: &Context,
    employee: Option<EmployeeId>,
) -> Result<Vec<TaxDeductionRow>, AppError> {
    // 一次读出全部员工（含作废的）在内存里查，不做"每一条查一遍"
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
    let mut rows = Vec::new();
    for record in repo::pay::tax_deductions(conn, employee, true)? {
        // 这一条有外键指到员工，正常不会走到"档案不存在"；真走到了也要让人认得出是哪一行
        let (employee_no, name, department) = match employees.get(&record.employee_id) {
            Some(employee) => (
                employee.input.employee_no.clone(),
                employee.input.name.clone(),
                ctx.names.department_name(employee.input.department_id),
            ),
            None => (
                String::new(),
                format!("（员工编号 {} 的档案不存在）", record.employee_id.0),
                String::new(),
            ),
        };
        rows.push(TaxDeductionRow {
            record,
            employee_no,
            name,
            department,
        });
    }
    Ok(rows)
}

/// 期初累计数小向导的默认值（`tax_opening_drafts`，存储与服务分册 4.4）：每个没作废的员工一条，按工号排列；
/// 工号、姓名、部门在这里翻译好，`recorded` 是这一年有没有他这一条，任职受雇月份数按 [`estimated_months_employed`] 估。
fn opening_drafts_in(
    conn: &Connection,
    ctx: &Context,
    tax_year: i16,
    as_of_month: TaxPeriod,
) -> Result<Vec<TaxOpeningDraft>, AppError> {
    let recorded: HashSet<EmployeeId> = repo::pay::tax_openings(conn, tax_year)?
        .into_iter()
        .map(|opening| opening.employee_id)
        .collect();
    let mut drafts = Vec::new();
    for employee in repo::employee::employees(conn, &EmployeeQuery::default())? {
        // 最初入职日期取 first_entry_date，没有时取 company_entry_date（同 [`crate::pay::Timeline`] 的做法）
        let entry_month = employee
            .input
            .first_entry_date
            .or(employee.input.company_entry_date)
            .map(YearMonth::of);
        drafts.push(TaxOpeningDraft {
            employee: employee.id,
            employee_no: employee.input.employee_no.clone(),
            name: employee.input.name.clone(),
            department: ctx.names.department_name(employee.input.department_id),
            months_employed_default: estimated_months_employed(tax_year, entry_month, as_of_month),
            recorded: recorded.contains(&employee.id),
        });
    }
    Ok(drafts)
}

// ---------- 期初累计数的主体 ----------

/// 期初累计数按年一次保存的主体（存储与服务分册 4.4 `save_tax_openings`）。清单里没有的人不动；清单里同一个员工出现两次时
/// 后者为准。返回写入几人和提醒。
///
/// 校验的顺序（每一行；有任何一行是错误就整批不写）：
/// 1. 员工存在而且没作废；
/// 2. [`tax::check_opening`] 返回 `Err` 的是不能保存的错误，文字来自领域层（截至月份不在这一年度、任职受雇月份数超过截至月份
///    当年过的月份数、有一项累计金额是负数）；返回 `Ok(Some(..))` 的是提醒，保存之后带给界面。
///
/// 被拒时是 [`AppError::Issues`]：每一条的 `field` 是那个人的工号、文字前面带"某（工号）："（总纲 3.6 第 2 轮修订）。
/// 纳税年度以参数 `tax_year` 为准、来源一律写 `typed`，都不采信调用方填的；编号在写入时按库里有没有这一条来定。
/// 清单是空的就什么都不做（也不记日志——没有东西被保存）。
pub(crate) fn save_tax_openings_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    tax_year: i16,
    rows: Vec<TaxOpening>,
) -> Result<TaxOpeningReport, AppError> {
    let Actor { at, operator } = *actor;

    // 清单里同一个员工出现两次时后者为准（位置按第一次出现的算）
    let mut unique: Vec<TaxOpening> = Vec::with_capacity(rows.len());
    let mut positions: HashMap<EmployeeId, usize> = HashMap::new();
    for row in rows {
        match positions.get(&row.employee_id) {
            Some(index) => unique[*index] = row,
            None => {
                positions.insert(row.employee_id, unique.len());
                unique.push(row);
            }
        }
    }
    if unique.is_empty() {
        return Ok(TaxOpeningReport {
            written: 0,
            warnings: Vec::new(),
        });
    }

    // 每一期的个税参数只取一次（向导里各行的截至月份通常相同）
    let rules = repo::pay::pay_rules(tx)?;
    let mut params_by_month: HashMap<TaxPeriod, (TaxParams, bool)> = HashMap::new();
    let mut issues = Issues::new();
    let mut warnings = Vec::new();
    let mut prepared = Vec::with_capacity(unique.len());
    for mut row in unique {
        row.tax_year = tax_year;
        row.source = OPENING_SOURCE_TYPED.to_string();
        let employee = match repo::employee::employee(tx, row.employee_id)? {
            Some(employee) if !employee.voided => employee,
            Some(employee) => {
                issues.errors.push(issue_of(
                    &employee,
                    "档案已经作废，不能再登记期初累计数；请把这个人从清单里去掉",
                ));
                continue;
            }
            None => {
                issues.errors.push(DomainError {
                    // 档案不在，工号也就无从得知：这一条指不到人，用统一的字段名
                    field: Some(FIELD_TAX_OPENING),
                    message: format!(
                        "{}：不能登记期初累计数；请把这个人从清单里去掉",
                        person_label(None, row.employee_id)
                    ),
                });
                continue;
            }
        };
        let (params, by_reference) = match params_by_month.get(&row.as_of_month) {
            Some(found) => found.clone(),
            None => {
                let found = tax_params_for(&rules, row.as_of_month)?;
                params_by_month.insert(row.as_of_month, found.clone());
                found
            }
        };
        match tax::check_opening(&row, &params) {
            // 不能保存的错误先记下、接着查下一行（几个人同时出错就是几条），写库留到全部查完之后
            Err(error) => issues.errors.push(issue_of(&employee, &error.message)),
            Ok(Some(warning)) => {
                warnings.push(opening_warning_of(&employee, &warning, by_reference));
                prepared.push(row);
            }
            Ok(None) => prepared.push(row),
        }
    }
    // 有任何一行是错误就整批不写（上面只是收集，还没有动库）
    if !issues.errors.is_empty() {
        return Err(AppError::Issues(issues));
    }

    for row in &mut prepared {
        match repo::pay::tax_opening(tx, row.employee_id, tax_year)? {
            Some(existing) => {
                row.id = existing.id;
                repo::pay::update_tax_opening(tx, row, at, operator)?;
            }
            None => repo::pay::insert_tax_opening(tx, row, at, operator)?,
        }
    }
    // 日志：只写年度和人数（录入；第 1 步没有导入），不写金额
    if !prepared.is_empty() {
        audit_in(
            tx,
            at,
            operator,
            codes::audit::MODIFY,
            codes::entity::TAX_OPENING,
            &tax_year.to_string(),
            format!(
                "保存 {tax_year} 年度个税期初累计数：{} 人（录入）",
                prepared.len()
            ),
        )?;
    }

    Ok(TaxOpeningReport {
        written: prepared.len(),
        warnings,
    })
}

// ---------- 用例的外壳 ----------

impl HrService {
    /// 扣除记录列表：`employee` 给了就只列这个人的，没给列所有人的。含作废的，按员工、起始月份排列；
    /// 每一行带着工号、姓名、部门名称。只读。
    pub fn tax_deductions(
        &self,
        employee: Option<EmployeeId>,
    ) -> Result<Vec<TaxDeductionRow>, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            tax_deduction_rows_in(conn, &ctx, employee)
        })
    }

    /// 登记或修改一条扣除记录：`record.id` 是 0 就是新增，保存后编号回填。返回保存后的提示（可空）：这一段的日期落在
    /// 已封账的税款所属期时是二期方案 5.6 的那句追溯提示；每月金额超过参考标准时是提醒——都只提示、不拦，
    /// 已封账月份存的金额不变。
    ///
    /// 不针对某个工资月份，不受封账拦截。
    pub fn save_tax_deduction(&self, record: &mut TaxDeduction) -> Result<Vec<String>, AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            let ctx = Context::load(tx)?;
            save_tax_deduction_in(tx, &ctx, &actor, record)
        })
    }

    /// 作废一条扣除记录（要原因，记进操作日志）。只标作废、不删除；已封账月份存的金额不变。
    pub fn void_tax_deduction(&self, id: TaxDeductionId, reason: &str) -> Result<(), AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            let ctx = Context::load(tx)?;
            void_tax_deduction_in(tx, &ctx, &actor, id, reason)
        })
    }

    /// 某个纳税年度的全部期初累计数，按员工编号排列。只读。
    pub fn tax_openings(&self, tax_year: i16) -> Result<Vec<TaxOpening>, AppError> {
        self.read(|conn| Ok(repo::pay::tax_openings(conn, tax_year)?))
    }

    /// 期初累计数小向导的默认值：每个没作废的员工一条（工号、姓名、部门、估出来的任职受雇月份数、这一年是不是已经录过）。
    /// 只读；它只是起点，保存时同样过领域层的校验。
    pub fn tax_opening_drafts(
        &self,
        tax_year: i16,
        as_of_month: TaxPeriod,
    ) -> Result<Vec<TaxOpeningDraft>, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            opening_drafts_in(conn, &ctx, tax_year, as_of_month)
        })
    }

    /// 一次保存一年的期初累计数：清单里没有的人不动；清单里同一个员工出现两次时后者为准。返回写入几人和提醒
    /// （领域层 [`tax::check_opening`] 觉得要核对的，不拦）。
    ///
    /// 有一行是错误（截至月份不在这一年度、月份数超过、累计金额为负……）就整批不写，报 [`AppError::Issues`]：
    /// 每一条的 `field` 是那个人的工号、文字前面带"某（工号）："。核对用的个税参数按每一行截至的那一期取，那一期取不到时
    /// 用参考值照样核对，按参考值算出来的提醒文字后面注明。不针对某个工资月份，不受封账拦截。
    pub fn save_tax_openings(
        &self,
        tax_year: i16,
        rows: Vec<TaxOpening>,
    ) -> Result<TaxOpeningReport, AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            save_tax_openings_in(tx, &actor, tax_year, rows)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn period(text: &str) -> TaxPeriod {
        TaxPeriod::parse(text).expect("测试税款所属期有效")
    }

    /// 一条扣除记录的"形状"：起、止、是否作废。
    fn record(start: &str, end: Option<&str>, voided: bool) -> TaxDeduction {
        TaxDeduction {
            id: TaxDeductionId(0),
            employee_id: EmployeeId(1),
            kind: "other".to_string(),
            amount_cents: 0,
            start_month: period(start),
            end_month: end.map(period),
            note: String::new(),
            voided,
        }
    }

    #[test]
    fn overlapping_ranges_overlap_in_every_direction_but_touching_ones_do_not() {
        let existing = record("2026-03", Some("2026-12"), false);
        // 新的一段从中间起、从前面伸进来、整个包住已有的一段、同一个月起
        assert!(overlaps(
            &existing,
            &record("2026-06", Some("2027-05"), false)
        ));
        assert!(overlaps(
            &existing,
            &record("2026-01", Some("2026-03"), false)
        ));
        assert!(overlaps(&existing, &record("2026-01", None, false)));
        assert!(overlaps(
            &existing,
            &record("2026-03", Some("2026-03"), false)
        ));
        // 首尾相接不算
        assert!(!overlaps(
            &existing,
            &record("2026-01", Some("2026-02"), false)
        ));
        assert!(!overlaps(&existing, &record("2027-01", None, false)));
        // 作废标记由调用方先滤掉，这里只比日期段；而"某一期是否生效"要看作废
        assert!(overlaps(
            &existing,
            &record("2026-06", Some("2026-07"), true)
        ));
        assert!(!covers(
            &record("2026-06", Some("2026-07"), true),
            period("2026-06")
        ));
        // 已有的那一条一直有效：之后起的都重叠
        let open_ended = record("2026-03", None, false);
        assert!(overlaps(&open_ended, &record("2027-05", None, false)));
        assert!(!overlaps(
            &open_ended,
            &record("2026-01", Some("2026-02"), false)
        ));
    }

    #[test]
    fn estimated_months_count_from_the_later_of_january_and_the_entry_month() {
        let as_of = period("2027-05");
        // 1 月（或更早）入职、截至 5 月：5；3 月入职：3；5 月入职：1；入职晚于截至月份：0
        assert_eq!(
            estimated_months_employed(2027, Some(ym("2027-01")), as_of),
            5
        );
        assert_eq!(
            estimated_months_employed(2027, Some(ym("2020-01")), as_of),
            5
        );
        assert_eq!(
            estimated_months_employed(2027, Some(ym("2027-03")), as_of),
            3
        );
        assert_eq!(
            estimated_months_employed(2027, Some(ym("2027-05")), as_of),
            1
        );
        assert_eq!(
            estimated_months_employed(2027, Some(ym("2027-10")), as_of),
            0
        );
        // 没有入职日期：当作年初就在
        assert_eq!(estimated_months_employed(2027, None, as_of), 5);
        // 不超过截至月份当年已经过的月份数：截至月份在别的年度时也不多估（截至月份比这一年的 1 月还早时是 0）
        assert_eq!(
            estimated_months_employed(2027, Some(ym("2026-01")), period("2026-03")),
            0
        );
        assert_eq!(
            estimated_months_employed(2027, Some(ym("2026-01")), period("2028-03")),
            3
        );
    }

    fn ym(text: &str) -> YearMonth {
        YearMonth::parse(text).expect("测试月份有效")
    }

    #[test]
    fn ranges_are_described_without_amounts() {
        assert_eq!(
            describe_range(&record("2026-03", Some("2026-12"), false)),
            "税款所属期 2026-03 至 2026-12"
        );
        assert_eq!(
            describe_range(&record("2026-03", Some("2026-03"), false)),
            "税款所属期 2026-03"
        );
        assert_eq!(
            describe_range(&record("2026-03", None, false)),
            "税款所属期 2026-03 起一直有效"
        );
    }
}
