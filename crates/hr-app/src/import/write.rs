//! 导入的最后一步：写入。在一个事务里先建好要新增的档案和取值，再逐行写员工和从表；
//! 每一行的原始值同时保存，日后可以回查"当时导进来的是什么"（设计方案 8.1 节）。
//!
//! 走到这里的数据都已经校验过：没有错误行。写入中出的任何问题都让整个事务撤销。

use hr_domain::model::codes;
use hr_domain::model::{
    Department, DictItem, Employee, EmployeeId, ItemStatus, JobGrade, Position, Unit, UnitId,
};
use hr_storage::repo;
use rusqlite::Transaction;

use super::validate::{Addition, CheckedPerson, RowAction};
use crate::catalog::new_code;
use crate::error::AppError;
use crate::service::Context;

/// 一次导入写进库里的情况。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WriteOutcome {
    /// 这次导入的批次号。
    pub batch_id: i64,
    pub inserted: usize,
    pub updated: usize,
    pub skipped: usize,
}

/// 写入全部的行。
pub(crate) fn write_all(
    tx: &Transaction<'_>,
    ctx: &Context,
    sheets: &[Vec<CheckedPerson>],
    file_name: &str,
    file_hash: &str,
    operator: &str,
) -> Result<WriteOutcome, AppError> {
    let at = hr_domain::clock::now_text();
    let checked: Vec<&CheckedPerson> = sheets.iter().flatten().collect();
    create_additions(tx, ctx, &checked, &at, operator)?;

    let mut outcome = WriteOutcome::default();
    let mut batch = hr_domain::model::ImportBatch {
        id: 0,
        file_name: file_name.to_string(),
        file_hash: file_hash.to_string(),
        imported_at: at.clone(),
        operator: operator.to_string(),
    };
    repo::system::insert_import_batch(tx, &mut batch)?;
    outcome.batch_id = batch.id;

    // 新增的档案已经建好：按原文把编号对回去
    let lookups = Lookups::load(tx)?;
    for person in &checked {
        write_person(tx, person, &lookups, &at, operator, &mut outcome)
            .map_err(|err| explain_write_error(person, err))?;
        let status = match person.action {
            RowAction::Insert => "inserted",
            RowAction::Update => "updated",
            RowAction::Skip => "skipped",
        };
        repo::system::insert_import_row(
            tx,
            &hr_domain::model::ImportRow {
                batch_id: batch.id,
                row_no: person.row_no,
                sheet: person.sheet.clone(),
                raw_json: raw_json(person),
                status: status.to_string(),
                errors: person
                    .warnings
                    .iter()
                    .map(|(field, message)| format!("{field}：{message}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            },
        )?;
    }
    Ok(outcome)
}

/// 写入时的错误带上是哪一行，使用者找得到地方。已经是给使用者看的话就原样返回。
fn explain_write_error(person: &CheckedPerson, err: AppError) -> AppError {
    match err {
        AppError::Message(_) => err,
        other => AppError::message(format!(
            "写到「{}第 {} 行」（{}）时没有成功，整个导入已经撤销：{other}",
            person.sheet, person.row_no, person.input.name
        )),
    }
}

fn raw_json(person: &CheckedPerson) -> String {
    serde_json::to_string(&person.raw).unwrap_or_else(|_| "[]".to_string())
}

/// 写一个人和他的从表。
fn write_person(
    tx: &Transaction<'_>,
    person: &CheckedPerson,
    lookups: &Lookups,
    at: &str,
    by: &str,
    outcome: &mut WriteOutcome,
) -> Result<(), AppError> {
    if person.action == RowAction::Skip {
        outcome.skipped += 1;
        return Ok(());
    }
    let mut input = person.input.clone();
    if input.unit_id.is_none() {
        // 表里写了所在单位就按它找；没写而库里（包括刚建的）只有一个单位，就归它
        input.unit_id = if person.pending.unit.is_empty() {
            (lookups.units.len() == 1).then(|| lookups.units[0].id)
        } else {
            lookups.unit(&person.pending.unit)
        };
    }
    if input.department_id.is_none() && !person.pending.department.is_empty() {
        input.department_id = lookups.department(input.unit_id, &person.pending.department);
    }
    if input.position_id.is_none() && !person.pending.position.is_empty() {
        input.position_id = lookups.position(&person.pending.position);
    }
    if input.job_grade_id.is_none() && !person.pending.grade.code.is_empty() {
        input.job_grade_id = lookups.grade(&person.pending.grade.code);
    }

    let creating = person.existing.is_none();
    let mut employee = match &person.existing {
        Some(existing) => {
            let mut employee = existing.clone();
            employee.input = input;
            employee
        }
        None => Employee {
            id: EmployeeId(0),
            input,
            voided: false,
            created_at: at.to_string(),
            updated_at: at.to_string(),
            updated_by: by.to_string(),
        },
    };
    if creating {
        repo::employee::insert_employee(tx, &mut employee, at, by)?;
        outcome.inserted += 1;
    } else {
        repo::employee::update_employee(tx, &employee, at, by)?;
        outcome.updated += 1;
    }
    let id = employee.id;
    let records = &person.records;

    // 合同按"第几次签订"去重，考核按年度去重；教育背景和职称资格库里已有就不再追加，
    // 免得同一个人导入两次之后出现两套
    let seqs: Vec<u32> = repo::records::contracts(tx, id, false)?
        .iter()
        .map(|found| found.seq)
        .collect();
    for mut contract in records.contracts.clone() {
        if seqs.contains(&contract.seq) {
            continue;
        }
        contract.employee_id = id;
        repo::records::insert_contract(tx, &mut contract, at, by)?;
    }
    if creating || repo::records::educations(tx, id, false)?.is_empty() {
        for mut record in records.education.clone() {
            record.employee_id = id;
            repo::records::insert_education(tx, &mut record, at, by)?;
        }
    }
    if creating || repo::records::qualifications(tx, id, false)?.is_empty() {
        for mut record in records.qualifications.clone() {
            record.employee_id = id;
            repo::records::insert_qualification(tx, &mut record, at, by)?;
        }
    }
    let years: Vec<i16> = repo::records::assessments(tx, id, false)?
        .iter()
        .map(|found| found.year)
        .collect();
    for mut record in records.assessments.clone() {
        if years.contains(&record.year) {
            continue;
        }
        record.employee_id = id;
        repo::records::insert_assessment(tx, &mut record, at, by)?;
    }
    if let Some(mut departure) = records.departure.clone() {
        departure.employee_id = id;
        if repo::records::departure(tx, id, false)?.is_none() {
            repo::records::insert_departure(tx, &mut departure, at, by)?;
        }
    }
    if let Some(mut record) = records.early_retirement.clone() {
        record.employee_id = id;
        // 库里已有内退记录的人不更新（一期起就这样），也就不会生成薪酬标准
        if repo::records::early_retirement(tx, id, false)?.is_none() {
            repo::records::insert_early_retirement(tx, &mut record, at, by)?;
            // WP33：税前数有值时用它生成一条"固定月金额"的薪酬标准（和办内退的用例同一主体）；
            // 生成失败让整个导入撤销。校验阶段已经预查过重叠，正常走不到这一步失败
            if let Some(cents) = record.allowance_before_tax_cents {
                let actor = crate::pay::periods::Actor { at, operator: by };
                crate::pay::standards::from_early_retirement_in(
                    tx,
                    &actor,
                    id,
                    record.start_date,
                    cents,
                )?;
            }
        }
    }
    Ok(())
}

/// 建好这一批导入要用到的新档案和新取值。同一项只要建一次。
fn create_additions(
    tx: &Transaction<'_>,
    ctx: &Context,
    checked: &[&CheckedPerson],
    at: &str,
    by: &str,
) -> Result<(), AppError> {
    let mut wanted: Vec<Addition> = Vec::new();
    for person in checked {
        for addition in &person.additions {
            let key = addition.key();
            if !wanted.iter().any(|found| found.key() == key) {
                wanted.push(addition.clone());
            }
        }
    }
    // 先建单位，再建挂在上面的部门
    wanted.sort_by_key(|addition| addition.order());
    for addition in wanted {
        match addition {
            Addition::Unit(name) => {
                let existing = repo::org::units(tx)?;
                let mut unit = Unit {
                    id: UnitId(0),
                    code: new_code(
                        &name,
                        "U",
                        &codes_of(existing.iter().map(|unit| &unit.code)),
                    ),
                    name,
                    short_name: String::new(),
                    sort_order: next_order(existing.iter().map(|unit| unit.sort_order)),
                    status: ItemStatus::Active,
                };
                unit.short_name = unit.name.clone();
                repo::org::insert_unit(tx, &mut unit, at, by)?;
            }
            Addition::Department { unit, name } => {
                let units = repo::org::units(tx)?;
                let unit_id = unit.or_else(|| units.first().map(|found| found.id));
                let existing = repo::org::departments(tx, unit_id)?;
                let mut department = Department {
                    id: hr_domain::model::DepartmentId(0),
                    unit_id: unit_id
                        .ok_or_else(|| AppError::message("要新增部门，得先有一个单位"))?,
                    parent_id: None,
                    code: new_code(
                        &name,
                        "D",
                        &codes_of(existing.iter().map(|found| &found.code)),
                    ),
                    name,
                    sort_order: next_order(existing.iter().map(|found| found.sort_order)),
                    status: ItemStatus::Active,
                };
                repo::org::insert_department(tx, &mut department, at, by)?;
            }
            Addition::Position(name) => {
                let existing = repo::org::positions(tx)?;
                let mut position = Position {
                    id: hr_domain::model::PositionId(0),
                    code: new_code(
                        &name,
                        "P",
                        &codes_of(existing.iter().map(|found| &found.code)),
                    ),
                    name,
                    sort_order: next_order(existing.iter().map(|found| found.sort_order)),
                    status: ItemStatus::Active,
                };
                repo::org::insert_position(tx, &mut position, at, by)?;
            }
            Addition::Grade(grade) => {
                let existing = repo::org::job_grades(tx)?;
                let mut record = JobGrade {
                    id: hr_domain::model::JobGradeId(0),
                    code: grade.code.clone(),
                    name: grade.code.clone(),
                    // 表里职级后面括号里的"管理 / 非管理"就是通道；对不上字典就不设
                    track: grade
                        .note
                        .as_deref()
                        .and_then(|note| ctx.names.code_of(codes::dict::JOB_TRACK, note)),
                    sort_order: next_order(existing.iter().map(|found| found.sort_order)),
                    status: ItemStatus::Active,
                };
                repo::org::insert_job_grade(tx, &mut record, at, by)?;
            }
            Addition::DictValue {
                type_code,
                name,
                code,
            } => {
                let existing = repo::dict::dict_items(tx, type_code)?;
                let mut item = DictItem {
                    type_code: type_code.to_string(),
                    code,
                    name,
                    sort_order: next_order(existing.iter().map(|found| found.sort_order)),
                    description: "导入时自动新增".to_string(),
                    enabled: true,
                    attrs: hr_domain::model::ItemAttrs::default(),
                    builtin: false,
                    reference_count: 0,
                };
                repo::dict::insert_dict_item(tx, &mut item, at, by)?;
            }
        }
    }
    Ok(())
}

fn codes_of<'a>(codes: impl Iterator<Item = &'a String>) -> Vec<String> {
    codes.cloned().collect()
}

fn next_order(orders: impl Iterator<Item = u32>) -> u32 {
    orders.max().map_or(1, |max| max + 1)
}

/// 档案建好之后，按名称（或编码）把编号找回来。
struct Lookups {
    units: Vec<Unit>,
    departments: Vec<Department>,
    positions: Vec<Position>,
    grades: Vec<JobGrade>,
}

impl Lookups {
    fn load(tx: &Transaction<'_>) -> Result<Self, AppError> {
        Ok(Self {
            units: repo::org::units(tx)?,
            departments: repo::org::departments(tx, None)?,
            positions: repo::org::positions(tx)?,
            grades: repo::org::job_grades(tx)?,
        })
    }

    fn unit(&self, name: &str) -> Option<UnitId> {
        let wanted = name.trim();
        self.units
            .iter()
            .find(|unit| unit.name.trim() == wanted || unit.short_name.trim() == wanted)
            .map(|unit| unit.id)
    }

    fn department(
        &self,
        unit: Option<UnitId>,
        name: &str,
    ) -> Option<hr_domain::model::DepartmentId> {
        let wanted = name.trim();
        let mut found: Vec<&Department> = self
            .departments
            .iter()
            .filter(|department| department.name.trim() == wanted)
            .collect();
        // 本单位的排前面，再按排序值
        found.sort_by_key(|department| (Some(department.unit_id) != unit, department.sort_order));
        found.first().map(|department| department.id)
    }

    fn position(&self, name: &str) -> Option<hr_domain::model::PositionId> {
        let wanted = name.trim();
        self.positions
            .iter()
            .find(|position| position.name.trim() == wanted)
            .map(|position| position.id)
    }

    fn grade(&self, code: &str) -> Option<hr_domain::model::JobGradeId> {
        let wanted = code.trim().to_ascii_lowercase();
        self.grades
            .iter()
            .find(|grade| grade.code.trim().to_ascii_lowercase() == wanted)
            .map(|grade| grade.id)
    }
}
