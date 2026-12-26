//! 状态变动：在岗、待岗、内退、离职、退休、未正式入职之间怎么办变动，以及状态不变只调整部门、职务、职级、类别。
//!
//! 每一次变动都做三件事：改主数据、留一条履历、记操作日志，三件事在同一个事务里。
//! 哪些状态之间允许变动由系统参数里的流转表决定（默认表见 `hr_domain::status_flow`）。
//!
//! 2026-12-20 终端用户评审之后的两项变化（使用者 2026-12-21 定）：
//! - 退休是独立状态，办理时离职原因固定记"退休"，人仍归入离职人员花名册；
//! - 离职、退休的人可以复职：沿用原来的档案和工号，"进入本公司时间"改成这次入职的日期（本公司工龄不连续）。
//!
//! 履历登记之后不改写。办错了用 [`HrService::undo_change`] 撤销：只能撤最新的一条，
//! 档案恢复到变动前，那条履历标成"已撤销"，随它登记的离职、内退信息一并作废。

use hr_domain::civil::Date;
use hr_domain::dates;
use hr_domain::model::codes;
use hr_domain::model::{
    ChangeFields, ChangeRef, DepartmentId, Departure, EarlyRetirement, EmployeeId,
    EmploymentChange, JobGradeId, PositionId, RecordId,
};
use hr_domain::pay_model::{PayMonth, StandardSource};
use hr_domain::status_flow;
use hr_storage::repo;

use crate::error::AppError;
use crate::model::StatusTarget;
use crate::service::{Context, HrService, check_dict};

const ENTITY_EMPLOYEE: &str = "employee";
const ENTITY_CHANGE: &str = "employment_change";

/// 办状态变动时一起登记的信息。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum StatusExtra {
    /// 不需要附加信息。
    #[default]
    None,
    /// 办离职：离职原因、经济补偿的说明和金额（"分"）。
    Leave {
        reason: String,
        severance_note: String,
        severance_amount_cents: Option<i64>,
    },
    /// 办内退：内退月生活费的税前、税后金额（"分"），只记录不计算。
    EarlyRetire {
        allowance_before_tax_cents: Option<i64>,
        allowance_after_tax_cents: Option<i64>,
    },
    /// 复职：这次入职后的部门、职务、职级、类别（给了值的才改，没给的沿用上次的）。
    Rehire { fields: FieldChange },
}

/// 状态不变时可以调整的几项：给了值的才改。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldChange {
    pub department_id: Option<DepartmentId>,
    pub position_id: Option<PositionId>,
    pub job_grade_id: Option<JobGradeId>,
    pub category_code: Option<String>,
}

impl FieldChange {
    /// 把给了值的几项写到档案上。
    fn apply_to(&self, input: &mut hr_domain::model::EmployeeInput) {
        input.department_id = self.department_id.or(input.department_id);
        input.position_id = self.position_id.or(input.position_id);
        input.job_grade_id = self.job_grade_id.or(input.job_grade_id);
        input.category_code = self.category_code.clone().or(input.category_code.clone());
    }
}

/// 一名员工当前的组织信息和状态（名称）。
fn fields_of(employee: &hr_domain::model::Employee, ctx: &Context) -> ChangeFields {
    let input = &employee.input;
    ChangeFields {
        department: Some(ctx.names.department_name(input.department_id)),
        position: Some(ctx.names.position_name(input.position_id)),
        job_grade: Some(ctx.names.grade_name(input.job_grade_id)),
        category: Some(ctx.names.dict(
            codes::dict::PERSON_CATEGORY,
            input.category_code.as_deref().unwrap_or_default(),
        )),
        employment_status: Some(
            ctx.names
                .dict(codes::dict::EMPLOYMENT_STATUS, &input.employment_status),
        ),
        company_entry_date: input.company_entry_date.map(dates::format_day),
    }
}

/// `YYYY-MM-DD` 文本转日期。
fn day_of(text: &str) -> Option<Date> {
    match dates::parse_date_text(text) {
        Some(dates::ParsedDate::Day(day)) => Some(day),
        _ => None,
    }
}

/// 登记一条离职信息：同一个人同一个离职日期已经有一条有效的就更新它，否则新增
/// （复职后再次离职是另一段，日期不同，各存各的）。
fn write_departure(
    tx: &rusqlite::Transaction<'_>,
    record: &mut Departure,
    at: &str,
    by: &str,
) -> Result<(), AppError> {
    record.severance_note = record.severance_note.trim().to_string();
    match repo::records::live_departure_on(tx, record.employee_id, record.leave_date)? {
        Some(existing) => {
            record.id = existing.id;
            repo::records::update_departure(tx, record, at, by)?;
        }
        None => repo::records::insert_departure(tx, record, at, by)?,
    }
    Ok(())
}

/// 登记一条内退信息，规则同 [`write_departure`]。
fn write_early_retirement(
    tx: &rusqlite::Transaction<'_>,
    record: &mut EarlyRetirement,
    at: &str,
    by: &str,
) -> Result<(), AppError> {
    match repo::records::live_early_retirement_on(tx, record.employee_id, record.start_date)? {
        Some(existing) => {
            record.id = existing.id;
            repo::records::update_early_retirement(tx, record, at, by)?;
        }
        None => repo::records::insert_early_retirement(tx, record, at, by)?,
    }
    Ok(())
}

/// 现行一段的离职记录里日期最新的那条（复职前的各段不算）：`since` 是这一段的开始日期。
fn current_segment_departure(
    tx: &rusqlite::Transaction<'_>,
    employee_id: EmployeeId,
    since: Option<Date>,
) -> Result<Option<Departure>, AppError> {
    Ok(repo::records::live_departures(tx, employee_id)?
        .into_iter()
        .filter(|record| since.is_none_or(|since| record.leave_date >= since))
        .max_by_key(|record| record.leave_date))
}

impl HrService {
    /// 从 `from` 这个状态可以办到哪些状态，各自能登记的变动类型（第一个是默认的）。
    pub fn status_targets(&self, from: &str) -> Result<Vec<StatusTarget>, AppError> {
        self.read(|storage| {
            let ctx = Context::load(storage)?;
            let mut targets: Vec<StatusTarget> = Vec::new();
            for transition in ctx.transitions.transitions() {
                if transition.from != from {
                    continue;
                }
                let existing = targets.iter().position(|target| target.to == transition.to);
                let pairs: Vec<(String, String)> = transition
                    .change_types
                    .iter()
                    .map(|code| (code.clone(), ctx.names.dict(codes::dict::CHANGE_TYPE, code)))
                    .collect();
                match existing {
                    Some(ix) => targets[ix].change_types.extend(pairs),
                    None => targets.push(StatusTarget {
                        to: transition.to.clone(),
                        to_name: ctx
                            .names
                            .dict(codes::dict::EMPLOYMENT_STATUS, &transition.to),
                        change_types: pairs,
                    }),
                }
            }
            Ok(targets)
        })
    }

    /// 办一次状态变动：改主数据的状态，留一条履历；办离职、退休、内退时顺带登记离职、内退信息。
    ///
    /// 复职（离职、退休→在岗）沿用工号，把"进入本公司时间"改成生效日期，初次入职日期不动。
    /// 办退休时离职原因固定为"退休"。
    pub fn apply_status_change(
        &self,
        id: EmployeeId,
        to: &str,
        change_type: Option<&str>,
        effective_date: Date,
        reason: &str,
        extra: StatusExtra,
    ) -> Result<EmploymentChange, AppError> {
        let (mut employee, ctx) = self.read(|storage| {
            let Some(employee) = crate::employees::live_employee(storage, id)? else {
                return Err(AppError::message("这名员工不存在，或者已经被作废"));
            };
            Ok((employee, Context::load(storage)?))
        })?;
        let from = employee.input.employment_status.clone();
        let retiring = to == codes::status::RETIRED;
        let departing = status_flow::is_departure(to);
        let rehiring = status_flow::is_rehire(&from, to);
        let mut issues = hr_domain::Issues::new();
        check_dict(
            &ctx,
            &mut issues,
            "employment_status",
            codes::dict::EMPLOYMENT_STATUS,
            Some(to),
        );
        match &extra {
            StatusExtra::Leave {
                reason,
                severance_amount_cents,
                ..
            } => {
                check_dict(
                    &ctx,
                    &mut issues,
                    "reason",
                    codes::dict::DEPARTURE_REASON,
                    Some(reason),
                );
                if severance_amount_cents.is_some_and(|cents| cents < 0) {
                    issues.error("severance_amount_cents", "补偿金额不能是负数");
                }
            }
            StatusExtra::EarlyRetire {
                allowance_before_tax_cents,
                allowance_after_tax_cents,
            } => {
                // WP33：税前生活费必填——办内退要用它生成一条"固定月金额"的薪酬标准，之后的生活费
                // 由薪酬标准维护；税后只是"办内退时的标准"，可以不填。两个都仍查不为负
                if allowance_before_tax_cents.is_none() {
                    issues.error(
                        "allowance_before_tax_cents",
                        "办内退要填税前生活费，系统按它生成薪酬标准",
                    );
                }
                for cents in [allowance_before_tax_cents, allowance_after_tax_cents]
                    .into_iter()
                    .flatten()
                {
                    if *cents < 0 {
                        issues.error("allowance_before_tax_cents", "内退月生活费不能是负数");
                    }
                }
            }
            StatusExtra::Rehire { fields } => {
                if let Some(code) = fields.category_code.as_deref() {
                    check_dict(
                        &ctx,
                        &mut issues,
                        "category_code",
                        codes::dict::PERSON_CATEGORY,
                        Some(code),
                    );
                }
            }
            StatusExtra::None => {}
        }
        if departing && !retiring && !matches!(extra, StatusExtra::Leave { .. }) {
            issues.error("reason", "办理离职要选择离职原因");
        }
        if rehiring {
            // 复职的这次入职不能早于上次的离职（或内退开始）日期
            let last_end = self.read(|storage| {
                let departure = repo::records::departure(storage, id, false)?;
                let early = repo::records::early_retirement(storage, id, false)?;
                Ok(departure
                    .map(|record| record.leave_date)
                    .into_iter()
                    .chain(early.map(|record| record.start_date))
                    .max())
            })?;
            if last_end.is_some_and(|last| effective_date <= last) {
                issues.error(
                    "effective_date",
                    format!(
                        "本次入职日期不能早于上次的离职日期 {}",
                        last_end.map_or_else(String::new, dates::format_day)
                    ),
                );
            }
        }
        if let Err(error) = ctx.transitions.check(&from, to, change_type) {
            issues.errors.push(error);
        }
        // 只有提醒没有错误的照常保存
        if issues.has_errors() {
            return Err(AppError::Issues(issues));
        }
        let kind = change_type
            .map(str::to_string)
            .or_else(|| status_flow::preferred_change_type(&ctx.transitions, &from, to))
            .unwrap_or_else(|| {
                if retiring {
                    codes::change_type::RETIRE.to_string()
                } else {
                    codes::change_type::LEAVE.to_string()
                }
            });

        let before = fields_of(&employee, &ctx);
        let before_ref = ChangeRef::of(&employee.input);
        employee.input.employment_status = to.to_string();
        if rehiring {
            if let StatusExtra::Rehire { fields } = &extra {
                fields.apply_to(&mut employee.input);
            }
            // 沿用工号；本公司工龄从这次入职重新算，初次入职日期留着
            employee.input.company_entry_date = Some(effective_date);
            if employee.input.first_entry_date.is_none() {
                employee.input.first_entry_date = Some(effective_date);
            }
        }
        let after = fields_of(&employee, &ctx);
        let after_ref = ChangeRef::of(&employee.input);

        // 办离职、退休时写的离职记录
        let departure_data = match (&extra, retiring) {
            (
                StatusExtra::Leave {
                    severance_note,
                    severance_amount_cents,
                    ..
                },
                true,
            ) => Some((
                codes::departure_reason::RETIRE.to_string(),
                severance_note.clone(),
                *severance_amount_cents,
            )),
            (_, true) => Some((
                codes::departure_reason::RETIRE.to_string(),
                String::new(),
                None,
            )),
            (
                StatusExtra::Leave {
                    reason,
                    severance_note,
                    severance_amount_cents,
                },
                false,
            ) => Some((
                reason.clone(),
                severance_note.clone(),
                *severance_amount_cents,
            )),
            _ => None,
        };

        self.transaction(|tx| {
            let now = hr_domain::clock::now_text();
            repo::employee::update_employee(tx, &employee, &now, &self.operator)?;
            let mut change = EmploymentChange {
                id: RecordId(0),
                employee_id: id,
                change_type: kind.clone(),
                effective_date,
                before: before.clone(),
                after: after.clone(),
                before_ref: Some(before_ref),
                after_ref: Some(after_ref),
                reason: reason.trim().to_string(),
                operator: self.operator.clone(),
                created_at: String::new(),
                voided: false,
                voided_at: String::new(),
                voided_by: String::new(),
                void_reason: String::new(),
            };
            repo::records::insert_change(tx, &mut change, &now)?;
            if let Some((leave_reason, severance_note, severance_amount_cents)) = departure_data {
                let mut departure = Departure {
                    id: RecordId(0),
                    employee_id: id,
                    leave_date: effective_date,
                    reason: leave_reason,
                    severance_note,
                    severance_amount_cents,
                    voided: false,
                };
                write_departure(tx, &mut departure, &now, &self.operator)?;
            }
            // 生成成功时拼进这次变动的日志摘要（"；已生成自 YYYY-MM 起的薪酬标准"）
            let mut generated = String::new();
            if let StatusExtra::EarlyRetire {
                allowance_before_tax_cents,
                allowance_after_tax_cents,
            } = extra
            {
                let mut early = EarlyRetirement {
                    id: RecordId(0),
                    employee_id: id,
                    start_date: effective_date,
                    allowance_before_tax_cents,
                    allowance_after_tax_cents,
                    voided: false,
                };
                write_early_retirement(tx, &mut early, &now, &self.operator)?;
                // WP33：税前数生成一条"固定月金额"的薪酬标准（生活费从此由薪酬标准维护）。
                // 和写内退记录在同一个事务里，生成失败（例如重叠）整个变动撤销。
                // 校验保证税前数必填；这里仍按"有值才生成"写，防御别的调用方
                if let Some(cents) = allowance_before_tax_cents {
                    let actor = crate::pay::periods::Actor {
                        at: &now,
                        operator: &self.operator,
                    };
                    crate::pay::standards::from_early_retirement_in(
                        tx,
                        &actor,
                        id,
                        effective_date,
                        cents,
                    )?;
                    generated = format!(
                        "；已生成自 {} 起的薪酬标准",
                        PayMonth::of(effective_date).display()
                    );
                }
            }
            self.audit(
                tx,
                codes::audit::STATUS_CHANGE,
                ENTITY_EMPLOYEE,
                &id.0.to_string(),
                format!(
                    "{}：{}（{}），生效 {}{generated}",
                    ctx.names.dict(codes::dict::CHANGE_TYPE, &kind),
                    crate::service::describe_change(&before, &after),
                    employee.input.name,
                    dates::format_day(effective_date)
                ),
                "",
            )?;
            Ok(change)
        })
    }

    /// 状态不变，调整部门、职务、职级、类别：留一条履历。
    pub fn apply_field_change(
        &self,
        id: EmployeeId,
        change_type: &str,
        effective_date: Date,
        reason: &str,
        change: &FieldChange,
    ) -> Result<EmploymentChange, AppError> {
        let (mut employee, ctx, department_exists) = self.read(|storage| {
            let Some(employee) = crate::employees::live_employee(storage, id)? else {
                return Err(AppError::message("这名员工不存在，或者已经被作废"));
            };
            let ctx = Context::load(storage)?;
            let exists = match change.department_id {
                Some(department) => repo::org::department(storage, department)?.is_some(),
                None => true,
            };
            Ok((employee, ctx, exists))
        })?;
        if !status_flow::adjustment_allowed(&employee.input.employment_status) {
            return Err(AppError::message(
                "已离职、退休或未正式入职的人员不能再调整部门、职务、职级和类别",
            ));
        }
        let mut issues = hr_domain::Issues::new();
        if ctx
            .names
            .items(codes::dict::CHANGE_TYPE)
            .iter()
            .all(|item| item.code != change_type)
        {
            issues.error("change_type", "变动类型不在字典里，请重新选择");
        }
        if let Some(code) = change.category_code.as_deref() {
            check_dict(
                &ctx,
                &mut issues,
                "category_code",
                codes::dict::PERSON_CATEGORY,
                Some(code),
            );
        }
        if !department_exists {
            issues.error("department_id", "选择的部门不存在，请重新选择");
        }
        // 只有提醒没有错误的照常保存
        if issues.has_errors() {
            return Err(AppError::Issues(issues));
        }
        let before = fields_of(&employee, &ctx);
        let before_ref = ChangeRef::of(&employee.input);
        change.apply_to(&mut employee.input);
        let after = fields_of(&employee, &ctx);
        if before == after {
            return Err(AppError::message("没有改动任何一项"));
        }
        let after_ref = ChangeRef::of(&employee.input);
        self.transaction(|tx| {
            let now = hr_domain::clock::now_text();
            repo::employee::update_employee(tx, &employee, &now, &self.operator)?;
            let mut record = EmploymentChange {
                id: RecordId(0),
                employee_id: id,
                change_type: change_type.to_string(),
                effective_date,
                before: before.clone(),
                after: after.clone(),
                before_ref: Some(before_ref),
                after_ref: Some(after_ref),
                reason: reason.trim().to_string(),
                operator: self.operator.clone(),
                created_at: String::new(),
                voided: false,
                voided_at: String::new(),
                voided_by: String::new(),
                void_reason: String::new(),
            };
            repo::records::insert_change(tx, &mut record, &now)?;
            self.audit(
                tx,
                codes::audit::STATUS_CHANGE,
                ENTITY_EMPLOYEE,
                &id.0.to_string(),
                format!(
                    "{}：{}（{}），生效 {}",
                    ctx.names.dict(codes::dict::CHANGE_TYPE, change_type),
                    crate::service::describe_change(&before, &after),
                    employee.input.name,
                    dates::format_day(effective_date)
                ),
                "",
            )?;
            Ok(record)
        })
    }

    /// 某人的变动履历（含已撤销的），按生效日期排列。
    pub fn change_history(&self, id: EmployeeId) -> Result<Vec<EmploymentChange>, AppError> {
        self.read(|storage| Ok(repo::records::changes(storage, id)?))
    }

    /// 撤销一个人**最新的一条**变动：部门、职务、职级、类别、状态、进入本公司日期恢复到变动前，
    /// 那条履历标成"已撤销"（不删除），随这次变动登记的离职、内退信息一并作废。
    ///
    /// 升级前登记的履历没有保存变动前的编号，撤不了；之后又办过变动的要先撤后面的。
    pub fn undo_change(
        &self,
        change_id: RecordId,
        reason: &str,
    ) -> Result<EmploymentChange, AppError> {
        let reason = reason.trim().to_string();
        if reason.is_empty() {
            return Err(AppError::message("撤销要填写原因，原因会记进操作日志"));
        }
        self.transaction(|tx| {
            let now = hr_domain::clock::now_text();
            let Some(change) = repo::records::change(tx, change_id)? else {
                return Err(AppError::message("这条变动记录不存在"));
            };
            if change.voided {
                return Err(AppError::message("这条变动已经撤销过了"));
            }
            let Some(mut employee) = crate::employees::live_employee(tx, change.employee_id)? else {
                return Err(AppError::message("这名员工不存在，或者已经被作废"));
            };
            let has_later = repo::records::changes(tx, change.employee_id)?.into_iter().any(
                |other| {
                    !other.voided
                        && (other.effective_date, other.id) > (change.effective_date, change.id)
                },
            );
            if has_later {
                return Err(AppError::message(
                    "这不是这个人最新的一次变动：要先撤销后面那次，才能撤销这一次",
                ));
            }
            let Some(before_ref) = change.before_ref.clone() else {
                return Err(AppError::message(
                    "这次变动登记于升级之前，没有保存变动前的编号，不能撤销；需要的话按相反的方向再办一次",
                ));
            };

            // 档案恢复到变动前
            employee.input.department_id = before_ref.department_id.map(DepartmentId);
            employee.input.position_id = before_ref.position_id.map(PositionId);
            employee.input.job_grade_id = before_ref.job_grade_id.map(JobGradeId);
            employee.input.category_code = before_ref.category_code.clone();
            employee.input.employment_status = before_ref.employment_status.clone();
            if let Some(entry) = before_ref.company_entry_date.as_deref().and_then(day_of) {
                employee.input.company_entry_date = Some(entry);
            }
            repo::employee::update_employee(tx, &employee, &now, &self.operator)?;
            repo::records::void_change(tx, change_id, &reason, &now, &self.operator)?;

            // 随这次变动登记的离职、内退信息一并作废：只动现行一段的记录，复职前的各段是历史，留着
            let segment_start = repo::records::rehire_dates(tx, change.employee_id)?
                .into_iter()
                .filter(|date| *date <= change.effective_date)
                .max();
            // 撤销内退时对随它生成的薪酬标准的处理结果，追加进撤销日志（undo_generated_standard）
            let mut standard_note = String::new();
            match change.change_type.as_str() {
                codes::change_type::LEAVE | codes::change_type::RETIRE => {
                    if let Some(departure) =
                        current_segment_departure(tx, change.employee_id, segment_start)?
                    {
                        repo::records::void_departure(tx, departure.id, &now, &self.operator)?;
                    }
                }
                codes::change_type::EARLY_RETIRE => {
                    if let Some(early) = current_segment_early_retirement(
                        tx,
                        change.employee_id,
                        segment_start,
                    )? {
                        repo::records::void_early_retirement(tx, early.id, &now, &self.operator)?;
                    }
                    // WP33：办内退时生成的那段"固定月金额"的薪酬标准一并作废；
                    // 没能跟着恢复的前一段，提醒去薪酬标准里检查
                    let actor = crate::pay::periods::Actor {
                        at: &now,
                        operator: &self.operator,
                    };
                    standard_note = undo_generated_standard(
                        tx,
                        &actor,
                        change.employee_id,
                        change.effective_date,
                    )?;
                }
                _ => {}
            }

            let ctx = Context::load(tx)?;
            self.audit(
                tx,
                codes::audit::UNDO_CHANGE,
                ENTITY_CHANGE,
                &change_id.0.to_string(),
                format!(
                    "撤销 {}（{}）在 {} 的变动「{}」，恢复为变动前（{}）；原因：{reason}{standard_note}",
                    employee.input.name,
                    employee.input.employee_no,
                    dates::format_day(change.effective_date),
                    ctx.names.dict(codes::dict::CHANGE_TYPE, &change.change_type),
                    crate::service::describe_change(&change.after, &change.before),
                ),
                "",
            )?;
            let undone = repo::records::change(tx, change_id)?
                .ok_or_else(|| AppError::message("这条变动记录不存在"))?;
            Ok(undone)
        })
    }
}

/// 撤销内退变动时，作废随这次内退生成的薪酬标准（WP33）：`source = early_retirement`、
/// 生效月份等于这次内退生效月份的那一段，作废原因固定写"撤销内退变动"（走薪酬标准作废用例，
/// 它自己的日志和"前一段恢复"的判断都在那里）。这次内退登记于升级之前、或生成的那段已经被人
/// 作废时，没有要作废的标准，什么都不动。
///
/// 返回要追加进撤销日志摘要的一句提醒：前一段被这次内退截止到了它生效月份的上一个月、但这次内退
/// 生成的**不是**最晚一段（作废用例只在最晚一段时恢复前一段）时，是
/// "原薪酬标准仍截止在 ×× 月，请到薪酬标准里检查"；其余情况是空串。
fn undo_generated_standard(
    tx: &rusqlite::Transaction<'_>,
    actor: &crate::pay::periods::Actor<'_>,
    employee_id: EmployeeId,
    effective_date: Date,
) -> Result<String, AppError> {
    let generation_month = PayMonth::of(effective_date);
    // 没作废的各段，按生效月份排列
    let standards = repo::pay::salary_standards(tx, Some(employee_id), false)?;
    let Some(index) = standards.iter().position(|standard| {
        standard.source == StandardSource::EarlyRetirement
            && standard.effective_from == generation_month.0
    }) else {
        return Ok(String::new());
    };
    // 前一段正好截止在内退生效月份的上一个月，说明那次衔接是这次内退留下的
    let month_before = generation_month.0.previous();
    let was_cut = index > 0
        && month_before.is_some_and(|month| standards[index - 1].effective_to == Some(month));
    let is_latest = index + 1 == standards.len();
    crate::pay::standards::void_salary_standard_in(tx, actor, standards[index].id, "撤销内退变动")?;
    if was_cut && !is_latest {
        // 后面还有别的段，作废用例不会把前一段恢复成一直有效——截止是事实，提醒去检查
        return Ok(format!(
            "；原薪酬标准仍截止在 {}，请到薪酬标准里检查",
            month_before.map_or_else(String::new, |month| month.display())
        ));
    }
    Ok(String::new())
}

/// 现行一段的内退记录里日期最新的那条；`since` 是这一段的开始日期。
fn current_segment_early_retirement(
    tx: &rusqlite::Transaction<'_>,
    employee_id: EmployeeId,
    since: Option<Date>,
) -> Result<Option<EarlyRetirement>, AppError> {
    let Some(latest) = repo::records::early_retirement(tx, employee_id, false)? else {
        return Ok(None);
    };
    Ok(since
        .is_none_or(|since| latest.start_date >= since)
        .then_some(latest))
}
