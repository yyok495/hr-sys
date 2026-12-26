//! 薪酬标准的用例（WP12）：按人登记、修改、作废一段薪酬标准，新旧两段的自动衔接，日期段落在已封账月份时的提示
//! （二期开发方案 3.6；存储与服务分册 4.3、5.4）。
//!
//! 一段薪酬标准是"某人自某月起按哪一种发法、金额多少"（表 `salary_standard`）。一个人可以有多段，各段在时间上不能重叠：
//! 这条规则由领域层的 [`payroll::check_segments`] 校验，报错的文字也是它的。几条规矩：
//!
//! - **只自动处理"新的一段接在后面"这一种衔接**（二期方案 3.2 的简化版）：新的一段生效月份晚于这个人最晚的那一段 P，
//!   而 P 一直有效、或者截止月份不早于新的一段时，服务层先把 P 截止到新的一段生效月份的上一个月，再查不重叠
//!   （[`link_previous_in`]）。要在中间插一段的，使用者自己把两头填对，系统只负责查不重叠；
//! - **不锁输入的日期段**（二期方案 5.6，默认口径问题 28）：薪酬标准的日期段可以落在已封账的月份——已封账月份存的金额
//!   不变、不重算，只有编辑中的月份按新的数据算。保存后这一段落在某个已封账的工资月份、而且那个月这个人是计发的，
//!   就返回"已封账月份的工资不变。"（[`TRACEBACK_HINT`]），只提示、不拦。所以这里的写用例都不调封账拦截
//!   `ensure_editable`（它们不针对某个工资月份）；
//! - 不物理删除（红线 2）：作废只标 `voided`。作废的是这个人最晚的一段、而它前面最近的一段正好截止在它的上一个月时，
//!   那一段恢复成一直有效——分不出那个截止是自动衔接留下的还是使用者自己填的，一律照这条办；
//! - 每个写用例都记操作日志，摘要里不写金额（二期开发方案 1.5 第 6 条），对象编号是记录编号；
//! - 调用方提交上来的作废标记一律不采信（作废只走 `void_salary_standard`），新建的一律存成"手工登记"（`manual`），
//!   "办内退时生成"的那一段只由办内退的用例写（存储与服务分册 5.4）。这两样在校验**之前**就定好、校验查的是要存的
//!   那一份：领域层的 `check_segments` 只看没作废的段，拿 `voided = true` 的那一份去查等于什么都没查。
//!
//! 每个写用例拆成两层（存储与服务分册 3.1）：`HrService` 上的外壳只开事务、读一次时钟；`_in` 主体在调用方的事务里做事，
//! 时间和操作人由调用方用 [`Actor`] 传进来、自己不读时钟（总纲 WP39），演示数据在自己的事务里直接调它，走的才是和服务层
//! 一模一样的写入路径。

use std::collections::HashMap;

use hr_domain::DomainError;
use hr_domain::Issues;
use hr_domain::civil::Date;
use hr_domain::clock;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{Employee, EmployeeId};
use hr_domain::pay_model::{
    PayMethod, PayMonth, PeriodStatus, SalaryStandard, SalaryStandardId, StandardSource,
};
use hr_domain::payroll;
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rusqlite::{Connection, Transaction};

use crate::HrService;
use crate::error::AppError;
use crate::pay::periods::Actor;
use crate::pay::view::SalaryStandardRow;
use crate::pay::{audit_in, label_of};
use crate::service::Context;

// ---------- 常量 ----------

/// 日期段落在已封账月份时的追溯提示：二期方案 5.6 的原句。只提示、不拦（默认口径问题 28）。
pub const TRACEBACK_HINT: &str = "已封账月份的工资不变。";

/// [`HrService::save_salary_standard`] 被拒时（[`AppError::Issues`]）每一条问题的 `field`：表单上的人员一栏，
/// 界面据此把提示写到对应的输入框旁。
pub const FIELD_EMPLOYEE: &str = "employee";
/// 同上：金额一栏。
pub const FIELD_AMOUNT: &str = "amount";
/// 同上：截止月份一栏。
pub const FIELD_EFFECTIVE_TO: &str = "effective_to";

// ---------- 小件 ----------

/// 这一段在某个月是否生效：没作废、生效月份不晚于这个月、截止月份（有的话）不早于这个月。
fn covers(segment: &SalaryStandard, month: YearMonth) -> bool {
    !segment.voided
        && segment.effective_from <= month
        && segment
            .effective_to
            .is_none_or(|effective_to| month <= effective_to)
}

/// 某个月生效的那一段薪酬标准（不看发法）；没有返回 `None`。两段重叠是数据问题，报错让人去薪酬标准页检查
/// （判断用领域层的 [`payroll::check_segments`]，文字也是它的）。
///
/// `periods.rs`（取名单）和 `input.rs`（装配输入）里各有一段同样的私有函数；那两个文件不归本包改，这里另写一份，
/// 三处应当保持一致。
pub(crate) fn effective_segment(
    segments: &[SalaryStandard],
    month: PayMonth,
) -> Result<Option<&SalaryStandard>, AppError> {
    payroll::check_segments(segments)?;
    Ok(segments.iter().find(|segment| covers(segment, month.0)))
}

/// 某人没作废的各段薪酬标准，按生效月份排列。
fn live_standards_of(
    conn: &Connection,
    employee: EmployeeId,
) -> Result<Vec<SalaryStandard>, AppError> {
    Ok(repo::pay::salary_standards(conn, Some(employee), false)?)
}

/// 日志里指这个人：`某（工号）`；档案找不到时是"员工编号 N（档案不存在）"。
fn person_label(employee: Option<&Employee>, employee_id: EmployeeId) -> String {
    employee.map_or_else(
        || format!("员工编号 {}（档案不存在）", employee_id.0),
        |employee| label_of(&employee.input.employee_no, &employee.input.name),
    )
}

/// 日志里的一段薪酬标准：`自 2027-03 起按固定月金额`；有截止月份时是 `自 2027-03 起至 2027-08 按固定月金额`。不写金额。
fn describe(standard: &SalaryStandard) -> String {
    let from = standard.effective_from.display();
    match standard.effective_to {
        Some(effective_to) => format!(
            "自 {from} 起至 {} 按{}",
            effective_to.display(),
            standard.method.label()
        ),
        None => format!("自 {from} 起按{}", standard.method.label()),
    }
}

/// 领域层对单独一段报的问题（金额为负、截止月份早于生效月份）换到表单对应的字段上，文字仍是领域层的。
/// 领域层以后加了别的检查、对不上这两个字段时，沿用它的字段名。
fn single_segment_issue(standard: &SalaryStandard, error: DomainError) -> DomainError {
    let field = if standard.amount_cents < 0 {
        FIELD_AMOUNT
    } else if standard
        .effective_to
        .is_some_and(|effective_to| effective_to < standard.effective_from)
    {
        FIELD_EFFECTIVE_TO
    } else {
        return error;
    };
    DomainError {
        field: Some(field),
        message: error.message,
    }
}

/// 一份只有一条问题的校验结果。
fn one_issue(error: DomainError) -> AppError {
    let mut issues = Issues::new();
    issues.errors.push(error);
    AppError::Issues(issues)
}

// ---------- 新旧两段的衔接 ----------

/// "接在后面"的自动衔接（存储与服务分册 4.3 第 4 条）。`standard` 是要存的那一段，`others` 是这个人其余没作废的各段
/// （按生效月份排列，衔接上了会跟着改）。
///
/// 新的一段生效月份晚于这个人最晚的那一段 P，而且 P 一直有效、或者截止月份不早于新的一段时，P 和新的一段会重叠——
/// 这正是"新的一段接在旧的一段后面"的样子：把 P 的截止改成新的一段生效月份的上一个月（`YearMonth::previous()`），
/// 库里和 `others` 里一起改。别的情况（在中间插一段、新的一段在 P 之前、P 本来就截止在它上一个月之前）不动任何段，
/// 由调用方接着查不重叠。
///
/// 返回 P 在改动之前的原样（日志里写"原来的一段截止到 ×× 月"用）；没有要衔接的是 `None`。
pub(crate) fn link_previous_in(
    tx: &Transaction<'_>,
    at: &str,
    operator: &str,
    standard: &SalaryStandard,
    others: &mut [SalaryStandard],
) -> Result<Option<SalaryStandard>, AppError> {
    // others 按生效月份排好，最后一段就是"这个人最晚的那一段"
    let Some(latest) = others.last_mut() else {
        return Ok(None);
    };
    if standard.effective_from <= latest.effective_from
        || latest
            .effective_to
            .is_some_and(|effective_to| effective_to < standard.effective_from)
    {
        return Ok(None);
    }
    let cut_to = standard.effective_from.previous().ok_or_else(|| {
        AppError::message(format!(
            "生效月份 {} 太早，前面那一段没有办法截止到它的上一个月；请把生效月份改成 0001-01 或更晚",
            standard.effective_from.display()
        ))
    })?;
    let before = latest.clone();
    latest.effective_to = Some(cut_to);
    repo::pay::update_salary_standard(tx, latest, at, operator)?;
    Ok(Some(before))
}

// ---------- 办内退时生成（WP33） ----------

/// 用内退信息表的税前数生成一条"固定月金额"的薪酬标准（存储与服务分册 5.4，WP33）：
/// 生效月份是内退开始日期所在的月、一直有效、来源 `early_retirement`，并把这个人生效月份最晚的
/// 那一段截止到它的上一个月（和 [`save_salary_standard_in`] 的衔接是同一段代码 [`link_previous_in`]）。
///
/// 校验和登记薪酬标准的用例一样：这个人要存在且没作废、金额不为负、衔接之后和其余各段不重叠——
/// 重叠时报 [`AppError::Domain`]（领域层的话原样带出来），调用方的事务整个撤销。
/// 之后调生活费到「工资 › 薪酬标准」改这一段的金额；内退信息表上的两个金额只是"办内退时的标准"，不再参与计算。
pub(crate) fn from_early_retirement_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    employee: EmployeeId,
    start_date: Date,
    amount_before_tax_cents: i64,
) -> Result<SalaryStandardId, AppError> {
    let Actor { at, operator } = *actor;
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: employee,
        method: PayMethod::Monthly,
        effective_from: YearMonth::of(start_date),
        effective_to: None,
        amount_cents: amount_before_tax_cents,
        source: StandardSource::EarlyRetirement,
        note: String::from("办内退时由内退信息表的税前数生成"),
        voided: false,
    };

    // 这一段自己：金额不为负（一直有效、来源已定，查不出别的）
    if let Err(error) = payroll::check_segments(std::slice::from_ref(&standard)) {
        return Err(one_issue(single_segment_issue(&standard, error)));
    }
    // 这个人要存在且没作废（和登记薪酬标准的用例同一句）
    let who = repo::employee::employee(tx, employee)?;
    let Some(who) = who.filter(|who| !who.voided) else {
        return Err(one_issue(DomainError::new(
            FIELD_EMPLOYEE,
            "请选择一名没有作废的员工",
        )));
    };
    let label = label_of(&who.input.employee_no, &who.input.name);

    // 接在后面：这个人最晚的一段自动截止到内退生效月份的上一个月；之后查不重叠
    let mut others = live_standards_of(tx, employee)?;
    let cut = link_previous_in(tx, at, operator, &standard, &mut others)?;
    let mut segments = others;
    segments.push(standard.clone());
    payroll::check_segments(&segments)?;

    // 不重叠查过之后同一个月不会再有第二段，这里只是把"已经有一条一样的"翻译出来
    repo::pay::insert_salary_standard(tx, &mut standard, at, operator).map_err(|error| {
        if error.is_unique_violation() {
            AppError::message(format!(
                "{label}在 {} 已经有一段薪酬标准",
                standard.effective_from.display()
            ))
        } else {
            AppError::Storage(error)
        }
    })?;

    // 日志（不写金额）；衔接上了，上一个月就一定算得出来（link_previous_in 已经查过）
    let mut summary = format!("办内退时生成 {label}的薪酬标准：{}", describe(&standard));
    if cut.is_some()
        && let Some(cut_to) = standard.effective_from.previous()
    {
        summary.push_str(&format!("，原来的一段截止到 {}", cut_to.display()));
    }
    audit_in(
        tx,
        at,
        operator,
        codes::audit::REGISTER,
        codes::entity::SALARY_STANDARD,
        &standard.id.to_string(),
        summary,
    )?;
    Ok(standard.id)
}

/// 截止 `month` 所在月生效的那一段薪酬标准的每月金额（WP33：内退名册的"税前金额"、员工详情的
/// "现行生活费"都从这里取）。生效的那一段不是固定月金额（例如被手工改过发法）时是 `None`——
/// "每月金额"对年薪制的那一段没有意义。
pub(crate) fn standard_amount_on(
    conn: &Connection,
    employee: EmployeeId,
    month: PayMonth,
) -> Result<Option<i64>, AppError> {
    let segments = live_standards_of(conn, employee)?;
    Ok(effective_segment(&segments, month)?
        .filter(|segment| segment.method == PayMethod::Monthly)
        .map(|segment| segment.amount_cents))
}

/// 预查"给这个人再生成一段自 `from` 起、一直有效的薪酬标准"会不会重叠（导入内退名册的校验用，
/// 写入之前就把这样的行拦下来）。重叠时返回给使用者看的错误文字（领域层 [`payroll::check_segments`]
/// 的原话），不重叠时是 `None`。
///
/// 按 [`save_salary_standard_in`] 的同一套判断模拟：新的一段生效月份晚于最晚的一段 P、而 P 还没截止时，
/// 生成会先把 P 截止到它的上一个月，截止之后不重叠就不算重叠——这里只在内存里模拟，库里不动。
pub(crate) fn early_retirement_overlap(
    conn: &Connection,
    employee: EmployeeId,
    from: YearMonth,
) -> Result<Option<String>, AppError> {
    let mut others = live_standards_of(conn, employee)?;
    let candidate = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: employee,
        method: PayMethod::Monthly,
        effective_from: from,
        effective_to: None,
        amount_cents: 0,
        source: StandardSource::EarlyRetirement,
        note: String::new(),
        voided: false,
    };
    // 与 link_previous_in 同一套条件：能接在后面就先把最晚的一段截止掉再查
    if let Some(latest) = others.last_mut()
        && candidate.effective_from > latest.effective_from
        && latest
            .effective_to
            .is_none_or(|effective_to| effective_to >= candidate.effective_from)
    {
        match candidate.effective_from.previous() {
            Some(cut_to) => latest.effective_to = Some(cut_to),
            None => {
                return Ok(Some(format!(
                    "办内退要生成的薪酬标准自 {} 起，月份太早，前面那一段没有办法截止到它的上一个月",
                    from.display()
                )));
            }
        }
    }
    others.push(candidate);
    Ok(payroll::check_segments(&others)
        .err()
        .map(|error| error.message))
}

// ---------- 追溯提示 ----------

/// 这一段的日期段落在已封账的工资月份里、而且那个月这个人是计发的，就给出追溯提示（只提示、不拦）。
///
/// 没有截止月份的段算到已封账的最晚月份。只看"计发"的月份：不计发的那个月工资本来就是 0，不随薪酬标准变。
/// 要不要顺手算出"按新数据重算那几个月和已发的差额"还没有定（存储与服务分册第八节第 15 条），这里只给那一句。
fn traceback_hints(conn: &Connection, standard: &SalaryStandard) -> Result<Vec<String>, AppError> {
    for period in repo::pay::pay_periods(conn)? {
        if period.status != PeriodStatus::Closed || !covers(standard, period.month.0) {
            continue;
        }
        let paid = repo::pay::pay_member_of(conn, period.id, standard.employee_id)?
            .is_some_and(|member| member.active && member.included);
        if paid {
            return Ok(vec![TRACEBACK_HINT.to_string()]);
        }
    }
    Ok(Vec::new())
}

// ---------- 用例的主体（在调用方的事务里；演示数据在自己的事务里直接调） ----------

/// 登记或修改一段薪酬标准的主体（存储与服务分册 4.3 `save_salary_standard`）。`standard.id` 是 0 就是新增，
/// 保存后编号回填；被拒时什么都不写，传进来的 `standard` 也不变。返回追溯提示（可空）。
///
/// 校验的顺序：
/// 1. 员工存在而且没作废（[`FIELD_EMPLOYEE`]）；修改时这一段要在库里、没作废、还是同一个人的；
/// 2. 规范化：先造好要存的那一份——作废标记一律清掉，新建的记成"手工登记"、修改的来源不变。后面的校验都查这一份，
///    不查调用方传来的那一份（领域层的 [`payroll::check_segments`] 只看没作废的段）；
/// 3. 这一段自己的金额不为负、截止月份不早于生效月份（领域层的 `check_segments`，问题换到 [`FIELD_AMOUNT`]、
///    [`FIELD_EFFECTIVE_TO`] 上）；
/// 4. 接在后面：这个人最晚的那一段自动截止到新的一段生效月份的上一个月（[`link_previous_in`]）；
/// 5. 和这个人其余各段不重叠（同样是领域层的 `check_segments`）——在中间插一段的，两头由使用者自己填对。
///
/// 重叠（以及别的段在库里就已经不合法）时报的是 [`AppError::Domain`]，字段和文字都是领域层的（字段 `standard`：
/// 不针对表单上的某一栏，界面写在表单下面）；第 1、3 条报 [`AppError::Issues`]，界面按字段就地提示。
pub(crate) fn save_salary_standard_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    standard: &mut SalaryStandard,
) -> Result<Vec<String>, AppError> {
    let Actor { at, operator } = *actor;

    // 1. 员工
    let employee = repo::employee::employee(tx, standard.employee_id)?;
    let Some(employee) = employee.filter(|employee| !employee.voided) else {
        return Err(one_issue(DomainError::new(
            FIELD_EMPLOYEE,
            "请选择一名没有作废的员工",
        )));
    };

    // 修改：这一段要在库里、没作废、还是同一个人的（所属员工不改）
    let stored = if standard.id.0 == 0 {
        None
    } else {
        match repo::pay::salary_standard(tx, standard.id)? {
            None => {
                return Err(AppError::message(
                    "要修改的这段薪酬标准在数据文件里找不到了，请关掉对话框重新打开",
                ));
            }
            Some(stored) if stored.voided => {
                return Err(AppError::message("这段薪酬标准已经作废，不能再修改"));
            }
            Some(stored) if stored.employee_id != employee.id => {
                return Err(AppError::message(
                    "修改时不能把薪酬标准换成另一个人；要给别人登记请用「新增」",
                ));
            }
            Some(stored) => Some(stored),
        }
    };

    // 规范化：先造好要存的那一份，后面的校验都查它，不查调用方传来的那一份。作废标记一律不采信（作废只走
    // `void_salary_standard`）：领域层的 `check_segments` 只看没作废的段，拿 `voided = true` 的那一份去查等于什么都没查，
    // 重叠、截止早于生效的段就会以"没作废"存进库。新建的记成"手工登记"；修改的来源不变（"办内退时生成"的那一段
    // 改金额之后还是那一段）
    let mut saved = standard.clone();
    saved.employee_id = employee.id;
    saved.voided = false;
    saved.source = match stored.as_ref() {
        None => StandardSource::Manual,
        Some(stored) => stored.source,
    };

    // 2. 这一段自己的金额、月份
    if let Err(error) = payroll::check_segments(std::slice::from_ref(&saved)) {
        return Err(one_issue(single_segment_issue(&saved, error)));
    }

    // 3. 接在后面
    let mut others = live_standards_of(tx, employee.id)?;
    others.retain(|other| other.id != saved.id);
    let cut = link_previous_in(tx, at, operator, &saved, &mut others)?;

    // 4. 和其余各段不重叠
    let mut segments = others;
    segments.push(saved.clone());
    payroll::check_segments(&segments)?;

    // 5. 写入
    let is_new = stored.is_none();
    if is_new {
        // 不重叠查过之后同一个月不会再有第二段，这里只是把"已经有一条一样的"翻译出来，不把数据库的话原样给人看
        repo::pay::insert_salary_standard(tx, &mut saved, at, operator).map_err(|error| {
            if error.is_unique_violation() {
                AppError::message(format!(
                    "{}在 {} 已经有一段薪酬标准",
                    label_of(&employee.input.employee_no, &employee.input.name),
                    saved.effective_from.display()
                ))
            } else {
                AppError::Storage(error)
            }
        })?;
    } else {
        repo::pay::update_salary_standard(tx, &saved, at, operator)?;
    }
    *standard = saved;

    // 6. 日志（不写金额）
    let action = if is_new {
        codes::audit::REGISTER
    } else {
        codes::audit::MODIFY
    };
    let mut summary = format!(
        "{} {}的薪酬标准：{}",
        if is_new { "登记" } else { "修改" },
        label_of(&employee.input.employee_no, &employee.input.name),
        describe(standard)
    );
    // 衔接上了，上一个月就一定算得出来（link_previous_in 已经查过）
    if cut.is_some()
        && let Some(cut_to) = standard.effective_from.previous()
    {
        summary.push_str(&format!("，原来的一段截止到 {}", cut_to.display()));
    }
    audit_in(
        tx,
        at,
        operator,
        action,
        codes::entity::SALARY_STANDARD,
        &standard.id.to_string(),
        summary,
    )?;

    // 7. 追溯提示
    traceback_hints(tx, standard)
}

/// 作废一段薪酬标准的主体（存储与服务分册 4.3 `void_salary_standard`）：只标 `voided`，不删除。
///
/// 校验的顺序：原因非空 → 这一段存在而且没作废。作废的是这个人最晚的一段 W、而它前面最近的一段 P 正好截止在 W 的上一个月时，
/// 把 P 的截止清掉（P 恢复成一直有效）；作废的不是最晚的一段时不碰别的段——中间空出来的月份没有标准，是事实。
pub(crate) fn void_salary_standard_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    id: SalaryStandardId,
    reason: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message(
            "作废薪酬标准要填写原因，原因会记进操作日志",
        ));
    }
    let Some(target) = repo::pay::salary_standard(tx, id)? else {
        return Err(AppError::message(
            "要作废的这段薪酬标准在数据文件里找不到了，请关掉对话框重新打开",
        ));
    };
    if target.voided {
        return Err(AppError::message("这段薪酬标准已经作废"));
    }
    repo::pay::void_salary_standard(tx, id, at, operator)?;

    // 作废之后读出这个人剩下的各段（按生效月份排列），最后一段就是"前面最近的一段"
    let others = live_standards_of(tx, target.employee_id)?;
    let is_latest = others
        .last()
        .is_none_or(|latest| latest.effective_from < target.effective_from);
    let reopened = if is_latest {
        match (others.last(), target.effective_from.previous()) {
            (Some(previous), Some(month_before)) if previous.effective_to == Some(month_before) => {
                let mut restored = previous.clone();
                restored.effective_to = None;
                repo::pay::update_salary_standard(tx, &restored, at, operator)?;
                true
            }
            _ => false,
        }
    } else {
        false
    };

    let who = repo::employee::employee(tx, target.employee_id)?;
    let label = person_label(who.as_ref(), target.employee_id);
    let mut summary = format!(
        "作废 {label}自 {} 起的那一段薪酬标准；原因：{reason}",
        target.effective_from.display()
    );
    if reopened {
        summary.push_str("；前面一段恢复成一直有效");
    }
    audit_in(
        tx,
        at,
        operator,
        codes::audit::VOID,
        codes::entity::SALARY_STANDARD,
        &id.to_string(),
        summary,
    )
}

// ---------- 只读 ----------

/// 薪酬标准列表的行（`salary_standards`）：含作废的段，按员工、生效月份排列（界面自己再排"现行在前、新的在前"）。
/// 工号、姓名、部门在这里翻译好，部门取档案上现在的；档案已作废的人也在清单里（他的历史几段还要能看）。
fn salary_standard_rows_in(
    conn: &Connection,
    ctx: &Context,
    employee: Option<EmployeeId>,
) -> Result<Vec<SalaryStandardRow>, AppError> {
    // 一次读出全部员工（含作废的）在内存里查，不做"每一段查一遍"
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
    for standard in repo::pay::salary_standards(conn, employee, true)? {
        // 这一段有外键指到员工，正常不会走到"档案不存在"；真走到了也要让人认得出是哪一行
        let (employee_no, name, department) = match employees.get(&standard.employee_id) {
            Some(employee) => (
                employee.input.employee_no.clone(),
                employee.input.name.clone(),
                ctx.names.department_name(employee.input.department_id),
            ),
            None => (
                String::new(),
                format!("（员工编号 {} 的档案不存在）", standard.employee_id.0),
                String::new(),
            ),
        };
        rows.push(SalaryStandardRow {
            standard,
            employee_no,
            name,
            department,
        });
    }
    Ok(rows)
}

// ---------- 用例的外壳 ----------

impl HrService {
    /// 薪酬标准列表：`employee` 给了就只列这个人的，没给列所有人的。含作废的段，按员工、生效月份排列；
    /// 每一行带着工号、姓名、部门名称。只读。
    pub fn salary_standards(
        &self,
        employee: Option<EmployeeId>,
    ) -> Result<Vec<SalaryStandardRow>, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            salary_standard_rows_in(conn, &ctx, employee)
        })
    }

    /// 某个月生效的那一段薪酬标准（不看发法）；这个月没有一段是 `None`。两段重叠是数据问题，报错让人去薪酬标准页检查。只读。
    pub fn current_salary_standard(
        &self,
        employee: EmployeeId,
        month: PayMonth,
    ) -> Result<Option<SalaryStandard>, AppError> {
        self.read(|conn| {
            Ok(effective_segment(&live_standards_of(conn, employee)?, month)?.cloned())
        })
    }

    /// 登记或修改一段薪酬标准：`standard.id` 是 0 就是新增，保存后编号回填；新的一段接在后面时，这个人原来最晚的一段
    /// 自动截止到新的一段生效月份的上一个月。返回追溯提示：这一段的日期段落在已封账的工资月份（那个月这个人是计发的）
    /// 时是"已封账月份的工资不变。"，只提示、不拦；已封账月份存的金额不变。
    ///
    /// 不针对某个工资月份，不受封账拦截。
    pub fn save_salary_standard(
        &self,
        standard: &mut SalaryStandard,
    ) -> Result<Vec<String>, AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            save_salary_standard_in(tx, &actor, standard)
        })
    }

    /// 作废一段薪酬标准（要原因，记进操作日志）。作废的是这个人最晚的一段、而前一段正好截止在它的上一个月时，
    /// 前一段恢复成一直有效。已封账月份存的金额不变。
    pub fn void_salary_standard(&self, id: SalaryStandardId, reason: &str) -> Result<(), AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            void_salary_standard_in(tx, &actor, id, reason)
        })
    }
}
