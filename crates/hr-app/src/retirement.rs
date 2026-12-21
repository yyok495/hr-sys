//! 退休计划：每个人的退休年龄类别和计划退休日期。
//!
//! 日期怎么算是领域层的事（`hr_domain::retirement`）；这里把年龄表、这个人的类别和出生日期对上，
//! 给出详情和提醒共用的样子，并在保存退休计划时校验、记日志。

use hr_domain::civil::Date;
use hr_domain::dates::{self, YearMonth};
use hr_domain::model::codes;
use hr_domain::model::{EmployeeId, EmployeeInput};
use hr_domain::retirement;
use hr_domain::roster::RetirementRule;
use hr_domain::status_flow;
use hr_storage::repo;

use crate::error::AppError;
use crate::model::{RetirementOption, RetirementPlan, RetirementView};
use crate::service::{Context, HrService};

const ENTITY_EMPLOYEE: &str = "employee";
/// 退休计划的备注最多写这么多字。
pub const NOTE_LIMIT: usize = 200;

/// 年龄表的一行按某个出生日期算出来的几个日期；算不出来（日期越界）时是 `None`。
pub(crate) fn option_of(
    rule: &RetirementRule,
    birth: Date,
    policy_start: YearMonth,
) -> Option<RetirementOption> {
    let found = retirement::dates(birth, rule, policy_start)?;
    let (earliest_on, latest_on) = retirement::plan_range(found)?;
    Some(RetirementOption {
        key: rule.key(),
        label: rule.label(),
        original_on: found.original_on,
        statutory_on: found.statutory_on,
        earliest_on,
        latest_on,
    })
}

/// 这个人的退休信息：可选的类别、现在适用的那一行、已设置的计划，以及提醒用的日期。
pub(crate) fn view_of(input: &EmployeeInput, ctx: &Context) -> RetirementView {
    let mut view = RetirementView {
        planned_on: input.planned_retire_date,
        confirmed_on: input.retire_plan_confirmed_on,
        note: input.retire_plan_note.trim().to_string(),
        ..RetirementView::default()
    };
    let Some(birth) = input.birth_date else {
        return view;
    };
    // 可选的类别：年龄表里和这个人性别相同的各行
    view.options = ctx
        .retirement_rules
        .iter()
        .filter(|rule| Some(rule.gender.as_str()) == input.gender.as_deref())
        .filter_map(|rule| option_of(rule, birth, ctx.policy_start))
        .collect();
    let Some((rule, estimated)) = retirement::resolve_rule(
        input.retirement_category.as_deref(),
        birth,
        input.gender.as_deref(),
        &ctx.retirement_rules,
        ctx.policy_start,
    ) else {
        return view;
    };
    let Some(option) = option_of(rule, birth, ctx.policy_start) else {
        return view;
    };
    view.category_set = input
        .retirement_category
        .as_deref()
        .is_some_and(|key| key.trim() == option.key);
    view.estimated = estimated;
    // 明确选了另一性别的那一行时，也把它列进可选项，下拉框里才看得到现在选的是什么
    if !view.options.iter().any(|listed| listed.key == option.key) {
        view.options.push(option.clone());
    }
    view.plan_kind = input
        .planned_retire_date
        .map_or_else(String::new, |planned| {
            retirement::plan_kind(
                planned,
                retirement::RetirementDates {
                    original_on: option.original_on,
                    statutory_on: option.statutory_on,
                },
            )
            .label()
            .to_string()
        });
    // 计划日期已经过了、人还在职：改按现行法定退休日期提醒
    view.due_on = Some(
        input
            .planned_retire_date
            .filter(|planned| *planned >= ctx.today)
            .unwrap_or(option.statutory_on),
    );
    view.current = Some(option);
    view
}

/// 临近退休的一条提醒要说的话和它的日期。
pub(crate) struct RetirementReminder {
    pub subject: String,
    pub due_on: Date,
    pub days_left: i64,
    pub level: hr_domain::contract::ReminderLevel,
}

/// 这个人临近退休的提醒：按计划退休日期（没设计划按现行法定退休日期）。提前天数没设置、或者年龄表
/// 算不出这个人的退休日期的，不提醒。过了退休日期还没办理的按"已过期"提醒（提前天数没设置也提醒，
/// 和合同到期一样），办了退休才出列——到了年龄还没办的人最要紧，不能因为日子过了就不提醒了。
pub(crate) fn reminder_of(input: &EmployeeInput, ctx: &Context) -> Option<RetirementReminder> {
    let view = view_of(input, ctx);
    let current = view.current.as_ref()?;
    let due_on = view.due_on?;
    let days_left = dates::days_between(ctx.today, due_on);
    let overdue = days_left < 0;
    let level = if overdue {
        hr_domain::contract::ReminderLevel::Expired
    } else {
        hr_domain::contract::reminder_level_for_days(days_left, &ctx.retirement_days)?
    };
    // 提醒列表里"到期日"一列就是提醒用的日期（计划退休日期，没设计划是法定退休日期），内容里不再重复它；
    // 列宽有限，句子要短
    let statutory = dates::format_day(current.statutory_on);
    let mut subject = if overdue {
        "已过法定退休日期，还没办理退休".to_string()
    } else {
        match view.planned_on {
            Some(planned) if planned == due_on => {
                format!("{}退休；法定退休日期 {statutory}", view.plan_kind)
            }
            // 计划日期过了、人还在职：改按法定退休日期提醒
            Some(_) => "计划退休日期已过，按法定退休年龄".to_string(),
            None => "到达法定退休年龄".to_string(),
        }
    };
    if view.estimated {
        subject.push_str("（类别未设置，按最早一类估算，请核对）");
    }
    Some(RetirementReminder {
        subject,
        due_on,
        days_left,
        level,
    })
}

/// 校验退休计划，并写成一句给操作日志看的说明。
fn describe_plan(
    input: &EmployeeInput,
    plan: &RetirementPlan,
    ctx: &Context,
) -> Result<String, AppError> {
    if let Some(confirmed) = plan.confirmed_on {
        if plan.planned_on.is_none() {
            return Err(AppError::message("填了确认日期，就要先填计划退休日期"));
        }
        if confirmed > ctx.today {
            return Err(AppError::message(format!(
                "确认日期不能晚于今天（{}）",
                dates::format_day(ctx.today)
            )));
        }
    }
    let category_key = plan
        .category_key
        .as_deref()
        .map_or("", str::trim)
        .to_string();
    let chosen = if category_key.is_empty() {
        None
    } else {
        Some(
            ctx.retirement_rules
                .iter()
                .find(|rule| rule.key() == category_key)
                .ok_or_else(|| {
                    AppError::message(
                        "退休年龄类别不在年龄表里，请重新选择；年龄表在「系统管理 › 系统参数」里维护",
                    )
                })?,
        )
    };
    // 只设类别、或者整个清除：到这里为止
    let Some(planned) = plan.planned_on else {
        return Ok(match chosen {
            Some(rule) => format!("退休年龄类别：{}", rule.label()),
            None => "清除退休计划".to_string(),
        });
    };
    let Some(birth) = input.birth_date else {
        return Err(AppError::message(
            "这个人的出生日期没填，算不出法定退休日期；请先在档案里补上出生日期",
        ));
    };
    let (rule, estimated) = retirement::resolve_rule(
        Some(category_key.as_str()),
        birth,
        input.gender.as_deref(),
        &ctx.retirement_rules,
        ctx.policy_start,
    )
    .ok_or_else(|| {
        AppError::message(
            "年龄表里没有这个人适用的退休年龄，请先到「系统管理 › 系统参数」填好退休年龄表",
        )
    })?;
    let found = retirement::dates(birth, rule, ctx.policy_start)
        .ok_or_else(|| AppError::message("按出生日期算不出法定退休日期，请核对出生日期"))?;
    let kind = retirement::check_planned(planned, found).map_err(AppError::message)?;
    let note = plan.note.trim();
    Ok(format!(
        "退休年龄类别：{}{}；计划退休日期：{}（{}）；现行法定退休日期：{}{}",
        rule.label(),
        if estimated {
            "（按性别估算）"
        } else {
            ""
        },
        dates::format_day(planned),
        kind.label(),
        dates::format_day(found.statutory_on),
        if note.is_empty() {
            String::new()
        } else {
            format!("；备注：{note}")
        }
    ))
}

impl HrService {
    /// 设置、修改或清除一个人的退休计划：退休年龄类别、计划退休日期、确认日期、备注。
    ///
    /// 计划退休日期要在允许的范围里（不早于改革前的法定退休日期、不晚于现行法定退休日期往后 3 年），
    /// 范围按退休年龄类别算；没设置类别时按性别估算。已离职、退休、未正式入职的人和已作废的档案不办理。
    /// 每次修改都记操作日志（谁、何时、改成了什么）。
    pub fn set_retirement_plan(
        &self,
        id: EmployeeId,
        plan: &RetirementPlan,
    ) -> Result<(), AppError> {
        let note = plan.note.trim();
        if note.chars().count() > NOTE_LIMIT {
            return Err(AppError::message(format!("备注最多写 {NOTE_LIMIT} 个字")));
        }
        self.transaction(|tx| {
            let Some(mut employee) = repo::employee::employee(tx, id)? else {
                return Err(AppError::message("这名员工不存在"));
            };
            if employee.voided {
                return Err(AppError::message(
                    "这份档案已经作废，不能修改；要继续用请先撤销作废",
                ));
            }
            if !status_flow::adjustment_allowed(&employee.input.employment_status) {
                return Err(AppError::message(
                    "已离职、退休或未正式入职的人员不办理退休计划",
                ));
            }
            let ctx = Context::load(tx)?;
            let described = describe_plan(&employee.input, plan, &ctx)?;
            let cleared = described == "清除退休计划";
            employee.input.retirement_category = plan
                .category_key
                .clone()
                .filter(|key| !key.trim().is_empty());
            employee.input.planned_retire_date = plan.planned_on;
            employee.input.retire_plan_confirmed_on = plan.confirmed_on;
            employee.input.retire_plan_note = note.to_string();
            repo::employee::update_employee(
                tx,
                &employee,
                &hr_domain::clock::now_text(),
                &self.operator,
            )?;
            self.audit(
                tx,
                codes::audit::RETIRE_PLAN,
                ENTITY_EMPLOYEE,
                &id.0.to_string(),
                format!(
                    "{}退休计划 {}（{}）",
                    if cleared { "清除" } else { "设置" },
                    employee.input.name,
                    employee.input.employee_no
                ),
                &described,
            )
        })
    }
}
