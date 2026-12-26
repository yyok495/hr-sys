//! 二期工资的十张表：工资项目、带生效日期的规则参数、薪酬标准、工资月份、每个月份的名单、每人每项的金额、
//! 一次性发放与补差、扣除记录、个税期初累计数、封账快照（二期开发方案 3.1；建表脚本是迁移 004）。
//!
//! 做法同一期的各张表（[`crate::repo`]）：只做"存进去、读出来"，不做业务校验，仓储函数自己不开事务。
//! 日期存 `YYYY-MM-DD`，年月存 `YYYY-MM`，金额存整数"分"。可空的枚举列（公式槽、不计税的名目）空串或 NULL
//! 表示"没有"。创建和修改的时间、操作人由 `at`、`by` 传入：十张表对应的结构体不带这几列（见 `hr-domain`
//! 的 `pay_model.rs` 文件头），读出来也不读它们。
//!
//! 已封账或已作废的月份写不进名单、工资表、补差记录，靠的是迁移 004 里的触发器（红线 4 的第二道防线）。
//! 这里的函数不看月份状态；被拦下时的错误用 [`is_locked_period`] 认出来，由服务层换成给使用者看的提示。
//! 没有删除函数（红线 2）：名单用 `active`，其余用 `voided`。

use hr_domain::dates;
use hr_domain::dates::YearMonth;
use hr_domain::model::{DepartmentId, EmployeeId, ItemStatus};
use hr_domain::pay_model::{
    AdjustmentKind, EntryOrigin, JoinSource, NoTaxCategory, PayAdjustment, PayAdjustmentId,
    PayEntry, PayEntryId, PayFormula, PayItem, PayItemId, PayItemKind, PayMember, PayMemberId,
    PayMethod, PayMonth, PayPeriod, PayPeriodId, PayRule, PayRuleId, PaySnapshot, PaySource,
    PeriodStatus, Rounding, SalaryStandard, SalaryStandardId, SnapshotId, StandardSource,
    TaxAttribute, TaxDeduction, TaxDeductionId, TaxMethod, TaxOpening, TaxOpeningId, TaxPeriod,
};
use rusqlite::{Connection, Row, params};

use crate::error::StorageError;
use crate::repo::{
    Value, day, day_text, ensure_affected, flag, placeholders, query, query_one, required_day,
    unsigned,
};

// ---------- 读列的小函数 ----------

/// 年月存成 `YYYY-MM`（年份补足四位、月份两位）。不用 `YearMonth::display`：它不给年份补零，
/// 契约要求的写法和 [`PayMonth::display`] 一样，读回来才认得出。
/// `pub(crate)`：社保三张表（迁移 005）的起止月份也是这一种写法，两个模块共用一份。
pub(crate) fn year_month_text(value: YearMonth) -> String {
    format!("{:04}-{:02}", value.year, value.month)
}

/// 库里的 `YYYY-MM` 文本读成年月；只认这一种写法（同 [`PayMonth::parse`]），空值或认不出的文字当作没有。
pub(crate) fn read_year_month(text: Option<String>) -> Option<YearMonth> {
    text.and_then(|text| PayMonth::parse(&text))
        .map(|month| month.0)
}

/// 必填的年月列；认不出时报错，不悄悄当成没有。
pub(crate) fn required_year_month(row: &Row<'_>, column: &str) -> rusqlite::Result<YearMonth> {
    read_year_month(row.get(column)?).ok_or_else(|| unreadable(column))
}

/// 读不出必填列时的错误（同 `required_day` 的写法）。
pub(crate) fn unreadable(column: &str) -> rusqlite::Error {
    rusqlite::Error::InvalidColumnType(usize::MAX, column.to_string(), rusqlite::types::Type::Text)
}

/// 库里的 `YYYY-MM` 文本读成工资月份；空值或认不出的文字当作没有。
fn read_pay_month(text: Option<String>) -> Option<PayMonth> {
    text.and_then(|text| PayMonth::parse(&text))
}

/// 必填的工资月份列；认不出时报错，不悄悄当成没有。
fn required_pay_month(row: &Row<'_>, column: &str) -> rusqlite::Result<PayMonth> {
    read_pay_month(row.get(column)?).ok_or_else(|| unreadable(column))
}

/// 库里的 `YYYY-MM` 文本读成税款所属期；空值或认不出的文字当作没有。
fn read_tax_period(text: Option<String>) -> Option<TaxPeriod> {
    text.and_then(|text| TaxPeriod::parse(&text))
}

/// 必填的税款所属期列；认不出时报错，不悄悄当成没有。
fn required_tax_period(row: &Row<'_>, column: &str) -> rusqlite::Result<TaxPeriod> {
    read_tax_period(row.get(column)?).ok_or_else(|| unreadable(column))
}

/// 可空的枚举列：空串或 NULL 表示"没有"；写了却认不出的文字也当作没有——公式槽、名目没有"兜底成别的"的道理。
fn optional_enum<T>(text: Option<String>, parse: fn(&str) -> Option<T>) -> Option<T> {
    text.filter(|text| !text.is_empty())
        .and_then(|text| parse(&text))
}

/// 可空的枚举列怎么写：没有是空串（契约规定"库里用空串表示没有"）。
fn enum_text<T: Copy>(value: Option<T>, as_str: fn(T) -> &'static str) -> String {
    value.map_or_else(String::new, |value| as_str(value).to_string())
}

/// 可选筛选条件的拼装：加一个条件，占位符的编号跟着参数走。列名只能来自代码里的常量，值一律走参数绑定。
/// `pub(crate)`：社保三张表（迁移 005）的查询用同一套拼装。
#[derive(Default)]
pub(crate) struct Filters {
    clauses: Vec<String>,
    pub(crate) values: Vec<Value>,
}

impl Filters {
    /// 加一个"列 = 值"的条件。
    pub(crate) fn equal(&mut self, column: &'static str, value: impl Into<Value>) {
        self.values.push(value.into());
        self.clauses
            .push(format!("{column} = ?{}", self.values.len()));
    }

    /// 加一个不带参数的固定条件（例如 `voided = 0`）。
    pub(crate) fn fixed(&mut self, condition: &'static str) {
        self.clauses.push(condition.to_string());
    }

    /// 拼成 ` WHERE …`；一个条件都没有时是空串。
    pub(crate) fn where_clause(&self) -> String {
        if self.clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", self.clauses.join(" AND "))
        }
    }
}

// ---------- pay_item：工资项目及其属性 ----------

const ITEM_COLUMNS: &str = "id, code, name, kind, source, formula, in_gross, in_social_total, tax_attribute,
                            in_union_base, rounding, export_column, export_header, sort_order, status, builtin, note";

fn item_row(row: &Row<'_>) -> rusqlite::Result<PayItem> {
    Ok(PayItem {
        id: PayItemId(row.get("id")?),
        code: row.get("code")?,
        name: row.get("name")?,
        kind: PayItemKind::parse(&row.get::<_, String>("kind")?),
        source: PaySource::parse(&row.get::<_, String>("source")?),
        formula: optional_enum(row.get("formula")?, PayFormula::from_text),
        in_gross: flag(row.get("in_gross")?),
        in_social_total: flag(row.get("in_social_total")?),
        tax_attribute: TaxAttribute::parse(&row.get::<_, String>("tax_attribute")?),
        in_union_base: flag(row.get("in_union_base")?),
        rounding: Rounding::parse(&row.get::<_, String>("rounding")?),
        export_column: row.get("export_column")?,
        export_header: row.get("export_header")?,
        sort_order: unsigned(row, "sort_order")?,
        status: ItemStatus::parse(&row.get::<_, String>("status")?),
        builtin: flag(row.get("builtin")?),
        note: row.get("note")?,
    })
}

/// 全部工资项目（含停用的），按显示顺序。
pub fn pay_items(conn: &Connection) -> Result<Vec<PayItem>, StorageError> {
    query(
        conn,
        &format!("SELECT {ITEM_COLUMNS} FROM pay_item ORDER BY sort_order, id"),
        [],
        item_row,
    )
}

/// 按编号取一个工资项目（停用的也取得到）。
pub fn pay_item(conn: &Connection, id: PayItemId) -> Result<Option<PayItem>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {ITEM_COLUMNS} FROM pay_item WHERE id = ?1"),
        [id.0],
        item_row,
    )
}

/// 新增一个工资项目，编号回填到 `item.id`。编码重复、同一个公式已有启用的项目时是唯一约束错误，
/// 服务层转成看得懂的话。
pub fn insert_pay_item(
    conn: &Connection,
    item: &mut PayItem,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO pay_item (code, name, kind, source, formula, in_gross, in_social_total, tax_attribute,
                                in_union_base, rounding, export_column, export_header, sort_order, status, builtin,
                                note, created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?17, ?18, ?18)",
        params![
            item.code,
            item.name,
            item.kind.as_str(),
            item.source.as_str(),
            item.formula.map(PayFormula::as_str),
            item.in_gross,
            item.in_social_total,
            item.tax_attribute.as_str(),
            item.in_union_base,
            item.rounding.as_str(),
            item.export_column,
            item.export_header,
            item.sort_order,
            item.status.as_str(),
            item.builtin,
            item.note,
            at,
            by
        ],
    )?;
    item.id = PayItemId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一个工资项目。编码、种类、来源、公式能不能改由服务层管，这里都写。
pub fn update_pay_item(
    conn: &Connection,
    item: &PayItem,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE pay_item SET code = ?2, name = ?3, kind = ?4, source = ?5, formula = ?6, in_gross = ?7,
                in_social_total = ?8, tax_attribute = ?9, in_union_base = ?10, rounding = ?11,
                export_column = ?12, export_header = ?13, sort_order = ?14, status = ?15, builtin = ?16,
                note = ?17, updated_at = ?18, updated_by = ?19
         WHERE id = ?1",
        params![
            item.id.0,
            item.code,
            item.name,
            item.kind.as_str(),
            item.source.as_str(),
            item.formula.map(PayFormula::as_str),
            item.in_gross,
            item.in_social_total,
            item.tax_attribute.as_str(),
            item.in_union_base,
            item.rounding.as_str(),
            item.export_column,
            item.export_header,
            item.sort_order,
            item.status.as_str(),
            item.builtin,
            item.note,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "工资项目")
}

// ---------- pay_rule：带生效日期的规则参数 ----------

const RULE_COLUMNS: &str = "id, rule_key, effective_from, value_text, note, voided";

fn rule_row(row: &Row<'_>) -> rusqlite::Result<PayRule> {
    Ok(PayRule {
        id: PayRuleId(row.get("id")?),
        rule_key: row.get("rule_key")?,
        effective_from: required_year_month(row, "effective_from")?,
        value_text: row.get("value_text")?,
        note: row.get("note")?,
        voided: flag(row.get("voided")?),
    })
}

/// 全部版本的规则参数（含作废的），按键、生效月份排列。
pub fn pay_rules(conn: &Connection) -> Result<Vec<PayRule>, StorageError> {
    query(
        conn,
        &format!("SELECT {RULE_COLUMNS} FROM pay_rule ORDER BY rule_key, effective_from, id"),
        [],
        rule_row,
    )
}

/// 按编号取一版规则参数（作废的也取得到）。
pub fn pay_rule(conn: &Connection, id: PayRuleId) -> Result<Option<PayRule>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {RULE_COLUMNS} FROM pay_rule WHERE id = ?1"),
        [id.0],
        rule_row,
    )
}

/// 新增一版规则参数，编号回填到 `rule.id`。同一个键同一个生效月份只能有一版没作废的。
pub fn insert_pay_rule(
    conn: &Connection,
    rule: &mut PayRule,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO pay_rule (rule_key, effective_from, value_text, note, voided,
                                created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?7)",
        params![
            rule.rule_key,
            year_month_text(rule.effective_from),
            rule.value_text,
            rule.note,
            rule.voided,
            at,
            by
        ],
    )?;
    rule.id = PayRuleId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一版规则参数。键不改（改了就是另一个参数的另一版），其余都写。
pub fn update_pay_rule(
    conn: &Connection,
    rule: &PayRule,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE pay_rule SET effective_from = ?2, value_text = ?3, note = ?4, voided = ?5,
                updated_at = ?6, updated_by = ?7
         WHERE id = ?1",
        params![
            rule.id.0,
            year_month_text(rule.effective_from),
            rule.value_text,
            rule.note,
            rule.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "规则参数")
}

/// 作废一版规则参数（登记错了的版本）。
pub fn void_pay_rule(
    conn: &Connection,
    id: PayRuleId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE pay_rule SET voided = 1, updated_at = ?2, updated_by = ?3
         WHERE id = ?1 AND voided = 0",
        params![id.0, at, by],
    )?;
    ensure_affected(updated, "规则参数")
}

// ---------- salary_standard：薪酬标准 ----------

const STANDARD_COLUMNS: &str =
    "id, employee_id, method, effective_from, effective_to, amount_cents, source, note, voided";

fn standard_row(row: &Row<'_>) -> rusqlite::Result<SalaryStandard> {
    Ok(SalaryStandard {
        id: SalaryStandardId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        method: PayMethod::parse(&row.get::<_, String>("method")?),
        effective_from: required_year_month(row, "effective_from")?,
        effective_to: read_year_month(row.get("effective_to")?),
        amount_cents: row.get("amount_cents")?,
        source: StandardSource::parse(&row.get::<_, String>("source")?),
        note: row.get("note")?,
        voided: flag(row.get("voided")?),
    })
}

/// 薪酬标准。`employee` 为 `None` 时取所有人的；默认不含作废的。按员工、生效月份排列。
pub fn salary_standards(
    conn: &Connection,
    employee: Option<EmployeeId>,
    include_voided: bool,
) -> Result<Vec<SalaryStandard>, StorageError> {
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
            "SELECT {STANDARD_COLUMNS} FROM salary_standard{} ORDER BY employee_id, effective_from, id",
            filters.where_clause()
        ),
        rusqlite::params_from_iter(filters.values),
        standard_row,
    )
}

/// 按编号取一段薪酬标准（作废的也取得到）。
pub fn salary_standard(
    conn: &Connection,
    id: SalaryStandardId,
) -> Result<Option<SalaryStandard>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {STANDARD_COLUMNS} FROM salary_standard WHERE id = ?1"),
        [id.0],
        standard_row,
    )
}

/// 新增一段薪酬标准，编号回填到 `standard.id`。同一个人同一个月只能有一段没作废的。
pub fn insert_salary_standard(
    conn: &Connection,
    standard: &mut SalaryStandard,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO salary_standard (employee_id, method, effective_from, effective_to, amount_cents, source,
                                       note, voided, created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10, ?10)",
        params![
            standard.employee_id.0,
            standard.method.as_str(),
            year_month_text(standard.effective_from),
            standard.effective_to.map(year_month_text),
            standard.amount_cents,
            standard.source.as_str(),
            standard.note,
            standard.voided,
            at,
            by
        ],
    )?;
    standard.id = SalaryStandardId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一段薪酬标准。所属员工不改，其余都写。
pub fn update_salary_standard(
    conn: &Connection,
    standard: &SalaryStandard,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE salary_standard SET method = ?2, effective_from = ?3, effective_to = ?4, amount_cents = ?5,
                source = ?6, note = ?7, voided = ?8, updated_at = ?9, updated_by = ?10
         WHERE id = ?1",
        params![
            standard.id.0,
            standard.method.as_str(),
            year_month_text(standard.effective_from),
            standard.effective_to.map(year_month_text),
            standard.amount_cents,
            standard.source.as_str(),
            standard.note,
            standard.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "薪酬标准")
}

/// 作废一段薪酬标准。
pub fn void_salary_standard(
    conn: &Connection,
    id: SalaryStandardId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE salary_standard SET voided = 1, updated_at = ?2, updated_by = ?3
         WHERE id = ?1 AND voided = 0",
        params![id.0, at, by],
    )?;
    ensure_affected(updated, "薪酬标准")
}

// ---------- pay_period：工资月份 ----------

const PERIOD_COLUMNS: &str = "id, month, planned_pay_date, actual_pay_date, tax_period, status, void_reason,
                               voided_at, voided_by, calculated_at, calculated_by, rule_versions_json,
                               closed_at, closed_by, close_note";

fn period_row(row: &Row<'_>) -> rusqlite::Result<PayPeriod> {
    Ok(PayPeriod {
        id: PayPeriodId(row.get("id")?),
        month: required_pay_month(row, "month")?,
        planned_pay_date: required_day(row, "planned_pay_date")?,
        actual_pay_date: day(row.get("actual_pay_date")?),
        tax_period: required_tax_period(row, "tax_period")?,
        status: PeriodStatus::parse(&row.get::<_, String>("status")?),
        void_reason: row.get("void_reason")?,
        voided_at: row.get("voided_at")?,
        voided_by: row.get("voided_by")?,
        calculated_at: row.get("calculated_at")?,
        calculated_by: row.get("calculated_by")?,
        rule_versions_json: row.get("rule_versions_json")?,
        closed_at: row.get("closed_at")?,
        closed_by: row.get("closed_by")?,
        close_note: row.get("close_note")?,
    })
}

/// 全部工资月份（含已作废的），新的在前。
pub fn pay_periods(conn: &Connection) -> Result<Vec<PayPeriod>, StorageError> {
    query(
        conn,
        &format!("SELECT {PERIOD_COLUMNS} FROM pay_period ORDER BY month DESC, id DESC"),
        [],
        period_row,
    )
}

/// 按编号取一个工资月份。
pub fn pay_period(conn: &Connection, id: PayPeriodId) -> Result<Option<PayPeriod>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {PERIOD_COLUMNS} FROM pay_period WHERE id = ?1"),
        [id.0],
        period_row,
    )
}

/// 按工资月份取。
pub fn pay_period_by_month(
    conn: &Connection,
    month: PayMonth,
) -> Result<Option<PayPeriod>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {PERIOD_COLUMNS} FROM pay_period WHERE month = ?1"),
        [month.display()],
        period_row,
    )
}

/// 工资月份最大的那一个（含已作废的）；"新建月份只能建在最后一个之后"用它判断。
pub fn last_pay_period(conn: &Connection) -> Result<Option<PayPeriod>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {PERIOD_COLUMNS} FROM pay_period ORDER BY month DESC, id DESC LIMIT 1"),
        [],
        period_row,
    )
}

/// 落在同一个税款所属期的全部月份（任何状态），工资月份从小到大。装配个税累计、税额核对都用它。
pub fn pay_periods_in_tax_period(
    conn: &Connection,
    tax_period: TaxPeriod,
) -> Result<Vec<PayPeriod>, StorageError> {
    query(
        conn,
        &format!(
            "SELECT {PERIOD_COLUMNS} FROM pay_period WHERE tax_period = ?1 ORDER BY month, id"
        ),
        [tax_period.display()],
        period_row,
    )
}

/// 新建一个工资月份，编号回填到 `period.id`。同一个月只能建一次（含已作废的）。
pub fn insert_pay_period(
    conn: &Connection,
    period: &mut PayPeriod,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO pay_period (month, planned_pay_date, actual_pay_date, tax_period, status, void_reason,
                                  voided_at, voided_by, calculated_at, calculated_by, rule_versions_json,
                                  closed_at, closed_by, close_note,
                                  created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15, ?16, ?16)",
        params![
            period.month.display(),
            dates::format_day(period.planned_pay_date),
            day_text(period.actual_pay_date),
            period.tax_period.display(),
            period.status.as_str(),
            period.void_reason,
            period.voided_at,
            period.voided_by,
            period.calculated_at,
            period.calculated_by,
            period.rule_versions_json,
            period.closed_at,
            period.closed_by,
            period.close_note,
            at,
            by
        ],
    )?;
    period.id = PayPeriodId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一个工资月份：发放日期、税款所属期、状态、计算时间、参数版本、封账信息一揽子写。工资月份本身不改。
///
/// 把已封账的月份改成别的状态会被迁移 004 的触发器拒绝（[`is_locked_period`] 认不出来——那是另一句话，
/// 服务层不会走到这一步：没有"解除封账"的用例）。
pub fn update_pay_period(
    conn: &Connection,
    period: &PayPeriod,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE pay_period SET planned_pay_date = ?2, actual_pay_date = ?3, tax_period = ?4, status = ?5,
                void_reason = ?6, voided_at = ?7, voided_by = ?8, calculated_at = ?9, calculated_by = ?10,
                rule_versions_json = ?11, closed_at = ?12, closed_by = ?13, close_note = ?14,
                updated_at = ?15, updated_by = ?16
         WHERE id = ?1",
        params![
            period.id.0,
            dates::format_day(period.planned_pay_date),
            day_text(period.actual_pay_date),
            period.tax_period.display(),
            period.status.as_str(),
            period.void_reason,
            period.voided_at,
            period.voided_by,
            period.calculated_at,
            period.calculated_by,
            period.rule_versions_json,
            period.closed_at,
            period.closed_by,
            period.close_note,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "工资月份")
}

// ---------- pay_member：每个月份的名单 ----------

const MEMBER_COLUMNS: &str =
    "id, period_id, employee_id, pay_method, included, off_reason, off_note, joined_by,
                               active, department_id, agent_tax_cents, agent_tax_at, agent_tax_by,
                               agent_tax_source, negative_note";

fn member_row(row: &Row<'_>) -> rusqlite::Result<PayMember> {
    Ok(PayMember {
        id: PayMemberId(row.get("id")?),
        period_id: PayPeriodId(row.get("period_id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        pay_method: PayMethod::parse(&row.get::<_, String>("pay_method")?),
        included: flag(row.get("included")?),
        off_reason: row.get("off_reason")?,
        off_note: row.get("off_note")?,
        joined_by: JoinSource::parse(&row.get::<_, String>("joined_by")?),
        active: flag(row.get("active")?),
        department_id: row
            .get::<_, Option<i64>>("department_id")?
            .map(DepartmentId),
        agent_tax_cents: row.get("agent_tax_cents")?,
        agent_tax_at: row.get("agent_tax_at")?,
        agent_tax_by: row.get("agent_tax_by")?,
        agent_tax_source: row.get("agent_tax_source")?,
        negative_note: row.get("negative_note")?,
    })
}

/// 这个月的全部名单（含已移出的 `active = 0` 的），按编号。
pub fn pay_members(
    conn: &Connection,
    period_id: PayPeriodId,
) -> Result<Vec<PayMember>, StorageError> {
    query(
        conn,
        &format!("SELECT {MEMBER_COLUMNS} FROM pay_member WHERE period_id = ?1 ORDER BY id"),
        [period_id.0],
        member_row,
    )
}

/// 按编号取一名名单成员。
pub fn pay_member(conn: &Connection, id: PayMemberId) -> Result<Option<PayMember>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {MEMBER_COLUMNS} FROM pay_member WHERE id = ?1"),
        [id.0],
        member_row,
    )
}

/// 取某个月里某个人的那一行名单。
pub fn pay_member_of(
    conn: &Connection,
    period_id: PayPeriodId,
    employee: EmployeeId,
) -> Result<Option<PayMember>, StorageError> {
    query_one(
        conn,
        &format!(
            "SELECT {MEMBER_COLUMNS} FROM pay_member WHERE period_id = ?1 AND employee_id = ?2"
        ),
        [period_id.0, employee.0],
        member_row,
    )
}

/// 新增一名单成员，编号回填到 `member.id`。所属月份不是编辑中时被触发器拒绝。
pub fn insert_pay_member(
    conn: &Connection,
    member: &mut PayMember,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO pay_member (period_id, employee_id, pay_method, included, off_reason, off_note, joined_by,
                                  active, department_id, agent_tax_cents, agent_tax_at, agent_tax_by,
                                  agent_tax_source, negative_note, created_at, updated_at, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15, ?16)",
        params![
            member.period_id.0,
            member.employee_id.0,
            member.pay_method.as_str(),
            member.included,
            member.off_reason,
            member.off_note,
            member.joined_by.as_str(),
            member.active,
            member.department_id.map(|id| id.0),
            member.agent_tax_cents,
            member.agent_tax_at,
            member.agent_tax_by,
            member.agent_tax_source,
            member.negative_note,
            at,
            by
        ],
    )?;
    member.id = PayMemberId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一名单成员。所属月份、员工不改，其余都写。所属月份不是编辑中时被触发器拒绝。
pub fn update_pay_member(
    conn: &Connection,
    member: &PayMember,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE pay_member SET pay_method = ?2, included = ?3, off_reason = ?4, off_note = ?5, joined_by = ?6,
                active = ?7, department_id = ?8, agent_tax_cents = ?9, agent_tax_at = ?10, agent_tax_by = ?11,
                agent_tax_source = ?12, negative_note = ?13, updated_at = ?14, updated_by = ?15
         WHERE id = ?1",
        params![
            member.id.0,
            member.pay_method.as_str(),
            member.included,
            member.off_reason,
            member.off_note,
            member.joined_by.as_str(),
            member.active,
            member.department_id.map(|id| id.0),
            member.agent_tax_cents,
            member.agent_tax_at,
            member.agent_tax_by,
            member.agent_tax_source,
            member.negative_note,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "名单成员")
}

// ---------- pay_entry：每人每项的金额 ----------

const ENTRY_COLUMNS: &str =
    "id, member_id, item_id, amount_cents, system_cents, text_value, origin";

fn entry_row(row: &Row<'_>) -> rusqlite::Result<PayEntry> {
    Ok(PayEntry {
        id: PayEntryId(row.get("id")?),
        member_id: PayMemberId(row.get("member_id")?),
        item_id: PayItemId(row.get("item_id")?),
        amount_cents: row.get("amount_cents")?,
        system_cents: row.get("system_cents")?,
        text_value: row.get("text_value")?,
        origin: EntryOrigin::parse(&row.get::<_, String>("origin")?),
    })
}

/// 一次取出整个月份的全部格子（经 `pay_member` 找），按名单编号、项目编号。装配输入、算合计都只用这一次查询。
pub fn pay_entries(
    conn: &Connection,
    period_id: PayPeriodId,
) -> Result<Vec<PayEntry>, StorageError> {
    query(
        conn,
        &format!(
            "SELECT {ENTRY_COLUMNS} FROM pay_entry
             WHERE member_id IN (SELECT id FROM pay_member WHERE period_id = ?1)
             ORDER BY member_id, item_id"
        ),
        [period_id.0],
        entry_row,
    )
}

/// 某个人的全部格子，按项目编号。
pub fn pay_entries_of(
    conn: &Connection,
    member_id: PayMemberId,
) -> Result<Vec<PayEntry>, StorageError> {
    query(
        conn,
        &format!("SELECT {ENTRY_COLUMNS} FROM pay_entry WHERE member_id = ?1 ORDER BY item_id"),
        [member_id.0],
        entry_row,
    )
}

/// 新增一格，编号回填到 `entry.id`。同一个人同一个项目只能有一格。所属月份不是编辑中时被触发器拒绝。
pub fn insert_pay_entry(
    conn: &Connection,
    entry: &mut PayEntry,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO pay_entry (member_id, item_id, amount_cents, system_cents, text_value, origin,
                                 created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?8)",
        params![
            entry.member_id.0,
            entry.item_id.0,
            entry.amount_cents,
            entry.system_cents,
            entry.text_value,
            entry.origin.as_str(),
            at,
            by
        ],
    )?;
    entry.id = PayEntryId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一格。名单成员、项目不改，其余都写（清空一格是把金额写成空）。所属月份不是编辑中时被触发器拒绝。
pub fn update_pay_entry(
    conn: &Connection,
    entry: &PayEntry,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE pay_entry SET amount_cents = ?2, system_cents = ?3, text_value = ?4, origin = ?5,
                updated_at = ?6, updated_by = ?7
         WHERE id = ?1",
        params![
            entry.id.0,
            entry.amount_cents,
            entry.system_cents,
            entry.text_value,
            entry.origin.as_str(),
            at,
            by
        ],
    )?;
    ensure_affected(updated, "工资表格子")
}

/// 批量写入（重算用）：`member_id`、`item_id` 相同算同一格，有就改、没有就加。只改金额、系统数、文字、
/// 来源和修改时间、修改人；不改 `id`。
///
/// 一条 `INSERT … ON CONFLICT (member_id, item_id) DO UPDATE`。冲突时的更新同样经过更新触发器，
/// 所以已封账月份连重算也写不进去；中途被拒时调用方要靠自己的事务整体回滚。
pub fn upsert_pay_entries(
    conn: &Connection,
    entries: &[PayEntry],
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    if entries.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare(
        "INSERT INTO pay_entry (member_id, item_id, amount_cents, system_cents, text_value, origin,
                                 created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?8)
         ON CONFLICT (member_id, item_id) DO UPDATE SET
             amount_cents = excluded.amount_cents,
             system_cents = excluded.system_cents,
             text_value = excluded.text_value,
             origin = excluded.origin,
             updated_at = excluded.updated_at,
             updated_by = excluded.updated_by",
    )?;
    for entry in entries {
        stmt.execute(params![
            entry.member_id.0,
            entry.item_id.0,
            entry.amount_cents,
            entry.system_cents,
            entry.text_value,
            entry.origin.as_str(),
            at,
            by
        ])?;
    }
    Ok(())
}

// ---------- pay_adjustment：一次性发放、补发补扣、税款差额 ----------

const ADJUSTMENT_COLUMNS: &str =
    "id, period_id, employee_id, kind, amount_cents, tax_method, category, in_gross,
                                   in_union_base, reason, origin_period_id, auto, voided";

fn adjustment_row(row: &Row<'_>) -> rusqlite::Result<PayAdjustment> {
    Ok(PayAdjustment {
        id: PayAdjustmentId(row.get("id")?),
        period_id: PayPeriodId(row.get("period_id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        kind: AdjustmentKind::parse(&row.get::<_, String>("kind")?),
        amount_cents: row.get("amount_cents")?,
        tax_method: TaxMethod::parse(&row.get::<_, String>("tax_method")?),
        category: optional_enum(row.get("category")?, NoTaxCategory::from_text),
        in_gross: flag(row.get("in_gross")?),
        in_union_base: flag(row.get("in_union_base")?),
        reason: row.get("reason")?,
        origin_period_id: row
            .get::<_, Option<i64>>("origin_period_id")?
            .map(PayPeriodId),
        auto: flag(row.get("auto")?),
        voided: flag(row.get("voided")?),
    })
}

/// 一次性发放与补差记录。按月份、按人筛（`None` 不限）；默认不含作废的。按登记先后。
pub fn pay_adjustments(
    conn: &Connection,
    period: Option<PayPeriodId>,
    employee: Option<EmployeeId>,
    include_voided: bool,
) -> Result<Vec<PayAdjustment>, StorageError> {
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
            "SELECT {ADJUSTMENT_COLUMNS} FROM pay_adjustment{} ORDER BY id",
            filters.where_clause()
        ),
        rusqlite::params_from_iter(filters.values),
        adjustment_row,
    )
}

/// 按编号取一笔记录（作废的也取得到）。
pub fn pay_adjustment(
    conn: &Connection,
    id: PayAdjustmentId,
) -> Result<Option<PayAdjustment>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {ADJUSTMENT_COLUMNS} FROM pay_adjustment WHERE id = ?1"),
        [id.0],
        adjustment_row,
    )
}

/// 新增一笔记录，编号回填到 `adjustment.id`。所属月份不是编辑中时被触发器拒绝；
/// `origin_period_id` 指向的原月份是不是封账过不影响（补差本来就挂在后面的月份上）。
pub fn insert_pay_adjustment(
    conn: &Connection,
    adjustment: &mut PayAdjustment,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO pay_adjustment (period_id, employee_id, kind, amount_cents, tax_method, category, in_gross,
                                      in_union_base, reason, origin_period_id, auto, voided,
                                      created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13, ?14, ?14)",
        params![
            adjustment.period_id.0,
            adjustment.employee_id.0,
            adjustment.kind.as_str(),
            adjustment.amount_cents,
            adjustment.tax_method.as_str(),
            enum_text(adjustment.category, NoTaxCategory::as_str),
            adjustment.in_gross,
            adjustment.in_union_base,
            adjustment.reason,
            adjustment.origin_period_id.map(|id| id.0),
            adjustment.auto,
            adjustment.voided,
            at,
            by
        ],
    )?;
    adjustment.id = PayAdjustmentId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一笔记录。所属月份、员工不改，其余都写。所属月份不是编辑中时被触发器拒绝。
pub fn update_pay_adjustment(
    conn: &Connection,
    adjustment: &PayAdjustment,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE pay_adjustment SET kind = ?2, amount_cents = ?3, tax_method = ?4, category = ?5, in_gross = ?6,
                in_union_base = ?7, reason = ?8, origin_period_id = ?9, auto = ?10, voided = ?11,
                updated_at = ?12, updated_by = ?13
         WHERE id = ?1",
        params![
            adjustment.id.0,
            adjustment.kind.as_str(),
            adjustment.amount_cents,
            adjustment.tax_method.as_str(),
            enum_text(adjustment.category, NoTaxCategory::as_str),
            adjustment.in_gross,
            adjustment.in_union_base,
            adjustment.reason,
            adjustment.origin_period_id.map(|id| id.0),
            adjustment.auto,
            adjustment.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "补差记录")
}

/// 作废一笔记录。所属月份已封账或已作废时被触发器拒绝。
pub fn void_pay_adjustment(
    conn: &Connection,
    id: PayAdjustmentId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE pay_adjustment SET voided = 1, updated_at = ?2, updated_by = ?3
         WHERE id = ?1 AND voided = 0",
        params![id.0, at, by],
    )?;
    ensure_affected(updated, "补差记录")
}

/// 挂在这几个原月份上的、没作废的"税款差额"，而且它自己所在的月份没有作废——装配个税累计时用它更正
/// 原月份的已预扣税额（二期开发方案 3.1.7）。补发、退票重发这些不经过它。按登记先后。
pub fn tax_differences_for_origins(
    conn: &Connection,
    origin_period_ids: &[PayPeriodId],
) -> Result<Vec<PayAdjustment>, StorageError> {
    if origin_period_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut values: Vec<Value> = vec![
        Value::from(AdjustmentKind::TaxDifference.as_str().to_string()),
        Value::from(PeriodStatus::Voided.as_str().to_string()),
    ];
    values.extend(origin_period_ids.iter().map(|id| Value::from(id.0)));
    query(
        conn,
        &format!(
            "SELECT {ADJUSTMENT_COLUMNS} FROM pay_adjustment
             WHERE id IN (
                 SELECT a.id FROM pay_adjustment AS a
                 JOIN pay_period AS own ON own.id = a.period_id
                 WHERE a.kind = ?1 AND a.voided = 0 AND own.status <> ?2
                   AND a.origin_period_id IN ({}))
             ORDER BY id",
            placeholders(origin_period_ids.len())
        ),
        rusqlite::params_from_iter(values),
        adjustment_row,
    )
}

// ---------- tax_deduction：专项附加扣除、其他扣除 ----------

const DEDUCTION_COLUMNS: &str =
    "id, employee_id, kind, amount_cents, start_month, end_month, note, voided";

fn deduction_row(row: &Row<'_>) -> rusqlite::Result<TaxDeduction> {
    Ok(TaxDeduction {
        id: TaxDeductionId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        kind: row.get("kind")?,
        amount_cents: row.get("amount_cents")?,
        start_month: required_tax_period(row, "start_month")?,
        end_month: read_tax_period(row.get("end_month")?),
        note: row.get("note")?,
        voided: flag(row.get("voided")?),
    })
}

/// 扣除记录。`employee` 为 `None` 时取所有人的；默认不含作废的。按员工、起始月份排列。
pub fn tax_deductions(
    conn: &Connection,
    employee: Option<EmployeeId>,
    include_voided: bool,
) -> Result<Vec<TaxDeduction>, StorageError> {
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
            "SELECT {DEDUCTION_COLUMNS} FROM tax_deduction{} ORDER BY employee_id, start_month, id",
            filters.where_clause()
        ),
        rusqlite::params_from_iter(filters.values),
        deduction_row,
    )
}

/// 按编号取一条扣除记录（作废的也取得到）。
pub fn tax_deduction(
    conn: &Connection,
    id: TaxDeductionId,
) -> Result<Option<TaxDeduction>, StorageError> {
    query_one(
        conn,
        &format!("SELECT {DEDUCTION_COLUMNS} FROM tax_deduction WHERE id = ?1"),
        [id.0],
        deduction_row,
    )
}

/// 新增一条扣除记录，编号回填到 `record.id`。同一个人同一种扣除同一个月只能有一条没作废的。
pub fn insert_tax_deduction(
    conn: &Connection,
    record: &mut TaxDeduction,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO tax_deduction (employee_id, kind, amount_cents, start_month, end_month, note, voided,
                                     created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?9)",
        params![
            record.employee_id.0,
            record.kind,
            record.amount_cents,
            record.start_month.display(),
            record.end_month.map(TaxPeriod::display),
            record.note,
            record.voided,
            at,
            by
        ],
    )?;
    record.id = TaxDeductionId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一条扣除记录。所属员工不改，其余都写。
pub fn update_tax_deduction(
    conn: &Connection,
    record: &TaxDeduction,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE tax_deduction SET kind = ?2, amount_cents = ?3, start_month = ?4, end_month = ?5, note = ?6,
                voided = ?7, updated_at = ?8, updated_by = ?9
         WHERE id = ?1",
        params![
            record.id.0,
            record.kind,
            record.amount_cents,
            record.start_month.display(),
            record.end_month.map(TaxPeriod::display),
            record.note,
            record.voided,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "扣除记录")
}

/// 作废一条扣除记录。
pub fn void_tax_deduction(
    conn: &Connection,
    id: TaxDeductionId,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE tax_deduction SET voided = 1, updated_at = ?2, updated_by = ?3
         WHERE id = ?1 AND voided = 0",
        params![id.0, at, by],
    )?;
    ensure_affected(updated, "扣除记录")
}

// ---------- tax_opening：个税期初累计数 ----------

const OPENING_COLUMNS: &str = "id, employee_id, tax_year, as_of_month, cumulative_income_cents,
                                cumulative_special_deduction_cents, cumulative_extra_deduction_cents,
                                cumulative_tax_cents, months_employed, source, note";

fn opening_row(row: &Row<'_>) -> rusqlite::Result<TaxOpening> {
    Ok(TaxOpening {
        id: TaxOpeningId(row.get("id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        tax_year: row.get("tax_year")?,
        as_of_month: required_tax_period(row, "as_of_month")?,
        cumulative_income_cents: row.get("cumulative_income_cents")?,
        cumulative_special_deduction_cents: row.get("cumulative_special_deduction_cents")?,
        cumulative_extra_deduction_cents: row.get("cumulative_extra_deduction_cents")?,
        cumulative_tax_cents: row.get("cumulative_tax_cents")?,
        months_employed: unsigned(row, "months_employed")?,
        source: row.get("source")?,
        note: row.get("note")?,
    })
}

/// 某个纳税年度的全部期初累计数，按员工编号。
pub fn tax_openings(conn: &Connection, tax_year: i16) -> Result<Vec<TaxOpening>, StorageError> {
    query(
        conn,
        &format!(
            "SELECT {OPENING_COLUMNS} FROM tax_opening WHERE tax_year = ?1 ORDER BY employee_id"
        ),
        [tax_year],
        opening_row,
    )
}

/// 取某个人某个纳税年度的期初累计数。
pub fn tax_opening(
    conn: &Connection,
    employee: EmployeeId,
    tax_year: i16,
) -> Result<Option<TaxOpening>, StorageError> {
    query_one(
        conn,
        &format!(
            "SELECT {OPENING_COLUMNS} FROM tax_opening WHERE employee_id = ?1 AND tax_year = ?2"
        ),
        params![employee.0, tax_year],
        opening_row,
    )
}

/// 新增一条期初累计数，编号回填到 `record.id`。同一个人一个纳税年度只能有一条。
pub fn insert_tax_opening(
    conn: &Connection,
    record: &mut TaxOpening,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO tax_opening (employee_id, tax_year, as_of_month, cumulative_income_cents,
                                   cumulative_special_deduction_cents, cumulative_extra_deduction_cents,
                                   cumulative_tax_cents, months_employed, source, note,
                                   created_at, updated_at, created_by, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12, ?12)",
        params![
            record.employee_id.0,
            record.tax_year,
            record.as_of_month.display(),
            record.cumulative_income_cents,
            record.cumulative_special_deduction_cents,
            record.cumulative_extra_deduction_cents,
            record.cumulative_tax_cents,
            record.months_employed,
            record.source,
            record.note,
            at,
            by
        ],
    )?;
    record.id = TaxOpeningId(conn.last_insert_rowid());
    Ok(())
}

/// 修改一条期初累计数（录错了直接改这一条——它不是流水，没有作废）。所属员工、纳税年度不改。
pub fn update_tax_opening(
    conn: &Connection,
    record: &TaxOpening,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE tax_opening SET as_of_month = ?3, cumulative_income_cents = ?4,
                cumulative_special_deduction_cents = ?5, cumulative_extra_deduction_cents = ?6,
                cumulative_tax_cents = ?7, months_employed = ?8, source = ?9, note = ?10,
                updated_at = ?11, updated_by = ?12
         WHERE employee_id = ?1 AND tax_year = ?2",
        params![
            record.employee_id.0,
            record.tax_year,
            record.as_of_month.display(),
            record.cumulative_income_cents,
            record.cumulative_special_deduction_cents,
            record.cumulative_extra_deduction_cents,
            record.cumulative_tax_cents,
            record.months_employed,
            record.source,
            record.note,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "期初累计数")
}

// ---------- pay_snapshot：封账月份的快照 ----------

const SNAPSHOT_COLUMNS: &str =
    "id, period_id, employee_id, document_json, result_json, appendix_json, taken_at, taken_by";

fn snapshot_row(row: &Row<'_>) -> rusqlite::Result<PaySnapshot> {
    Ok(PaySnapshot {
        id: SnapshotId(row.get("id")?),
        period_id: PayPeriodId(row.get("period_id")?),
        employee_id: EmployeeId(row.get("employee_id")?),
        document_json: row.get("document_json")?,
        result_json: row.get("result_json")?,
        appendix_json: row.get("appendix_json")?,
        taken_at: row.get("taken_at")?,
        taken_by: row.get("taken_by")?,
    })
}

/// 某个月份的全部快照，按写入的先后（封账时按名单顺序写入）。
pub fn pay_snapshots(
    conn: &Connection,
    period_id: PayPeriodId,
) -> Result<Vec<PaySnapshot>, StorageError> {
    query(
        conn,
        &format!("SELECT {SNAPSHOT_COLUMNS} FROM pay_snapshot WHERE period_id = ?1 ORDER BY id"),
        [period_id.0],
        snapshot_row,
    )
}

/// 取某个月里某个人的那一行快照。
pub fn pay_snapshot(
    conn: &Connection,
    period_id: PayPeriodId,
    employee: EmployeeId,
) -> Result<Option<PaySnapshot>, StorageError> {
    query_one(
        conn,
        &format!(
            "SELECT {SNAPSHOT_COLUMNS} FROM pay_snapshot WHERE period_id = ?1 AND employee_id = ?2"
        ),
        [period_id.0, employee.0],
        snapshot_row,
    )
}

/// 写入一行快照，编号回填到 `snapshot.id`。时间和操作人取 `taken_at`、`taken_by`（这张表没有修改时间）。
/// 月份已封账后不能再追加（触发器）；封账的顺序是"写结果 → 写快照 → 改状态"，所以封账时写不被拦。
pub fn insert_pay_snapshot(
    conn: &Connection,
    snapshot: &mut PaySnapshot,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO pay_snapshot (period_id, employee_id, document_json, result_json, appendix_json,
                                    taken_at, taken_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            snapshot.period_id.0,
            snapshot.employee_id.0,
            snapshot.document_json,
            snapshot.result_json,
            snapshot.appendix_json,
            snapshot.taken_at,
            snapshot.taken_by
        ],
    )?;
    snapshot.id = SnapshotId(conn.last_insert_rowid());
    Ok(())
}

/// 往 `appendix_json` 里追加之后的回写——快照唯一允许的修改（`document_json`、`result_json` 不动）。
pub fn update_snapshot_appendix(
    conn: &Connection,
    id: SnapshotId,
    appendix_json: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE pay_snapshot SET appendix_json = ?2 WHERE id = ?1",
        params![id.0, appendix_json],
    )?;
    ensure_affected(updated, "快照")
}

// ---------- 封账拦截的识别 ----------

/// 触发器拒绝写入时说的那句话，和迁移 004 里的文字一字不差（存储层测试盯着）。
pub const PERIOD_LOCKED_MESSAGE: &str = "这个工资月份已封账或已作废，不能再修改";

/// 这个存储错误是不是封账触发器拒绝的（往已封账或已作废的月份写名单、工资表、补差记录）。
pub fn is_locked_period(err: &StorageError) -> bool {
    match err {
        StorageError::Sqlite(rusqlite::Error::SqliteFailure(_, Some(message))) => {
            message.contains(PERIOD_LOCKED_MESSAGE)
        }
        _ => false,
    }
}
