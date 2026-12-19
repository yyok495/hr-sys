//! 状态变动：在岗、待岗、内退、离职、未正式入职之间怎么办变动，以及状态不变只调整部门、职务、职级、类别。
//!
//! 每一次变动都做三件事：改主数据、留一条履历、记操作日志，三件事在同一个事务里。
//! 哪些状态之间允许变动由系统参数里的流转表决定（使用者 2026-12-19 确认了默认的那张）。

use hr_domain::civil::Date;
use hr_domain::dates;
use hr_domain::model::codes;
use hr_domain::model::{
    ChangeFields, Departure, EarlyRetirement, EmployeeId, EmploymentChange, RecordId,
};
use hr_domain::status_flow;
use hr_storage::repo;

use crate::error::AppError;
use crate::model::StatusTarget;
use crate::service::{Context, HrService, check_dict};

const ENTITY_EMPLOYEE: &str = "employee";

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
}

/// 状态不变时可以调整的几项：给了值的才改。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldChange {
    pub department_id: Option<hr_domain::model::DepartmentId>,
    pub position_id: Option<hr_domain::model::PositionId>,
    pub job_grade_id: Option<hr_domain::model::JobGradeId>,
    pub category_code: Option<String>,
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
    }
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

    /// 办一次状态变动：改主数据的状态，留一条履历；办离职、内退时顺带登记离职、内退信息。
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
                for cents in [allowance_before_tax_cents, allowance_after_tax_cents]
                    .into_iter()
                    .flatten()
                {
                    if *cents < 0 {
                        issues.error("allowance_before_tax_cents", "内退月生活费不能是负数");
                    }
                }
            }
            StatusExtra::None => {}
        }
        if to == codes::status::LEFT && !matches!(extra, StatusExtra::Leave { .. }) {
            issues.error("reason", "办理离职要选择离职原因");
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
            .unwrap_or_else(|| codes::change_type::LEAVE.to_string());

        let before = fields_of(&employee, &ctx);
        let mut after = before.clone();
        after.employment_status = Some(ctx.names.dict(codes::dict::EMPLOYMENT_STATUS, to));
        employee.input.employment_status = to.to_string();

        self.transaction(|tx| {
            repo::employee::update_employee(
                tx,
                &employee,
                &hr_domain::clock::now_text(),
                &self.operator,
            )?;
            let mut change = EmploymentChange {
                id: RecordId(0),
                employee_id: id,
                change_type: kind.clone(),
                effective_date,
                before: before.clone(),
                after: after.clone(),
                reason: reason.trim().to_string(),
                operator: self.operator.clone(),
                created_at: String::new(),
            };
            repo::records::insert_change(tx, &mut change, &hr_domain::clock::now_text())?;
            match extra {
                StatusExtra::Leave {
                    reason,
                    severance_note,
                    severance_amount_cents,
                } => {
                    let mut departure = Departure {
                        id: RecordId(0),
                        employee_id: id,
                        leave_date: effective_date,
                        reason,
                        severance_note: severance_note.trim().to_string(),
                        severance_amount_cents,
                        voided: false,
                    };
                    match repo::records::departure(tx, id, false)? {
                        Some(existing) => {
                            departure.id = existing.id;
                            repo::records::update_departure(
                                tx,
                                &departure,
                                &hr_domain::clock::now_text(),
                                &self.operator,
                            )?;
                        }
                        None => repo::records::insert_departure(
                            tx,
                            &mut departure,
                            &hr_domain::clock::now_text(),
                            &self.operator,
                        )?,
                    }
                }
                StatusExtra::EarlyRetire {
                    allowance_before_tax_cents,
                    allowance_after_tax_cents,
                } => {
                    let mut record = EarlyRetirement {
                        id: RecordId(0),
                        employee_id: id,
                        start_date: effective_date,
                        allowance_before_tax_cents,
                        allowance_after_tax_cents,
                        voided: false,
                    };
                    match repo::records::early_retirement(tx, id, false)? {
                        Some(existing) => {
                            record.id = existing.id;
                            repo::records::update_early_retirement(
                                tx,
                                &record,
                                &hr_domain::clock::now_text(),
                                &self.operator,
                            )?;
                        }
                        None => repo::records::insert_early_retirement(
                            tx,
                            &mut record,
                            &hr_domain::clock::now_text(),
                            &self.operator,
                        )?,
                    }
                }
                StatusExtra::None => {}
            }
            self.audit(
                tx,
                codes::audit::STATUS_CHANGE,
                ENTITY_EMPLOYEE,
                &id.0.to_string(),
                format!(
                    "{}：{}（{}），生效 {}",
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
                "已离职或未正式入职的人员不能再调整部门、职务、职级和类别",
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
        employee.input.department_id = change.department_id.or(employee.input.department_id);
        employee.input.position_id = change.position_id.or(employee.input.position_id);
        employee.input.job_grade_id = change.job_grade_id.or(employee.input.job_grade_id);
        employee.input.category_code = change
            .category_code
            .clone()
            .or(employee.input.category_code.clone());
        let after = fields_of(&employee, &ctx);
        if before == after {
            return Err(AppError::message("没有改动任何一项"));
        }
        self.transaction(|tx| {
            repo::employee::update_employee(
                tx,
                &employee,
                &hr_domain::clock::now_text(),
                &self.operator,
            )?;
            let mut record = EmploymentChange {
                id: RecordId(0),
                employee_id: id,
                change_type: change_type.to_string(),
                effective_date,
                before: before.clone(),
                after: after.clone(),
                reason: reason.trim().to_string(),
                operator: self.operator.clone(),
                created_at: String::new(),
            };
            repo::records::insert_change(tx, &mut record, &hr_domain::clock::now_text())?;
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

    /// 某人的变动履历，按生效日期排列。
    pub fn change_history(&self, id: EmployeeId) -> Result<Vec<EmploymentChange>, AppError> {
        self.read(|storage| Ok(repo::records::changes(storage, id)?))
    }
}
