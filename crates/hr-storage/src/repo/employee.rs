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
       voided, created_at, updated_at, updated_by";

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
                               voided, created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                 ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?25, ?26, ?26)",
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
                emergency_contact_phone = ?23, remark = ?24, voided = ?25,
                updated_at = ?26, updated_by = ?27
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
