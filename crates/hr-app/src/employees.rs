//! 员工档案：列表、详情、登记、修改、作废与撤销作废。
//!
//! 身份证号、电话、地址在传给界面之前已经掩码；完整身份证号要单独申请（[`HrService::reveal_id_number`]）并记日志。
//! 部门、职务、职级、类别、在岗状态这几项不能在"修改档案"里直接改，要通过状态变动留下履历。
//! 工号保存之后不能修改（使用者 2026-12-21 定）：服务层拒绝，界面上是只读的。

use hr_domain::contract::{self, Expiry};
use hr_domain::dates::{self, YearMonth};
use hr_domain::employee as rules;
use hr_domain::model::codes;
use hr_domain::model::{Contract, Employee, EmployeeId, EmployeeInput, RosterKind};
use hr_domain::status_flow;
use hr_storage::repo;

use crate::error::AppError;
use crate::model::{
    AssessmentRecord, ContractExpiry, ContractRecord, EarlyRetireRecord, EducationRecord,
    EmployeeDetail, EmployeeRow, LeaveRecord, QualificationRecord, StatusChangeRecord,
    sequence_label,
};
use crate::service::{Context, HrService, Records, check_dict, describe_change, keyword_hits};

const ENTITY_EMPLOYEE: &str = "employee";

/// 把一名员工变成列表里的一行。
fn row_of(employee: &Employee, ctx: &Context, contracts: &[Contract]) -> EmployeeRow {
    let input = &employee.input;
    let contract = match contract::expiry(contracts, ctx.today) {
        Expiry::NotRecorded => ContractExpiry::NotRecorded,
        Expiry::OpenEnded => ContractExpiry::OpenEnded,
        Expiry::EndUnknown => ContractExpiry::EndUnknown,
        Expiry::Fixed { end } => ContractExpiry::Fixed {
            expires_on: dates::format_day(end),
        },
    };
    EmployeeRow {
        id: employee.id,
        employee_no: input.employee_no.clone(),
        name: input.name.clone(),
        department: ctx.names.department_name(input.department_id),
        post: ctx.names.position_name(input.position_id),
        level: ctx.names.grade_name(input.job_grade_id),
        category: ctx.names.dict(
            codes::dict::PERSON_CATEGORY,
            input.category_code.as_deref().unwrap_or_default(),
        ),
        status: ctx
            .names
            .dict(codes::dict::EMPLOYMENT_STATUS, &input.employment_status),
        status_code: input.employment_status.clone(),
        joined_company_on: input
            .company_entry_date
            .map_or_else(String::new, dates::format_day),
        contract,
        gender: ctx.names.dict(
            codes::dict::GENDER,
            input.gender.as_deref().unwrap_or_default(),
        ),
        age: input
            .birth_date
            .and_then(|birth| hr_domain::tenure::age_at(birth, ctx.today)),
        tenure: input.work_start_date.map_or_else(String::new, |start| {
            hr_domain::tenure::tenure_months(start, ctx.today, ctx.tenure_cutoff).to_string()
        }),
        voided: employee.voided,
    }
}

/// 合同在详情里的到期情况文字。
fn expiry_text(contract: &Contract, is_current: bool, today: hr_domain::civil::Date) -> String {
    match (contract.end_date, is_current) {
        // 导入的历史合同可能只有签订时间：不把它说成无固定期限
        (None, true) if !contract.is_open_ended() => "结束日期未登记".to_string(),
        (None, true) => "无固定期限".to_string(),
        (None, false) => format!("{} 起", dates::format_day(contract.start_date)),
        (Some(end), true) => Expiry::Fixed { end }.countdown_text(today),
        (Some(end), false) => format!("{} 止", dates::format_day(end)),
    }
}

/// 一份合同在详情里的样子：类型、起止日期、是不是现行合同、到期情况。
pub(crate) fn contract_record(
    contract: &Contract,
    is_current: bool,
    ctx: &Context,
) -> ContractRecord {
    ContractRecord {
        id: contract.id,
        seq: contract.seq,
        sequence: sequence_label(contract.seq),
        contract_type_code: contract.contract_type.clone(),
        contract_type: ctx
            .names
            .dict(codes::dict::CONTRACT_TYPE, &contract.contract_type),
        start_on: dates::format_day(contract.start_date),
        end_on: contract.end_date.map(dates::format_day),
        is_current,
        expiry_text: expiry_text(contract, is_current, ctx.today),
    }
}

/// 把员工和各从表拼成一份完整档案。
pub(crate) fn detail_of(employee: &Employee, records: &Records, ctx: &Context) -> EmployeeDetail {
    let input = &employee.input;
    let current = contract::current_contract(&records.contracts, ctx.today);
    // 履历里最新的一条没撤销的变动：只有它能撤销
    let latest_live = records.changes.iter().rev().find(|change| !change.voided);
    EmployeeDetail {
        row: row_of(employee, ctx, &records.contracts),
        ethnicity: ctx.names.dict(
            codes::dict::ETHNICITY,
            input.ethnicity.as_deref().unwrap_or_default(),
        ),
        native_place: input.native_place.clone(),
        birth_date: input.birth_date.map_or_else(String::new, dates::format_day),
        id_number_masked: ctx.mask.mask_id(&input.id_number),
        political_status: ctx.names.dict(
            codes::dict::POLITICAL_STATUS,
            input.political_status.as_deref().unwrap_or_default(),
        ),
        work_start_on: input
            .work_start_date
            .map_or_else(String::new, YearMonth::display),
        system_start_on: input
            .group_entry_date
            .map_or_else(String::new, YearMonth::display),
        system_tenure: input.group_entry_date.map_or_else(String::new, |start| {
            hr_domain::tenure::tenure_months(start, ctx.today, ctx.tenure_cutoff).to_string()
        }),
        // 复职过的人"进入本公司时间"是最近一次入职，最初的日期单独给出
        first_joined_company_on: input
            .first_entry_date
            .filter(|first| Some(*first) != input.company_entry_date)
            .map(dates::format_day),
        address: ctx.mask.mask_address(&input.address),
        emergency_contact_name: input.emergency_contact_name.clone(),
        emergency_contact_relation: ctx.names.dict(
            codes::dict::CONTACT_RELATIONSHIP,
            input
                .emergency_contact_relationship
                .as_deref()
                .unwrap_or_default(),
        ),
        emergency_contact_phone: ctx.mask.mask_phone(&input.emergency_contact_phone),
        note: input.remark.clone(),
        contracts: records
            .contracts
            .iter()
            .map(|contract| {
                contract_record(
                    contract,
                    current.is_some_and(|found| found.id == contract.id),
                    ctx,
                )
            })
            .collect(),
        education: records
            .education
            .iter()
            .map(|record| EducationRecord {
                id: record.id,
                kind_code: record.kind.clone(),
                form: ctx.names.dict(codes::dict::EDUCATION_MODE, &record.kind),
                level_code: record.level.clone(),
                degree_code: record.degree.clone(),
                education: ctx.names.dict(
                    codes::dict::EDUCATION_LEVEL,
                    record.level.as_deref().unwrap_or_default(),
                ),
                degree: ctx.names.dict(
                    codes::dict::DEGREE,
                    record.degree.as_deref().unwrap_or_default(),
                ),
                school: record.school.clone(),
                major: record.major.clone(),
            })
            .collect(),
        qualifications: records
            .qualifications
            .iter()
            .map(|record| QualificationRecord {
                id: record.id,
                kind_code: record.kind.clone(),
                level_code: record.level.clone(),
                category: ctx
                    .names
                    .dict(codes::dict::QUALIFICATION_KIND, &record.kind),
                name: record.name.clone(),
                level: ctx.names.dict(
                    codes::dict::TITLE_LEVEL,
                    record.level.as_deref().unwrap_or_default(),
                ),
                obtained_on: record
                    .obtained_date
                    .map_or_else(String::new, dates::format_day),
                expiry_on: record
                    .expiry_date
                    .map_or_else(String::new, dates::format_day),
            })
            .collect(),
        // 履历新的在前。只有这个人的最新一条、没撤销过、带编号快照的变动可以撤销（档案作废了的也不能）
        changes: records
            .changes
            .iter()
            .rev()
            .map(|change| StatusChangeRecord {
                id: change.id,
                date: dates::format_day(change.effective_date),
                title: ctx
                    .names
                    .dict(codes::dict::CHANGE_TYPE, &change.change_type),
                description: describe_change(&change.before, &change.after),
                reason: change.reason.clone(),
                operator: change.operator.clone(),
                voided: change.voided,
                void_reason: change.void_reason.clone(),
                can_undo: !employee.voided
                    && change.before_ref.is_some()
                    && latest_live.is_some_and(|latest| latest.id == change.id),
                undo_description: change
                    .before_ref
                    .as_ref()
                    .map(|_| describe_change(&change.after, &change.before)),
            })
            .collect(),
        assessments: records
            .assessments
            .iter()
            .rev()
            .map(|record| AssessmentRecord {
                id: record.id,
                year: record.year,
                grade_code: record.grade_code.clone(),
                grade: ctx
                    .names
                    .dict(codes::dict::ASSESSMENT_GRADE, &record.grade_code),
            })
            .collect(),
        departure: records
            .departure
            .as_ref()
            .map(|record| leave_record(record, ctx)),
        past_departures: records
            .past_departures
            .iter()
            .map(|record| leave_record(record, ctx))
            .collect(),
        early_retirement: records
            .early_retirement
            .as_ref()
            .map(|record| EarlyRetireRecord {
                id: record.id,
                start_on: dates::format_day(record.start_date),
                allowance_before_tax_cents: record.allowance_before_tax_cents,
                allowance_after_tax_cents: record.allowance_after_tax_cents,
            }),
        // "现行生活费"和"最近一期实发"要查薪酬标准和已封账工资表，employee_detail 拿到这份之后
        // 再补（办了内退的人才有值）；这里先置空
        early_current_cents: None,
        early_last_net_cents: None,
        retirement: crate::retirement::view_of(input, ctx),
    }
}

/// 一条离职记录在详情里的样子。
fn leave_record(record: &hr_domain::model::Departure, ctx: &Context) -> LeaveRecord {
    LeaveRecord {
        id: record.id,
        leave_on: dates::format_day(record.leave_date),
        reason_code: record.reason.clone(),
        reason: ctx
            .names
            .dict(codes::dict::DEPARTURE_REASON, &record.reason),
        severance_note: record.severance_note.clone(),
        severance_amount_cents: record.severance_amount_cents,
    }
}

impl HrService {
    /// 员工列表：按工号排好，再按条件筛。勾了"显示已作废的档案"时已作废的也列出来（行上带作废标记）。
    pub fn employees(&self, filter: &crate::EmployeeFilter) -> Result<Vec<EmployeeRow>, AppError> {
        self.read(|storage| {
            let ctx = Context::load(storage)?;
            let query = repo::employee::EmployeeQuery {
                include_voided: filter.include_voided,
                ..repo::employee::EmployeeQuery::default()
            };
            let mut rows = Vec::new();
            for employee in repo::employee::employees(storage, &query)? {
                // 身份证号的匹配在这里做：行数据里只有掩码
                if !keyword_hits(
                    &filter.keyword,
                    &employee.input.name,
                    &employee.input.employee_no,
                    &employee.input.id_number,
                ) {
                    continue;
                }
                let contracts = repo::records::contracts(storage, employee.id, false)?;
                rows.push(row_of(&employee, &ctx, &contracts));
            }
            rows.sort_by(|a, b| a.employee_no.cmp(&b.employee_no));
            Ok(rows.into_iter().filter(|row| filter.matches(row)).collect())
        })
    }

    /// 一名员工的完整档案。已作废的档案也取得到（行上带作废标记），界面据此只读展示并给出"撤销作废"。
    pub fn employee_detail(&self, id: EmployeeId) -> Result<Option<EmployeeDetail>, AppError> {
        self.read(|storage| {
            let Some(employee) = repo::employee::employee(storage, id)? else {
                return Ok(None);
            };
            let ctx = Context::load(storage)?;
            let records = Records::load(
                storage,
                id,
                status_flow::is_departure(&employee.input.employment_status),
            )?;
            let mut detail = detail_of(&employee, &records, &ctx);
            // WP33：办了内退的人，详情"内退"一栏多两行"现行生活费（薪酬标准）"和"最近一期实发"，
            // 都算到今天的工资月份；数据来自薪酬标准和已封账工资表的快照
            if records.early_retirement.is_some() {
                let month = hr_domain::pay_model::PayMonth::of(ctx.today);
                detail.early_current_cents =
                    crate::pay::standards::standard_amount_on(storage, id, month)?;
                detail.early_last_net_cents =
                    crate::pay::closing::latest_closed_net_in(storage, id, month)?;
            }
            Ok(Some(detail))
        })
    }

    /// 一名员工的原样数据（编辑表单用）。
    pub fn employee(&self, id: EmployeeId) -> Result<Option<Employee>, AppError> {
        self.read(|storage| live_employee(storage, id))
    }

    /// 按工号找员工。
    pub fn employee_by_no(&self, employee_no: &str) -> Result<Option<Employee>, AppError> {
        self.read(|storage| Ok(repo::employee::employee_by_no(storage, employee_no)?))
    }

    /// 一张空白的新员工表单：证件类型默认居民身份证，状态默认在岗，单位只有一个时默认它。
    pub fn new_employee(&self) -> Result<Employee, AppError> {
        let ctx = self.read(Context::load)?;
        let mut input = EmployeeInput {
            employment_status: codes::status::ON_DUTY.to_string(),
            id_type: Some(codes::ID_TYPE_RESIDENT.to_string()),
            ..EmployeeInput::default()
        };
        if let Some(unit) = ctx.names.unit_ids().first().copied() {
            input.unit_id = Some(hr_domain::model::UnitId(unit));
        }
        Ok(Employee::new(input))
    }

    /// 下一个可用的工号：进入本公司的年份加四位流水号。
    pub fn next_employee_no(&self, entry_year: i16) -> Result<String, AppError> {
        self.read(|storage| Ok(next_employee_no(storage, entry_year)))
    }

    /// 保存之前检查一遍：字段规则（`hr-domain`）、引用的档案和字典取值要存在、工号和身份证号不能重复。
    /// 有问题时返回 [`AppError::Issues`]，界面按字段就地提示。
    pub fn check_employee(&self, employee: &Employee) -> Result<(), AppError> {
        self.read(|storage| {
            let ctx = Context::load(storage)?;
            let mut issues = rules::validate_employee(&employee.input, ctx.today);
            let input = &employee.input;
            check_dict(
                &ctx,
                &mut issues,
                "gender",
                codes::dict::GENDER,
                input.gender.as_deref(),
            );
            check_dict(
                &ctx,
                &mut issues,
                "ethnicity",
                codes::dict::ETHNICITY,
                input.ethnicity.as_deref(),
            );
            check_dict(
                &ctx,
                &mut issues,
                "political_status",
                codes::dict::POLITICAL_STATUS,
                input.political_status.as_deref(),
            );
            check_dict(
                &ctx,
                &mut issues,
                "category_code",
                codes::dict::PERSON_CATEGORY,
                input.category_code.as_deref(),
            );
            check_dict(
                &ctx,
                &mut issues,
                "employment_status",
                codes::dict::EMPLOYMENT_STATUS,
                Some(input.employment_status.as_str()),
            );
            check_dict(
                &ctx,
                &mut issues,
                "id_type",
                codes::dict::ID_TYPE,
                input.id_type.as_deref(),
            );
            if let Some(id) = input.department_id
                && repo::org::department(storage, id)?.is_none()
            {
                issues.error("department_id", "选择的部门不存在，请重新选择");
            }
            if let Some(id) = input.position_id
                && !repo::org::positions(storage)?
                    .iter()
                    .any(|found| found.id == id)
            {
                issues.error("position_id", "选择的职务不存在，请重新选择");
            }
            if let Some(id) = input.job_grade_id
                && !repo::org::job_grades(storage)?
                    .iter()
                    .any(|found| found.id == id)
            {
                issues.error("job_grade_id", "选择的职级不存在，请重新选择");
            }
            let number = input.employee_no.trim();
            if !number.is_empty()
                && let Some(other) = repo::employee::employee_by_no(storage, number)?
                && other.id != employee.id
            {
                issues.error(
                    "employee_no",
                    format!("工号「{number}」已经被 {} 使用", other.input.name),
                );
            }
            let id_number = input.id_number.trim();
            if !id_number.is_empty()
                && let Some(other) = repo::employee::employee_by_id_number(storage, id_number)?
                && other.id != employee.id
            {
                let message = if status_flow::is_departure(&other.input.employment_status) {
                    // 复职沿用原来的档案和工号（使用者 2026-12-21 定），所以不给再登记一份
                    format!(
                        "这个身份证号对应已{}的 {}（工号 {}）。复职不用重新登记：请到「人员信息 › 状态变动」里给这个人办理复职",
                        ctx.names
                            .dict(codes::dict::EMPLOYMENT_STATUS, &other.input.employment_status),
                        other.input.name,
                        other.input.employee_no
                    )
                } else {
                    format!("这个身份证号已经登记在 {} 名下", other.input.name)
                };
                issues.error("id_number", message);
            }
            // 只有提醒没有错误的照常保存
            if issues.has_errors() {
                Err(AppError::Issues(issues))
            } else {
                Ok(())
            }
        })
    }

    /// 登记一名新员工，或修改一名已有员工的档案。
    ///
    /// 工号为空时自动生成。居民身份证号里带着出生日期和性别，档案里没填的这两项从号码里补上。
    /// 修改时工号不能改（使用者 2026-12-21 定）；部门、职务、职级、类别、在岗状态变了会被拒绝，
    /// 这几项要到「状态变动」里办理；已离职、退休、未正式入职的人不能再改档案。
    pub fn save_employee(&self, employee: &mut Employee) -> Result<(), AppError> {
        // 号码有问题时这里不报错，下面的校验会给出具体的说明
        let _ = rules::fill_from_id_card(&mut employee.input);
        let creating = employee.id.0 == 0;
        if creating {
            if employee.input.employee_no.trim().is_empty() {
                // 工号必须在校验之前生成，否则校验会报"工号没填"
                let year = employee
                    .input
                    .company_entry_date
                    .map_or(hr_domain::clock::today().year(), |date| date.year());
                employee.input.employee_no = self.read(|conn| Ok(next_employee_no(conn, year)))?;
            }
            // 初次进入本公司的日期：登记时就是进入本公司的日期，以后复职也不变
            if employee.input.first_entry_date.is_none() {
                employee.input.first_entry_date = employee.input.company_entry_date;
            }
        }
        self.check_employee(employee)?;
        self.transaction(|tx| {
            let mut before: Option<EmployeeInput> = None;
            if creating {
                // 新增：工号上面已经生成好了
            } else {
                let Some(stored) = repo::employee::employee(tx, employee.id)? else {
                    return Err(AppError::message("这名员工不存在"));
                };
                if stored.voided {
                    return Err(AppError::message(
                        "这份档案已经作废，不能修改；要继续用请先撤销作废",
                    ));
                }
                // 工号保存后不能修改（终端用户 2026-12-20 评审意见，使用者 2026-12-21 定"绝对不可改"）
                if employee.input.employee_no.trim() != stored.input.employee_no.trim() {
                    let mut issues = hr_domain::Issues::new();
                    issues.error(
                        "employee_no",
                        format!(
                            "工号保存后不能修改（现在是 {}）。确属录错，只能作废后重新登记",
                            stored.input.employee_no
                        ),
                    );
                    return Err(AppError::Issues(issues));
                }
                employee.input.employee_no = stored.input.employee_no.clone();
                // 不在表单里的几项（初次入职日期、退休计划）沿用库里的值，不被表单提交的空值覆盖
                employee
                    .input
                    .keep_program_managed_fields_from(&stored.input);
                if !status_flow::adjustment_allowed(&stored.input.employment_status) {
                    return Err(AppError::message(
                        "已离职、退休或未正式入职的人员不能再修改档案；复职请到「人员信息 › 状态变动」办理，变动办错了可以在员工详情的「变动履历」里撤销",
                    ));
                }
                let changed = rules::changed_fields(&stored.input, &employee.input);
                let guarded: Vec<&str> = changed
                    .iter()
                    .copied()
                    .filter(|field| {
                        rules::CHANGE_ONLY_FIELDS
                            .iter()
                            .any(|(code, _)| code == field)
                    })
                    .map(rules::field_label)
                    .collect();
                if !guarded.is_empty() {
                    return Err(AppError::message(format!(
                        "{} 要变动，请到「人员信息 › 状态变动」里办理，以便留下履历",
                        guarded.join("、")
                    )));
                }
                employee.created_at = stored.created_at.clone();
                employee.voided = stored.voided;
                before = Some(stored.input);
            }
            let changed: Vec<&str> = before
                .as_ref()
                .map(|before| rules::changed_fields(before, &employee.input))
                .unwrap_or_default();
            let result = if creating {
                repo::employee::insert_employee(
                    tx,
                    employee,
                    &hr_domain::clock::now_text(),
                    &self.operator,
                )
            } else {
                repo::employee::update_employee(
                    tx,
                    employee,
                    &hr_domain::clock::now_text(),
                    &self.operator,
                )
            };
            match result {
                Ok(()) => {}
                Err(err) if err.is_unique_violation() => {
                    return Err(AppError::message("工号或身份证号和别人重复了，请核对"));
                }
                Err(err) if err.is_foreign_key_violation() => {
                    return Err(AppError::message("填的部门、职务或职级不存在，请重新选择"));
                }
                Err(err) => return Err(err.into()),
            }
            self.audit(
                tx,
                if creating {
                    codes::audit::REGISTER
                } else {
                    codes::audit::MODIFY
                },
                ENTITY_EMPLOYEE,
                &employee.id.0.to_string(),
                format!(
                    "{}员工 {}（{}）",
                    if creating { "登记" } else { "修改" },
                    employee.input.name,
                    employee.input.employee_no
                ),
                &changed
                    .iter()
                    .map(|field| rules::field_label(field))
                    .collect::<Vec<_>>()
                    .join("、"),
            )
        })
    }

    /// 作废一名员工（录错了、重复登记了）。记录还留在库里，工号和身份证号可以给别人再用。
    /// 作废用于误建、重复登记；人员离职、退休走状态变动。作废之后可以撤销（[`HrService::unvoid_employee`]）。
    pub fn void_employee(&self, id: EmployeeId, reason: &str) -> Result<(), AppError> {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(AppError::message("作废要填写原因，原因会记进操作日志"));
        }
        self.transaction(|tx| {
            let Some(employee) = repo::employee::employee(tx, id)? else {
                return Err(AppError::message("这名员工不存在"));
            };
            if employee.voided {
                return Err(AppError::message("这名员工已经作废过了"));
            }
            repo::employee::void_employee(tx, id, &hr_domain::clock::now_text(), &self.operator)?;
            self.audit(
                tx,
                codes::audit::VOID,
                ENTITY_EMPLOYEE,
                &id.0.to_string(),
                format!(
                    "作废员工 {}（{}）：{reason}",
                    employee.input.name, employee.input.employee_no
                ),
                "",
            )
        })
    }

    /// 这名员工名下有多少条履历、多少份合同、有没有办过离职或内退：作废之前提醒"有履历的人不要作废"。
    pub fn employee_history_count(
        &self,
        id: EmployeeId,
    ) -> Result<crate::model::EmployeeHistoryCount, AppError> {
        self.read(|storage| {
            let records = Records::load(storage, id, false)?;
            Ok(crate::model::EmployeeHistoryCount {
                changes: records.changes.len(),
                contracts: records.contracts.len(),
                departure: records.departure.is_some() || !records.past_departures.is_empty(),
                early_retirement: records.early_retirement.is_some(),
            })
        })
    }

    /// 撤销作废（使用者 2026-12-21 定）：把作废的档案恢复回来，名下的合同、履历等记录一直都在。
    /// 工号或身份证号在作废之后已经给了别人的，这份档案不能撤销（工号又不能改，所以只能保持作废）。
    pub fn unvoid_employee(&self, id: EmployeeId, reason: &str) -> Result<(), AppError> {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(AppError::message("撤销作废要填写原因，原因会记进操作日志"));
        }
        self.transaction(|tx| {
            let Some(employee) = repo::employee::employee(tx, id)? else {
                return Err(AppError::message("这名员工不存在"));
            };
            if !employee.voided {
                return Err(AppError::message("这名员工的档案没有作废过"));
            }
            let number = employee.input.employee_no.trim();
            if let Some(other) = repo::employee::employee_by_no(tx, number)? {
                return Err(AppError::message(format!(
                    "工号「{number}」在作废之后已经登记给了 {}。工号不能改，这份档案不能撤销作废",
                    other.input.name
                )));
            }
            let id_number = employee.input.id_number.trim();
            if !id_number.is_empty()
                && let Some(other) = repo::employee::employee_by_id_number(tx, id_number)?
            {
                return Err(AppError::message(format!(
                    "这个身份证号在作废之后已经登记在 {} 名下，这份档案不能撤销作废",
                    other.input.name
                )));
            }
            repo::employee::unvoid_employee(tx, id, &hr_domain::clock::now_text(), &self.operator)?;
            self.audit(
                tx,
                codes::audit::UNVOID,
                ENTITY_EMPLOYEE,
                &id.0.to_string(),
                format!(
                    "撤销作废员工 {}（{}）：{reason}",
                    employee.input.name, employee.input.employee_no
                ),
                "",
            )
        })
    }

    /// 查看一名员工的完整身份证号。每次查看都记进操作日志。
    pub fn reveal_id_number(&self, id: EmployeeId) -> Result<String, AppError> {
        let number = self.read(|storage| {
            Ok(repo::employee::employee(storage, id)?
                .map(|employee| employee.input.id_number)
                .unwrap_or_default())
        })?;
        self.transaction(|tx| {
            self.audit(
                tx,
                codes::audit::VIEW_SENSITIVE,
                ENTITY_EMPLOYEE,
                &id.0.to_string(),
                "查看完整身份证号",
                "",
            )
        })?;
        Ok(number)
    }

    /// 筛选下拉用的部门名称：现有员工里出现的，去重并排序（档案本身在 `catalog` 里）。
    pub fn filter_departments(&self) -> Result<Vec<String>, AppError> {
        Ok(unique_sorted(
            self.rows_for_filter()?
                .iter()
                .map(|row| row.department.clone()),
        ))
    }

    /// 筛选下拉用的在岗状态名称。
    pub fn filter_statuses(&self) -> Result<Vec<String>, AppError> {
        Ok(unique_sorted(
            self.rows_for_filter()?.iter().map(|row| row.status.clone()),
        ))
    }

    /// 筛选下拉用的人员类别名称。
    pub fn filter_categories(&self) -> Result<Vec<String>, AppError> {
        Ok(unique_sorted(
            self.rows_for_filter()?
                .iter()
                .map(|row| row.category.clone()),
        ))
    }

    fn rows_for_filter(&self) -> Result<Vec<EmployeeRow>, AppError> {
        self.employees(&crate::EmployeeFilter::default())
    }

    /// 算作在职的人数（在岗、待岗；口径在「在岗状态」字典上设置）。
    pub fn on_duty_count(&self) -> Result<usize, AppError> {
        let rules = self.read(|storage| Ok(Context::load(storage)?.roster_rules()))?;
        let active = rules.statuses_for(RosterKind::Active);
        Ok(self
            .rows_for_filter()?
            .iter()
            .filter(|row| active.contains(&row.status_code))
            .count())
    }
}

/// 按编号取一名没有作废的员工；不存在或者已经作废时是 `None`。
pub(crate) fn live_employee(
    conn: &rusqlite::Connection,
    id: EmployeeId,
) -> Result<Option<Employee>, AppError> {
    Ok(repo::employee::employee(conn, id)?.filter(|employee| !employee.voided))
}

/// 下一个可用的工号（在给定的连接上查已有的工号）。
pub(crate) fn next_employee_no(conn: &rusqlite::Connection, entry_year: i16) -> String {
    let taken: Vec<String> = repo::employee::employees(
        conn,
        &repo::employee::EmployeeQuery {
            include_voided: true,
            ..repo::employee::EmployeeQuery::default()
        },
    )
    .map(|employees| {
        employees
            .into_iter()
            .map(|employee| employee.input.employee_no)
            .collect()
    })
    .unwrap_or_default();
    let mut sequence = 1;
    loop {
        let candidate = rules::generate_employee_no(entry_year, sequence);
        if !taken.contains(&candidate) {
            return candidate;
        }
        sequence += 1;
    }
}

fn unique_sorted(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut values: Vec<String> = values.filter(|value| !value.is_empty()).collect();
    values.sort();
    values.dedup();
    values
}
