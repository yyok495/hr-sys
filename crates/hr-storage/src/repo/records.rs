//! 员工的从表：劳动合同、教育背景、职称与资格、年度考核、变动履历、离职、内退。
//!
//! 离职、内退记录可以有多段（复职后再次离职、内退会有第二条）：日期最新的一条是现行的，
//! 有效的记录里同一个日期只能有一条。变动履历只增不改，办错了用"撤销"打标记。

use hr_domain::civil::Date;
use hr_domain::dates;
use hr_domain::model::{
    Assessment, ChangeFields, ChangeRef, Contract, Departure, EarlyRetirement, Education,
    EmployeeId, EmploymentChange, Qualification, RecordId,
};
use rusqlite::{Connection, Row, params};

use crate::error::StorageError;
use crate::repo::{
    day, day_text, ensure_affected, flag, from_json, query, query_one, required_day, to_json,
    unsigned,
};

// ---------- 劳动合同 ----------

const CONTRACT_COLUMNS: &str = "id, employee_id, seq, contract_type, start_date, end_date, voided";

fn contract_row(row: &Row<'_>) -> rusqlite::Result<Contract> {
    Ok(Contract {
        id: RecordId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        seq: unsigned(row, "seq")?,
        contract_type: row.get("contract_type")?,
        start_date: required_day(row, "start_date")?,
        end_date: day(row.get("end_date")?),
        voided: flag(row.get("voided")?),
    })
}

/// 某人的全部合同，按第几次签订排列。默认不含作废的。
pub fn contracts(
    conn: &Connection,
    employee_id: EmployeeId,
    include_voided: bool,
) -> Result<Vec<Contract>, StorageError> {
    let voided_clause = if include_voided {
        ""
    } else {
        " AND voided = 0"
    };
    query(
        conn,
        &format!(
            "SELECT {CONTRACT_COLUMNS} FROM employment_contract WHERE employee_id = ?1{voided_clause}
             ORDER BY seq, id"
        ),
        [employee_id.0],
        contract_row,
    )
}

/// 新增一份合同，编号回填到 `contract.id`。同一个人同一次签订只能有一份没作废的合同。
pub fn insert_contract(
    conn: &Connection,
    contract: &mut Contract,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO employment_contract (employee_id, seq, contract_type, start_date, end_date, voided,
                                          created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?8)",
        params![
            contract.employee_id.0,
            contract.seq,
            contract.contract_type,
            dates::format_day(contract.start_date),
            day_text(contract.end_date),
            contract.voided,
            at,
            by
        ],
    )?;
    contract.id = RecordId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一份合同。
pub fn update_contract(
    conn: &Connection,
    contract: &Contract,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE employment_contract SET seq = ?2, contract_type = ?3, start_date = ?4, end_date = ?5,
                voided = ?6, updated_at = ?7, updated_by = ?8
         WHERE id = ?1",
        params![
            contract.id.0,
            contract.seq,
            contract.contract_type,
            dates::format_day(contract.start_date),
            day_text(contract.end_date),
            contract.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "劳动合同")
}

/// 作废一份合同。
pub fn void_contract(
    conn: &Connection,
    id: RecordId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE employment_contract SET voided = 1, updated_at = ?2, updated_by = ?3
         WHERE id = ?1 AND voided = 0",
        params![id.0, at, by],
    )?;
    ensure_affected(updated, "劳动合同")
}

// ---------- 教育背景 ----------

const EDUCATION_COLUMNS: &str = "id, employee_id, kind, level, degree, school, major, voided";

fn education_row(row: &Row<'_>) -> rusqlite::Result<Education> {
    Ok(Education {
        id: RecordId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        kind: row.get("kind")?,
        level: row.get("level")?,
        degree: row.get("degree")?,
        school: row.get("school")?,
        major: row.get("major")?,
        voided: flag(row.get("voided")?),
    })
}

/// 某人的教育背景。默认不含作废的。
pub fn educations(
    conn: &Connection,
    employee_id: EmployeeId,
    include_voided: bool,
) -> Result<Vec<Education>, StorageError> {
    let voided_clause = if include_voided {
        ""
    } else {
        " AND voided = 0"
    };
    query(
        conn,
        &format!(
            "SELECT {EDUCATION_COLUMNS} FROM education WHERE employee_id = ?1{voided_clause} ORDER BY id"
        ),
        [employee_id.0],
        education_row,
    )
}

/// 新增一条教育背景，编号回填到 `record.id`。
pub fn insert_education(
    conn: &Connection,
    record: &mut Education,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO education (employee_id, kind, level, degree, school, major, voided,
                                created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?9)",
        params![
            record.employee_id.0,
            record.kind,
            record.level,
            record.degree,
            record.school,
            record.major,
            record.voided,
            at,
            by
        ],
    )?;
    record.id = RecordId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一条教育背景。
pub fn update_education(
    conn: &Connection,
    record: &Education,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE education SET kind = ?2, level = ?3, degree = ?4, school = ?5, major = ?6, voided = ?7,
                updated_at = ?8, updated_by = ?9
         WHERE id = ?1",
        params![
            record.id.0,
            record.kind,
            record.level,
            record.degree,
            record.school,
            record.major,
            record.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "教育背景")
}

/// 作废一条教育背景。
pub fn void_education(
    conn: &Connection,
    id: RecordId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    void_record(conn, "education", id, at, by)
}

// ---------- 职称与资格 ----------

const QUALIFICATION_COLUMNS: &str =
    "id, employee_id, kind, name, level, obtained_date, expiry_date, voided";

fn qualification_row(row: &Row<'_>) -> rusqlite::Result<Qualification> {
    Ok(Qualification {
        id: RecordId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        kind: row.get("kind")?,
        name: row.get("name")?,
        level: row.get("level")?,
        obtained_date: day(row.get("obtained_date")?),
        expiry_date: day(row.get("expiry_date")?),
        voided: flag(row.get("voided")?),
    })
}

/// 某人的职称与资格。默认不含作废的。
pub fn qualifications(
    conn: &Connection,
    employee_id: EmployeeId,
    include_voided: bool,
) -> Result<Vec<Qualification>, StorageError> {
    let voided_clause = if include_voided {
        ""
    } else {
        " AND voided = 0"
    };
    query(
        conn,
        &format!(
            "SELECT {QUALIFICATION_COLUMNS} FROM qualification WHERE employee_id = ?1{voided_clause}
             ORDER BY id"
        ),
        [employee_id.0],
        qualification_row,
    )
}

/// 新增一条职称或资格，编号回填到 `record.id`。
pub fn insert_qualification(
    conn: &Connection,
    record: &mut Qualification,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO qualification (employee_id, kind, name, level, obtained_date, expiry_date, voided,
                                    created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?9)",
        params![
            record.employee_id.0,
            record.kind,
            record.name,
            record.level,
            day_text(record.obtained_date),
            day_text(record.expiry_date),
            record.voided,
            at,
            by
        ],
    )?;
    record.id = RecordId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一条职称或资格。
pub fn update_qualification(
    conn: &Connection,
    record: &Qualification,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE qualification SET kind = ?2, name = ?3, level = ?4, obtained_date = ?5, expiry_date = ?6,
                voided = ?7, updated_at = ?8, updated_by = ?9
         WHERE id = ?1",
        params![
            record.id.0,
            record.kind,
            record.name,
            record.level,
            day_text(record.obtained_date),
            day_text(record.expiry_date),
            record.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "职称或资格")
}

/// 作废一条职称或资格。
pub fn void_qualification(
    conn: &Connection,
    id: RecordId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    void_record(conn, "qualification", id, at, by)
}

/// 作废一条从表记录。表名来自上面几个函数里的常量，不是使用者的输入。
fn void_record(
    conn: &Connection,
    table: &'static str,
    id: RecordId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        &format!("UPDATE {table} SET voided = 1, updated_at = ?2, updated_by = ?3 WHERE id = ?1 AND voided = 0"),
        params![id.0, at, by],
    )?;
    ensure_affected(updated, table)
}

// ---------- 年度考核 ----------

const ASSESSMENT_COLUMNS: &str = "id, employee_id, year, grade_code, voided";

fn assessment_row(row: &Row<'_>) -> rusqlite::Result<Assessment> {
    Ok(Assessment {
        id: RecordId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        year: row.get("year")?,
        grade_code: row.get("grade_code")?,
        voided: flag(row.get("voided")?),
    })
}

/// 某人的年度考核，按年度排列。默认不含作废的。
pub fn assessments(
    conn: &Connection,
    employee_id: EmployeeId,
    include_voided: bool,
) -> Result<Vec<Assessment>, StorageError> {
    let voided_clause = if include_voided {
        ""
    } else {
        " AND voided = 0"
    };
    query(
        conn,
        &format!(
            "SELECT {ASSESSMENT_COLUMNS} FROM annual_assessment WHERE employee_id = ?1{voided_clause}
             ORDER BY year"
        ),
        [employee_id.0],
        assessment_row,
    )
}

/// 新增一条年度考核，编号回填到 `record.id`。一个人一年只能有一条没作废的。
pub fn insert_assessment(
    conn: &Connection,
    record: &mut Assessment,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO annual_assessment (employee_id, year, grade_code, voided,
                                        created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?6)",
        params![
            record.employee_id.0,
            record.year,
            record.grade_code,
            record.voided,
            at,
            by
        ],
    )?;
    record.id = RecordId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一条年度考核。
pub fn update_assessment(
    conn: &Connection,
    record: &Assessment,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE annual_assessment SET year = ?2, grade_code = ?3, voided = ?4, updated_at = ?5,
                updated_by = ?6
         WHERE id = ?1",
        params![
            record.id.0,
            record.year,
            record.grade_code,
            record.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "年度考核")
}

/// 作废一条年度考核。
pub fn void_assessment(
    conn: &Connection,
    id: RecordId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    void_record(conn, "annual_assessment", id, at, by)
}

// ---------- 变动履历 ----------

const CHANGE_COLUMNS: &str = "id, employee_id, change_type, effective_date, before_json, after_json, reason, operator, created_at,
       voided, voided_at, voided_by, void_reason, before_ref, after_ref";

fn change_row(row: &Row<'_>) -> rusqlite::Result<EmploymentChange> {
    Ok(EmploymentChange {
        id: RecordId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        change_type: row.get("change_type")?,
        effective_date: required_day(row, "effective_date")?,
        before: read_fields(row, "before_json")?,
        after: read_fields(row, "after_json")?,
        reason: row.get("reason")?,
        operator: row.get("operator")?,
        created_at: row.get("created_at")?,
        voided: flag(row.get("voided")?),
        voided_at: row.get("voided_at")?,
        voided_by: row.get("voided_by")?,
        void_reason: row.get("void_reason")?,
        before_ref: read_ref(row, "before_ref")?,
        after_ref: read_ref(row, "after_ref")?,
    })
}

fn read_fields(row: &Row<'_>, column: &str) -> rusqlite::Result<ChangeFields> {
    let text: String = row.get(column)?;
    from_json(&text, "变动履历").map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            usize::MAX,
            rusqlite::types::Type::Text,
            Box::new(err),
        )
    })
}

/// 变动前后的编号快照；空文本（升级前登记的履历）是 `None`。
fn read_ref(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<ChangeRef>> {
    let text: String = row.get(column)?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    from_json(&text, "变动履历的编号快照")
        .map(Some)
        .map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(
                usize::MAX,
                rusqlite::types::Type::Text,
                Box::new(err),
            )
        })
}

fn ref_text(snapshot: &Option<ChangeRef>) -> Result<String, StorageError> {
    match snapshot {
        Some(snapshot) => to_json(snapshot, "变动履历的编号快照"),
        None => Ok(String::new()),
    }
}

/// 某人的变动履历（含已撤销的），按生效日期排列。
pub fn changes(
    conn: &Connection,
    employee_id: EmployeeId,
) -> Result<Vec<EmploymentChange>, StorageError> {
    query(
        conn,
        &format!(
            "SELECT {CHANGE_COLUMNS} FROM employment_change WHERE employee_id = ?1
             ORDER BY effective_date, id"
        ),
        [employee_id.0],
        change_row,
    )
}

/// 按编号取一条变动履历；不存在时是 `None`。
pub fn change(conn: &Connection, id: RecordId) -> Result<Option<EmploymentChange>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {CHANGE_COLUMNS} FROM employment_change WHERE id = ?1"),
        [id.0],
        change_row,
    )
}

/// 记一条变动履历，编号回填到 `change.id`。内容登记之后不再改写，只有"撤销"会打标记。
pub fn insert_change(
    conn: &Connection,
    change: &mut EmploymentChange,
    at: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO employment_change (employee_id, change_type, effective_date, before_json, after_json,
                                        reason, operator, created_at, before_ref, after_ref)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            change.employee_id.0,
            change.change_type,
            dates::format_day(change.effective_date),
            to_json(&change.before, "变动履历")?,
            to_json(&change.after, "变动履历")?,
            change.reason,
            change.operator,
            at,
            ref_text(&change.before_ref)?,
            ref_text(&change.after_ref)?,
        ],
    )?;
    change.id = RecordId(conn.last_insert_rowid());
    Ok(())
}

/// 撤销一条变动履历：只打标记、记下谁在什么时候为什么撤销，内容本身留着。
pub fn void_change(
    conn: &Connection,
    id: RecordId,
    reason: &str,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE employment_change SET voided = 1, voided_at = ?2, voided_by = ?3, void_reason = ?4
         WHERE id = ?1 AND voided = 0",
        params![id.0, at, by, reason],
    )?;
    ensure_affected(updated, "变动履历")
}

/// 某人历次复职的生效日期（没撤销的"复职"履历），按日期排列。算某个月月末在不在职时用。
pub fn rehire_dates(conn: &Connection, employee_id: EmployeeId) -> Result<Vec<Date>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT effective_date FROM employment_change
          WHERE employee_id = ?1 AND change_type = ?2 AND voided = 0
          ORDER BY effective_date, id",
    )?;
    let rows = stmt.query_map(
        params![employee_id.0, hr_domain::model::codes::change_type::REHIRE],
        |row| row.get::<_, Option<String>>(0),
    )?;
    let mut dates = Vec::new();
    for row in rows {
        if let Some(date) = day(row?) {
            dates.push(date);
        }
    }
    Ok(dates)
}

// ---------- 离职 ----------

const DEPARTURE_COLUMNS: &str =
    "id, employee_id, leave_date, reason, severance_note, severance_amount_cents, voided";

fn departure_row(row: &Row<'_>) -> rusqlite::Result<Departure> {
    Ok(Departure {
        id: RecordId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        leave_date: required_day(row, "leave_date")?,
        reason: row.get("reason")?,
        severance_note: row.get("severance_note")?,
        severance_amount_cents: row.get("severance_amount_cents")?,
        voided: flag(row.get("voided")?),
    })
}

/// 某人现行的离职记录：有效的里面日期最新的一条；没有有效的而要看作废的时，取最近登记的那条作废记录
/// （编号最大）。复职后再次离职会有第二条，这里给的是最新一段的离职。
pub fn departure(
    conn: &Connection,
    employee_id: EmployeeId,
    include_voided: bool,
) -> Result<Option<Departure>, StorageError> {
    let voided_clause = if include_voided {
        ""
    } else {
        " AND voided = 0"
    };
    query_one(
        conn,
        &format!(
            "SELECT {DEPARTURE_COLUMNS} FROM departure WHERE employee_id = ?1{voided_clause}
             ORDER BY voided,
                      CASE WHEN voided = 0 THEN leave_date ELSE '' END DESC,
                      id DESC
             LIMIT 1"
        ),
        [employee_id.0],
        departure_row,
    )
}

/// 某人全部有效的离职记录，按离职日期排列（复职过的人会有多条）。
pub fn live_departures(
    conn: &Connection,
    employee_id: EmployeeId,
) -> Result<Vec<Departure>, StorageError> {
    query(
        conn,
        &format!(
            "SELECT {DEPARTURE_COLUMNS} FROM departure
              WHERE employee_id = ?1 AND voided = 0
              ORDER BY leave_date, id"
        ),
        [employee_id.0],
        departure_row,
    )
}

/// 某人有效的离职记录里有没有离职日期正好是 `leave_date` 的一条。
pub fn live_departure_on(
    conn: &Connection,
    employee_id: EmployeeId,
    leave_date: Date,
) -> Result<Option<Departure>, StorageError> {
    query_one(
        conn,
        &format!(
            "SELECT {DEPARTURE_COLUMNS} FROM departure
              WHERE employee_id = ?1 AND voided = 0 AND leave_date = ?2"
        ),
        params![employee_id.0, dates::format_day(leave_date)],
        departure_row,
    )
}

/// 新增一条离职记录，编号回填到 `record.id`。同一个人同一个离职日期只能有一条有效的。
pub fn insert_departure(
    conn: &Connection,
    record: &mut Departure,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO departure (employee_id, leave_date, reason, severance_note, severance_amount_cents,
                                voided, created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?8)",
        params![
            record.employee_id.0,
            dates::format_day(record.leave_date),
            record.reason,
            record.severance_note,
            record.severance_amount_cents,
            record.voided,
            at,
            by
        ],
    )?;
    record.id = RecordId(conn.last_insert_rowid());
    Ok(())
}

/// 修改离职记录。
pub fn update_departure(
    conn: &Connection,
    record: &Departure,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE departure SET leave_date = ?2, reason = ?3, severance_note = ?4,
                severance_amount_cents = ?5, voided = ?6, updated_at = ?7, updated_by = ?8
         WHERE id = ?1",
        params![
            record.id.0,
            dates::format_day(record.leave_date),
            record.reason,
            record.severance_note,
            record.severance_amount_cents,
            record.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "离职记录")
}

/// 作废离职记录；作废后这个人可以重新登记离职。
pub fn void_departure(
    conn: &Connection,
    id: RecordId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    void_record(conn, "departure", id, at, by)
}

// ---------- 内退 ----------

const EARLY_COLUMNS: &str =
    "id, employee_id, start_date, allowance_before_tax_cents, allowance_after_tax_cents, voided";

fn early_row(row: &Row<'_>) -> rusqlite::Result<EarlyRetirement> {
    Ok(EarlyRetirement {
        id: RecordId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        start_date: required_day(row, "start_date")?,
        allowance_before_tax_cents: row.get("allowance_before_tax_cents")?,
        allowance_after_tax_cents: row.get("allowance_after_tax_cents")?,
        voided: flag(row.get("voided")?),
    })
}

/// 某人现行的内退记录：有效的里面开始日期最新的一条；没有有效的而要看作废的时，取最近登记的那条作废记录
/// （编号最大）。
pub fn early_retirement(
    conn: &Connection,
    employee_id: EmployeeId,
    include_voided: bool,
) -> Result<Option<EarlyRetirement>, StorageError> {
    let voided_clause = if include_voided {
        ""
    } else {
        " AND voided = 0"
    };
    query_one(
        conn,
        &format!(
            "SELECT {EARLY_COLUMNS} FROM early_retirement WHERE employee_id = ?1{voided_clause}
             ORDER BY voided,
                      CASE WHEN voided = 0 THEN start_date ELSE '' END DESC,
                      id DESC
             LIMIT 1"
        ),
        [employee_id.0],
        early_row,
    )
}

/// 某人有效的内退记录里开始日期正好是 `start_date` 的那一条。
pub fn live_early_retirement_on(
    conn: &Connection,
    employee_id: EmployeeId,
    start_date: Date,
) -> Result<Option<EarlyRetirement>, StorageError> {
    query_one(
        conn,
        &format!(
            "SELECT {EARLY_COLUMNS} FROM early_retirement
              WHERE employee_id = ?1 AND voided = 0 AND start_date = ?2"
        ),
        params![employee_id.0, dates::format_day(start_date)],
        early_row,
    )
}

/// 新增内退记录，编号回填到 `record.id`。同一个人同一个开始日期只能有一条有效的。
pub fn insert_early_retirement(
    conn: &Connection,
    record: &mut EarlyRetirement,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO early_retirement (employee_id, start_date, allowance_before_tax_cents,
                                       allowance_after_tax_cents, voided, created_at, updated_at,
                                       created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?7)",
        params![
            record.employee_id.0,
            dates::format_day(record.start_date),
            record.allowance_before_tax_cents,
            record.allowance_after_tax_cents,
            record.voided,
            at,
            by
        ],
    )?;
    record.id = RecordId(conn.last_insert_rowid());
    Ok(())
}

/// 修改内退记录。
pub fn update_early_retirement(
    conn: &Connection,
    record: &EarlyRetirement,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE early_retirement SET start_date = ?2, allowance_before_tax_cents = ?3,
                allowance_after_tax_cents = ?4, voided = ?5, updated_at = ?6, updated_by = ?7
         WHERE id = ?1",
        params![
            record.id.0,
            dates::format_day(record.start_date),
            record.allowance_before_tax_cents,
            record.allowance_after_tax_cents,
            record.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "内退记录")
}

/// 作废内退记录；作废后这个人可以重新登记。
pub fn void_early_retirement(
    conn: &Connection,
    id: RecordId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    void_record(conn, "early_retirement", id, at, by)
}
