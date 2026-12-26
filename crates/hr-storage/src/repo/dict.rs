//! 数据字典：字典类型、取值、取值被引用的次数、把重复的取值合并成一个。

use std::collections::HashMap;

use hr_domain::model::codes::dict;
use hr_domain::model::{DictItem, DictType, DictionaryGroup};
use rusqlite::{Connection, Transaction, params};

use crate::error::StorageError;
use crate::repo::{ensure_affected, flag, from_json, query, to_json, unsigned};

const TYPE_COLUMNS: &str = "code, name, usage, group_kind";
const ITEM_COLUMNS: &str =
    "id, type_code, code, name, sort_order, description, enabled, attrs, builtin";

/// 一次合并的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeReport {
    /// 改写了多少条业务数据的引用。
    pub rewritten: usize,
}

/// 每种字典的取值被存在哪张表的哪一列：`(字典编码, 表, 列, 这张表有没有 voided 列, 附加条件)`。
///
/// 表名、列名、附加条件直接拼进 SQL 语句，所以只能来自这里的常量。算引用数、合并时改写引用都查这张表。
/// 附加条件接在已有的条件后面，空串表示没有。「不计发原因」存在工资月份的名单上：名单行所属的月份不是编辑中时
/// 封账触发器不许改（迁移 004；`open` 就是 `PeriodStatus::Open` 的存库文字），合并是 `UPDATE`，碰了已封账月份的行
/// 就会被拒绝、整个合并事务回滚。所以算引用、合并都只看编辑中月份的行；已封账月份的名单行留着原编码，
/// 被合并掉的取值只是停用、没有删除，名称照样翻译得出来。名单没有 `voided` 列：它的"还在名单里"是 `active`，
/// 移出名单的人留着原来的原因，所以不按 `active` 过滤。
const REFERENCES: &[(&str, &str, &str, bool, &str)] = &[
    (
        dict::EMPLOYMENT_STATUS,
        "employee",
        "employment_status",
        true,
        "",
    ),
    (dict::PERSON_CATEGORY, "employee", "category_code", true, ""),
    (dict::DEPARTURE_REASON, "departure", "reason", true, ""),
    (
        dict::CHANGE_TYPE,
        "employment_change",
        "change_type",
        false,
        "",
    ),
    (
        dict::CONTRACT_TYPE,
        "employment_contract",
        "contract_type",
        true,
        "",
    ),
    (dict::EDUCATION_MODE, "education", "kind", true, ""),
    (dict::JOB_TRACK, "job_grade", "track", false, ""),
    (dict::QUALIFICATION_KIND, "qualification", "kind", true, ""),
    (dict::GENDER, "employee", "gender", true, ""),
    (dict::ETHNICITY, "employee", "ethnicity", true, ""),
    (
        dict::POLITICAL_STATUS,
        "employee",
        "political_status",
        true,
        "",
    ),
    (dict::EDUCATION_LEVEL, "education", "level", true, ""),
    (dict::DEGREE, "education", "degree", true, ""),
    (dict::ID_TYPE, "employee", "id_type", true, ""),
    (
        dict::CONTACT_RELATIONSHIP,
        "employee",
        "emergency_contact_relationship",
        true,
        "",
    ),
    (dict::TITLE_LEVEL, "qualification", "level", true, ""),
    (
        dict::ASSESSMENT_GRADE,
        "annual_assessment",
        "grade_code",
        true,
        "",
    ),
    (dict::DEDUCTION_KIND, "tax_deduction", "kind", true, ""),
    (
        dict::PAY_OFF_REASON,
        "pay_member",
        "off_reason",
        false,
        // 只改写编辑中月份的名单行（见上面的说明）
        " AND period_id IN (SELECT id FROM pay_period WHERE status = 'open')",
    ),
];

fn type_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DictType> {
    Ok(DictType {
        code: row.get("code")?,
        name: row.get("name")?,
        usage: row.get("usage")?,
        group: DictionaryGroup::parse(&row.get::<_, String>("group_kind")?),
    })
}

fn item_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DictItem> {
    let attrs: String = row.get("attrs")?;
    Ok(DictItem {
        type_code: row.get("type_code")?,
        code: row.get("code")?,
        name: row.get("name")?,
        sort_order: unsigned(row, "sort_order")?,
        description: row.get("description")?,
        enabled: flag(row.get("enabled")?),
        attrs: from_json(&attrs, "字典取值的属性").map_err(rusqlite_error)?,
        builtin: flag(row.get("builtin")?),
        reference_count: 0,
    })
}

/// 把存储层的错误包成 rusqlite 的行读取错误，好让读行的闭包把错误传出来。
fn rusqlite_error(err: StorageError) -> rusqlite::Error {
    match err {
        StorageError::Sqlite(inner) => inner,
        other => rusqlite::Error::FromSqlConversionFailure(
            usize::MAX,
            rusqlite::types::Type::Text,
            Box::new(other),
        ),
    }
}

/// 全部字典类型，按录入的先后。
pub fn dict_types(conn: &Connection) -> Result<Vec<DictType>, StorageError> {
    query(
        conn,
        &format!("SELECT {TYPE_COLUMNS} FROM dict_type ORDER BY rowid"),
        [],
        type_row,
    )
}

/// 新增一种字典。已经有的编码不再改。
pub fn insert_dict_type(conn: &Connection, kind: &DictType, at: &str) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO dict_type (code, name, usage, group_kind, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![kind.code, kind.name, kind.usage, kind.group.as_str(), at],
    )?;
    Ok(())
}

/// 某种字典的全部取值（连同每个取值被引用的次数），按排序值。
pub fn dict_items(conn: &Connection, type_code: &str) -> Result<Vec<DictItem>, StorageError> {
    Ok(all_dict_items(conn)?
        .into_iter()
        .filter(|item| item.type_code == type_code)
        .collect())
}

/// 全部字典的全部取值，连同每个取值被引用的次数。
pub fn all_dict_items(conn: &Connection) -> Result<Vec<DictItem>, StorageError> {
    let mut items = query(
        conn,
        &format!("SELECT {ITEM_COLUMNS} FROM dict_item ORDER BY type_code, sort_order, id"),
        [],
        item_row,
    )?;
    let counts = reference_counts(conn)?;
    for item in &mut items {
        if let Some(count) = counts.get(&(item.type_code.as_str(), item.code.clone())) {
            item.reference_count = *count;
        }
    }
    Ok(items)
}

/// 每个取值被多少条没作废的业务数据引用：`(字典编码, 取值编码) → 次数`。
/// 挂了附加条件的字典（「不计发原因」）只数编辑中月份的行，和合并时会改写的行数一致。
pub fn reference_counts(
    conn: &Connection,
) -> Result<HashMap<(&'static str, String), u32>, StorageError> {
    let mut counts = HashMap::new();
    for (type_code, table, column, has_voided, extra) in REFERENCES {
        let mut sql = format!(
            "SELECT {column} AS code, COUNT(*) AS total FROM {table} WHERE {column} IS NOT NULL AND {column} <> ''"
        );
        if *has_voided {
            sql.push_str(" AND voided = 0");
        }
        sql.push_str(extra);
        sql.push_str(&format!(" GROUP BY {column}"));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>("code")?, row.get::<_, i64>("total")?))
        })?;
        for row in rows {
            let (code, total) = row?;
            let entry = counts.entry((*type_code, code)).or_insert(0u32);
            *entry = (*entry).saturating_add(u32::try_from(total).unwrap_or(u32::MAX));
        }
    }
    Ok(counts)
}

/// 新增一个取值，编号回填到 `item.id`。
pub fn insert_dict_item(
    conn: &Connection,
    item: &mut DictItem,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO dict_item (type_code, code, name, sort_order, description, enabled, attrs, builtin,
                                created_at, updated_at, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10)",
        params![
            item.type_code,
            item.code,
            item.name,
            item.sort_order,
            item.description,
            item.enabled,
            to_json(&item.attrs, "字典取值的属性")?,
            item.builtin,
            at,
            by
        ],
    )?;
    Ok(())
}

/// 修改一个取值：名称、排序、说明、是否启用、属性。编码和所属字典一经使用就不再改。
pub fn update_dict_item(
    conn: &Connection,
    item: &DictItem,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let updated = conn.execute(
        "UPDATE dict_item SET name = ?3, sort_order = ?4, description = ?5, enabled = ?6, attrs = ?7,
                updated_at = ?8, updated_by = ?9
         WHERE type_code = ?1 AND code = ?2",
        params![
            item.type_code,
            item.code,
            item.name,
            item.sort_order,
            item.description,
            item.enabled,
            to_json(&item.attrs, "字典取值的属性")?,
            at,
            by
        ],
    )?;
    ensure_affected(updated, "字典取值")
}

/// 把 `from_code` 这个取值合并到同一字典的 `to_code`：
/// 业务数据里用到它的地方全部改写成 `to_code`，它自己停用并在说明里记下并到了哪里。
/// 程序依赖的取值不能被合并掉。整个操作在一个事务里。
pub fn merge_dict_item(
    conn: &mut Connection,
    type_code: &str,
    from_code: &str,
    to_code: &str,
    at: &str,
    by: &str,
) -> Result<MergeReport, StorageError> {
    let tx = conn.transaction()?;
    let report = merge_dict_item_in(&tx, type_code, from_code, to_code, at, by)?;
    tx.commit()?;
    Ok(report)
}

/// [`merge_dict_item`] 的主体，在调用方开好的事务里执行，调用方可以在同一个事务里接着记操作日志。
pub fn merge_dict_item_in(
    tx: &Transaction<'_>,
    type_code: &str,
    from_code: &str,
    to_code: &str,
    at: &str,
    by: &str,
) -> Result<MergeReport, StorageError> {
    if from_code == to_code {
        return Err(StorageError::Invalid(
            "合并的两个取值不能是同一个".to_string(),
        ));
    }
    let items = dict_items(tx, type_code)?;
    let position = |code: &str| {
        items
            .iter()
            .position(|item| item.code == code)
            .ok_or(StorageError::NotFound("字典取值"))
    };
    let (source, target) = (position(from_code)?, position(to_code)?);
    if items[source].builtin {
        return Err(StorageError::Invalid(format!(
            "「{}」是程序要用到的取值，不能被合并掉",
            items[source].name
        )));
    }
    let mut rewritten = 0usize;
    for (_, table, column, _, extra) in REFERENCES.iter().filter(|(kind, ..)| *kind == type_code) {
        // 表名、列名、附加条件来自代码里的常量，取值编码走参数绑定
        let sql = format!("UPDATE {table} SET {column} = ?1 WHERE {column} = ?2{extra}");
        rewritten += tx.execute(&sql, params![to_code, from_code])?;
    }
    let (source, target) = (&items[source], &items[target]);
    let note = if source.description.trim().is_empty() {
        format!("已合并到「{}」", target.name)
    } else {
        format!("{}；已合并到「{}」", source.description.trim(), target.name)
    };
    tx.execute(
        "UPDATE dict_item SET enabled = 0, description = ?2, updated_at = ?3, updated_by = ?4
         WHERE type_code = ?1 AND code = ?5",
        params![type_code, note, at, by, from_code],
    )?;
    Ok(MergeReport { rewritten })
}
