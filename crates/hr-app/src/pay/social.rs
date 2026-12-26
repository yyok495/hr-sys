//! 社保公积金的服务层用例（二期第 2 步开发方案 1.4.1，工作包 S3）：参保信息、缴费基数、欠款台账的登记、修改、
//! 作废与查询，"上年度月平均应发"参考值，批量调整缴费基数的"先看后写"，以及**启用自动计算**。
//!
//! 缴费参数不在这里：社保的十个键登记在 `pay_rule::RULES` 里，保存和作废复用 [`super::rules`] 现有的
//! `save_pay_rule` / `void_pay_rule`（校验走领域层的 `validate_rule`，社保键的格式和取值范围由
//! `hr_domain::social` 的解析函数承担）。
//!
//! 几条贯穿的规矩：
//!
//! - **主数据的日期段不锁**（二期方案 5.6"封账只锁结果、不锁输入"）：参保、基数的起止月份可以落在已封账的
//!   工资月份，所以这几个写用例不调 [`ensure_editable`]；已封账月份存的数不变，编辑中的月份下次计算才用新数据；
//! - **欠款是计算结果，跟着月份锁**（迁移 005 的触发器）：手工收回挂在编辑中的月份上，作废欠款被触发器拦下时
//!   用 [`explain_write_error`] 换成和封账拦截同一句提示；
//! - **不物理删除**（红线 2）：登记错了只作废（标 `voided`），作废要原因；调用方提交上来的作废标记一律不采信；
//! - **日志不写金额**（二期开发方案 1.5 第 6 条）：基数、欠款的摘要只写"谁、哪个险种、自哪月起"，金额让界面从
//!   返回的行结构里取；
//! - 每个写用例拆成两层（存储与服务分册 3.1）：`HrService` 上的外壳只开事务、取环境、读一次时钟；`_in` 主体在
//!   调用方的事务里做事，时间和操作人由调用方用 [`Actor`] 传进来、自己不读时钟（总纲 WP39），示例数据在自己的
//!   事务里直接调主体，走的才是和服务层一模一样的写入路径。
//!
//! **启用自动计算**是唯一一处允许改预置工资项目来源的地方：`save_pay_item` 对内置项目锁死编码、种类、来源、
//! 公式，这里绕过那把锁、但保留其余约定——只改 `source` 和 `formula` 两栏，其余栏原样写回
//! （见 [`enable_social_auto_in`]）。只做单向，不提供"停用"。

use std::collections::{BTreeMap, HashMap, HashSet};

use hr_domain::clock;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{Employee, EmployeeId, ItemStatus};
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, ArrearsSource, EntryOrigin, NoTaxCategory, PayAdjustment, PayFormula, PayItem,
    PayItemId, PayMonth, PayPeriodId, PaySource, PeriodStatus, SocialArrears, SocialArrearsId,
    SocialBase, SocialBaseId, SocialEnrollment, SocialEnrollmentId, SocialKind,
};
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rusqlite::{Connection, Transaction};

use crate::HrService;
use crate::error::AppError;
use crate::pay::periods::Actor;
use crate::pay::view::{
    ArrearsEntryRow, ArrearsFlow, ArrearsRow, BaseBatchPlan, BaseBatchPreview, BaseBatchReport,
    BaseBatchRow, EnrollBatchAction, EnrollBatchPlan, EnrollBatchPreview, EnrollBatchReport,
    EnrollBatchRow, EnrollSegmentSnapshot, PrevYearAvg, SocialAutoReport, SocialAutoStatus,
    SocialBaseRow, SocialBaseSnapshot, SocialEnrollmentRow, SocialFilter,
};
use crate::pay::{
    add_cents, audit_in, ensure_editable, explain_write_error, label_of, period_by_month,
    recalculate_in,
};
use crate::service::Context;

// ---------- 常量 ----------

/// [`HrService::save_enrollment`] 被拒时（[`AppError::Issues`]）每一条问题的 `field`：表单上的人员一栏，
/// 界面据此把提示写到对应的输入框旁。下面几个同此。
pub const FIELD_EMPLOYEE: &str = "employee";
/// 同上：基数一栏（缴费基数不能是负数）。
pub const FIELD_AMOUNT: &str = "amount";
/// 同上：截止月份一栏（截止早于起始）。
pub const FIELD_END_MONTH: &str = "end_month";
/// 同人同险种两段时间重叠：不针对表单上的某一栏，界面写在表单下面（字段名照薪酬标准重叠的用法，
/// 那边是领域层的 `standard`，这边是整段的问题）。
pub const FIELD_SEGMENT: &str = "segment";

/// 作废、手工收回要原因；原因会记进操作日志。
const REASON_REQUIRED: &str = "请填写原因，原因会记进操作日志";
/// `source = auto` 的欠款不能单独作废的原因（二期第 2 步开发方案 1.4.1）。
const AUTO_VOID_HINT: &str = "这一笔是计算时自动记的欠款，随当月重算整批重写，不能单独作废；要更正请重新计算那个月份的工资表";
/// 批量调整没有预览过就调写入。
const PREVIEW_REQUIRED_HINT: &str = "请先预览，逐人核对之后再写入";
/// 预览和写入之间数据变了。
const PREVIEW_CHANGED_HINT: &str =
    "预览之后缴费基数有了变化（有人先改过），这次没有写入；请重新预览，核对之后再写入";
/// 批量登记参保：预览和写入之间参保信息变了。
const ENROLL_PREVIEW_CHANGED_HINT: &str =
    "预览之后参保信息有了变化（有人先改过），这次没有写入；请重新预览，核对之后再写入";
/// 启用日志的操作对象编号：这一条日志说的是五个项目一起的事，用这个记号而不是某一个项目的编码
/// （摘要里写明了内容，日志页按对象类型 `pay_item` 能查到）。
const ENABLE_ENTITY_ID: &str = "social_auto";
/// 启用日志摘要的开头（`social_auto_status` 靠它认出启用那一条）。
const ENABLE_SUMMARY_PREFIX: &str = "启用社保公积金自动计算";
/// 启用时把手工数转成覆盖值，覆盖的原因（记进启用日志的摘要；`pay_entry` 表没有"原因"栏，不逐格记）。
const OVERRIDE_REASON: &str = "启用自动计算之前手工填的数";
/// 从操作日志里找启用那一条时的翻页大小（启用是极少发生的一次性操作，最近的几页里就该找到）。
const AUDIT_PAGE: u32 = 500;

// ---------- 小件 ----------

/// 一份只有一条问题的校验结果。
fn one_issue(error: hr_domain::DomainError) -> AppError {
    let mut issues = hr_domain::Issues::new();
    issues.errors.push(error);
    AppError::Issues(issues)
}

/// 全部员工（含已作废的档案——作废的人名下的历史参保、基数、欠款还要能查），按编号在内存里查。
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

/// 行上这个人的工号、姓名、部门：档案在的照实翻译（部门取档案上现在的）；档案不在的也能认得出是哪一行
/// （记录有外键指着员工，正常不会走到"档案不存在"）。
fn row_person(
    employees: &HashMap<EmployeeId, Employee>,
    ctx: &Context,
    employee_id: EmployeeId,
) -> (String, String, String) {
    match employees.get(&employee_id) {
        Some(employee) => (
            employee.input.employee_no.clone(),
            employee.input.name.clone(),
            ctx.names.department_name(employee.input.department_id),
        ),
        None => (
            String::new(),
            format!("（员工编号 {} 的档案不存在）", employee_id.0),
            String::new(),
        ),
    }
}

/// 一段起止自身检查：截止月份（有的话）不早于起始月份。出问题的字段是 [`FIELD_END_MONTH`]。
fn check_segment_months(
    start: YearMonth,
    end: Option<YearMonth>,
) -> Result<(), hr_domain::DomainError> {
    if let Some(end) = end
        && end < start
    {
        return Err(hr_domain::DomainError::new(
            FIELD_END_MONTH,
            format!(
                "截止月份（{}）早于起始月份（{}），请改成同一个月份或更晚",
                end.display(),
                start.display()
            ),
        ));
    }
    Ok(())
}

/// 两段起止是否重叠（截止 `None` = 一直有效，和后面任何一段都重叠）。
fn spans_overlap(
    left: (YearMonth, Option<YearMonth>),
    right: (YearMonth, Option<YearMonth>),
) -> bool {
    let (left_start, left_end) = left;
    let (right_start, right_end) = right;
    // 各自把"没有截止"换成对方看得懂的月份再比：两边都取到对方起始月或更晚就重叠
    left_start <= right_end.unwrap_or(left_start) && right_start <= left_end.unwrap_or(right_start)
}

/// 要存的这一段和库里其余没作废的段不重叠（同一个人同一险种）。`others` 按起始月份排列、已经去掉了要存的
/// 这一段自己。重叠报 [`FIELD_SEGMENT`]，做法和领域层对薪酬标准的 `check_segments` 相同（那边查的是
/// `SalaryStandard`，这里是社保的日期段，类型不同，句子照它的句式）。
fn check_no_overlap<T>(
    saved: &(YearMonth, Option<YearMonth>),
    others: &[T],
    span_of: impl Fn(&T) -> (YearMonth, Option<YearMonth>),
) -> Result<(), hr_domain::DomainError> {
    for other in others {
        let span = span_of(other);
        if spans_overlap(*saved, span) {
            return Err(hr_domain::DomainError::new(
                FIELD_SEGMENT,
                format!(
                    "同一险种的两段时间有重叠：这一段（自 {} 起）和库里自 {} 起的那一段重叠，请把两段的起止改到不重叠",
                    saved.0.display(),
                    span.0.display()
                ),
            ));
        }
    }
    Ok(())
}

/// 日志里指一个人：`某（工号）`；档案找不到时是"员工编号 N（档案不存在）"。
fn person_label(employees: &HashMap<EmployeeId, Employee>, employee_id: EmployeeId) -> String {
    employees.get(&employee_id).map_or_else(
        || format!("员工编号 {}（档案不存在）", employee_id.0),
        |employee| label_of(&employee.input.employee_no, &employee.input.name),
    )
}

// ---------- 参保信息的主体（在调用方的事务里；示例数据在自己的事务里直接调） ----------

/// 参保信息清单的主体（存储与服务分册 3.5 的读法）：含作废与否按筛选，按员工、险种、起始月份排列
/// （仓储的排序）。工号、姓名、部门在这里翻译好。只读。
pub(crate) fn enrollment_rows_in(
    conn: &Connection,
    ctx: &Context,
    filter: &SocialFilter,
) -> Result<Vec<SocialEnrollmentRow>, AppError> {
    let employees = employees_by_id(conn)?;
    let mut rows = Vec::new();
    for enrollment in repo::social::social_enrollments(conn, None, filter.include_voided)? {
        // 部门、险种、状态在内存里筛（单机版的数据量小，不必为每条记录各查一遍员工）
        let (employee_no, name, department) = row_person(&employees, ctx, enrollment.employee_id);
        if !filter.departments.is_empty() {
            let in_department = employees
                .get(&enrollment.employee_id)
                .and_then(|employee| employee.input.department_id)
                .is_some_and(|department_id| filter.departments.contains(&department_id));
            if !in_department {
                continue;
            }
        }
        if let Some(kind) = filter.kind
            && enrollment.kind != kind
        {
            continue;
        }
        if let Some(status) = filter.status
            && enrollment.status != status
        {
            continue;
        }
        rows.push(SocialEnrollmentRow {
            enrollment,
            employee_no,
            name,
            department,
        });
    }
    Ok(rows)
}

/// 登记或修改一段参保信息的主体（存储与服务分册 3.1 `save_enrollment`）。`enrollment.id` 是 0 就是新增，
/// 保存后编号回填；被拒时什么都不写，传进来的 `enrollment` 也不变。
///
/// 校验的顺序：员工存在而且没作废（[`FIELD_EMPLOYEE`]）→ 修改时这一段要在库里、没作废、还是同一个人
/// 同一个险种 → 截止月份不早于起始月份（[`FIELD_END_MONTH`]）→ 和这个人这个险种其余没作废的段不重叠
/// （[`FIELD_SEGMENT`]）。和薪酬标准不同，这里**不做"接在后面"的自动衔接**：行为契约只拦重叠，
/// 在中间插一段、新段接旧段的两头怎么填由使用者自己定（批量调整才自动截止旧段）。
///
/// 参保信息没有金额，日志摘要只写状态和起止。
pub(crate) fn save_enrollment_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    enrollment: &mut SocialEnrollment,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;

    // 1. 员工
    let stored_employee = repo::employee::employee(tx, enrollment.employee_id)?;
    let Some(employee) = stored_employee.filter(|employee| !employee.voided) else {
        return Err(one_issue(hr_domain::DomainError::new(
            FIELD_EMPLOYEE,
            "请选择一名没有作废的员工",
        )));
    };

    // 2. 修改：这一段要在库里、没作废、还是同一个人同一个险种（员工、险种不改）
    let stored = if enrollment.id.0 == 0 {
        None
    } else {
        match repo::social::social_enrollment(tx, enrollment.id)? {
            None => {
                return Err(AppError::message(
                    "要修改的这段参保信息在数据文件里找不到了，请关掉对话框重新打开",
                ));
            }
            Some(stored) if stored.voided => {
                return Err(AppError::message("这段参保信息已经作废，不能再修改"));
            }
            Some(stored) if stored.employee_id != employee.id => {
                return Err(AppError::message(
                    "修改时不能把参保信息换成另一个人；要给别人登记请用「新增」",
                ));
            }
            Some(stored) if stored.kind != enrollment.kind => {
                return Err(AppError::message(
                    "修改时不能换险种；要登记别的险种请用「新增」",
                ));
            }
            Some(stored) => Some(stored),
        }
    };

    // 规范化：先造好要存的那一份，后面的校验和写入都查它。作废标记一律不采信（作废只走 `void_enrollment`）；
    // 员工以刚校验过的为准
    let mut saved = enrollment.clone();
    saved.employee_id = employee.id;
    saved.voided = false;

    // 3. 这一段自己的起止
    check_segment_months(saved.start_month, saved.end_month).map_err(one_issue)?;

    // 4. 和其余段不重叠（同一个人同一险种）
    let mut others: Vec<SocialEnrollment> =
        repo::social::social_enrollments(tx, Some(employee.id), false)?
            .into_iter()
            .filter(|other| other.kind == saved.kind && other.id != saved.id)
            .collect();
    others.sort_by_key(|other| (other.start_month, other.id));
    check_no_overlap(&(saved.start_month, saved.end_month), &others, |other| {
        (other.start_month, other.end_month)
    })
    .map_err(AppError::Domain)?;

    // 5. 写入（"已经有一条一样的"翻成看得懂的话，不把数据库的原话给人看）
    let is_new = stored.is_none();
    if is_new {
        repo::social::insert_social_enrollment(tx, &mut saved, at, operator).map_err(|error| {
            if error.is_unique_violation() {
                AppError::message(format!(
                    "{}在 {} 已经有一段{}参保信息",
                    label_of(&employee.input.employee_no, &employee.input.name),
                    saved.start_month.display(),
                    saved.kind.label()
                ))
            } else {
                AppError::Storage(error)
            }
        })?;
    } else {
        repo::social::update_social_enrollment(tx, &saved, at, operator)?;
    }
    *enrollment = saved;

    // 6. 日志（参保信息没有金额）
    let span = match enrollment.end_month {
        Some(end) => format!("，至 {} 止", end.display()),
        None => String::new(),
    };
    audit_in(
        tx,
        at,
        operator,
        if is_new {
            codes::audit::REGISTER
        } else {
            codes::audit::MODIFY
        },
        codes::entity::SOCIAL_ENROLLMENT,
        &enrollment.id.to_string(),
        format!(
            "{} {}的{}参保：{}，自 {} 起{span}",
            if is_new { "登记" } else { "修改" },
            label_of(&employee.input.employee_no, &employee.input.name),
            enrollment.kind.label(),
            enrollment.status.label(),
            enrollment.start_month.display(),
        ),
    )
}

/// 作废一段参保信息的主体：只标 `voided`，不删除（红线 2）。
pub(crate) fn void_enrollment_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    id: SocialEnrollmentId,
    reason: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message(REASON_REQUIRED));
    }
    let Some(target) = repo::social::social_enrollment(tx, id)? else {
        return Err(AppError::message(
            "要作废的这段参保信息在数据文件里找不到了，请关掉对话框重新打开",
        ));
    };
    if target.voided {
        return Err(AppError::message("这段参保信息已经作废"));
    }
    let employees = employees_by_id(tx)?;
    repo::social::void_social_enrollment(tx, id, at, operator)?;
    audit_in(
        tx,
        at,
        operator,
        codes::audit::VOID,
        codes::entity::SOCIAL_ENROLLMENT,
        &id.to_string(),
        format!(
            "作废 {}自 {} 起的{}参保登记；原因：{reason}",
            person_label(&employees, target.employee_id),
            target.start_month.display(),
            target.kind.label(),
        ),
    )
}

// ---------- 缴费基数的主体 ----------

/// 缴费基数清单的主体：行上带"上年度月平均应发"参考值（按当前年份的上一年算，每个人算一次）。
pub(crate) fn social_base_rows_in(
    conn: &Connection,
    ctx: &Context,
    filter: &SocialFilter,
) -> Result<Vec<SocialBaseRow>, AppError> {
    let employees = employees_by_id(conn)?;
    let year = ctx.today.year() - 1;
    let mut cache: HashMap<EmployeeId, PrevYearAvg> = HashMap::new();
    let mut rows = Vec::new();
    for base in repo::social::social_bases(conn, None, filter.include_voided)? {
        let (employee_no, name, department) = row_person(&employees, ctx, base.employee_id);
        if !filter.departments.is_empty() {
            let in_department = employees
                .get(&base.employee_id)
                .and_then(|employee| employee.input.department_id)
                .is_some_and(|department_id| filter.departments.contains(&department_id));
            if !in_department {
                continue;
            }
        }
        if let Some(kind) = filter.kind
            && base.kind != kind
        {
            continue;
        }
        let prev_year_avg = match cache.get(&base.employee_id) {
            Some(avg) => avg.clone(),
            None => {
                let avg = prev_year_avg_in(conn, base.employee_id, year)?;
                cache.insert(base.employee_id, avg.clone());
                avg
            }
        };
        rows.push(SocialBaseRow {
            base,
            employee_no,
            name,
            department,
            prev_year_avg,
        });
    }
    Ok(rows)
}

/// 登记或修改一段缴费基数的主体。校验的顺序同 [`save_enrollment_in`]，多一条：基数不能是负数
/// （[`FIELD_AMOUNT`]；缴的时候低于下限按下限、高于上限按上限，登记的是截断之前的值）。
/// 日志不写金额（二期开发方案 1.5 第 6 条）。
pub(crate) fn save_social_base_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    base: &mut SocialBase,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;

    // 1. 员工
    let stored_employee = repo::employee::employee(tx, base.employee_id)?;
    let Some(employee) = stored_employee.filter(|employee| !employee.voided) else {
        return Err(one_issue(hr_domain::DomainError::new(
            FIELD_EMPLOYEE,
            "请选择一名没有作废的员工",
        )));
    };

    // 2. 修改：这一段要在库里、没作废、还是同一个人同一个险种
    let stored = if base.id.0 == 0 {
        None
    } else {
        match repo::social::social_base(tx, base.id)? {
            None => {
                return Err(AppError::message(
                    "要修改的这段缴费基数在数据文件里找不到了，请关掉对话框重新打开",
                ));
            }
            Some(stored) if stored.voided => {
                return Err(AppError::message("这段缴费基数已经作废，不能再修改"));
            }
            Some(stored) if stored.employee_id != employee.id => {
                return Err(AppError::message(
                    "修改时不能把缴费基数换成另一个人；要给别人登记请用「新增」",
                ));
            }
            Some(stored) if stored.kind != base.kind => {
                return Err(AppError::message(
                    "修改时不能换险种；要登记别的险种请用「新增」",
                ));
            }
            Some(stored) => Some(stored),
        }
    };

    // 规范化（同参保信息：作废标记不采信，员工以校验过的为准）
    let mut saved = base.clone();
    saved.employee_id = employee.id;
    saved.voided = false;

    // 3. 这一段自己的基数、起止
    if saved.base_cents < 0 {
        return Err(one_issue(hr_domain::DomainError::new(
            FIELD_AMOUNT,
            "缴费基数不能是负数，请填 0 或正数（实际缴的时候低于下限按下限、高于上限按上限）",
        )));
    }
    check_segment_months(saved.start_month, saved.end_month).map_err(one_issue)?;

    // 4. 和其余段不重叠
    let mut others: Vec<SocialBase> = repo::social::social_bases(tx, Some(employee.id), false)?
        .into_iter()
        .filter(|other| other.kind == saved.kind && other.id != saved.id)
        .collect();
    others.sort_by_key(|other| (other.start_month, other.id));
    check_no_overlap(&(saved.start_month, saved.end_month), &others, |other| {
        (other.start_month, other.end_month)
    })
    .map_err(AppError::Domain)?;

    // 5. 写入
    let is_new = stored.is_none();
    if is_new {
        repo::social::insert_social_base(tx, &mut saved, at, operator).map_err(|error| {
            if error.is_unique_violation() {
                AppError::message(format!(
                    "{}在 {} 已经有一段{}缴费基数",
                    label_of(&employee.input.employee_no, &employee.input.name),
                    saved.start_month.display(),
                    saved.kind.label()
                ))
            } else {
                AppError::Storage(error)
            }
        })?;
    } else {
        repo::social::update_social_base(tx, &saved, at, operator)?;
    }
    *base = saved;

    // 6. 日志（不写金额）
    let span = match base.end_month {
        Some(end) => format!("，至 {} 止", end.display()),
        None => String::new(),
    };
    audit_in(
        tx,
        at,
        operator,
        if is_new {
            codes::audit::REGISTER
        } else {
            codes::audit::MODIFY
        },
        codes::entity::SOCIAL_BASE,
        &base.id.to_string(),
        format!(
            "{} {}的{}缴费基数：自 {} 起{span}",
            if is_new { "登记" } else { "修改" },
            label_of(&employee.input.employee_no, &employee.input.name),
            base.kind.label(),
            base.start_month.display(),
        ),
    )
}

/// 作废一段缴费基数的主体：只标 `voided`，不删除。
pub(crate) fn void_social_base_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    id: SocialBaseId,
    reason: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message(REASON_REQUIRED));
    }
    let Some(target) = repo::social::social_base(tx, id)? else {
        return Err(AppError::message(
            "要作废的这段缴费基数在数据文件里找不到了，请关掉对话框重新打开",
        ));
    };
    if target.voided {
        return Err(AppError::message("这段缴费基数已经作废"));
    }
    let employees = employees_by_id(tx)?;
    repo::social::void_social_base(tx, id, at, operator)?;
    audit_in(
        tx,
        at,
        operator,
        codes::audit::VOID,
        codes::entity::SOCIAL_BASE,
        &id.to_string(),
        format!(
            "作废 {}自 {} 起的{}缴费基数；原因：{reason}",
            person_label(&employees, target.employee_id),
            target.start_month.display(),
            target.kind.label(),
        ),
    )
}

// ---------- 批量调整缴费基数：先看后写 ----------

/// 逐人逐险种算"旧的一段怎么截止、新的一段怎么起"。预览和写入共用这一段（写入靠它重校验）。
///
/// 每行看这个人这个险种**起始月不晚于新段起始月的那一段**（最新的现行段）：
/// - 没有段 → 新段直接从起始月开始；
/// - 现行段截止在新段起始月之前 → 新段接在后面，旧段不动；
/// - 现行段覆盖新段起始月 → 旧段自动截止到新段起始月的上一个月（`cut_to`），再接新段；
/// - 现行段起始月正好等于新段起始月、或者在新段起始月**之后** → 这一行有问题（库里已有段会撞唯一约束
///   或和新段重叠），整批不写。
///
/// 范围里有人不在册、险种没选、新基数是负数：整批的问题，直接报错。
fn batch_rows_in(
    conn: &Connection,
    ctx: &Context,
    plan: &BaseBatchPlan,
) -> Result<Vec<BaseBatchRow>, AppError> {
    let _ = ctx;
    if plan.employees.is_empty() {
        return Err(AppError::message("请选择要调整的人员范围"));
    }
    if plan.kinds.is_empty() {
        return Err(AppError::message("请选择要调整的险种"));
    }
    if plan.base_cents < 0 {
        return Err(AppError::message(
            "批量调整的新基数不能是负数，请填 0 或正数",
        ));
    }
    let employees = employees_by_id(conn)?;
    // 范围里有人不在册：把人一次报全，改完再一次过
    let missing: Vec<String> = plan
        .employees
        .iter()
        .filter_map(|id| match employees.get(id) {
            Some(employee) if !employee.voided => None,
            Some(_) => Some(format!("员工编号 {}（档案已作废）", id.0)),
            None => Some(format!("员工编号 {}（档案不存在）", id.0)),
        })
        .collect();
    if !missing.is_empty() {
        return Err(AppError::message(format!(
            "调整范围里有人不在册：{}；请把范围改到在册的员工",
            missing.join("、")
        )));
    }
    // 同一个人、同一个险种只出一行（界面上重复选了就合并）
    let mut kinds: Vec<SocialKind> = Vec::new();
    for kind in &plan.kinds {
        if !kinds.contains(kind) {
            kinds.push(*kind);
        }
    }
    let mut rows = Vec::new();
    for employee_id in &plan.employees {
        let person = employees
            .get(employee_id)
            .expect("上面刚查过范围里的人都在册");
        // 这个人全部没作废的基数段一次读出，按险种在内存里挑
        let segments = repo::social::social_bases(conn, Some(*employee_id), false)?;
        for kind in &kinds {
            let mut own: Vec<&SocialBase> = segments
                .iter()
                .filter(|segment| segment.kind == *kind)
                .collect();
            own.sort_by(|left, right| {
                (left.start_month, left.id).cmp(&(right.start_month, right.id))
            });
            let (old, cut_to, problem) = match own.last() {
                None => (None, None, None),
                Some(latest) => {
                    let snapshot = SocialBaseSnapshot {
                        id: latest.id,
                        start_month: latest.start_month,
                        end_month: latest.end_month,
                        base_cents: latest.base_cents,
                    };
                    if latest.start_month > plan.start_month {
                        (
                            Some(snapshot),
                            None,
                            Some(format!(
                                "{}之后库里还有一段{}缴费基数（自 {} 起），新的一段会和它重叠；请先把那一段截止或作废",
                                plan.start_month.display(),
                                kind.label(),
                                latest.start_month.display()
                            )),
                        )
                    } else if latest.start_month == plan.start_month {
                        (
                            Some(snapshot),
                            None,
                            Some(format!(
                                "自 {} 起已经有一段{}缴费基数，请先把那一段改对或者作废",
                                plan.start_month.display(),
                                kind.label()
                            )),
                        )
                    } else if latest.end_month.is_none_or(|end| end >= plan.start_month) {
                        // 覆盖新段起始月：旧段截到上一个月
                        match plan.start_month.previous() {
                            Some(cut_to) => (Some(snapshot), Some(cut_to), None),
                            None => (
                                Some(snapshot),
                                None,
                                Some(format!(
                                    "新段起始月份 {} 太早，旧的一段截不出上一个月；请把起始月份改晚一点",
                                    plan.start_month.display()
                                )),
                            ),
                        }
                    } else {
                        // 旧段截止在新段之前：新段接在后面，旧段不动
                        (Some(snapshot), None, None)
                    }
                }
            };
            rows.push(BaseBatchRow {
                employee: *employee_id,
                employee_no: person.input.employee_no.clone(),
                name: person.input.name.clone(),
                kind: *kind,
                old,
                cut_to,
                new_start: plan.start_month,
                new_base_cents: plan.base_cents,
                problem,
            });
        }
    }
    Ok(rows)
}

/// 批量调整写入的主体：把预览那段计算**再跑一遍**（人员、基数、险种全部重校验），逐行核对预览时的现状，
/// 对不上就拒；全部干净才写入——旧段先截止、新段一直有效。返回写了多少人多少段。
pub(crate) fn batch_adjust_bases_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    plan: &BaseBatchPlan,
) -> Result<BaseBatchReport, AppError> {
    let Actor { at, operator } = *actor;

    // 1. 重新算一遍"现在要写什么"
    let rows = batch_rows_in(tx, ctx, plan)?;
    if rows.is_empty() {
        return Err(AppError::message("没有要写入的行：请检查人员和险种"));
    }

    // 2. 写入前重校验：逐行核对预览时的旧段。预览没做过、做过但数据变了，都拒——
    //    使用者看到的预览必须就是将要写进去的样子
    if plan.expected.is_empty() {
        return Err(AppError::message(PREVIEW_REQUIRED_HINT));
    }
    let mut expected: HashMap<(EmployeeId, SocialKind), &BaseBatchRow> = plan
        .expected
        .iter()
        .map(|row| ((row.employee, row.kind), row))
        .collect();
    if plan.expected.len() != expected.len() {
        // 同一人同一险种在预览里出现了两次：界面把预览的行原样带回来的，不该走到这里
        return Err(AppError::message(PREVIEW_CHANGED_HINT));
    }
    for row in &rows {
        let matches = expected
            .remove(&(row.employee, row.kind))
            .is_some_and(|expected_row| {
                expected_row.old == row.old && expected_row.cut_to == row.cut_to
            });
        if !matches {
            return Err(AppError::message(PREVIEW_CHANGED_HINT));
        }
    }
    if !expected.is_empty() {
        return Err(AppError::message(PREVIEW_CHANGED_HINT));
    }

    // 3. 有问题的行整批不写（预览里已经能看出，这里再拦一道）
    if let Some(problem) = rows.iter().find_map(|row| row.problem.clone()) {
        return Err(AppError::message(format!("批量调整没有写入：{problem}")));
    }

    // 4. 写入：先截止旧段（改它的截止月份），再插入一直有效的新段
    for row in &rows {
        if let (Some(old), Some(cut_to)) = (&row.old, row.cut_to) {
            let mut stored = repo::social::social_base(tx, old.id)?.ok_or_else(|| {
                AppError::message("要截止的那段缴费基数在数据文件里找不到了，请重新预览")
            })?;
            stored.end_month = Some(cut_to);
            repo::social::update_social_base(tx, &stored, at, operator)?;
        }
        let mut segment = SocialBase {
            id: SocialBaseId(0),
            employee_id: row.employee,
            kind: row.kind,
            base_cents: row.new_base_cents,
            start_month: row.new_start,
            end_month: None,
            note: plan.note.trim().to_string(),
            voided: false,
        };
        repo::social::insert_social_base(tx, &mut segment, at, operator).map_err(|error| {
            if error.is_unique_violation() {
                AppError::message(format!(
                    "{}在 {} 已经有一段{}缴费基数，请重新预览",
                    row.employee_no,
                    row.new_start.display(),
                    row.kind.label()
                ))
            } else {
                AppError::Storage(error)
            }
        })?;
    }

    // 5. 日志（不写金额）
    let employees = rows
        .iter()
        .map(|row| row.employee)
        .collect::<HashSet<_>>()
        .len();
    let kinds = rows
        .iter()
        .map(|row| row.kind)
        .collect::<HashSet<_>>()
        .len();
    audit_in(
        tx,
        at,
        operator,
        codes::audit::REGISTER,
        codes::entity::SOCIAL_BASE,
        &plan.start_month.display(),
        format!(
            "批量调整 {employees} 人 {kinds} 个险种的缴费基数，自 {} 起",
            plan.start_month.display()
        ),
    )?;
    Ok(BaseBatchReport {
        written: rows.len(),
        employees,
        start_month: plan.start_month,
    })
}

// ---------- 批量登记参保：先看后写（工作包 S6 的配套用例，做法照批量调整缴费基数） ----------

/// 逐人逐险种算"新增一段还是跳过"。预览和写入共用这一段（写入靠它重校验）。
///
/// 每行看这个人这个险种**起始月最新的那段**（没作废的）：
/// - 没有段 → 新增一段从计划的起始月开始；
/// - 最新段覆盖起始月（起始月 ≤ 计划起始月 ≤ 截止月或没有截止）→ 跳过，原因写"已登记：YYYY-MM 起××"；
/// - 最新段的起始月不早于计划起始月（同月会撞唯一约束，更晚会重叠）→ 跳过，原因同上；
/// - 最新段截止在计划起始月之前 → 新增一段接在后面（旧段不动——参保信息和基数不同，这里不做
///   "自动截止旧段"：启用自动计算后多一段"其他单位缴 / 不缴"是有意的登记，覆盖旧段要单独确认）。
///
/// 范围里有人不在册、险种没选：整批的问题，直接报错。
fn enroll_batch_rows_in(
    conn: &Connection,
    plan: &EnrollBatchPlan,
) -> Result<Vec<EnrollBatchRow>, AppError> {
    if plan.employees.is_empty() {
        return Err(AppError::message("请选择要登记的人员范围"));
    }
    if plan.kinds.is_empty() {
        return Err(AppError::message("请选择要登记的险种"));
    }
    let employees = employees_by_id(conn)?;
    // 范围里有人不在册：把人一次报全，改完再一次过
    let missing: Vec<String> = plan
        .employees
        .iter()
        .filter_map(|id| match employees.get(id) {
            Some(employee) if !employee.voided => None,
            Some(_) => Some(format!("员工编号 {}（档案已作废）", id.0)),
            None => Some(format!("员工编号 {}（档案不存在）", id.0)),
        })
        .collect();
    if !missing.is_empty() {
        return Err(AppError::message(format!(
            "登记范围里有人不在册：{}；请把范围改到在册的员工",
            missing.join("、")
        )));
    }
    // 同一个人、同一个险种只出一行（界面上重复选了就合并）
    let mut kinds: Vec<SocialKind> = Vec::new();
    for kind in &plan.kinds {
        if !kinds.contains(kind) {
            kinds.push(*kind);
        }
    }
    let mut rows = Vec::new();
    for employee_id in &plan.employees {
        let person = employees
            .get(employee_id)
            .expect("上面刚查过范围里的人都在册");
        // 这个人全部没作废的参保段一次读出，按险种在内存里挑
        let segments = repo::social::social_enrollments(conn, Some(*employee_id), false)?;
        for kind in &kinds {
            let mut own: Vec<&SocialEnrollment> = segments
                .iter()
                .filter(|segment| segment.kind == *kind)
                .collect();
            own.sort_by(|left, right| {
                (left.start_month, left.id).cmp(&(right.start_month, right.id))
            });
            let (action, skip_reason, existing) = match own.last() {
                None => (EnrollBatchAction::Add, None, None),
                Some(latest) => {
                    let snapshot = EnrollSegmentSnapshot {
                        id: latest.id,
                        start_month: latest.start_month,
                        end_month: latest.end_month,
                        status: latest.status,
                    };
                    let covered = latest.start_month <= plan.start_month
                        && latest.end_month.is_none_or(|end| end >= plan.start_month);
                    if covered || latest.start_month >= plan.start_month {
                        (
                            EnrollBatchAction::Skip,
                            Some(format!(
                                "已登记：{} 起{}",
                                latest.start_month.display(),
                                latest.status.label()
                            )),
                            Some(snapshot),
                        )
                    } else {
                        (EnrollBatchAction::Add, None, Some(snapshot))
                    }
                }
            };
            rows.push(EnrollBatchRow {
                employee: *employee_id,
                employee_no: person.input.employee_no.clone(),
                name: person.input.name.clone(),
                kind: *kind,
                action,
                skip_reason,
                existing,
                new_start: plan.start_month,
            });
        }
    }
    Ok(rows)
}

/// 批量登记写入的主体：把预览那段计算**再跑一遍**（人员、险种、现状全部重校验），逐行核对预览时的
/// 现状，对不上就拒；一个人都加不进去也拒。全部干净才写入——跳过的行不动，新增的行插一段
/// 从起始月起、不设截止的参保信息。返回新增、跳过各多少段。
pub(crate) fn enroll_batch_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    plan: &EnrollBatchPlan,
) -> Result<EnrollBatchReport, AppError> {
    let Actor { at, operator } = *actor;

    // 1. 重新算一遍"现在要写什么"
    let rows = enroll_batch_rows_in(tx, plan)?;
    let added_rows: Vec<&EnrollBatchRow> = rows
        .iter()
        .filter(|row| row.action == EnrollBatchAction::Add)
        .collect();

    // 2. 写入前重校验：逐行核对预览时的现状。预览没做过、做过但参保信息变了，都拒——
    //    使用者看到的预览必须就是将要写进去的样子
    if plan.expected.is_empty() {
        return Err(AppError::message(PREVIEW_REQUIRED_HINT));
    }
    let mut expected: HashMap<(EmployeeId, SocialKind), &EnrollBatchRow> = plan
        .expected
        .iter()
        .map(|row| ((row.employee, row.kind), row))
        .collect();
    if plan.expected.len() != expected.len() {
        // 同一人同一险种在预览里出现了两次：界面把预览的行原样带回来的，不该走到这里
        return Err(AppError::message(ENROLL_PREVIEW_CHANGED_HINT));
    }
    for row in &rows {
        let matches = expected
            .remove(&(row.employee, row.kind))
            .is_some_and(|expected_row| expected_row.existing == row.existing);
        if !matches {
            return Err(AppError::message(ENROLL_PREVIEW_CHANGED_HINT));
        }
    }
    if !expected.is_empty() {
        return Err(AppError::message(ENROLL_PREVIEW_CHANGED_HINT));
    }

    // 3. 一个人都加不进去：报错说明（预览里能看出全是跳过，写入时不悄悄交白卷）
    if added_rows.is_empty() {
        return Err(AppError::message(
            "这次批量登记没有要新增的参保信息：范围里的人选中的险种都已经登记过了；请检查人员、险种和起始月份",
        ));
    }

    // 4. 写入：新增的行插一段自起始月起、一直有效的参保信息（作废标记不采信，新增的一律未作废）
    for row in &added_rows {
        let mut segment = SocialEnrollment {
            id: SocialEnrollmentId(0),
            employee_id: row.employee,
            kind: row.kind,
            status: plan.status,
            start_month: row.new_start,
            end_month: None,
            note: plan.note.trim().to_string(),
            voided: false,
        };
        repo::social::insert_social_enrollment(tx, &mut segment, at, operator).map_err(
            |error| {
                if error.is_unique_violation() {
                    AppError::message(format!(
                        "{}在 {} 已经有一段{}参保信息，请重新预览",
                        row.employee_no,
                        row.new_start.display(),
                        row.kind.label()
                    ))
                } else {
                    AppError::Storage(error)
                }
            },
        )?;
    }

    // 5. 日志（一条；不写金额）
    let employees = rows
        .iter()
        .map(|row| row.employee)
        .collect::<HashSet<_>>()
        .len();
    let kinds = added_rows
        .iter()
        .map(|row| row.kind)
        .collect::<HashSet<_>>()
        .len();
    audit_in(
        tx,
        at,
        operator,
        codes::audit::REGISTER,
        codes::entity::SOCIAL_ENROLLMENT,
        &plan.start_month.display(),
        format!(
            "批量登记 {employees} 人 {kinds} 个险种的参保信息为{}，自 {} 起；新增 {} 段、跳过 {} 段",
            plan.status.label(),
            plan.start_month.display(),
            added_rows.len(),
            rows.len() - added_rows.len(),
        ),
    )?;
    Ok(EnrollBatchReport {
        added: added_rows.len(),
        skipped: rows.len() - added_rows.len(),
        employees,
        start_month: plan.start_month,
    })
}

// ---------- 参考值：上年度月平均应发 ----------

/// "上年度月平均应发"的主体（二期第 2 步开发方案 0.3 假设 4）：`year` 年度各**已封账**工资月份里这个人的
/// 应发工资合计 ÷ 有数的月数。开放月份不算（数字还会变）；当月不计发、或者应发一格是空的，那个月不算"有数"。
/// 月平均四舍五入到分。上一年度还没有已封账月份时合计和月数都是 0、带一句说明。
pub(crate) fn prev_year_avg_in(
    conn: &Connection,
    employee: EmployeeId,
    year: i16,
) -> Result<PrevYearAvg, AppError> {
    let gross_item = repo::pay::pay_items(conn)?
        .into_iter()
        .find(|item| item.code == pay_item::GROSS_PAY)
        .ok_or_else(|| AppError::message("程序的问题：预置项目「应发工资」不见了"))?;
    let mut periods = repo::pay::pay_periods(conn)?;
    periods.sort_by_key(|period| period.month.0);
    let mut total = 0i64;
    let mut months = 0u32;
    let mut closed = 0u32;
    for period in periods {
        if period.status != PeriodStatus::Closed || period.month.0.year != year {
            continue;
        }
        closed += 1;
        let member =
            repo::pay::pay_member_of(conn, period.id, employee)?.filter(|member| member.active);
        let Some(member) = member else {
            continue;
        };
        let cents = repo::pay::pay_entries_of(conn, member.id)?
            .into_iter()
            .find(|entry| entry.item_id == gross_item.id)
            .and_then(|entry| entry.amount_cents);
        if let Some(cents) = cents {
            total = add_cents(total, cents)?;
            months += 1;
        }
    }
    // 合计 ÷ 月数，四舍五入到分：(2 × 合计 + 月数) ÷ (2 × 月数) 取整数部分就是四舍五入，
    // 整数算术、没有浮点（红线 6）；i128 防乘 2 溢出
    let avg_cents = (months > 0).then(|| {
        let doubled = i128::from(total) * 2 + i128::from(months);
        let rounded = doubled / (i128::from(months) * 2);
        i64::try_from(rounded).unwrap_or(i64::MAX)
    });
    let note = if closed == 0 {
        format!("{year} 年还没有已封账的工资月份，算不出 {year} 年的月平均应发")
    } else if months == 0 {
        format!("{year} 年已封账的工资月份里没有这个人的应发工资记录（比如当月不计发）")
    } else {
        String::new()
    };
    Ok(PrevYearAvg {
        year,
        total_cents: total,
        months,
        avg_cents,
        note,
    })
}

// ---------- 欠款台账 ----------

/// 一笔记录算不算进余额：没作废的都算，但 `exclude_period` 那个月**程序自动记的**不算——
/// 本月刚产生的欠款不能本月就补扣（二期第 2 步开发方案 1.4.4），生成补扣的那一遍计算要先把它们摘出去；
/// 那个月手工登记的记录照算。`is_auto` 对欠款行是 `source == auto`，对补差行是 `auto` 标记。
fn counts_toward_balance(
    record_period: PayPeriodId,
    is_auto: bool,
    exclude_period: Option<PayPeriodId>,
) -> bool {
    exclude_period != Some(record_period) || !is_auto
}

/// 一笔补差算不算"收回欠款"：补扣 + 不计税名目"补扣欠扣"。余额的定义（二期第 2 步开发方案 1.4.4：
/// Σ 未作废的欠款 − Σ 未作废的补扣欠款）和 [`arrears_balance_in`] 都以这两个判定为准，
/// 明细清单（`arrears_rows_in`）用的是同一对函数，口径不会走样。
fn is_arrears_recovery(record: &PayAdjustment) -> bool {
    record.kind == AdjustmentKind::BackDeduct && record.category == Some(NoTaxCategory::Arrears)
}

/// 这个人未还的欠款余额（单位"分"）：Σ 未作废欠款行的**带符号**金额（正数是产生，负数是手工收回）
/// − Σ 未作废的补扣欠款补差（[`is_arrears_recovery`]）。`exclude_period` 给了就**不算那个月份里
/// 程序自动生成的两类记录**——`social_arrears` 里 `source = auto` 的行、`pay_adjustment` 里补扣欠款且
/// `auto = 1` 的记录；那个月手工登记的（含手工收回的负数行）照算。公开用例
/// [`HrService::arrears_balance`] 传 `None`。
pub(crate) fn arrears_balance_in(
    conn: &Connection,
    employee: EmployeeId,
    exclude_period: Option<PayPeriodId>,
) -> Result<i64, AppError> {
    let mut produced = 0i64;
    for record in repo::social::social_arrears_list(conn, None, Some(employee), false)? {
        if !counts_toward_balance(
            record.period_id,
            record.source == ArrearsSource::Auto,
            exclude_period,
        ) {
            continue;
        }
        // 欠款行按带符号金额算：正数的产生加上去，负数的手工收回自然抵减
        produced = add_cents(produced, record.amount_cents)?;
    }
    let mut recovered = 0i64;
    for record in repo::pay::pay_adjustments(conn, None, Some(employee), false)? {
        if !is_arrears_recovery(&record)
            || !counts_toward_balance(record.period_id, record.auto, exclude_period)
        {
            continue;
        }
        // 补扣记的是负数；收回的钱从余额里减
        let positive = record
            .amount_cents
            .checked_neg()
            .ok_or_else(|| AppError::message("金额超出系统能计算的范围"))?;
        recovered = add_cents(recovered, positive)?;
    }
    produced
        .checked_sub(recovered)
        .ok_or_else(|| AppError::message("金额超出系统能计算的范围"))
}

/// 欠款余额清单的主体：有欠款流水的人逐人一行（余额、构成、最早未还月份）。
/// 余额不为 0 的才列（还清了的人在构成里也看不到新东西）；按工号排列。
pub(crate) fn arrears_rows_in(
    conn: &Connection,
    ctx: &Context,
) -> Result<Vec<ArrearsRow>, AppError> {
    let employees = employees_by_id(conn)?;
    let months: HashMap<PayPeriodId, PayMonth> = repo::pay::pay_periods(conn)?
        .into_iter()
        .map(|period| (period.id, period.month))
        .collect();
    let mut produced: BTreeMap<EmployeeId, i64> = BTreeMap::new();
    let mut recovered: BTreeMap<EmployeeId, i64> = BTreeMap::new();
    let mut entries: BTreeMap<EmployeeId, Vec<ArrearsEntryRow>> = BTreeMap::new();
    for record in repo::social::social_arrears_list(conn, None, None, false)? {
        // 欠款行按带符号金额汇总：正数的产生加上去，负数的手工收回自然抵减
        let total = produced.entry(record.employee_id).or_default();
        *total = add_cents(*total, record.amount_cents)?;
        if let Some(month) = months.get(&record.period_id).copied() {
            // 负数行是手工收回（本人交现金这类不从工资扣的收回），按收回的流水列出
            let is_recovery = record.amount_cents < 0;
            let entry_id = record.id;
            entries
                .entry(record.employee_id)
                .or_default()
                .push(ArrearsEntryRow {
                    month,
                    flow: if is_recovery {
                        ArrearsFlow::Recovered
                    } else {
                        ArrearsFlow::Produced
                    },
                    source_label: if is_recovery {
                        "手工收回".to_string()
                    } else {
                        record.source.label().to_string()
                    },
                    amount_cents: record.amount_cents,
                    reason: record.reason.clone(),
                    record: Some(entry_id),
                });
        }
    }
    for record in repo::pay::pay_adjustments(conn, None, None, false)? {
        if !is_arrears_recovery(&record) {
            continue;
        }
        let positive = record
            .amount_cents
            .checked_neg()
            .ok_or_else(|| AppError::message("金额超出系统能计算的范围"))?;
        let total = recovered.entry(record.employee_id).or_default();
        *total = add_cents(*total, positive)?;
        if let Some(month) = months.get(&record.period_id).copied() {
            entries
                .entry(record.employee_id)
                .or_default()
                .push(ArrearsEntryRow {
                    month,
                    flow: ArrearsFlow::Recovered,
                    source_label: if record.auto {
                        ArrearsSource::Auto.label().to_string()
                    } else {
                        ArrearsSource::Manual.label().to_string()
                    },
                    amount_cents: positive,
                    reason: record.reason.clone(),
                    // 从工资补扣的收回不是台账行，作废要走补差的作废，欠款块不提供入口
                    record: None,
                });
        }
    }
    let mut rows = Vec::new();
    for (employee_id, mut flows) in entries {
        let balance = produced
            .get(&employee_id)
            .copied()
            .unwrap_or_default()
            .checked_sub(recovered.get(&employee_id).copied().unwrap_or_default())
            .ok_or_else(|| AppError::message("金额超出系统能计算的范围"))?;
        if balance == 0 {
            continue;
        }
        flows.sort_by_key(|flow| flow.month.0);
        let (employee_no, name, department) = row_person(&employees, ctx, employee_id);
        let earliest_month = flows
            .iter()
            .filter(|flow| flow.flow == ArrearsFlow::Produced)
            .map(|flow| flow.month)
            .min();
        rows.push(ArrearsRow {
            employee: employee_id,
            employee_no,
            name,
            department,
            balance_cents: balance,
            earliest_month,
            entries: flows,
        });
    }
    rows.sort_by(|left, right| left.employee_no.cmp(&right.employee_no));
    Ok(rows)
}

/// 手工收回一笔欠款的主体（存储与服务分册 3.1 `record_manual_recover`）：本人交现金、离职结算这类
/// **不从工资扣**的收回，在欠款台账里落一行**负数**（`source = manual`，金额 = −登记的数），
/// 登记在指定的编辑中月份上。不写补差记录、**不动工资**——通过工资补扣的收回走"一次性发放与补差"里
/// 的手工登记（补扣欠款），那边的记录本来就按 [`is_arrears_recovery`] 进余额，不需要这里再记一遍。
///
/// 校验的顺序：月份是编辑中的（[`ensure_editable`]，收回登记跟着工资月份锁，已封账、已作废的月份连
/// 触发器也拦）→ 原因非空 → 员工存在且没作废 → 金额是正数 → 不超过未还余额（[`arrears_balance_in`]）。
/// 收回落账后余额相应减少；作废这笔收回（[`void_arrears_in`]），等于这笔欠款恢复未还。
pub(crate) fn record_manual_recover_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    employee: EmployeeId,
    month: PayMonth,
    amount_cents: i64,
    reason: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;

    // 1. 登记的月份必须是编辑中的（收回跟着工资月份锁）
    let period = period_by_month(tx, month)?;
    ensure_editable(tx, period.id)?;

    // 2. 原因、人、金额
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message(REASON_REQUIRED));
    }
    let Some(person) = repo::employee::employee(tx, employee)?.filter(|person| !person.voided)
    else {
        return Err(AppError::message("请选择一名没有作废的员工"));
    };
    if amount_cents <= 0 {
        return Err(AppError::message(
            "收回金额要填正数（登记他实际交回来的数；分几笔收就登记几笔）",
        ));
    }
    let balance = arrears_balance_in(tx, employee, None)?;
    if amount_cents > balance {
        return Err(AppError::message(format!(
            "收回的金额超过了这个人未还的欠款余额（余额 {}，收回 {}）；请按实际收回的数登记",
            yuan_text(balance),
            yuan_text(amount_cents)
        )));
    }

    // 3. 台账里落一行负数（source = manual）；不写补差记录、不重算工资
    let mut record = SocialArrears {
        id: SocialArrearsId(0),
        employee_id: employee,
        period_id: period.id,
        amount_cents: amount_cents
            .checked_neg()
            .ok_or_else(|| AppError::message("金额超出系统能计算的范围"))?,
        source: ArrearsSource::Manual,
        reason: reason.to_string(),
        voided: false,
        void_reason: String::new(),
    };
    repo::social::insert_social_arrears(tx, &mut record, at, operator)?;

    // 4. 日志（不写金额）
    audit_in(
        tx,
        at,
        operator,
        codes::audit::REGISTER,
        codes::entity::SOCIAL_ARREARS,
        &record.id.to_string(),
        format!(
            "{}收回社保欠款一笔，登记在 {}；原因：{reason}",
            label_of(&person.input.employee_no, &person.input.name),
            month.display()
        ),
    )
}

/// 作废一笔欠款的主体：只标 `voided`（作废原因写进 `void_reason`）。
/// `source = auto` 的行不能单独作废——它随当月重算整批重写；行所属月份已封账时触发器也拦
/// （错误用 [`explain_write_error`] 换成封账拦截的同一句）。
pub(crate) fn void_arrears_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    id: SocialArrearsId,
    reason: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message(REASON_REQUIRED));
    }
    let Some(record) = repo::social::social_arrears(tx, id)? else {
        return Err(AppError::message(
            "要作废的这笔欠款在数据文件里找不到了，请关掉对话框重新打开",
        ));
    };
    if record.voided {
        return Err(AppError::message("这笔欠款已经作废"));
    }
    if record.source == ArrearsSource::Auto {
        return Err(AppError::message(AUTO_VOID_HINT));
    }
    let employees = employees_by_id(tx)?;
    let month = repo::pay::pay_period(tx, record.period_id)?.map(|period| period.month);
    let month_text = month.map_or_else(
        || format!("编号 {}", record.period_id.0),
        |month| month.display(),
    );
    repo::social::void_social_arrears(tx, id, reason, at, operator)
        .map_err(|error| explain_write_error(tx, error, record.period_id))?;
    audit_in(
        tx,
        at,
        operator,
        codes::audit::VOID,
        codes::entity::SOCIAL_ARREARS,
        &id.to_string(),
        format!(
            "作废 {}{month_text}的一笔社保欠款；原因：{reason}",
            person_label(&employees, record.employee_id),
        ),
    )
}

// ---------- 启用自动计算 ----------

/// 自动计算的启用状态（存储与服务分册 3.5 的读法）：五个预置项目是不是都已经带上了对应的公式槽；
/// 启用那一条操作日志的时间和操作人（新的在前翻页找，找到最近的一条就停）。
pub(crate) fn social_auto_status_in(conn: &Connection) -> Result<SocialAutoStatus, AppError> {
    let items = repo::pay::pay_items(conn)?;
    let enabled = PayFormula::SOCIAL_SLOTS.iter().all(|slot| {
        items
            .iter()
            .find(|item| item.code == slot.as_str())
            .is_some_and(|item| item.source == PaySource::Formula && item.formula == Some(*slot))
    });
    let mut found: Option<(String, String)> = None;
    let mut before: Option<i64> = None;
    while found.is_none() {
        let page = repo::system::audit_log(conn, before, AUDIT_PAGE)?;
        if page.is_empty() {
            break;
        }
        if let Some(entry) = page.iter().find(|entry| {
            entry.action == codes::audit::MODIFY
                && entry.entity_type == codes::entity::PAY_ITEM
                && entry.entity_id == ENABLE_ENTITY_ID
        }) {
            found = Some((entry.acted_at.clone(), entry.actor.clone()));
        } else {
            before = Some(page.last().map_or(0, |entry| entry.id));
        }
    }
    let (enabled_at, enabled_by) = match found {
        Some((at, by)) => (Some(at), Some(by)),
        None => (None, None),
    };
    Ok(SocialAutoStatus {
        enabled,
        enabled_at,
        enabled_by,
    })
}

/// 启用自动计算的主体（二期第 2 步开发方案 1.4.1）。一个事务里做完四件事，调用方（外壳或示例数据）
/// 已经在事务里：
///
/// ① **核对**五个预置项目（`social_pension` / `social_unemployment` / `social_medical` /
///    `social_critical_illness` / `social_hpf`）都在、内置标记没被改过、来源还是"手工录入"、
///    对应的公式槽没有被别的启用项目占着，不满足就拒（说明是哪一项不对）；五个都已经带公式 = 已经启用过，
///    直接拒（只做单向，不提供"停用"）；
/// ② 把它们的 `source` 改成"按公式算"、`formula` 改成对应的槽。这是**唯一一处允许改预置项目来源的地方**：
///    `save_pay_item` 对内置项目锁死编码、种类、来源、公式，这里绕过那把锁但保留其余约定——
///    先照 [`save_pay_item_in`] 同样的条件查过公式槽占用和内置标记，然后直接用仓储的
///    `update_pay_item` 整行写回，除这两栏外其余栏（名称、种类、四个属性、取整、导出列、顺序、状态）
///    都是库里读出来的原值，一字不改；
/// ③ **编辑中的月份**里这五项已经手工填过数的格转成覆盖值（`origin = override`、金额原样，
///    显示的数不变；系统数由随后的重算刷进去）。已封账、已作废的月份一格不动——快照自包含，照旧复算。
///    已移出名单的人的格也转（重算碰不到他们，不转的话将来回到名单时手工数会被无声覆盖）；
/// ④ 对编辑中的月份逐个重算。参保、基数、参数没录齐的人会进"算不出来"（领域层第 4.5 步），
///    这正是启用前要二次确认的事；缺必需参数（工资规则那十个键）的月份整月写不进，照旧亮"结果不是最新的"。
///
/// 转成覆盖值的原因没有逐格记（`pay_entry` 表没有"原因"栏），写在启用日志的摘要里：
/// "启用自动计算之前手工填的数"。日志 `modify` / `pay_item`，不写金额。
pub(crate) fn enable_social_auto_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
) -> Result<SocialAutoReport, AppError> {
    let Actor { at, operator } = *actor;

    // ① 核对五个预置项目
    let items = repo::pay::pay_items(tx)?;
    let mut problems: Vec<String> = Vec::new();
    let mut already = 0usize;
    let mut targets: Vec<(PayItem, PayFormula)> = Vec::new();
    for slot in PayFormula::SOCIAL_SLOTS {
        let code = slot.as_str();
        let Some(item) = items.iter().find(|item| item.code == code) else {
            problems.push(format!("预置项目「{code}」不见了，数据文件可能被改过"));
            continue;
        };
        if !item.builtin {
            problems.push(format!("「{}」的内置标记被改过，不能再动它", item.name));
            continue;
        }
        if item.status != ItemStatus::Active {
            problems.push(format!("「{}」已经停用；它是程序要用到的项目", item.name));
            continue;
        }
        if item.source == PaySource::Formula {
            already += 1;
            if item.formula != Some(slot) {
                problems.push(format!(
                    "「{}」已经是按公式算的项目，公式却不是{}这一槽",
                    item.name,
                    slot.label()
                ));
            }
            continue;
        }
        if item.source != PaySource::Manual {
            problems.push(format!(
                "「{}」不是手工录入的项目（现在是「{}」），来源被改过",
                item.name,
                item.source.label()
            ));
            continue;
        }
        if let Some(holder) = items.iter().find(|other| {
            other.id != item.id && other.status == ItemStatus::Active && other.formula == Some(slot)
        }) {
            problems.push(format!(
                "{}这个公式已经由「{}」在用，同一个公式只能有一个启用的项目",
                slot.label(),
                holder.name
            ));
            continue;
        }
        targets.push((item.clone(), slot));
    }
    if already == PayFormula::SOCIAL_SLOTS.len() {
        return Err(AppError::message(
            "社保公积金自动计算已经启用过，不用再启用（只做单向，不提供停用）",
        ));
    }
    if !problems.is_empty() {
        return Err(AppError::message(format!(
            "现在不能启用自动计算：{}",
            problems.join("；")
        )));
    }
    let target_ids: HashSet<PayItemId> = targets.iter().map(|(item, _)| item.id).collect();

    // ② 来源改成"按公式算"、公式改成对应的槽；其余栏原样写回
    for (mut item, slot) in targets {
        item.source = PaySource::Formula;
        item.formula = Some(slot);
        repo::pay::update_pay_item(tx, &item, at, operator)?;
    }

    // ③＋④ 逐个编辑中的月份：手工数转覆盖值，然后重算
    let mut overridden_cells = 0usize;
    let mut recalculated_months = 0usize;
    let mut problem_people: HashSet<EmployeeId> = HashSet::new();
    let mut periods = repo::pay::pay_periods(tx)?;
    periods.sort_by_key(|period| period.month.0);
    for period in periods
        .into_iter()
        .filter(|period| period.status == PeriodStatus::Open)
    {
        for entry in repo::pay::pay_entries(tx, period.id)? {
            if !target_ids.contains(&entry.item_id)
                || entry.origin != EntryOrigin::Manual
                || entry.amount_cents.is_none()
            {
                continue;
            }
            let mut converted = entry;
            converted.origin = EntryOrigin::Override;
            repo::pay::update_pay_entry(tx, &converted, at, operator)?;
            overridden_cells += 1;
        }
        let summary = recalculate_in(tx, at, ctx, &period, operator)?;
        recalculated_months += 1;
        for problem in summary.problems {
            problem_people.insert(problem.employee);
        }
    }

    // 日志（不写金额；覆盖的原因在摘要里）
    audit_in(
        tx,
        at,
        operator,
        codes::audit::MODIFY,
        codes::entity::PAY_ITEM,
        ENABLE_ENTITY_ID,
        format!(
            "{ENABLE_SUMMARY_PREFIX}：五个项目改为按基数和比例计算；编辑中月份 {overridden_cells} 格手工数转为覆盖值（原因：{OVERRIDE_REASON}）"
        ),
    )?;
    Ok(SocialAutoReport {
        overridden_cells,
        recalculated_months,
        problem_employees: problem_people.len(),
    })
}

/// 错误提示里金额的写法：不带千分位的元、两位小数（和值文本一致；提示可以说金额，日志不行）。
fn yuan_text(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let absolute = cents.unsigned_abs();
    format!("{sign}{}.{:02}", absolute / 100, absolute % 100)
}

// ---------- 用例的外壳 ----------

impl HrService {
    /// 参保信息清单：按筛选条件（部门、险种、状态、是否含作废）。工号、姓名、部门已翻译。只读。
    pub fn enrollments(&self, filter: SocialFilter) -> Result<Vec<SocialEnrollmentRow>, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            enrollment_rows_in(conn, &ctx, &filter)
        })
    }

    /// 登记或修改一段参保信息：`row.id` 是 0 就是新增，保存后编号回填。同人同险种的段不能重叠、
    /// 截止月份不能早于起始月份；被拒时什么都不写（问题按字段带回，界面就地提示）。
    ///
    /// 不针对某个工资月份，不受封账拦截：参保的日期段可以落在已封账月份，已封账月份存的数不变
    /// （二期方案 5.6）。
    pub fn save_enrollment(&self, row: &mut SocialEnrollment) -> Result<(), AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            save_enrollment_in(tx, &actor, row)
        })
    }

    /// 作废一段参保信息（要原因，记进操作日志）。只标作废、不删除。
    pub fn void_enrollment(&self, id: SocialEnrollmentId, reason: &str) -> Result<(), AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            void_enrollment_in(tx, &actor, id, reason)
        })
    }

    /// 缴费基数清单：按筛选条件（部门、险种、是否含作废），每行带这个人"上年度月平均应发"的参考值
    /// （按当前年份的上一年算）。只读。
    pub fn social_bases(&self, filter: SocialFilter) -> Result<Vec<SocialBaseRow>, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            social_base_rows_in(conn, &ctx, &filter)
        })
    }

    /// 登记或修改一段缴费基数：`row.id` 是 0 就是新增，保存后编号回填。基数不能是负数，
    /// 同人同险种的段不能重叠、截止月份不能早于起始月份；被拒时什么都不写。日志不写金额。
    ///
    /// 不针对某个工资月份，不受封账拦截（同参保信息）。
    pub fn save_social_base(&self, row: &mut SocialBase) -> Result<(), AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            save_social_base_in(tx, &actor, row)
        })
    }

    /// 作废一段缴费基数（要原因，记进操作日志）。只标作废、不删除。
    pub fn void_social_base(&self, id: SocialBaseId, reason: &str) -> Result<(), AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            void_social_base_in(tx, &actor, id, reason)
        })
    }

    /// 批量调整缴费基数的预览（先看后写的"看"）：逐人逐险种列出旧的一段怎么截止、新的一段怎么起，
    /// 有问题的行带原因。只读，不写库。确认之后把返回的 `rows` 原样放进 [`BaseBatchPlan::expected`]
    /// 调 [`HrService::batch_adjust_bases`]。
    pub fn preview_base_batch(&self, plan: &BaseBatchPlan) -> Result<BaseBatchPreview, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            let rows = batch_rows_in(conn, &ctx, plan)?;
            Ok(BaseBatchPreview {
                error_rows: rows.iter().filter(|row| row.problem.is_some()).count(),
                employees: rows
                    .iter()
                    .map(|row| row.employee)
                    .collect::<HashSet<_>>()
                    .len(),
                kinds: rows
                    .iter()
                    .map(|row| row.kind)
                    .collect::<HashSet<_>>()
                    .len(),
                rows,
            })
        })
    }

    /// 批量调整缴费基数的写入（先看后写的"写"）：写入前把人员、基数、险种、旧段全部重校验，
    /// 和预览对不上的（预览之后有人改过基数）整批拒；有问题的行整批不写。写入是"旧段截止到新段前一月、
    /// 新段一直有效"，日志记一条（人数、险种数、起始月，不写金额）。
    pub fn batch_adjust_bases(&self, plan: &BaseBatchPlan) -> Result<BaseBatchReport, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            batch_adjust_bases_in(tx, &ctx, &actor, plan)
        })
    }

    /// 批量登记参保的预览（先看后写的"看"）：逐人逐险种列出"新增 / 跳过（原因）"。只读，不写库。
    /// 确认之后把返回的 `rows` 原样放进 [`EnrollBatchPlan::expected`] 调 [`HrService::enroll_batch`]。
    pub fn preview_enroll_batch(
        &self,
        plan: &EnrollBatchPlan,
    ) -> Result<EnrollBatchPreview, AppError> {
        self.read(|conn| {
            let rows = enroll_batch_rows_in(conn, plan)?;
            let added = rows
                .iter()
                .filter(|row| row.action == EnrollBatchAction::Add)
                .count();
            Ok(EnrollBatchPreview {
                added,
                skipped: rows.len() - added,
                employees: rows
                    .iter()
                    .map(|row| row.employee)
                    .collect::<HashSet<_>>()
                    .len(),
                rows,
            })
        })
    }

    /// 批量登记参保的写入（先看后写的"写"）：写入前把人员、险种、每行的现状全部重校验，
    /// 和预览对不上的（预览之后有人改过参保信息）整批拒；一个人都加不进去也拒。
    /// 写入是"跳过的行不动、新增的行插一段自起始月起一直有效的参保信息"，日志记一条
    /// （人数、险种数、状态、起始月，不写金额）。
    pub fn enroll_batch(&self, plan: &EnrollBatchPlan) -> Result<EnrollBatchReport, AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            enroll_batch_in(tx, &actor, plan)
        })
    }

    /// "上年度月平均应发"参考值：`year` 年度各已封账工资月份此人应发工资合计、有数的月数、月平均
    /// （四舍五入到分）。界面传当前年份的上一年（如现在是 2027 年就传 2026）。上一年度还没有已封账月份时
    /// 合计和月数是 0、说明文字里写了原因。只读。
    pub fn prev_year_avg_gross(
        &self,
        employee: EmployeeId,
        year: i16,
    ) -> Result<PrevYearAvg, AppError> {
        self.read(|conn| prev_year_avg_in(conn, employee, year))
    }

    /// 欠款余额清单：有欠款流水、余额不为 0 的人逐人一行（余额、构成、最早未还月份），按工号排列。只读。
    pub fn arrears_list(&self) -> Result<Vec<ArrearsRow>, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            arrears_rows_in(conn, &ctx)
        })
    }

    /// 这个人未还的欠款余额（单位"分"）：Σ 未作废的欠款 − Σ 未作废的补扣欠款。余额只在这里定义
    /// （二期第 2 步开发方案 1.4.4），缴费明细导出和界面都调它。只读。
    pub fn arrears_balance(&self, employee: EmployeeId) -> Result<i64, AppError> {
        self.read(|conn| arrears_balance_in(conn, employee, None))
    }

    /// 手工收回一笔社保欠款（本人交现金、离职结算这类**不从工资扣**的收回）：在欠款台账里落一行负数
    /// （登记在指定的**编辑中**月份上），余额相应减少；不写补差记录、不动当月工资——通过工资补扣的
    /// 收回请在"一次性发放与补差"里手工登记。要原因；收回的金额不能超过未还余额；作废这笔收回，
    /// 等于这笔欠款恢复未还。已封账、已作废的月份被拒。
    pub fn record_manual_recover(
        &self,
        employee: EmployeeId,
        month: PayMonth,
        amount_cents: i64,
        reason: &str,
    ) -> Result<(), AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            record_manual_recover_in(tx, &actor, employee, month, amount_cents, reason)
        })
    }

    /// 作废一笔欠款记录（要原因）。手工登记的才能单独作废；计算自动记的（`source = auto`）随当月重算
    /// 整批重写，单独作废被拒；行所属月份已封账或已作废时被拦（触发器）。
    pub fn void_arrears(&self, id: SocialArrearsId, reason: &str) -> Result<(), AppError> {
        self.transaction(|tx| {
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            void_arrears_in(tx, &actor, id, reason)
        })
    }

    /// 自动计算的启用状态：五个预置项目是不是已经带公式、哪天由谁启用的（操作日志里那一条）。只读。
    pub fn social_auto_status(&self) -> Result<SocialAutoStatus, AppError> {
        self.read(social_auto_status_in)
    }

    /// 启用社保公积金自动计算（二次确认由界面做，确认框要写明的三件事见二期第 2 步开发方案 0.5）。
    /// 一个事务里做完四件事：核对五个预置项目 → 改成公式项 → 编辑中月份里这五项的手工数转成覆盖值
    /// （显示的数不变）→ 逐个编辑中的月份重算。返回转成覆盖的格数、重算了几个月、几个人因此进了
    /// "算不出来"。重复启用被拒；只做单向，不提供"停用"。
    pub fn enable_social_auto(&self) -> Result<SocialAutoReport, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            enable_social_auto_in(tx, &ctx, &actor)
        })
    }
}

// ---------- 单元测试：余额的排除月份 ----------
//
// `arrears_balance_in` 是 `pub(crate)`、带 `exclude_period` 参数，集成测试够不着（S4 按这个签名调用它），
// 所以放在这里测。数据全部编造；每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属目录），测完清理。

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HrService;
    use hr_domain::model::{Employee, EmployeeInput};
    use hr_domain::pay_model::{PayAdjustmentId, PayPeriod, SocialArrears, TaxMethod, TaxPeriod};
    use hr_storage::{OpenOptions, Storage};
    use std::path::{Path, PathBuf};

    /// 测试里所有写入用同一个固定的时间。
    const AT: &str = "2027-03-01 09:00:00";
    const BY: &str = "测试用户";

    /// 测试专用的临时数据目录，测完整个删掉。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("hr_sys_app_social_{}_{tag}", std::process::id()));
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

    /// 一个带预置数据的数据文件：一名员工、两个编辑中的工资月份（M、N）。
    // 字段按这个顺序声明：数据文件（连同打开的连接）先释放，临时目录才删得掉（Windows 上文件被占用着删不了）。
    struct Scenario {
        storage: Storage,
        employee: EmployeeId,
        period_m: PayPeriodId,
        period_n: PayPeriodId,
        _dir: TempDir,
    }

    impl Scenario {
        fn new(tag: &str) -> Self {
            let dir = TempDir::new(tag);
            let (service, _) = HrService::open(dir.path(), BY).expect("打开数据文件");
            drop(service);
            let (storage, _) =
                Storage::open(&OpenOptions::new(dir.path(), AT)).expect("直接打开数据文件");
            let conn = storage.connection();
            let input = EmployeeInput {
                employee_no: "T0001".to_string(),
                name: "测试甲".to_string(),
                id_number: "000000201507010001".to_string(),
                company_entry_date: hr_domain::dates::parse_day("2015-07-01", "date").ok(),
                first_entry_date: hr_domain::dates::parse_day("2015-07-01", "date").ok(),
                employment_status: codes::status::ON_DUTY.to_string(),
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            let period_m = Self::open_month(conn, "2027-01");
            let period_n = Self::open_month(conn, "2027-02");
            Self {
                storage,
                employee: employee.id,
                period_m,
                period_n,
                _dir: dir,
            }
        }

        /// 直接写一个编辑中的工资月份（走服务层的新建用例要过名单规则，这里只要一个能挂记录的月份）。
        fn open_month(conn: &Connection, month: &str) -> PayPeriodId {
            let tax_period = TaxPeriod::parse(month).expect("测试税款所属期有效");
            let mut period = PayPeriod {
                id: PayPeriodId(0),
                month: PayMonth::parse(month).expect("测试工资月份有效"),
                planned_pay_date: hr_domain::dates::parse_day(&format!("{month}-10"), "date")
                    .expect("测试发放日期有效"),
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
            };
            repo::pay::insert_pay_period(conn, &mut period, AT, BY).expect("写工资月份");
            period.id
        }

        /// 写一笔欠款记录（金额单位"分"）。
        fn arrears(&self, period: PayPeriodId, source: ArrearsSource, amount: i64) {
            let mut record = SocialArrears {
                id: SocialArrearsId(0),
                employee_id: self.employee,
                period_id: period,
                amount_cents: amount,
                source,
                reason: "测试欠款（编造）".to_string(),
                voided: false,
                void_reason: String::new(),
            };
            repo::social::insert_social_arrears(self.storage.connection(), &mut record, AT, BY)
                .expect("写欠款");
        }

        /// 写一笔补扣欠款的补差记录（金额是负数，单位"分"）；`auto` 是不是程序自动生成的。
        fn recovery(&self, period: PayPeriodId, auto: bool, amount: i64) {
            let mut record = PayAdjustment {
                id: PayAdjustmentId(0),
                period_id: period,
                employee_id: self.employee,
                kind: AdjustmentKind::BackDeduct,
                amount_cents: -amount,
                tax_method: TaxMethod::None,
                category: Some(NoTaxCategory::Arrears),
                in_gross: false,
                in_union_base: false,
                reason: "测试收回（编造）".to_string(),
                origin_period_id: None,
                auto,
                voided: false,
            };
            repo::pay::insert_pay_adjustment(self.storage.connection(), &mut record, AT, BY)
                .expect("写补差");
        }
    }

    /// 排除月份只摘那个月的**自动**记录：M 月的自动欠款、自动补扣不算，M 月的手工欠款照算，
    /// 别的月份（N 月的自动欠款）全都算。余额的定义不变，只是排除的范围跟着 `exclude_period` 走。
    #[test]
    fn balance_excludes_only_the_given_period_auto_records() {
        let scenario = Scenario::new("balance");
        let conn = scenario.storage.connection();
        // M 月：自动欠款 500、手工欠款 300、手工收回的负数行 −150、自动补扣 200、手工补扣 100
        scenario.arrears(scenario.period_m, ArrearsSource::Auto, 500);
        scenario.arrears(scenario.period_m, ArrearsSource::Manual, 300);
        scenario.arrears(scenario.period_m, ArrearsSource::Manual, -150);
        scenario.recovery(scenario.period_m, true, 200);
        scenario.recovery(scenario.period_m, false, 100);
        // N 月：自动欠款 1000
        scenario.arrears(scenario.period_n, ArrearsSource::Auto, 1000);
        // 全量（欠款行带符号算）：500 + 300 − 150 + 1000 − 200 − 100 = 1350
        assert_eq!(
            arrears_balance_in(conn, scenario.employee, None).expect("取余额"),
            1350
        );
        // 排除 M 月的自动记录（自动欠款 500、自动补扣 200），M 月的手工欠款 300、手工收回的
        // 负数行 −150、手工补扣 100 照算：300 − 150 + 1000 − 100 = 1050
        assert_eq!(
            arrears_balance_in(conn, scenario.employee, Some(scenario.period_m)).expect("取余额"),
            1050
        );
        // 排除 N 月：500 + 300 − 150 − 200 − 100 = 350
        assert_eq!(
            arrears_balance_in(conn, scenario.employee, Some(scenario.period_n)).expect("取余额"),
            350
        );
    }

    /// 两段起止的重叠判定：截止为空 = 一直有效，和后面任何一段都重叠；恰好相接（上月止、本月起）不算重叠。
    #[test]
    fn span_overlap_matches_the_payroll_rule() {
        let ym = |text: &str| YearMonth::parse(text).expect("测试月份有效");
        let jan_to_mar = (ym("2027-01"), Some(ym("2027-03")));
        let apr_on = (ym("2027-04"), None);
        let mar_on = (ym("2027-03"), None);
        let feb_to = (ym("2027-02"), Some(ym("2027-02")));
        let jan_open = (ym("2027-01"), None);
        assert!(
            !spans_overlap(jan_to_mar, apr_on),
            "3 月止、4 月起，相接不重叠"
        );
        assert!(
            spans_overlap(jan_to_mar, mar_on),
            "3 月还覆盖着，和自 3 月起的一段重叠"
        );
        assert!(spans_overlap(jan_to_mar, feb_to), "2 月在里面");
        assert!(
            !spans_overlap(feb_to, apr_on),
            "2 月一段和 4 月起的一段不重叠"
        );
        assert!(
            spans_overlap(jan_open, feb_to),
            "一直有效的段（自 1 月起）和任何一段都重叠"
        );
    }
}
