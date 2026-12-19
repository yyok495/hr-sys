//! 导入的第三步：把一行文字拆成系统的数据（标准化）。
//!
//! 现有表格里一格装多条信息的写法在这里拆开（设计方案 2.4 节）：合同起止是一段文字、
//! 紧急联系人和电话写在一起、年内考核情况是一段"年份 + 结果"、经济补偿金的情况里夹着金额，
//! 职称和职业资格一格多行。部门和所在单位是合并单元格，只有第一行有字，这里向下补齐。
//! 拆文字的规则都在领域层（`hr_domain::text_split`），这里只是按列接上。
//!
//! 这一步不查库：字典取值、部门、职务这些要到校验时才能对上库里的档案，所以这里保留原文。

use std::collections::BTreeMap;

use hr_domain::civil::Date;
use hr_domain::dates::{self, ParsedDate, YearMonth};
use hr_domain::import_map::GradeText;
use hr_domain::model::RosterKind;
use hr_domain::text_split::{self, ParsedContract};

use super::read::RawSheet;

/// 一行标准化之后的内容。日期、金额认不出时不中断，把说明记进 [`PersonText::notes`]，
/// 由校验一并报告。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PersonText {
    pub name: String,
    pub native_place: String,
    pub id_number: String,
    /// 身份证号那一格在 Excel 里是数值格式（后几位可能已经被 Excel 改掉）。
    pub id_number_is_numeric: bool,
    pub birth_date: Option<Date>,
    pub work_start: Option<YearMonth>,
    pub group_entry: Option<YearMonth>,
    pub company_entry: Option<Date>,
    pub address: String,
    pub remark: String,
    pub contact_name: String,
    pub contact_phones: Vec<String>,
    /// 合同，按签订的先后。离职花名册只有首次签订的时间，结束日是 `None`。
    pub contracts: Vec<ContractText>,
    pub titles: Vec<String>,
    pub certificates: Vec<String>,
    /// 年度考核：年份（没有写年份时是 `None`）和等次的原文。
    pub assessments: Vec<(Option<i16>, String)>,
    pub grade: GradeText,
    pub leave_date: Option<Date>,
    pub severance_note: String,
    pub severance_amount: Option<i64>,
    pub early_retire_start: Option<Date>,
    pub allowance_before_tax: Option<i64>,
    pub allowance_after_tax: Option<i64>,
    /// 标准化时发现的问题：出问题的列和说明。
    pub notes: Vec<(&'static str, String)>,
}

/// 一段合同文本拆出来的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ContractText {
    pub start: Option<Date>,
    pub end: Option<Date>,
    pub open_ended: bool,
}

/// 一行（一个人）标准化之后的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportPerson {
    pub kind: RosterKind,
    pub sheet: String,
    pub row_no: u32,
    /// 每一列的原文（列键 → 文字），部门和所在单位已经向下补齐。
    pub values: BTreeMap<&'static str, String>,
    /// 原始行（按表头的列顺序），写进导入记录备查。
    pub raw: Vec<String>,
    pub text: PersonText,
}

impl ImportPerson {
    /// 某一列的原文。
    pub(crate) fn value(&self, key: &str) -> &str {
        self.values.get(key).map_or("", String::as_str)
    }
}

/// 把一个工作表的每一行标准化。`keys` 是表头各列对应的列键（不导入的列是 `None`）。
pub(crate) fn normalize_sheet(
    raw: &RawSheet,
    kind: RosterKind,
    keys: &[Option<&'static str>],
) -> Vec<ImportPerson> {
    let mut last_department = String::new();
    let mut last_unit = String::new();
    raw.rows
        .iter()
        .map(|row| {
            let mut values: BTreeMap<&'static str, String> = BTreeMap::new();
            let mut numeric_keys: Vec<&'static str> = Vec::new();
            for ((cell, is_number), key) in row.cells.iter().zip(&row.numeric).zip(keys) {
                if let Some(key) = key {
                    values.entry(key).or_insert_with(|| cell.clone());
                    if *is_number {
                        numeric_keys.push(key);
                    }
                }
            }
            // 合并单元格只有第一行有字：部门和所在单位向下补齐。别的列不补，空着可能真的是没填
            for (key, last) in [
                ("department", &mut last_department),
                ("unit", &mut last_unit),
            ] {
                let value = values.entry(key).or_default();
                if value.trim().is_empty() {
                    *value = last.clone();
                } else {
                    *last = value.clone();
                }
            }
            let text = normalize_text(&values, &numeric_keys);
            ImportPerson {
                kind,
                sheet: raw.name.clone(),
                row_no: row.row_no,
                raw: row.cells.clone(),
                values,
                text,
            }
        })
        .collect()
}

fn normalize_text(
    values: &BTreeMap<&'static str, String>,
    numeric_keys: &[&'static str],
) -> PersonText {
    let get = |key: &str| {
        values
            .get(key)
            .map_or("", String::as_str)
            .trim()
            .to_string()
    };
    // 标准化时发现的问题，最后一起交给校验报告
    let mut notes = Vec::new();
    let mut text = PersonText {
        name: get("name"),
        native_place: get("native_place"),
        id_number: text_split::half_width(&get("id_number")).replace(' ', ""),
        id_number_is_numeric: numeric_keys.contains(&"id_number"),
        address: get("address"),
        remark: get("remark"),
        grade: hr_domain::import_map::parse_grade(&get("grade")),
        titles: text_split::split_items(&get("titles")),
        certificates: text_split::split_items(&get("certificates")),
        severance_note: get("severance_note"),
        ..PersonText::default()
    };

    // 日期：精确到日的和只到月的两种列
    for (key, target) in [
        ("birth_date", 0),
        ("company_entry", 1),
        ("leave_date", 2),
        ("start_date", 3),
    ] {
        let Some(day) = parse_day_field(&get(key), key, &mut notes) else {
            continue;
        };
        match target {
            0 => text.birth_date = Some(day),
            1 => text.company_entry = Some(day),
            2 => text.leave_date = Some(day),
            _ => text.early_retire_start = Some(day),
        }
    }
    text.work_start = parse_month_field(&get("work_start"), "work_start", &mut notes);
    text.group_entry = parse_month_field(&get("group_entry"), "group_entry", &mut notes);

    // 紧急联系人：姓名在前、电话在后
    let contact = text_split::split_contact(&get("contact"));
    text.contact_name = contact.name;
    text.contact_phones = contact.phones;

    // 合同：在职名册三列起止时间；离职名册只有首次签订的时间
    for key in ["contract_0", "contract_1", "contract_2"] {
        match contract_from_period(&get(key), key, &mut notes) {
            Some(contract) => text.contracts.push(contract),
            None => break,
        }
    }
    if let Some(start) = parse_day_field(&get("first_contract"), "first_contract", &mut notes) {
        text.contracts.push(ContractText {
            start: Some(start),
            end: None,
            open_ended: false,
        });
    }

    // 年度考核：一段"年份 + 结果"
    text.assessments = text_split::split_assessments(&get("assessments"));

    // 金额：补偿金额那一格，或者从"经济补偿金情况"的文字里抠出来
    let (note, amount_in_note) = text_split::extract_amount(&text.severance_note);
    if amount_in_note.is_some() {
        text.severance_note = note;
    }
    let amount = match parse_amount(&get("severance_amount"), "severance_amount", &mut notes) {
        Some(cents) => Some(cents),
        None => amount_in_note,
    };
    text.severance_amount = amount;
    text.allowance_before_tax = parse_amount(
        &get("allowance_before_tax"),
        "allowance_before_tax",
        &mut notes,
    );
    text.allowance_after_tax = parse_amount(
        &get("allowance_after_tax"),
        "allowance_after_tax",
        &mut notes,
    );

    text.notes = notes;
    text
}

/// 一个精确到日的列。
fn parse_day_field(
    raw: &str,
    key: &'static str,
    notes: &mut Vec<(&'static str, String)>,
) -> Option<Date> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    match dates::parse_date_text(raw) {
        Some(ParsedDate::Day(day)) => Some(day),
        Some(ParsedDate::Month(_)) => {
            notes.push((key, format!("「{raw}」只写到月，这一项需要完整的日期")));
            None
        }
        None => {
            notes.push((
                key,
                format!("「{raw}」认不出是日期，请写成 1990-05-12 这样的形式"),
            ));
            None
        }
    }
}

/// 一个只到月的列：写成整日的取它的年月。
fn parse_month_field(
    raw: &str,
    key: &'static str,
    notes: &mut Vec<(&'static str, String)>,
) -> Option<YearMonth> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    match dates::parse_date_text(raw) {
        Some(ParsedDate::Day(day)) => Some(YearMonth::of(day)),
        Some(ParsedDate::Month(month)) => Some(month),
        None => {
            notes.push((
                key,
                format!("「{raw}」认不出是年月，请写成 2010-05 或 2010年5月"),
            ));
            None
        }
    }
}

/// 一格合同起止时间。空格返回 `None`。
fn contract_from_period(
    raw: &str,
    key: &'static str,
    notes: &mut Vec<(&'static str, String)>,
) -> Option<ContractText> {
    match text_split::parse_contract_text(raw) {
        Ok(None) => None,
        Ok(Some(ParsedContract {
            start,
            end,
            open_ended,
        })) => Some(ContractText {
            start,
            end,
            open_ended,
        }),
        Err(error) => {
            notes.push((key, error.message));
            None
        }
    }
}

/// 一格金额。
fn parse_amount(
    raw: &str,
    key: &'static str,
    notes: &mut Vec<(&'static str, String)>,
) -> Option<i64> {
    match hr_domain::money::parse_cents(raw) {
        Ok(cents) => cents,
        Err(error) => {
            notes.push((key, error.to_string()));
            None
        }
    }
}
