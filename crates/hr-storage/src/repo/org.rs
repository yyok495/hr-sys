//! 基础档案：单位、部门（树形）、职务、职级。

use hr_domain::model::{Department, ItemStatus, JobGrade, Position, Unit};
use hr_domain::model::{DepartmentId, JobGradeId, PositionId, UnitId};
use rusqlite::{Connection, Row, params};

use crate::error::StorageError;
use crate::repo::{ensure_affected, query, query_one, unsigned};

const UNIT_COLUMNS: &str = "id, code, name, short_name, sort_order, status";
const DEPARTMENT_COLUMNS: &str = "id, unit_id, parent_id, code, name, sort_order, status";
const POSITION_COLUMNS: &str = "id, code, name, sort_order, status";
const JOB_GRADE_COLUMNS: &str = "id, code, name, track, sort_order, status";

fn unit_row(row: &Row<'_>) -> rusqlite::Result<Unit> {
    Ok(Unit {
        id: UnitId(row.get("id")?),
        code: row.get("code")?,
        name: row.get("name")?,
        short_name: row.get("short_name")?,
        sort_order: unsigned(row, "sort_order")?,
        status: ItemStatus::parse(&row.get::<_, String>("status")?),
    })
}

fn department_row(row: &Row<'_>) -> rusqlite::Result<Department> {
    Ok(Department {
        id: DepartmentId(row.get("id")?),
        unit_id: UnitId(row.get("unit_id")?),
        parent_id: row.get::<_, Option<i64>>("parent_id")?.map(DepartmentId),
        code: row.get("code")?,
        name: row.get("name")?,
        sort_order: unsigned(row, "sort_order")?,
        status: ItemStatus::parse(&row.get::<_, String>("status")?),
    })
}

fn position_row(row: &Row<'_>) -> rusqlite::Result<Position> {
    Ok(Position {
        id: PositionId(row.get("id")?),
        code: row.get("code")?,
        name: row.get("name")?,
        sort_order: unsigned(row, "sort_order")?,
        status: ItemStatus::parse(&row.get::<_, String>("status")?),
    })
}

fn job_grade_row(row: &Row<'_>) -> rusqlite::Result<JobGrade> {
    Ok(JobGrade {
        id: JobGradeId(row.get("id")?),
        code: row.get("code")?,
        name: row.get("name")?,
        track: row.get("track")?,
        sort_order: unsigned(row, "sort_order")?,
        status: ItemStatus::parse(&row.get::<_, String>("status")?),
    })
}

/// 全部单位，按排序值。
pub fn units(conn: &Connection) -> Result<Vec<Unit>, StorageError> {
    query(
        conn,
        &format!("SELECT {UNIT_COLUMNS} FROM unit ORDER BY sort_order, id"),
        [],
        unit_row,
    )
}

/// 按编号取一个单位。
pub fn unit(conn: &Connection, id: UnitId) -> Result<Option<Unit>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {UNIT_COLUMNS} FROM unit WHERE id = ?1"),
        [id.0],
        unit_row,
    )
}

/// 新增一个单位，编号回填到 `unit.id`。
pub fn insert_unit(
    conn: &Connection,
    unit: &mut Unit,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO unit (code, name, short_name, sort_order, status, created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?7)",
        params![
            unit.code,
            unit.name,
            unit.short_name,
            unit.sort_order,
            unit.status.as_str(),
            at,
            by
        ],
    )?;
    unit.id = UnitId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一个单位。
pub fn update_unit(conn: &Connection, unit: &Unit, at: &str, by: &str) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE unit SET code = ?2, name = ?3, short_name = ?4, sort_order = ?5, status = ?6,
                updated_at = ?7, updated_by = ?8
         WHERE id = ?1",
        params![
            unit.id.0,
            unit.code,
            unit.name,
            unit.short_name,
            unit.sort_order,
            unit.status.as_str(),
            at,
            by
        ],
    )?;
    ensure_affected(updated, "单位")
}

/// 部门。给了单位就只取那个单位的；按单位、排序值排列。
pub fn departments(
    conn: &Connection,
    unit_id: Option<UnitId>,
) -> Result<Vec<Department>, StorageError> {
    match unit_id {
        Some(unit_id) => query(
            conn,
            &format!(
                "SELECT {DEPARTMENT_COLUMNS} FROM department WHERE unit_id = ?1 ORDER BY sort_order, id"
            ),
            [unit_id.0],
            department_row,
        ),
        None => query(
            conn,
            &format!(
                "SELECT {DEPARTMENT_COLUMNS} FROM department ORDER BY unit_id, sort_order, id"
            ),
            [],
            department_row,
        ),
    }
}

/// 按编号取一个部门。
pub fn department(conn: &Connection, id: DepartmentId) -> Result<Option<Department>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {DEPARTMENT_COLUMNS} FROM department WHERE id = ?1"),
        [id.0],
        department_row,
    )
}

/// 新增一个部门，编号回填到 `department.id`。上级部门不存在时数据库会拒绝。
pub fn insert_department(
    conn: &Connection,
    department: &mut Department,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO department (unit_id, parent_id, code, name, sort_order, status,
                                 created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?8)",
        params![
            department.unit_id.0,
            department.parent_id.map(|id| id.0),
            department.code,
            department.name,
            department.sort_order,
            department.status.as_str(),
            at,
            by
        ],
    )?;
    department.id = DepartmentId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一个部门（包括换上级部门）。
pub fn update_department(
    conn: &Connection,
    department: &Department,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE department SET unit_id = ?2, parent_id = ?3, code = ?4, name = ?5, sort_order = ?6,
                status = ?7, updated_at = ?8, updated_by = ?9
         WHERE id = ?1",
        params![
            department.id.0,
            department.unit_id.0,
            department.parent_id.map(|id| id.0),
            department.code,
            department.name,
            department.sort_order,
            department.status.as_str(),
            at,
            by
        ],
    )?;
    ensure_affected(updated, "部门")
}

/// 全部职务，按排序值。
pub fn positions(conn: &Connection) -> Result<Vec<Position>, StorageError> {
    query(
        conn,
        &format!("SELECT {POSITION_COLUMNS} FROM position ORDER BY sort_order, id"),
        [],
        position_row,
    )
}

/// 新增一个职务，编号回填到 `position.id`。
pub fn insert_position(
    conn: &Connection,
    position: &mut Position,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO position (code, name, sort_order, status, created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?6)",
        params![
            position.code,
            position.name,
            position.sort_order,
            position.status.as_str(),
            at,
            by
        ],
    )?;
    position.id = PositionId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一个职务。
pub fn update_position(
    conn: &Connection,
    position: &Position,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE position SET code = ?2, name = ?3, sort_order = ?4, status = ?5,
                updated_at = ?6, updated_by = ?7
         WHERE id = ?1",
        params![
            position.id.0,
            position.code,
            position.name,
            position.sort_order,
            position.status.as_str(),
            at,
            by
        ],
    )?;
    ensure_affected(updated, "职务")
}

/// 全部职级，按排序值。
pub fn job_grades(conn: &Connection) -> Result<Vec<JobGrade>, StorageError> {
    query(
        conn,
        &format!("SELECT {JOB_GRADE_COLUMNS} FROM job_grade ORDER BY sort_order, id"),
        [],
        job_grade_row,
    )
}

/// 新增一个职级，编号回填到 `grade.id`。
pub fn insert_job_grade(
    conn: &Connection,
    grade: &mut JobGrade,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO job_grade (code, name, track, sort_order, status,
                                created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?7)",
        params![
            grade.code,
            grade.name,
            grade.track,
            grade.sort_order,
            grade.status.as_str(),
            at,
            by
        ],
    )?;
    grade.id = JobGradeId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一个职级。
pub fn update_job_grade(
    conn: &Connection,
    grade: &JobGrade,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE job_grade SET code = ?2, name = ?3, track = ?4, sort_order = ?5, status = ?6,
                updated_at = ?7, updated_by = ?8
         WHERE id = ?1",
        params![
            grade.id.0,
            grade.code,
            grade.name,
            grade.track,
            grade.sort_order,
            grade.status.as_str(),
            at,
            by
        ],
    )?;
    ensure_affected(updated, "职级")
}
