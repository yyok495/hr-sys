//! 系统管理相关的表：系统参数、界面设置、操作日志、导入批次与原始行、月末人数快照。

use hr_domain::civil::Date;
use hr_domain::dates::YearMonth;
use hr_domain::model::{AuditEntry, HeadcountRow, ImportBatch, ImportRow, Parameter};
use hr_domain::model::{DepartmentId, UnitId};
use rusqlite::{Connection, Row, params};

use crate::error::StorageError;
use crate::repo::{day, day_text, query, query_one, unsigned};

// ---------- 系统参数 ----------

const PARAMETER_COLUMNS: &str = "key, value_text, effective_from, note";

fn parameter_row(row: &Row<'_>) -> rusqlite::Result<Parameter> {
    Ok(Parameter {
        key: row.get("key")?,
        value: row.get("value_text")?,
        effective_from: day(row.get("effective_from")?),
        note: row.get("note")?,
    })
}

/// 全部系统参数，按键排列。只包含使用者设置过的，没设置的用代码里的默认值。
pub fn parameters(conn: &Connection) -> Result<Vec<Parameter>, StorageError> {
    query(
        conn,
        &format!("SELECT {PARAMETER_COLUMNS} FROM app_parameter ORDER BY key"),
        [],
        parameter_row,
    )
}

/// 取一个参数的使用者设置值；没设置过时是 `None`。
pub fn parameter(conn: &Connection, key: &str) -> Result<Option<Parameter>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {PARAMETER_COLUMNS} FROM app_parameter WHERE key = ?1"),
        [key],
        parameter_row,
    )
}

/// 保存一个参数的值（设置过就覆盖）。
pub fn set_parameter(
    conn: &Connection,
    key: &str,
    value: &str,
    effective_from: Option<Date>,
    note: &str,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO app_parameter (key, value_text, effective_from, note, updated_at, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (key) DO UPDATE SET
            value_text = excluded.value_text,
            effective_from = excluded.effective_from,
            note = excluded.note,
            updated_at = excluded.updated_at,
            updated_by = excluded.updated_by",
        params![key, value, day_text(effective_from), note, at, by],
    )?;
    Ok(())
}

/// 删掉一个参数的设置，让它回到默认值。设置不是业务数据，删掉不影响任何记录。
pub fn clear_parameter(conn: &Connection, key: &str) -> Result<(), StorageError> {
    conn.execute("DELETE FROM app_parameter WHERE key = ?1", [key])?;
    Ok(())
}

// ---------- 界面设置（表格列宽、我的视图等，随备份一起保存） ----------

/// 取一条设置（JSON 文本）；没有时是 `None`。
pub fn setting(conn: &Connection, key: &str) -> Result<Option<String>, StorageError> {
    query_one(
        conn,
        "SELECT value_json FROM app_setting WHERE key = ?1",
        [key],
        |row| row.get("value_json"),
    )
}

/// 保存一条设置（JSON 文本）。
pub fn set_setting(
    conn: &Connection,
    key: &str,
    value_json: &str,
    at: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO app_setting (key, value_json, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
        params![key, value_json, at],
    )?;
    Ok(())
}

/// 键以 `prefix` 开头的全部设置，按键排列。
pub fn settings_with_prefix(
    conn: &Connection,
    prefix: &str,
) -> Result<Vec<(String, String)>, StorageError> {
    // 用 instr 找开头位置，不用 LIKE：前缀里的 % 和 _ 不会被当成通配符
    query(
        conn,
        "SELECT key, value_json FROM app_setting WHERE instr(key, ?1) = 1 ORDER BY key",
        [prefix],
        |row| Ok((row.get("key")?, row.get("value_json")?)),
    )
}

// ---------- 操作日志 ----------

const AUDIT_COLUMNS: &str =
    "id, acted_at, actor, action, entity_type, entity_id, summary, changed_fields";

fn audit_row(row: &Row<'_>) -> rusqlite::Result<AuditEntry> {
    Ok(AuditEntry {
        id: row.get("id")?,
        acted_at: row.get("acted_at")?,
        actor: row.get("actor")?,
        action: row.get("action")?,
        entity_type: row.get("entity_type")?,
        entity_id: row.get("entity_id")?,
        summary: row.get("summary")?,
        changed_fields: row.get("changed_fields")?,
    })
}

/// 记一条操作日志，返回它的编号。日志只增不改不删。
pub fn add_audit(conn: &Connection, entry: &AuditEntry) -> Result<i64, StorageError> {
    conn.execute(
        "INSERT INTO audit_log (acted_at, actor, action, entity_type, entity_id, summary, changed_fields)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            entry.acted_at,
            entry.actor,
            entry.action,
            entry.entity_type,
            entry.entity_id,
            entry.summary,
            entry.changed_fields
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 操作日志，新的在前。`before_id` 是上一页最后一条的编号（第一次取传 `None`）。
pub fn audit_log(
    conn: &Connection,
    before_id: Option<i64>,
    limit: u32,
) -> Result<Vec<AuditEntry>, StorageError> {
    query(
        conn,
        &format!("SELECT {AUDIT_COLUMNS} FROM audit_log WHERE id < ?1 ORDER BY id DESC LIMIT ?2"),
        params![before_id.unwrap_or(i64::MAX), limit],
        audit_row,
    )
}

// ---------- 导入 ----------

const BATCH_COLUMNS: &str = "id, file_name, file_hash, imported_at, operator";

fn batch_row(row: &Row<'_>) -> rusqlite::Result<ImportBatch> {
    Ok(ImportBatch {
        id: row.get("id")?,
        file_name: row.get("file_name")?,
        file_hash: row.get("file_hash")?,
        imported_at: row.get("imported_at")?,
        operator: row.get("operator")?,
    })
}

/// 全部导入批次，新的在前。
pub fn import_batches(conn: &Connection) -> Result<Vec<ImportBatch>, StorageError> {
    query(
        conn,
        &format!("SELECT {BATCH_COLUMNS} FROM import_batch ORDER BY id DESC"),
        [],
        batch_row,
    )
}

/// 新增一个导入批次，编号回填到 `batch.id`。
pub fn insert_import_batch(conn: &Connection, batch: &mut ImportBatch) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO import_batch (file_name, file_hash, imported_at, operator) VALUES (?1, ?2, ?3, ?4)",
        params![batch.file_name, batch.file_hash, batch.imported_at, batch.operator],
    )?;
    batch.id = conn.last_insert_rowid();
    Ok(())
}

/// 保存导入的一行原始值。
pub fn insert_import_row(conn: &Connection, row: &ImportRow) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO import_row (batch_id, row_no, sheet, raw_json, status, errors)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            row.batch_id,
            row.row_no,
            row.sheet,
            row.raw_json,
            row.status,
            row.errors
        ],
    )?;
    Ok(())
}

/// 某个批次导入的全部行，按 Excel 里的行号排列。
pub fn import_rows(conn: &Connection, batch_id: i64) -> Result<Vec<ImportRow>, StorageError> {
    query(
        conn,
        "SELECT batch_id, row_no, sheet, raw_json, status, errors FROM import_row
         WHERE batch_id = ?1 ORDER BY row_no, id",
        [batch_id],
        |row| {
            Ok(ImportRow {
                batch_id: row.get("batch_id")?,
                row_no: unsigned(row, "row_no")?,
                sheet: row.get("sheet")?,
                raw_json: row.get("raw_json")?,
                status: row.get("status")?,
                errors: row.get("errors")?,
            })
        },
    )
}

// ---------- 月末人数快照 ----------

const HEADCOUNT_COLUMNS: &str =
    "period, unit_id, department_id, category_code, employment_status, headcount";

fn headcount_row(row: &Row<'_>) -> rusqlite::Result<HeadcountRow> {
    // 单位、部门存的是编号的文字；空串表示"合计"
    let id_of = |column: &str| -> rusqlite::Result<Option<i64>> {
        let text: String = row.get(column)?;
        Ok(text.parse().ok())
    };
    let category: String = row.get("category_code")?;
    Ok(HeadcountRow {
        period: row.get("period")?,
        unit_id: id_of("unit_id")?.map(UnitId),
        department_id: id_of("department_id")?.map(DepartmentId),
        category_code: (!category.is_empty()).then_some(category),
        employment_status: row.get("employment_status")?,
        headcount: row.get("headcount")?,
    })
}

/// 某个月的人数快照。
pub fn headcount(conn: &Connection, period: &YearMonth) -> Result<Vec<HeadcountRow>, StorageError> {
    query(
        conn,
        &format!(
            "SELECT {HEADCOUNT_COLUMNS} FROM headcount_snapshot WHERE period = ?1 ORDER BY id"
        ),
        [period.display()],
        headcount_row,
    )
}

/// 保存某个月的人数快照。同一个月同一组的数已经有过就更新它，不重复插入。
pub fn save_headcount(
    conn: &Connection,
    period: &YearMonth,
    rows: &[HeadcountRow],
    at: &str,
) -> Result<(), StorageError> {
    let text_of = |id: Option<i64>| id.map(|id| id.to_string()).unwrap_or_default();
    for row in rows {
        conn.execute(
            "INSERT INTO headcount_snapshot (period, unit_id, department_id, category_code,
                                             employment_status, headcount, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (period, unit_id, department_id, category_code, employment_status)
             DO UPDATE SET headcount = excluded.headcount",
            params![
                period.display(),
                text_of(row.unit_id.map(|id| id.0)),
                text_of(row.department_id.map(|id| id.0)),
                row.category_code.clone().unwrap_or_default(),
                row.employment_status,
                row.headcount,
                at
            ],
        )?;
    }
    Ok(())
}
