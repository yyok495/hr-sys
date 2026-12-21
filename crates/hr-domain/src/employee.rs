//! 员工档案的登记规则：保存前的校验、工号生成、改动比对。
//!
//! 这里只管不查库就能判断的规则（格式、先后、身份证）。"编码在不在字典里""工号有没有重复"
//! 这类要查数据的检查在应用层做，两边用的都是 [`Issues`]。

use jiff::civil::Date;

use crate::contract;
use crate::dates::{self, YearMonth};
use crate::error::Issues;
use crate::id_card::{self, Sex};
use crate::model::{ChangeFields, Contract, EmployeeInput, codes};
use crate::tenure::age_at;

/// 可以在档案里直接修改的字段：字段名和给使用者看的名称。
pub const EDITABLE_FIELDS: &[(&str, &str)] = &[
    ("employee_no", "工号"),
    ("unit", "单位"),
    ("name", "姓名"),
    ("gender", "性别"),
    ("ethnicity", "民族"),
    ("native_place", "籍贯"),
    ("birth_date", "出生日期"),
    ("id_number", "身份证号"),
    ("political_status", "政治面貌"),
    ("work_start_date", "参加工作时间"),
    ("group_entry_date", "进入上级体系时间"),
    ("company_entry_date", "进入本公司时间"),
    ("address", "联系地址"),
    ("emergency_contact_name", "紧急联系人"),
    ("emergency_contact_relationship", "与紧急联系人的关系"),
    ("emergency_contact_phone", "紧急联系人电话"),
    ("remark", "备注"),
];

/// 必须走"状态变动"登记、不能在档案里直接改的字段。
pub const CHANGE_ONLY_FIELDS: &[(&str, &str)] = &[
    ("department", "部门"),
    ("position", "职务"),
    ("job_grade", "职级"),
    ("category", "类别"),
    ("employment_status", "在岗状态"),
];

/// 字段的名称；没登记的字段原样返回。
pub fn field_label(field: &str) -> &str {
    EDITABLE_FIELDS
        .iter()
        .chain(CHANGE_ONLY_FIELDS)
        .find(|(name, _)| *name == field)
        .map_or(field, |(_, label)| label)
}

fn first_day(month: Option<YearMonth>) -> Option<Date> {
    month.and_then(YearMonth::first_day)
}

/// 是不是居民身份证（没选证件类型时按居民身份证处理）。
fn is_resident_id(input: &EmployeeInput) -> bool {
    matches!(
        input.id_type.as_deref(),
        None | Some(codes::ID_TYPE_RESIDENT)
    )
}

/// 保存前的校验。
pub fn validate_employee(input: &EmployeeInput, today: Date) -> Issues {
    let mut issues = Issues::new();
    if input.name.trim().is_empty() {
        issues.error("name", "姓名必须填写");
    }
    if input.employee_no.trim().is_empty() {
        issues.error("employee_no", "工号必须填写");
    }
    if input.department_id.is_none() {
        issues.error("department", "必须选择部门");
    }
    if input.category_code.as_deref().is_none_or(str::is_empty) {
        issues.error("category", "必须选择人员类别");
    }
    if input.employment_status.trim().is_empty() {
        issues.error("employment_status", "必须选择在岗状态");
    }
    if input.id_number.trim().is_empty() {
        issues.error("id_number", "证件号码必须填写");
    } else if is_resident_id(input) {
        validate_resident_id(input, &mut issues);
    }
    check_dates(input, today, &mut issues);
    check_emergency_contact(input, &mut issues);
    issues
}

fn validate_resident_id(input: &EmployeeInput, issues: &mut Issues) {
    let number = input.id_number.trim();
    if id_card::is_masked(number) {
        issues.error(
            "id_number",
            "身份证号是脱敏过的值（带 * 号），请填写完整的 18 位号码",
        );
        return;
    }
    let card = match id_card::validate(number) {
        Ok(card) => card,
        Err(error) => {
            issues
                .errors
                .push(crate::DomainError::new("id_number", error.to_string()));
            return;
        }
    };
    match input.birth_date {
        Some(birth) if birth != card.birth_date => issues.error(
            "birth_date",
            format!(
                "填写的出生日期与身份证号里的出生日期（{}）对不上，请核对",
                dates::format_day(card.birth_date)
            ),
        ),
        _ => {}
    }
    match input.gender.as_deref() {
        Some(gender) if gender != card.sex.code() => issues.error(
            "gender",
            format!(
                "填写的性别与身份证号里的性别（{}）对不上，请核对",
                card.sex.label()
            ),
        ),
        _ => {}
    }
}

fn check_dates(input: &EmployeeInput, today: Date, issues: &mut Issues) {
    let birth = input.birth_date;
    let work_start = first_day(input.work_start_date);
    let entry = input.company_entry_date;
    if let (Some(birth), Some(work_start)) = (birth, work_start)
        && birth > work_start
    {
        issues.error(
            "work_start_date",
            "出生日期晚于参加工作时间，请核对这两个日期",
        );
    }
    if let (Some(birth), Some(entry)) = (birth, entry) {
        if birth > entry {
            issues.error(
                "company_entry_date",
                "出生日期晚于进入本公司时间，请核对这两个日期",
            );
        } else if age_at(birth, entry).is_some_and(|age| age < 16) {
            issues.error(
                "company_entry_date",
                "进入本公司时未满 16 周岁，请核对出生日期或进入时间",
            );
        }
        if entry > today {
            issues.warn("company_entry_date", "进入本公司时间在今天之后");
        }
    }
    if let (Some(work_start), Some(entry)) = (work_start, entry)
        && work_start > entry
    {
        issues.warn(
            "work_start_date",
            "参加工作时间晚于进入本公司时间，请核对是不是填反了",
        );
    }
    if let Some(birth) = birth
        && birth > today
    {
        issues.error("birth_date", "出生日期在今天之后");
    }
}

fn check_emergency_contact(input: &EmployeeInput, issues: &mut Issues) {
    let has_name = !input.emergency_contact_name.trim().is_empty();
    let has_phone = !input.emergency_contact_phone.trim().is_empty();
    match (has_name, has_phone) {
        (true, false) => issues.warn("emergency_contact_phone", "填了紧急联系人但没有填电话"),
        (false, true) => issues.warn("emergency_contact_name", "填了紧急联系人电话但没有填姓名"),
        (true, true) if input.emergency_contact_relationship.is_none() => issues.warn(
            "emergency_contact_relationship",
            "紧急联系人没有填关系（配偶、父母、子女等）",
        ),
        _ => {}
    }
}

/// 自动生成工号：进入本公司的年份加四位流水号，例如 `20260007`。
pub fn generate_employee_no(entry_year: i16, sequence: u32) -> String {
    format!("{entry_year}{sequence:04}")
}

/// 两份档案的业务字段有哪几处不同（字段名）。部门、职务、职级、类别、状态这几项也会报出来，
/// 调用方据此决定是不是该走"状态变动"。
pub fn changed_fields(before: &EmployeeInput, after: &EmployeeInput) -> Vec<&'static str> {
    let mut changed = Vec::new();
    let mut note = |same: bool, field: &'static str| {
        if !same {
            changed.push(field);
        }
    };
    note(before.employee_no == after.employee_no, "employee_no");
    note(before.unit_id == after.unit_id, "unit");
    note(before.name == after.name, "name");
    note(before.gender == after.gender, "gender");
    note(before.ethnicity == after.ethnicity, "ethnicity");
    note(before.native_place == after.native_place, "native_place");
    note(before.birth_date == after.birth_date, "birth_date");
    note(before.id_number == after.id_number, "id_number");
    note(
        before.political_status == after.political_status,
        "political_status",
    );
    note(
        before.work_start_date == after.work_start_date,
        "work_start_date",
    );
    note(
        before.group_entry_date == after.group_entry_date,
        "group_entry_date",
    );
    note(
        before.company_entry_date == after.company_entry_date,
        "company_entry_date",
    );
    note(before.department_id == after.department_id, "department");
    note(before.position_id == after.position_id, "position");
    note(before.job_grade_id == after.job_grade_id, "job_grade");
    note(before.category_code == after.category_code, "category");
    note(
        before.employment_status == after.employment_status,
        "employment_status",
    );
    note(before.address == after.address, "address");
    note(
        before.emergency_contact_name == after.emergency_contact_name,
        "emergency_contact_name",
    );
    note(
        before.emergency_contact_relationship == after.emergency_contact_relationship,
        "emergency_contact_relationship",
    );
    note(
        before.emergency_contact_phone == after.emergency_contact_phone,
        "emergency_contact_phone",
    );
    note(before.remark == after.remark, "remark");
    changed
}

/// 改动里有没有必须走"状态变动"的字段。
pub fn touches_change_only_fields(changed: &[&str]) -> bool {
    changed
        .iter()
        .any(|field| CHANGE_ONLY_FIELDS.iter().any(|(name, _)| name == field))
}

/// 一名员工几项组织信息的名称，写变动履历时用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeNames<'a> {
    pub department: &'a str,
    pub position: &'a str,
    pub job_grade: &'a str,
    pub category: &'a str,
    pub employment_status: &'a str,
}

impl ChangeNames<'_> {
    /// 变动履历里要记的那几项。
    pub fn to_fields(self) -> ChangeFields {
        ChangeFields {
            department: Some(self.department.to_string()),
            position: Some(self.position.to_string()),
            job_grade: Some(self.job_grade.to_string()),
            category: Some(self.category.to_string()),
            employment_status: Some(self.employment_status.to_string()),
            company_entry_date: None,
        }
    }
}

/// 从离职、内退花名册导入的历史人员：那两张表没有身份证号、人员类别和进入本公司的时间，
/// 这几项不强制（身份证号填了照样校验）；其余规则和 [`validate_employee`] 一样。
pub fn validate_history_employee(input: &EmployeeInput, today: Date) -> Issues {
    let mut issues = validate_employee(input, today);
    let category_blank = input.category_code.as_deref().is_none_or(str::is_empty);
    issues.errors.retain(|error| {
        !(error.field == Some("id_number") && input.id_number.trim().is_empty())
            && !(error.field == Some("category") && category_blank)
    });
    issues
}

/// 保存一份合同之前检查日期，并把问题记到 `issues` 里。
pub fn validate_contract_record(contract: &Contract, issues: &mut Issues) {
    if let Err(error) = contract::validate_contract(
        &contract.contract_type,
        contract.start_date,
        contract.end_date,
    ) {
        issues.errors.push(error);
    }
}

/// 从身份证号补全出生日期和性别：档案里没填的才补，填了又不一致的在 [`validate_employee`] 里报错。
/// 号码校验不过时报错；不是居民身份证时什么都不做，返回 `None`。
pub fn fill_from_id_card(
    input: &mut EmployeeInput,
) -> Result<Option<Sex>, crate::id_card::IdCardError> {
    if !is_resident_id(input) || id_card::is_masked(input.id_number.trim()) {
        return Ok(None);
    }
    let card = id_card::validate(input.id_number.trim())?;
    if input.birth_date.is_none() {
        input.birth_date = Some(card.birth_date);
    }
    if input.gender.is_none() {
        input.gender = Some(card.sex.code().to_string());
    }
    Ok(Some(card.sex))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EmployeeId, RecordId};

    fn date(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("测试日期有效")
    }

    /// 编造的测试号码：地址码和顺序码随意，出生日期 1988-04-12，男性，校验位按算法算出来是 6。
    const VALID_ID: &str = "320102198804120016";

    fn valid_input() -> EmployeeInput {
        EmployeeInput {
            employee_no: "20260007".to_string(),
            name: "测试甲".to_string(),
            gender: Some("male".to_string()),
            birth_date: Some(date(1988, 4, 12)),
            id_number: VALID_ID.to_string(),
            work_start_date: YearMonth::new(2010, 7),
            company_entry_date: Some(date(2022, 3, 15)),
            department_id: Some(crate::model::DepartmentId(1)),
            category_code: Some("staff".to_string()),
            employment_status: codes::status::ON_DUTY.to_string(),
            ..EmployeeInput::default()
        }
    }

    fn today() -> Date {
        date(2026, 12, 18)
    }

    #[test]
    fn a_complete_record_passes() {
        assert_eq!(validate_employee(&valid_input(), today()).check(), None);
    }

    #[test]
    fn people_from_history_rosters_skip_the_columns_those_rosters_lack() {
        // 离职、内退花名册没有身份证号和人员类别这两列：不填不算错
        let mut input = valid_input();
        input.id_number.clear();
        input.company_entry_date = None;
        input.category_code = None;
        input.employment_status = codes::status::LEFT.to_string();
        assert_eq!(validate_history_employee(&input, today()).check(), None);
        for field in ["id_number", "category"] {
            assert!(
                validate_employee(&input, today())
                    .errors
                    .iter()
                    .any(|error| error.field == Some(field)),
                "正式登记时 {field} 仍然必填"
            );
        }
        // 填了就照样校验
        input.id_number = "320102198804120019".to_string();
        assert!(
            validate_history_employee(&input, today())
                .errors
                .iter()
                .any(|error| error.field == Some("id_number"))
        );
        // 别的必填项没有放松
        let mut input = valid_input();
        input.id_number.clear();
        input.category_code = None;
        input.name.clear();
        input.department_id = None;
        let fields: Vec<Option<&str>> = validate_history_employee(&input, today())
            .errors
            .iter()
            .map(|error| error.field)
            .collect();
        assert!(fields.contains(&Some("name")));
        assert!(fields.contains(&Some("department")));
    }

    #[test]
    fn required_fields_are_reported_with_their_own_field() {
        let mut input = valid_input();
        input.name.clear();
        input.employee_no.clear();
        input.department_id = None;
        input.category_code = None;
        input.employment_status.clear();
        input.id_number.clear();
        let issues = validate_employee(&input, today());
        let fields: Vec<&str> = issues
            .errors
            .iter()
            .filter_map(|error| error.field)
            .collect();
        assert_eq!(
            fields,
            [
                "name",
                "employee_no",
                "department",
                "category",
                "employment_status",
                "id_number"
            ]
        );
        assert!(issues.warnings.is_empty());
    }

    #[test]
    fn a_bad_id_number_and_mismatching_birth_date_are_errors() {
        let mut input = valid_input();
        input.id_number = VALID_ID[..17].to_string() + "0";
        let issues = validate_employee(&input, today());
        assert_eq!(issues.errors[0].field, Some("id_number"));
        assert!(
            issues.errors[0].message.contains("校验位"),
            "{}",
            issues.errors[0].message
        );

        let mut input = valid_input();
        input.birth_date = Some(date(1988, 4, 13));
        let issues = validate_employee(&input, today());
        assert_eq!(issues.errors[0].field, Some("birth_date"));
        assert!(
            issues.errors[0].message.contains("1988-04-12"),
            "{}",
            issues.errors[0].message
        );

        let mut input = valid_input();
        input.gender = Some("female".to_string());
        let issues = validate_employee(&input, today());
        assert_eq!(issues.errors[0].field, Some("gender"));

        let mut input = valid_input();
        input.id_number = "3201**********0018".to_string();
        let issues = validate_employee(&input, today());
        assert!(
            issues.errors[0].message.contains("脱敏"),
            "{}",
            issues.errors[0].message
        );

        // 护照等其他证件只要求填写，不做校验位
        let mut input = valid_input();
        input.id_type = Some("passport".to_string());
        input.id_number = "AB1234567".to_string();
        assert_eq!(validate_employee(&input, today()).check(), None);
    }

    #[test]
    fn impossible_date_orders_are_rejected() {
        let mut input = valid_input();
        input.work_start_date = YearMonth::new(1987, 12);
        let issues = validate_employee(&input, today());
        assert_eq!(issues.errors[0].field, Some("work_start_date"));

        let mut input = valid_input();
        input.company_entry_date = Some(date(2004, 1, 10));
        let issues = validate_employee(&input, today());
        assert_eq!(issues.errors[0].field, Some("company_entry_date"));
        assert!(
            issues.errors[0].message.contains("16 周岁"),
            "{}",
            issues.errors[0].message
        );
        // 2004-04-12 满 16 周岁，当天可以（参加工作时间晚于进入时间只是提醒）
        input.company_entry_date = Some(date(2004, 4, 12));
        assert!(validate_employee(&input, today()).errors.is_empty());

        let mut input = valid_input();
        input.birth_date = Some(date(2040, 1, 1));
        let issues = validate_employee(&input, today());
        assert!(
            issues
                .errors
                .iter()
                .any(|error| error.field == Some("birth_date"))
        );
    }

    #[test]
    fn soft_problems_are_warnings_not_errors() {
        let mut input = valid_input();
        input.work_start_date = YearMonth::new(2028, 1);
        input.emergency_contact_name = "李某某".to_string();
        input.company_entry_date = Some(date(2027, 1, 4));
        let issues = validate_employee(&input, today()).check().expect("有提醒");
        assert!(issues.errors.is_empty());
        let fields: Vec<&str> = issues
            .warnings
            .iter()
            .filter_map(|error| error.field)
            .collect();
        assert_eq!(
            fields,
            [
                "company_entry_date",
                "work_start_date",
                "emergency_contact_phone"
            ]
        );

        let mut input = valid_input();
        input.emergency_contact_name = "李某某".to_string();
        input.emergency_contact_phone = "13800001111".to_string();
        let issues = validate_employee(&input, today()).check().expect("有提醒");
        assert_eq!(
            issues.warnings[0].field,
            Some("emergency_contact_relationship")
        );
    }

    #[test]
    fn employee_numbers_combine_year_and_sequence() {
        assert_eq!(generate_employee_no(2026, 7), "20260007");
        assert_eq!(generate_employee_no(1999, 12345), "199912345");
    }

    #[test]
    fn changed_fields_lists_every_difference() {
        let before = valid_input();
        let mut after = before.clone();
        assert!(changed_fields(&before, &after).is_empty());
        after.name = "测试乙".to_string();
        after.department_id = Some(crate::model::DepartmentId(2));
        after.remark = "备注".to_string();
        let changed = changed_fields(&before, &after);
        assert_eq!(changed, ["name", "department", "remark"]);
        assert!(touches_change_only_fields(&changed));
        assert!(!touches_change_only_fields(&["name", "remark"]));
        assert_eq!(field_label("work_start_date"), "参加工作时间");
        assert_eq!(field_label("whatever"), "whatever");
    }

    #[test]
    fn a_new_record_gets_birth_date_and_gender_from_the_id_number() {
        let mut input = valid_input();
        input.birth_date = None;
        input.gender = None;
        let sex = fill_from_id_card(&mut input).expect("号码有效");
        assert_eq!(sex, Some(Sex::Male));
        assert_eq!(input.birth_date, Some(date(1988, 4, 12)));
        assert_eq!(input.gender.as_deref(), Some("male"));

        let mut input = valid_input();
        input.birth_date = Some(date(1990, 1, 1));
        fill_from_id_card(&mut input).expect("号码有效");
        assert_eq!(input.birth_date, Some(date(1990, 1, 1)), "已经填了的不覆盖");

        let mut input = valid_input();
        input.id_number = "320102198804120010".to_string();
        assert!(fill_from_id_card(&mut input).is_err());

        let mut input = valid_input();
        input.id_type = Some("passport".to_string());
        input.id_number = "AB1234567".to_string();
        assert_eq!(
            fill_from_id_card(&mut input).unwrap(),
            None,
            "其他证件不做提取"
        );
    }

    #[test]
    fn contract_records_are_checked_before_saving() {
        let mut contract = Contract {
            id: RecordId(0),
            employee_id: EmployeeId(1),
            seq: 0,
            contract_type: codes::contract_type::FIXED.to_string(),
            start_date: date(2024, 1, 1),
            end_date: Some(date(2023, 12, 31)),
            voided: false,
        };
        let mut issues = Issues::new();
        validate_contract_record(&contract, &mut issues);
        assert_eq!(issues.errors.len(), 1);
        assert_eq!(issues.errors[0].field, Some("contract_end"));

        contract.end_date = Some(date(2026, 12, 31));
        let mut issues = Issues::new();
        validate_contract_record(&contract, &mut issues);
        assert_eq!(issues.check(), None);
    }
}
