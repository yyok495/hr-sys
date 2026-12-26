//! 员工的从表：劳动合同、教育背景、职称资格、年度考核、离职信息、内退信息的登记、修改、作废。
//!
//! 作废只是打标记，记录还在库里。办理离职、内退请走状态变动（`status` 模块），它会同时改主数据、留履历；
//! 这里的保存用于补录和更正。

use hr_domain::Issues;
use hr_domain::contract;
use hr_domain::dates;
use hr_domain::employee as rules;
use hr_domain::model::codes;
use hr_domain::model::{
    Assessment, Contract, Departure, EarlyRetirement, Education, EmployeeId, Qualification,
    RecordId, RosterKind,
};
use hr_storage::{StorageError, repo};
use rusqlite::Transaction;

use crate::error::AppError;
use crate::model::ContractRow;
use crate::service::{Context, HrService, check_dict};

const ENTITY_CONTRACT: &str = "contract";
const ENTITY_EDUCATION: &str = "education";
const ENTITY_QUALIFICATION: &str = "qualification";
const ENTITY_ASSESSMENT: &str = "assessment";
const ENTITY_DEPARTURE: &str = "departure";
const ENTITY_EARLY_RETIREMENT: &str = "early_retirement";

/// 写一条从表记录时要用的两样固定信息。
struct RecordSpec {
    entity: &'static str,
    /// 给使用者看的名称，如"劳动合同"。
    label: &'static str,
}

/// 新增或修改一条从表记录并记日志。`write` 负责真正的写入；`after` 在写入成功之后、记日志之前
/// 在同一个事务里做别的事（目前只有内退新增要接着生成薪酬标准，WP33），报错同样让整个事务撤销。
// 八个参数是六种从表记录共用这一条写入路径的代价：记录本身、怎么写、写完还要做什么、怎么记日志，
// 各是不同的一件东西；收成结构体只会把同样的名字再抄一遍。
#[allow(clippy::too_many_arguments)]
fn write_record<T>(
    service: &HrService,
    spec: RecordSpec,
    creating: bool,
    record: &mut T,
    id_of: impl Fn(&T) -> RecordId,
    write: impl FnOnce(&Transaction<'_>, &mut T, &str, &str) -> Result<(), StorageError>,
    after: impl FnOnce(&Transaction<'_>) -> Result<(), AppError>,
    summary: impl FnOnce(&T) -> String,
) -> Result<(), AppError> {
    let RecordSpec { entity, label } = spec;
    service.transaction(|tx| {
        write(
            tx,
            record,
            &hr_domain::clock::now_text(),
            service.operator(),
        )
        .map_err(|err| match err {
            // 这些记录一个人只能有一条（合同是每一次签订一条），库里靠唯一索引拦重复
            err if err.is_unique_violation() => AppError::message(format!(
                "重复登记了：这个人的这条{label}已经有了，请修改已有的那条"
            )),
            StorageError::NotFound(_) => {
                AppError::message(format!("这条{label}不存在，可能已经作废"))
            }
            err if err.is_foreign_key_violation() => AppError::message("这名员工不存在"),
            other => other.into(),
        })?;
        after(tx)?;
        let id = id_of(record).0.to_string();
        service.audit(
            tx,
            if creating {
                codes::audit::REGISTER
            } else {
                codes::audit::MODIFY
            },
            entity,
            &id,
            summary(record),
            "",
        )
    })
}

/// 作废一条从表记录并记日志。原因必填，写进日志。
fn void_record(
    service: &HrService,
    entity: &'static str,
    label: &'static str,
    id: RecordId,
    reason: &str,
    void: impl FnOnce(&Transaction<'_>, RecordId, &str, &str) -> Result<(), StorageError>,
) -> Result<(), AppError> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message("作废要填写原因，原因会记进操作日志"));
    }
    service.transaction(|tx| {
        void(tx, id, &hr_domain::clock::now_text(), service.operator()).map_err(
            |err| match err {
                StorageError::NotFound(_) => {
                    AppError::message(format!("这条{label}不存在，可能已经作废"))
                }
                other => other.into(),
            },
        )?;
        service.audit(
            tx,
            codes::audit::VOID,
            entity,
            &id.0.to_string(),
            format!("作废{label}：{reason}"),
            "",
        )
    })
}

impl HrService {
    /// 某人的全部合同（含作废的），按第几次签订排列。
    pub fn contracts(&self, employee_id: EmployeeId) -> Result<Vec<Contract>, AppError> {
        self.read(|storage| Ok(repo::records::contracts(storage, employee_id, true)?))
    }

    /// 登记或修改一份劳动合同。结束早于开始会被拦下；新登记时 `seq` 填 0 表示接在已有的合同后面。
    pub fn save_contract(&self, contract: &mut Contract) -> Result<(), AppError> {
        let ctx = self.read(Context::load)?;
        let mut issues = Issues::new();
        rules::validate_contract_record(contract, &mut issues);
        check_dict(
            &ctx,
            &mut issues,
            "contract_type",
            codes::dict::CONTRACT_TYPE,
            Some(contract.contract_type.as_str()),
        );
        // 只有提醒没有错误的照常保存
        if issues.has_errors() {
            return Err(AppError::Issues(issues));
        }
        let creating = contract.id.0 == 0;
        if creating && contract.seq == 0 {
            let existing = self.contracts(contract.employee_id)?;
            if !existing.is_empty() {
                contract.seq = contract::next_seq(&existing);
            }
        }
        let seq = contract.seq;
        write_record(
            self,
            RecordSpec {
                entity: ENTITY_CONTRACT,
                label: "劳动合同",
            },
            creating,
            contract,
            |record| record.id,
            |tx, record, at, by| {
                if creating {
                    repo::records::insert_contract(tx, record, at, by)
                } else {
                    repo::records::update_contract(tx, record, at, by)
                }
            },
            |_| Ok(()),
            |record| {
                format!(
                    "{}第 {} 次签订的劳动合同（{} 起）",
                    if creating { "登记" } else { "修改" },
                    seq + 1,
                    dates::format_day(record.start_date)
                )
            },
        )
    }

    /// 作废一份合同。
    pub fn void_contract(&self, id: RecordId, reason: &str) -> Result<(), AppError> {
        void_record(
            self,
            ENTITY_CONTRACT,
            "劳动合同",
            id,
            reason,
            |tx, id, at, by| repo::records::void_contract(tx, id, at, by),
        )
    }

    /// 登记或修改一条教育背景。
    pub fn save_education(&self, record: &mut Education) -> Result<(), AppError> {
        let ctx = self.read(Context::load)?;
        let mut issues = Issues::new();
        check_dict(
            &ctx,
            &mut issues,
            "kind",
            codes::dict::EDUCATION_MODE,
            Some(record.kind.as_str()),
        );
        check_dict(
            &ctx,
            &mut issues,
            "level",
            codes::dict::EDUCATION_LEVEL,
            record.level.as_deref(),
        );
        check_dict(
            &ctx,
            &mut issues,
            "degree",
            codes::dict::DEGREE,
            record.degree.as_deref(),
        );
        // 只有提醒没有错误的照常保存
        if issues.has_errors() {
            return Err(AppError::Issues(issues));
        }
        let creating = record.id.0 == 0;
        write_record(
            self,
            RecordSpec {
                entity: ENTITY_EDUCATION,
                label: "教育背景",
            },
            creating,
            record,
            |record| record.id,
            |tx, record, at, by| {
                if creating {
                    repo::records::insert_education(tx, record, at, by)
                } else {
                    repo::records::update_education(tx, record, at, by)
                }
            },
            |_| Ok(()),
            |record| {
                format!(
                    "{}教育背景：{} {}",
                    if creating { "登记" } else { "修改" },
                    ctx.names.dict(
                        codes::dict::EDUCATION_LEVEL,
                        record.level.as_deref().unwrap_or_default()
                    ),
                    record.school
                )
            },
        )
    }

    /// 作废一条教育背景。
    pub fn void_education(&self, id: RecordId, reason: &str) -> Result<(), AppError> {
        void_record(
            self,
            ENTITY_EDUCATION,
            "教育背景",
            id,
            reason,
            |tx, id, at, by| repo::records::void_education(tx, id, at, by),
        )
    }

    /// 登记或修改一条职称或资格。
    pub fn save_qualification(&self, record: &mut Qualification) -> Result<(), AppError> {
        let ctx = self.read(Context::load)?;
        let mut issues = Issues::new();
        check_dict(
            &ctx,
            &mut issues,
            "kind",
            codes::dict::QUALIFICATION_KIND,
            Some(record.kind.as_str()),
        );
        check_dict(
            &ctx,
            &mut issues,
            "level",
            codes::dict::TITLE_LEVEL,
            record.level.as_deref(),
        );
        if record.name.trim().is_empty() {
            issues.error("name", "请填写职称或资格的名称");
        }
        if let (Some(obtained), Some(expiry)) = (record.obtained_date, record.expiry_date)
            && expiry < obtained
        {
            issues.error("expiry_date", "有效期不能早于取得时间");
        }
        // 只有提醒没有错误的照常保存
        if issues.has_errors() {
            return Err(AppError::Issues(issues));
        }
        let creating = record.id.0 == 0;
        write_record(
            self,
            RecordSpec {
                entity: ENTITY_QUALIFICATION,
                label: "职称资格",
            },
            creating,
            record,
            |record| record.id,
            |tx, record, at, by| {
                if creating {
                    repo::records::insert_qualification(tx, record, at, by)
                } else {
                    repo::records::update_qualification(tx, record, at, by)
                }
            },
            |_| Ok(()),
            |record| {
                format!(
                    "{}{}：{}",
                    if creating { "登记" } else { "修改" },
                    ctx.names
                        .dict(codes::dict::QUALIFICATION_KIND, &record.kind),
                    record.name
                )
            },
        )
    }

    /// 作废一条职称或资格。
    pub fn void_qualification(&self, id: RecordId, reason: &str) -> Result<(), AppError> {
        void_record(
            self,
            ENTITY_QUALIFICATION,
            "职称资格",
            id,
            reason,
            |tx, id, at, by| repo::records::void_qualification(tx, id, at, by),
        )
    }

    /// 登记或修改一条年度考核（一人一年一条）。
    pub fn save_assessment(&self, record: &mut Assessment) -> Result<(), AppError> {
        let ctx = self.read(Context::load)?;
        let mut issues = Issues::new();
        if !(1900..=9999).contains(&record.year) {
            issues.error("year", "年度不对，请填四位数的年份");
        }
        check_dict(
            &ctx,
            &mut issues,
            "grade_code",
            codes::dict::ASSESSMENT_GRADE,
            Some(record.grade_code.as_str()),
        );
        // 只有提醒没有错误的照常保存
        if issues.has_errors() {
            return Err(AppError::Issues(issues));
        }
        let creating = record.id.0 == 0;
        let year = record.year;
        write_record(
            self,
            RecordSpec {
                entity: ENTITY_ASSESSMENT,
                label: "年度考核",
            },
            creating,
            record,
            |record| record.id,
            |tx, record, at, by| {
                if creating {
                    repo::records::insert_assessment(tx, record, at, by)
                } else {
                    repo::records::update_assessment(tx, record, at, by)
                }
            },
            |_| Ok(()),
            |record| {
                format!(
                    "{} {year} 年度考核：{}",
                    if creating { "登记" } else { "修改" },
                    ctx.names
                        .dict(codes::dict::ASSESSMENT_GRADE, &record.grade_code)
                )
            },
        )
    }

    /// 作废一条年度考核。
    pub fn void_assessment(&self, id: RecordId, reason: &str) -> Result<(), AppError> {
        void_record(
            self,
            ENTITY_ASSESSMENT,
            "年度考核",
            id,
            reason,
            |tx, id, at, by| repo::records::void_assessment(tx, id, at, by),
        )
    }

    /// 登记或修改离职信息（补录、更正用）。
    pub fn save_departure(&self, record: &mut Departure) -> Result<(), AppError> {
        let ctx = self.read(Context::load)?;
        let mut issues = Issues::new();
        check_dict(
            &ctx,
            &mut issues,
            "reason",
            codes::dict::DEPARTURE_REASON,
            Some(record.reason.as_str()),
        );
        // 只有提醒没有错误的照常保存
        if issues.has_errors() {
            return Err(AppError::Issues(issues));
        }
        let creating = record.id.0 == 0;
        write_record(
            self,
            RecordSpec {
                entity: ENTITY_DEPARTURE,
                label: "离职记录",
            },
            creating,
            record,
            |record| record.id,
            |tx, record, at, by| {
                if creating {
                    repo::records::insert_departure(tx, record, at, by)
                } else {
                    repo::records::update_departure(tx, record, at, by)
                }
            },
            |_| Ok(()),
            |record| {
                format!(
                    "{}离职记录：{} {}",
                    if creating { "登记" } else { "修改" },
                    dates::format_day(record.leave_date),
                    ctx.names
                        .dict(codes::dict::DEPARTURE_REASON, &record.reason)
                )
            },
        )
    }

    /// 作废离职记录。
    pub fn void_departure(&self, id: RecordId, reason: &str) -> Result<(), AppError> {
        void_record(
            self,
            ENTITY_DEPARTURE,
            "离职记录",
            id,
            reason,
            |tx, id, at, by| repo::records::void_departure(tx, id, at, by),
        )
    }

    /// 登记或修改内退信息（补录、更正用）。
    ///
    /// **新增**且税前生活费有值时，顺带用它生成一条"固定月金额"的薪酬标准（WP33）；
    /// **修改**时不碰薪酬标准——内退信息表上的两个金额是"办内退时的标准"，之后调生活费
    /// 到「工资 › 薪酬标准」改。
    pub fn save_early_retirement(&self, record: &mut EarlyRetirement) -> Result<(), AppError> {
        let creating = record.id.0 == 0;
        let generate = creating.then_some((
            record.employee_id,
            record.start_date,
            record.allowance_before_tax_cents,
        ));
        write_record(
            self,
            RecordSpec {
                entity: ENTITY_EARLY_RETIREMENT,
                label: "内退记录",
            },
            creating,
            record,
            |record| record.id,
            |tx, record, at, by| {
                if creating {
                    repo::records::insert_early_retirement(tx, record, at, by)
                } else {
                    repo::records::update_early_retirement(tx, record, at, by)
                }
            },
            |tx| {
                // 新增且税前数有值才生成（导入的口径一致）；生成失败（重叠等）整个保存撤销
                if let Some((employee, start_date, Some(cents))) = generate {
                    let actor = crate::pay::periods::Actor {
                        at: &hr_domain::clock::now_text(),
                        operator: self.operator(),
                    };
                    crate::pay::standards::from_early_retirement_in(
                        tx, &actor, employee, start_date, cents,
                    )?;
                }
                Ok(())
            },
            |record| {
                format!(
                    "{}内退记录：{} 起",
                    if creating { "登记" } else { "修改" },
                    dates::format_day(record.start_date)
                )
            },
        )
    }

    /// 作废内退记录。
    pub fn void_early_retirement(&self, id: RecordId, reason: &str) -> Result<(), AppError> {
        void_record(
            self,
            ENTITY_EARLY_RETIREMENT,
            "内退记录",
            id,
            reason,
            |tx, id, at, by| repo::records::void_early_retirement(tx, id, at, by),
        )
    }
}

impl HrService {
    /// 劳动合同页的全部行：每个人一条，带现行合同和到期情况。
    ///
    /// 已到期的排最前，其次是快到期的，再是其余；同一档里剩余天数少的在前。
    pub fn contract_rows(&self) -> Result<Vec<ContractRow>, AppError> {
        self.read(|storage| {
            let ctx = Context::load(storage)?;
            let active = ctx.roster_rules().statuses_for(RosterKind::Active);
            let mut rows: Vec<(ContractRow, (u8, i64))> = Vec::new();
            for employee in
                repo::employee::employees(storage, &repo::employee::EmployeeQuery::default())?
            {
                let input = &employee.input;
                let contracts = repo::records::contracts(storage, employee.id, false)?;
                let current = contract::current_contract(&contracts, ctx.today);
                let expiry = contract::expiry(&contracts, ctx.today);
                // 排序用的键：缓急档次，其次是剩余天数（没有到期日的排在同一档的最后）
                let reminder = contract::reminder_level(expiry, ctx.today, &ctx.contract_days);
                let rank = match reminder {
                    Some(contract::ReminderLevel::Expired) => 0,
                    Some(contract::ReminderLevel::Urgent) => 1,
                    Some(contract::ReminderLevel::Upcoming) => 2,
                    None => 3,
                };
                let days_left = expiry.days_left(ctx.today).unwrap_or(i64::MAX);
                let row = ContractRow {
                    id: employee.id,
                    employee_no: input.employee_no.clone(),
                    name: input.name.clone(),
                    department: ctx.names.department_name(input.department_id),
                    post: ctx.names.position_name(input.position_id),
                    status: ctx
                        .names
                        .dict(codes::dict::EMPLOYMENT_STATUS, &input.employment_status),
                    status_code: input.employment_status.clone(),
                    active: active.contains(&input.employment_status),
                    current: current
                        .map(|contract| crate::employees::contract_record(contract, true, &ctx)),
                    total: contracts.len(),
                    reminder,
                };
                rows.push((row, (rank, days_left)));
            }
            rows.sort_by(|(a, key_a), (b, key_b)| {
                key_a
                    .cmp(key_b)
                    .then_with(|| a.employee_no.cmp(&b.employee_no))
            });
            Ok(rows.into_iter().map(|(row, _)| row).collect())
        })
    }
}
