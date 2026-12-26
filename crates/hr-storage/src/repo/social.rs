//! 二期第 2 步"社保公积金"的三张表（迁移 005）：参保信息、缴费基数、欠款台账
//! （契约见 `docs/phase2-step2/dev-plan.md` 1.1）。
//!
//! 做法同 [`crate::repo::pay`]：只做"存进去、读出来"，不做业务校验（段重叠、金额、月份倒置在 `hr-domain`，
//! 编排在 `hr-app`），仓储函数自己不开事务。年月存 `YYYY-MM`（补零写法与工资表一致）、金额存整数"分"。
//! `social_enrollment`、`social_base` 是主数据的日期段，**没有封账触发器**（新段可以起始于已封账月份，
//! 封账只锁结果不锁输入）；`social_arrears` 是计算结果，所属月份不是编辑中时三个触发器拒绝写入，
//! 错误用 [`crate::repo::pay::is_locked_period`] 认出来。没有删除函数（红线 2）：一律打 `voided` 标记。

use rusqlite::{Connection, Row, params};

use hr_domain::dates::YearMonth;
use hr_domain::model::EmployeeId;
use hr_domain::pay_model::{
    ArrearsSource, EnrollStatus, PayPeriodId, SocialArrears, SocialArrearsId, SocialBase,
    SocialBaseId, SocialEnrollment, SocialEnrollmentId, SocialKind,
};

use crate::error::StorageError;
use crate::repo::pay::{
    Filters, read_year_month, required_year_month, unreadable, year_month_text,
};
use crate::repo::{ensure_affected, flag, query, query_one};

/// 读一个必填的险种列；认不出是错（险种没有"兜底成别的"的道理，算错一个险种就是张冠李戴）。
fn required_kind(row: &Row<'_>, column: &str) -> rusqlite::Result<SocialKind> {
    SocialKind::from_text(&row.get::<_, String>(column)?).ok_or_else(|| unreadable(column))
}

/// 读一个必填的参保状态列；同上。
fn required_status(row: &Row<'_>, column: &str) -> rusqlite::Result<EnrollStatus> {
    EnrollStatus::from_text(&row.get::<_, String>(column)?).ok_or_else(|| unreadable(column))
}

/// 读一个必填的欠款来源列；认不出的按手工处理（自动记的行不能误当成手工的，反过来手工的当成自动的
/// 会被重算整批重写——宁可按保守的一边兜底）。
fn source_of(row: &Row<'_>, column: &str) -> rusqlite::Result<ArrearsSource> {
    Ok(ArrearsSource::parse(&row.get::<_, String>(column)?))
}

// ---------- social_enrollment：参保信息 ----------

const ENROLLMENT_COLUMNS: &str =
    "id, employee_id, kind, status, start_month, end_month, note, voided";

fn enrollment_row(row: &Row<'_>) -> rusqlite::Result<SocialEnrollment> {
    Ok(SocialEnrollment {
        id: SocialEnrollmentId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        kind: required_kind(row, "kind")?,
        status: required_status(row, "status")?,
        start_month: required_year_month(row, "start_month")?,
        end_month: read_year_month(row.get("end_month")?),
        note: row.get("note")?,
        voided: flag(row.get("voided")?),
    })
}

/// 参保信息。`employee` 为 `None` 时取所有人的；默认不含作废的。按员工、险种、起始月份排列。
pub fn social_enrollments(
    conn: &Connection,
    employee: Option<EmployeeId>,
    include_voided: bool,
) -> Result<Vec<SocialEnrollment>, StorageError> {
    let mut filters = Filters::default();
    if let Some(employee) = employee {
        filters.equal("employee_id", employee.0);
    }
    if !include_voided {
        filters.fixed("voided = 0");
    }
    query(
        conn,
        &format!(
            "SELECT {ENROLLMENT_COLUMNS} FROM social_enrollment{} ORDER BY employee_id, kind, start_month, id",
            filters.where_clause()
        ),
        rusqlite::params_from_iter(filters.values),
        enrollment_row,
    )
}

/// 按编号取一段参保信息（作废的也取得到）。
pub fn social_enrollment(
    conn: &Connection,
    id: SocialEnrollmentId,
) -> Result<Option<SocialEnrollment>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {ENROLLMENT_COLUMNS} FROM social_enrollment WHERE id = ?1"),
        [id.0],
        enrollment_row,
    )
}

/// 这个人某个险种在某个缴费月份现行的一段（起始月 ≤ 月份 ≤ 截止月或没有截止；没作废）。
///
/// 段重叠由服务层拦住，这里不该碰上；真碰上了取起始月最新的那段（同月的取编号大的），结果才是确定的。
/// 没有覆盖这个月的段是 `None`——装配缴费输入时按它判定"这个险种没有参保信息"。
pub fn social_enrollment_in(
    conn: &Connection,
    employee: EmployeeId,
    kind: SocialKind,
    month: YearMonth,
) -> Result<Option<SocialEnrollment>, StorageError> {
    query_one(
        conn,
        &format!(
            "SELECT {ENROLLMENT_COLUMNS} FROM social_enrollment
             WHERE employee_id = ?1 AND kind = ?2 AND voided = 0
               AND start_month <= ?3 AND (end_month IS NULL OR end_month >= ?3)
             ORDER BY start_month DESC, id DESC LIMIT 1"
        ),
        params![employee.0, kind.as_str(), year_month_text(month)],
        enrollment_row,
    )
}

/// 新增一段参保信息，编号回填到 `row.id`。同一个人同一险种同一起始月份只能有一段没作废的
/// （唯一约束在"未作废的里面"），服务层把唯一约束错误转成"段重叠"的提示。
pub fn insert_social_enrollment(
    conn: &Connection,
    row: &mut SocialEnrollment,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO social_enrollment (employee_id, kind, status, start_month, end_month, note, voided,
                                        created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?9)",
        params![
            row.employee_id.0,
            row.kind.as_str(),
            row.status.as_str(),
            year_month_text(row.start_month),
            row.end_month.map(year_month_text),
            row.note,
            row.voided,
            at,
            by
        ],
    )?;
    row.id = SocialEnrollmentId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一段参保信息。员工、险种不改（改了就是另一个人的另一段），其余都写。
pub fn update_social_enrollment(
    conn: &Connection,
    row: &SocialEnrollment,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE social_enrollment SET status = ?2, start_month = ?3, end_month = ?4, note = ?5,
                voided = ?6, updated_at = ?7, updated_by = ?8
         WHERE id = ?1",
        params![
            row.id.0,
            row.status.as_str(),
            year_month_text(row.start_month),
            row.end_month.map(year_month_text),
            row.note,
            row.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "参保信息")
}

/// 作废一段参保信息（登记错了的段；打标记不删除）。
pub fn void_social_enrollment(
    conn: &Connection,
    id: SocialEnrollmentId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE social_enrollment SET voided = 1, updated_at = ?2, updated_by = ?3
         WHERE id = ?1 AND voided = 0",
        params![id.0, at, by],
    )?;
    ensure_affected(updated, "参保信息")
}

// ---------- social_base：缴费基数 ----------

const BASE_COLUMNS: &str =
    "id, employee_id, kind, base_cents, start_month, end_month, note, voided";

fn base_row(row: &Row<'_>) -> rusqlite::Result<SocialBase> {
    Ok(SocialBase {
        id: SocialBaseId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        kind: required_kind(row, "kind")?,
        base_cents: row.get("base_cents")?,
        start_month: required_year_month(row, "start_month")?,
        end_month: read_year_month(row.get("end_month")?),
        note: row.get("note")?,
        voided: flag(row.get("voided")?),
    })
}

/// 缴费基数。`employee` 为 `None` 时取所有人的；默认不含作废的。按员工、险种、起始月份排列。
pub fn social_bases(
    conn: &Connection,
    employee: Option<EmployeeId>,
    include_voided: bool,
) -> Result<Vec<SocialBase>, StorageError> {
    let mut filters = Filters::default();
    if let Some(employee) = employee {
        filters.equal("employee_id", employee.0);
    }
    if !include_voided {
        filters.fixed("voided = 0");
    }
    query(
        conn,
        &format!(
            "SELECT {BASE_COLUMNS} FROM social_base{} ORDER BY employee_id, kind, start_month, id",
            filters.where_clause()
        ),
        rusqlite::params_from_iter(filters.values),
        base_row,
    )
}

/// 按编号取一段缴费基数（作废的也取得到）。
pub fn social_base(
    conn: &Connection,
    id: SocialBaseId,
) -> Result<Option<SocialBase>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {BASE_COLUMNS} FROM social_base WHERE id = ?1"),
        [id.0],
        base_row,
    )
}

/// 这个人某个险种在某个缴费月份现行的一段基数；判定办法同 [`social_enrollment_in`]。
pub fn social_base_in(
    conn: &Connection,
    employee: EmployeeId,
    kind: SocialKind,
    month: YearMonth,
) -> Result<Option<SocialBase>, StorageError> {
    query_one(
        conn,
        &format!(
            "SELECT {BASE_COLUMNS} FROM social_base
             WHERE employee_id = ?1 AND kind = ?2 AND voided = 0
               AND start_month <= ?3 AND (end_month IS NULL OR end_month >= ?3)
             ORDER BY start_month DESC, id DESC LIMIT 1"
        ),
        params![employee.0, kind.as_str(), year_month_text(month)],
        base_row,
    )
}

/// 新增一段缴费基数，编号回填到 `row.id`。基数是负数时被库里的 CHECK 拦住。
pub fn insert_social_base(
    conn: &Connection,
    row: &mut SocialBase,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO social_base (employee_id, kind, base_cents, start_month, end_month, note, voided,
                                  created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?9)",
        params![
            row.employee_id.0,
            row.kind.as_str(),
            row.base_cents,
            year_month_text(row.start_month),
            row.end_month.map(year_month_text),
            row.note,
            row.voided,
            at,
            by
        ],
    )?;
    row.id = SocialBaseId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一段缴费基数。员工、险种不改，其余都写。
pub fn update_social_base(
    conn: &Connection,
    row: &SocialBase,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE social_base SET base_cents = ?2, start_month = ?3, end_month = ?4, note = ?5,
                voided = ?6, updated_at = ?7, updated_by = ?8
         WHERE id = ?1",
        params![
            row.id.0,
            row.base_cents,
            year_month_text(row.start_month),
            row.end_month.map(year_month_text),
            row.note,
            row.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "缴费基数")
}

/// 作废一段缴费基数（登记错了的段；打标记不删除）。
pub fn void_social_base(
    conn: &Connection,
    id: SocialBaseId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE social_base SET voided = 1, updated_at = ?2, updated_by = ?3
         WHERE id = ?1 AND voided = 0",
        params![id.0, at, by],
    )?;
    ensure_affected(updated, "缴费基数")
}

// ---------- social_arrears：欠款台账 ----------

const ARREARS_COLUMNS: &str =
    "id, employee_id, period_id, amount_cents, source, reason, voided, void_reason";

fn arrears_row(row: &Row<'_>) -> rusqlite::Result<SocialArrears> {
    Ok(SocialArrears {
        id: SocialArrearsId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        period_id: PayPeriodId(row.get("period_id")?),
        amount_cents: row.get("amount_cents")?,
        source: source_of(row, "source")?,
        reason: row.get("reason")?,
        voided: flag(row.get("voided")?),
        void_reason: row.get("void_reason")?,
    })
}

/// 欠款记录。按月份、按人筛（`None` 不限）；默认不含作废的。按登记先后。
pub fn social_arrears_list(
    conn: &Connection,
    period: Option<PayPeriodId>,
    employee: Option<EmployeeId>,
    include_voided: bool,
) -> Result<Vec<SocialArrears>, StorageError> {
    let mut filters = Filters::default();
    if let Some(period) = period {
        filters.equal("period_id", period.0);
    }
    if let Some(employee) = employee {
        filters.equal("employee_id", employee.0);
    }
    if !include_voided {
        filters.fixed("voided = 0");
    }
    query(
        conn,
        &format!(
            "SELECT {ARREARS_COLUMNS} FROM social_arrears{} ORDER BY id",
            filters.where_clause()
        ),
        rusqlite::params_from_iter(filters.values),
        arrears_row,
    )
}

/// 按编号取一笔欠款记录（作废的也取得到）。
pub fn social_arrears(
    conn: &Connection,
    id: SocialArrearsId,
) -> Result<Option<SocialArrears>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {ARREARS_COLUMNS} FROM social_arrears WHERE id = ?1"),
        [id.0],
        arrears_row,
    )
}

/// 新增一笔欠款记录，编号回填到 `row.id`。所属月份不是编辑中时被触发器拒绝（欠款是计算结果，
/// 封账后随工资表冻结）；金额为 0 时被 CHECK 拦住（正数是产生，负数是手工收回）。
pub fn insert_social_arrears(
    conn: &Connection,
    row: &mut SocialArrears,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO social_arrears (employee_id, period_id, amount_cents, source, reason, voided, void_reason,
                                     created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?9)",
        params![
            row.employee_id.0,
            row.period_id.0,
            row.amount_cents,
            row.source.as_str(),
            row.reason,
            row.voided,
            row.void_reason,
            at,
            by
        ],
    )?;
    row.id = SocialArrearsId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一笔欠款记录。员工、所属月份不改，其余都写；所属月份不是编辑中时被触发器拒绝。
pub fn update_social_arrears(
    conn: &Connection,
    row: &SocialArrears,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE social_arrears SET amount_cents = ?2, source = ?3, reason = ?4, voided = ?5, void_reason = ?6,
                updated_at = ?7, updated_by = ?8
         WHERE id = ?1",
        params![
            row.id.0,
            row.amount_cents,
            row.source.as_str(),
            row.reason,
            row.voided,
            row.void_reason,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "欠款记录")
}

/// 作废一笔欠款记录：作废要原因（原因写进 `void_reason`）。所属月份已封账或已作废时被触发器拒绝；
/// 已经作废的再作废是"没有这条"。
pub fn void_social_arrears(
    conn: &Connection,
    id: SocialArrearsId,
    reason: &str,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE social_arrears SET voided = 1, void_reason = ?2, updated_at = ?3, updated_by = ?4
         WHERE id = ?1 AND voided = 0",
        params![id.0, reason, at, by],
    )?;
    ensure_affected(updated, "欠款记录")
}

/// 这个人某个缴费月份的欠款记录（含作废的；重算"先清本月的 auto 行再重写"和余额的构成都用得到）。
/// 按登记先后。
pub fn social_arrears_of(
    conn: &Connection,
    period: PayPeriodId,
    employee: EmployeeId,
) -> Result<Vec<SocialArrears>, StorageError> {
    query(
        conn,
        &format!(
            "SELECT {ARREARS_COLUMNS} FROM social_arrears
             WHERE period_id = ?1 AND employee_id = ?2 ORDER BY id"
        ),
        params![period.0, employee.0],
        arrears_row,
    )
}
