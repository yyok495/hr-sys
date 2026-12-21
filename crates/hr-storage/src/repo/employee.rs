//! 员工主数据。

use hr_domain::model::{
    DepartmentId, Employee, EmployeeId, EmployeeInput, JobGradeId, PositionId, UnitId,
};
use rusqlite::{Connection, Row, params, params_from_iter};

use crate::error::StorageError;
use crate::repo::{
    Value, day, day_text, ensure_affected, flag, month, month_text, placeholders, query, query_one,
    text_values,
};

const COLUMNS: &str =
    "id, employee_no, unit_id, name, gender, ethnicity, native_place, birth_date, id_type,
       id_number, political_status, work_start_date, group_entry_date, company_entry_date,
       department_id, position_id, job_grade_id, category_code, employment_status, address,
       emergency_contact_name, emergency_contact_relationship, emergency_contact_phone, remark,
       first_entry_date, retirement_category, planned_retire_date, retire_plan_confirmed_on,
       retire_plan_note, voided, created_at, updated_at, updated_by";

/// 员工列表的筛选条件。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmployeeQuery {
    /// 只看这些在岗状态；空表示全部状态。
    pub statuses: Vec<String>,
    /// 只看这些部门；空表示全部部门。
    pub department_ids: Vec<DepartmentId>,
    /// 姓名、工号、身份证号里包含的文字。
    pub keyword: Option<String>,
    /// 把已经作废的也列出来。
    pub include_voided: bool,
}

fn employee_row(row: &Row<'_>) -> rusqlite::Result<Employee> {
    Ok(Employee {
        id: EmployeeId(row.get("id")?),
        input: EmployeeInput {
            employee_no: row.get("employee_no")?,
            unit_id: row.get::<_, Option<i64>>("unit_id")?.map(UnitId),
            name: row.get("name")?,
            gender: row.get("gender")?,
            ethnicity: row.get("ethnicity")?,
            native_place: row.get("native_place")?,
            birth_date: day(row.get("birth_date")?),
            id_type: row.get("id_type")?,
            id_number: row.get("id_number")?,
            political_status: row.get("political_status")?,
            work_start_date: month(row.get("work_start_date")?),
            group_entry_date: month(row.get("group_entry_date")?),
            company_entry_date: day(row.get("company_entry_date")?),
            department_id: row
                .get::<_, Option<i64>>("department_id")?
                .map(DepartmentId),
            position_id: row.get::<_, Option<i64>>("position_id")?.map(PositionId),
            job_grade_id: row.get::<_, Option<i64>>("job_grade_id")?.map(JobGradeId),
            category_code: row.get("category_code")?,
            employment_status: row.get("employment_status")?,
            address: row.get("address")?,
            emergency_contact_name: row.get("emergency_contact_name")?,
            emergency_contact_relationship: row.get("emergency_contact_relationship")?,
            emergency_contact_phone: row.get("emergency_contact_phone")?,
            remark: row.get("remark")?,
            first_entry_date: day(row.get("first_entry_date")?),
            retirement_category: row.get("retirement_category")?,
            planned_retire_date: day(row.get("planned_retire_date")?),
            retire_plan_confirmed_on: day(row.get("retire_plan_confirmed_on")?),
            retire_plan_note: row.get("retire_plan_note")?,
        },
        voided: flag(row.get("voided")?),
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        updated_by: row.get("updated_by")?,
    })
}

/// 按条件查出员工，按工号排列。默认不含已经作废的。
pub fn employees(conn: &Connection, filter: &EmployeeQuery) -> Result<Vec<Employee>, StorageError> {
    let mut sql = format!("SELECT {COLUMNS} FROM employee WHERE 1 = 1");
    let mut values: Vec<Value> = Vec::new();
    if !filter.include_voided {
        sql.push_str(" AND voided = 0");
    }
    if !filter.statuses.is_empty() {
        sql.push_str(&format!(
            " AND employment_status IN ({})",
            placeholders(filter.statuses.len())
        ));
        values.extend(text_values(&filter.statuses));
    }
    if !filter.department_ids.is_empty() {
        sql.push_str(&format!(
            " AND department_id IN ({})",
            placeholders(filter.department_ids.len())
        ));
        values.extend(filter.department_ids.iter().map(|id| Value::from(id.0)));
    }
    if let Some(keyword) = filter
        .keyword
        .as_deref()
        .map(str::trim)
        .filter(|keyword| !keyword.is_empty())
    {
        // 用 instr 而不是 LIKE：输入里的 % 和 _ 不当成通配符
        sql.push_str(
            " AND (instr(name, ?) > 0 OR instr(employee_no, ?) > 0 OR instr(id_number, ?) > 0)",
        );
        values.extend(std::iter::repeat_n(Value::from(keyword.to_string()), 3));
    }
    sql.push_str(" ORDER BY employee_no, id");
    query(conn, &sql, params_from_iter(values), employee_row)
}

/// 按编号取一个员工。
pub fn employee(conn: &Connection, id: EmployeeId) -> Result<Option<Employee>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {COLUMNS} FROM employee WHERE id = ?1"),
        [id.0],
        employee_row,
    )
}

/// 按工号找一个还没作废的员工。
pub fn employee_by_no(
    conn: &Connection,
    employee_no: &str,
) -> Result<Option<Employee>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {COLUMNS} FROM employee WHERE employee_no = ?1 AND voided = 0"),
        [employee_no],
        employee_row,
    )
}

/// 按身份证号找一个还没作废的员工。
pub fn employee_by_id_number(
    conn: &Connection,
    id_number: &str,
) -> Result<Option<Employee>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {COLUMNS} FROM employee WHERE id_number = ?1 AND voided = 0"),
        [id_number],
        employee_row,
    )
}

/// 没作废的员工人数；给了状态就只数这些状态的。
pub fn employee_count(conn: &Connection, statuses: &[String]) -> Result<u32, StorageError> {
    let (sql, values): (String, Vec<Value>) = if statuses.is_empty() {
        (
            "SELECT COUNT(*) FROM employee WHERE voided = 0".to_string(),
            Vec::new(),
        )
    } else {
        (
            format!(
                "SELECT COUNT(*) FROM employee WHERE voided = 0 AND employment_status IN ({})",
                placeholders(statuses.len())
            ),
            text_values(statuses),
        )
    };
    let total: i64 = conn.query_row(&sql, params_from_iter(values), |row| row.get(0))?;
    Ok(u32::try_from(total).unwrap_or(u32::MAX))
}

/// 新增一名员工，编号回填到 `employee.id`。
pub fn insert_employee(
    conn: &Connection,
    employee: &mut Employee,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO employee (employee_no, unit_id, name, gender, ethnicity, native_place, birth_date,
                               id_type, id_number, political_status, work_start_date, group_entry_date,
                               company_entry_date, department_id, position_id, job_grade_id, category_code,
                               employment_status, address, emergency_contact_name,
                               emergency_contact_relationship, emergency_contact_phone, remark,
                               first_entry_date, retirement_category, planned_retire_date,
                               retire_plan_confirmed_on, retire_plan_note,
                               voided, created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                 ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?30, ?31, ?31)",
        params![
            employee.input.employee_no,
            employee.input.unit_id.map(|id| id.0),
            employee.input.name,
            employee.input.gender,
            employee.input.ethnicity,
            employee.input.native_place,
            day_text(employee.input.birth_date),
            employee.input.id_type,
            employee.input.id_number,
            employee.input.political_status,
            month_text(employee.input.work_start_date),
            month_text(employee.input.group_entry_date),
            day_text(employee.input.company_entry_date),
            employee.input.department_id.map(|id| id.0),
            employee.input.position_id.map(|id| id.0),
            employee.input.job_grade_id.map(|id| id.0),
            employee.input.category_code,
            employee.input.employment_status,
            employee.input.address,
            employee.input.emergency_contact_name,
            employee.input.emergency_contact_relationship,
            employee.input.emergency_contact_phone,
            employee.input.remark,
            day_text(employee.input.first_entry_date),
            employee.input.retirement_category,
            day_text(employee.input.planned_retire_date),
            day_text(employee.input.retire_plan_confirmed_on),
            employee.input.retire_plan_note,
            employee.voided,
            at,
            by
        ],
    )?;
    employee.id = EmployeeId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一名员工。
pub fn update_employee(
    conn: &Connection,
    employee: &Employee,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE employee SET employee_no = ?2, unit_id = ?3, name = ?4, gender = ?5, ethnicity = ?6,
                native_place = ?7, birth_date = ?8, id_type = ?9, id_number = ?10,
                political_status = ?11, work_start_date = ?12, group_entry_date = ?13,
                company_entry_date = ?14, department_id = ?15, position_id = ?16,
                job_grade_id = ?17, category_code = ?18, employment_status = ?19, address = ?20,
                emergency_contact_name = ?21, emergency_contact_relationship = ?22,
                emergency_contact_phone = ?23, remark = ?24, first_entry_date = ?25,
                retirement_category = ?26, planned_retire_date = ?27,
                retire_plan_confirmed_on = ?28, retire_plan_note = ?29, voided = ?30,
                updated_at = ?31, updated_by = ?32
         WHERE id = ?1",
        params![
            employee.id.0,
            employee.input.employee_no,
            employee.input.unit_id.map(|id| id.0),
            employee.input.name,
            employee.input.gender,
            employee.input.ethnicity,
            employee.input.native_place,
            day_text(employee.input.birth_date),
            employee.input.id_type,
            employee.input.id_number,
            employee.input.political_status,
            month_text(employee.input.work_start_date),
            month_text(employee.input.group_entry_date),
            day_text(employee.input.company_entry_date),
            employee.input.department_id.map(|id| id.0),
            employee.input.position_id.map(|id| id.0),
            employee.input.job_grade_id.map(|id| id.0),
            employee.input.category_code,
            employee.input.employment_status,
            employee.input.address,
            employee.input.emergency_contact_name,
            employee.input.emergency_contact_relationship,
            employee.input.emergency_contact_phone,
            employee.input.remark,
            day_text(employee.input.first_entry_date),
            employee.input.retirement_category,
            day_text(employee.input.planned_retire_date),
            day_text(employee.input.retire_plan_confirmed_on),
            employee.input.retire_plan_note,
            employee.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "员工")
}

/// 作废一名员工：记录还留在库里，只是不再出现在各处列表中。
pub fn void_employee(
    conn: &Connection,
    id: EmployeeId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE employee SET voided = 1, updated_at = ?2, updated_by = ?3 WHERE id = ?1 AND voided = 0",
        params![id.0, at, by],
    )?;
    ensure_affected(updated, "员工")
}

/// 撤销作废：档案重新出现在各处列表中。名下的合同、履历等记录一直都在，不用另外恢复。
/// 工号、身份证号能不能要回来由调用方先查（没有作废的人已经占用了就不能撤销）。
pub fn unvoid_employee(
    conn: &Connection,
    id: EmployeeId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE employee SET voided = 0, updated_at = ?2, updated_by = ?3 WHERE id = ?1 AND voided = 1",
        params![id.0, at, by],
    )?;
    ensure_affected(updated, "员工")
}

/// 一名员工的现行照片：压缩后的原图和列表用的缩略图，都是图片文件字节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmployeePhoto {
    pub employee_id: EmployeeId,
    /// 展示用的图（JPEG 字节）。
    pub photo: Vec<u8>,
    /// 列表小图（JPEG 字节）。
    pub thumb: Vec<u8>,
    pub updated_at: String,
    pub updated_by: String,
}

fn photo_row(row: &Row<'_>) -> rusqlite::Result<EmployeePhoto> {
    Ok(EmployeePhoto {
        employee_id: EmployeeId(row.get("employee_id")?),
        photo: row.get("photo")?,
        thumb: row.get("thumb")?,
        updated_at: row.get("updated_at")?,
        updated_by: row.get("updated_by")?,
    })
}

/// 取一名员工的现行照片；还没设过照片时是 `None`。
pub fn employee_photo(
    conn: &Connection,
    id: EmployeeId,
) -> Result<Option<EmployeePhoto>, StorageError> {
    query_one(
        conn,
        "SELECT employee_id, photo, thumb, updated_at, updated_by
         FROM employee_photo WHERE employee_id = ?1",
        params![id.0],
        photo_row,
    )
}

/// 一批员工的列表小图：`(员工编号, 缩略图字节)`。给列表页一次取齐用。
pub fn employee_thumbs(
    conn: &Connection,
    ids: &[EmployeeId],
) -> Result<Vec<(EmployeeId, Vec<u8>)>, StorageError> {
    let mut rows = Vec::new();
    if ids.is_empty() {
        return Ok(rows);
    }
    // 每个员工最多一张现行照片（主键即员工编号），按 id 挨个查，条数就是列表长度
    let mut stmt = conn.prepare(
        "SELECT employee_id, thumb FROM employee_photo
         WHERE employee_id = ?1",
    )?;
    for id in ids {
        let found: Vec<(EmployeeId, Vec<u8>)> = stmt
            .query_map(params![id.0], |row| {
                Ok((
                    EmployeeId(row.get::<_, i64>("employee_id")?),
                    row.get::<_, Vec<u8>>("thumb")?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        rows.extend(found);
    }
    Ok(rows)
}

/// 存一名员工的现行照片。已经有的直接覆盖（换新不留旧照片，使用者 2026-12-20 决定）。
pub fn set_employee_photo(
    conn: &Connection,
    photo: &EmployeePhoto,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "INSERT INTO employee_photo (employee_id, photo, thumb, updated_at, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (employee_id)
         DO UPDATE SET photo = excluded.photo, thumb = excluded.thumb,
                       updated_at = excluded.updated_at, updated_by = excluded.updated_by",
        params![photo.employee_id.0, photo.photo, photo.thumb, at, by],
    )?;
    ensure_affected(updated, "员工照片")
}

/// 删掉一名员工的现行照片（换成了空）。本来就没有时不算错。
pub fn clear_employee_photo(conn: &Connection, id: EmployeeId) -> Result<(), StorageError> {
    conn.execute(
        "DELETE FROM employee_photo WHERE employee_id = ?1",
        params![id.0],
    )?;
    Ok(())
}
