//! 到期提醒：劳动合同到期、资格证到期、临近退休。
//!
//! 提前多少天提醒由系统参数决定；缓急怎么判断是领域层的规则（`hr_domain::contract`）。
//! 只给"算作在职"的人算（口径在「在岗状态」字典上）：已经离职的人，合同到期不再有提醒的意义。

use hr_domain::contract::{self, Expiry, ReminderLevel};
use hr_domain::dates;
use hr_domain::model::codes;
use hr_domain::roster;
use hr_storage::repo;

use crate::error::AppError;
use crate::model::Reminder;
use crate::service::{Context, HrService};

/// 缓急的先后：已过期的排最前。
fn level_rank(level: ReminderLevel) -> u8 {
    match level {
        ReminderLevel::Expired => 0,
        ReminderLevel::Urgent => 1,
        ReminderLevel::Upcoming => 2,
    }
}

impl HrService {
    /// 全部到期提醒：已过期的在前，同一种缓急里剩余天数少的在前。
    pub fn reminders(&self) -> Result<Vec<Reminder>, AppError> {
        self.read(|storage| {
            let ctx = Context::load(storage)?;
            let rules = ctx.roster_rules();
            let mut reminders: Vec<Reminder> = Vec::new();
            let employees =
                repo::employee::employees(storage, &repo::employee::EmployeeQuery::default())?;
            for employee in employees {
                let input = &employee.input;
                if !rules.counts_as_active(&input.employment_status) {
                    continue;
                }
                let department = ctx.names.department_name(input.department_id);
                let base = Reminder {
                    employee: employee.id,
                    employee_name: input.name.clone(),
                    department,
                    kind_code: String::new(),
                    kind: String::new(),
                    subject: String::new(),
                    due_on: ctx.today,
                    days_left: 0,
                    level: ReminderLevel::Upcoming,
                };

                // 劳动合同：按现行合同的到期日
                let contracts = repo::records::contracts(storage, employee.id, false)?;
                let expiry = contract::expiry(&contracts, ctx.today);
                if let Expiry::Fixed { end } = expiry
                    && let Some(level) =
                        contract::reminder_level(expiry, ctx.today, &ctx.contract_days)
                {
                    reminders.push(Reminder {
                        kind_code: codes::reminder::CONTRACT.to_string(),
                        kind: ctx
                            .names
                            .dict(codes::dict::REMINDER_TYPE, codes::reminder::CONTRACT),
                        subject: format!("劳动合同 {} 到期", dates::format_day(end)),
                        due_on: end,
                        days_left: dates::days_between(ctx.today, end),
                        level,
                        ..base.clone()
                    });
                }

                // 资格证：每一条有有效期的各提醒一次
                if !ctx.qualification_days.is_empty() {
                    let qualifications =
                        repo::records::qualifications(storage, employee.id, false)?;
                    for qualification in qualifications {
                        let Some(expiry_on) = qualification.expiry_date else {
                            continue;
                        };
                        let days_left = dates::days_between(ctx.today, expiry_on);
                        let Some(level) =
                            contract::reminder_level_for_days(days_left, &ctx.qualification_days)
                        else {
                            continue;
                        };
                        reminders.push(Reminder {
                            kind_code: codes::reminder::QUALIFICATION.to_string(),
                            kind: ctx
                                .names
                                .dict(codes::dict::REMINDER_TYPE, codes::reminder::QUALIFICATION),
                            subject: format!(
                                "{}（{}）到期",
                                ctx.names
                                    .dict(codes::dict::QUALIFICATION_KIND, &qualification.kind),
                                qualification.name
                            ),
                            due_on: expiry_on,
                            days_left,
                            level,
                            ..base.clone()
                        });
                    }
                }

                // 临近退休：退休日期按法定退休年龄表推算；已经过了退休日期的不提醒
                let retire_on = match (input.birth_date, input.gender.as_deref()) {
                    (Some(birth), Some(gender))
                        if !ctx.retirement_days.is_empty() && !ctx.retirement_rules.is_empty() =>
                    {
                        roster::retirement_date(birth, gender, &ctx.retirement_rules)
                    }
                    _ => None,
                };
                if let Some(retire_on) = retire_on {
                    let days_left = dates::days_between(ctx.today, retire_on);
                    if days_left >= 0
                        && let Some(level) =
                            contract::reminder_level_for_days(days_left, &ctx.retirement_days)
                    {
                        reminders.push(Reminder {
                            kind_code: codes::reminder::RETIREMENT.to_string(),
                            kind: ctx
                                .names
                                .dict(codes::dict::REMINDER_TYPE, codes::reminder::RETIREMENT),
                            subject: format!(
                                "到达法定退休年龄（{}）",
                                dates::format_day(retire_on)
                            ),
                            due_on: retire_on,
                            days_left,
                            level,
                            ..base.clone()
                        });
                    }
                }
            }
            reminders.sort_by(|a, b| {
                level_rank(a.level)
                    .cmp(&level_rank(b.level))
                    .then_with(|| a.days_left.cmp(&b.days_left))
                    .then_with(|| a.employee_name.cmp(&b.employee_name))
            });
            Ok(reminders)
        })
    }
}
