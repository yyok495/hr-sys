//! 导入的第四步：校验。把标准化之后的一行对上库里的字典取值和档案，再过一遍领域层的规则，
//! 给出每一行的错误和提醒：错误必须解决才能写入，提醒可以带着继续（设计方案 8.2 节）。
//!
//! 这里也决定库里没有的部门、职务、职级和取值要不要自动新增（使用者选了才新增），
//! 以及身份证号已经在库里的人怎么办。错误里只说"哪一项、为什么、怎么改"，不写日志。

use std::collections::{BTreeMap, HashMap};

use hr_domain::employee as rules;
use hr_domain::import_map::GradeText;
use hr_domain::model::codes;
use hr_domain::model::{
    Assessment, Contract, DepartmentId, Departure, EarlyRetirement, Education, Employee,
    EmployeeId, EmployeeInput, JobGradeId, PositionId, Qualification, RecordId, RosterKind, UnitId,
};
use hr_domain::text_split;
use hr_storage::repo;
use rusqlite::Connection;

use super::normalize::ImportPerson;
use crate::catalog::suggest_code;
use crate::employees::next_employee_no;
use crate::service::Context;

/// 身份证号（或姓名）已经在库里的人怎么办。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OnExisting {
    /// 报错，留给使用者决定（默认）。
    #[default]
    Reject,
    /// 用表里的内容更新已有的档案；表里空着的项保留原值。
    Update,
    /// 跳过这一行，不动已有的档案。
    Skip,
}

/// 校验时的两个选择。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CheckOptions {
    /// 库里没有的单位、部门、职务、职级和字典取值自动新增。
    pub add_missing: bool,
    pub on_existing: OnExisting,
}

/// 这一行将怎么处理。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RowAction {
    /// 新增一名员工。
    #[default]
    Insert,
    /// 更新已有的员工。
    Update,
    /// 跳过，什么都不做。
    Skip,
}

impl RowAction {
    /// 界面上的说法。
    pub fn label(self) -> &'static str {
        match self {
            RowAction::Insert => "新增",
            RowAction::Update => "更新",
            RowAction::Skip => "跳过",
        }
    }
}

/// 写入之前要先建好的档案或取值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Addition {
    Unit(String),
    Department {
        unit: Option<UnitId>,
        name: String,
    },
    Position(String),
    Grade(GradeText),
    DictValue {
        type_code: &'static str,
        name: String,
        code: String,
    },
}

impl Addition {
    /// 去重用的键。
    pub(crate) fn key(&self) -> String {
        match self {
            Addition::Unit(name) => format!("unit:{name}"),
            Addition::Department { unit, name } => {
                format!("department:{}:{name}", unit.map_or(0, |unit| unit.0))
            }
            Addition::Position(name) => format!("position:{name}"),
            Addition::Grade(grade) => format!("grade:{}", grade.code),
            Addition::DictValue {
                type_code, name, ..
            } => format!("dict:{type_code}:{name}"),
        }
    }

    /// 界面上的说法，例如 `部门「投资部」`、`离职原因的取值「合同到期」`。
    pub(crate) fn label(&self, ctx: &Context) -> String {
        match self {
            Addition::Unit(name) => format!("单位「{name}」"),
            Addition::Department { name, .. } => format!("部门「{name}」"),
            Addition::Position(name) => format!("职务「{name}」"),
            Addition::Grade(grade) => format!("职级「{}」", grade.code),
            Addition::DictValue {
                type_code, name, ..
            } => {
                format!("{}的取值「{name}」", ctx.names.type_name(type_code))
            }
        }
    }

    /// 属于哪一类：单位、部门、职务、职级，或者哪个字典的取值。界面上先按类报数量，
    /// 整份清单收起来（全列出来会占掉半屏，下面的校验结果表就没地方了）。
    pub(crate) fn kind_label(&self, ctx: &Context) -> String {
        match self {
            Addition::Unit(_) => "单位".to_string(),
            Addition::Department { .. } => "部门".to_string(),
            Addition::Position(_) => "职务".to_string(),
            Addition::Grade(_) => "职级".to_string(),
            Addition::DictValue { type_code, .. } => {
                format!("{}的取值", ctx.names.type_name(type_code))
            }
        }
    }

    /// 列出和建立的先后：单位在最前，部门挂在单位下面。
    pub(crate) fn order(&self) -> u8 {
        match self {
            Addition::Unit(_) => 0,
            Addition::Department { .. } => 1,
            Addition::Position(_) => 2,
            Addition::Grade(_) => 3,
            Addition::DictValue { .. } => 4,
        }
    }
}

/// 一个人各从表的数据，已经转成系统的结构，员工编号和记录编号留空。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PersonRecords {
    pub contracts: Vec<Contract>,
    pub education: Vec<Education>,
    pub qualifications: Vec<Qualification>,
    pub assessments: Vec<Assessment>,
    pub departure: Option<Departure>,
    pub early_retirement: Option<EarlyRetirement>,
}

/// 一行校验之后的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckedPerson {
    pub sheet: String,
    pub row_no: u32,
    pub action: RowAction,
    /// 库里已经有的人（更新或跳过时）。
    pub existing: Option<Employee>,
    /// 补齐了字典编码和工号的档案。单位、部门、职务、职级是"将要新增"的档案时编号留空，
    /// 写入时按 [`CheckedPerson::pending`] 里的原文再对回编号。
    pub input: EmployeeInput,
    /// 单位、部门、职务、职级的原文。
    pub pending: PendingText,
    /// 这一行用到的、写入前要先建好的档案和取值。
    pub additions: Vec<Addition>,
    /// Excel 里这一行的原始值（按表头的列顺序）。
    pub raw: Vec<String>,
    pub records: PersonRecords,
    pub errors: Vec<(&'static str, String)>,
    pub warnings: Vec<(&'static str, String)>,
}

/// 单位、部门、职务、职级的原文。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PendingText {
    pub unit: String,
    pub department: String,
    pub position: String,
    pub grade: GradeText,
}

/// 整个文件共用的状态：工号的流水号、已经出现过的人。
#[derive(Debug, Default)]
pub(crate) struct CheckState {
    /// 每个年份的工号已经用到第几号。
    sequences: BTreeMap<i16, u32>,
    /// 身份证号（没有身份证号时是姓名）→ 第一次出现在哪一行。
    seen: HashMap<String, String>,
}

impl CheckState {
    /// 本次导入里的下一个工号：某个年份第一次用到时从库里接着排，之后在本次导入里递增。
    fn next_employee_no(&mut self, conn: &Connection, year: i16) -> String {
        let sequence = match self.sequences.get(&year) {
            Some(last) => last + 1,
            None => next_employee_no(conn, year)
                .get(4..)
                .and_then(|tail| tail.parse::<u32>().ok())
                .unwrap_or(1),
        };
        self.sequences.insert(year, sequence);
        rules::generate_employee_no(year, sequence)
    }

    /// 记下这个人出现在哪一行；之前已经出现过时返回第一次的位置。
    fn remember(&mut self, key: String, place: String) -> Option<String> {
        self.seen.insert(key, place)
    }
}

/// 一行里的问题：出问题的列（或字段）和说明。
type Problems = Vec<(&'static str, String)>;

/// "将要新增"的档案在领域校验时占的编号，只在校验里用，不会写进库。
const PENDING_ID: i64 = i64::MAX;

/// 校验一个人时手里的几样东西：字典和档案的翻译表、导入选项，以及这一行的问题和将要新增的项。
struct Checking<'a> {
    ctx: &'a Context,
    options: CheckOptions,
    additions: &'a mut Vec<Addition>,
    errors: &'a mut Problems,
    warnings: &'a mut Problems,
}

impl Checking<'_> {
    fn error(&mut self, field: &'static str, message: impl Into<String>) {
        self.errors.push((field, message.into()));
    }

    fn warn(&mut self, field: &'static str, message: impl Into<String>) {
        self.warnings.push((field, message.into()));
    }

    /// 库里没有这一项时，记下"将要新增"还是报错。
    fn missing(&mut self, addition: Addition, field: &'static str, what: &str) {
        if self.options.add_missing {
            self.additions.push(addition);
        } else {
            self.error(
                field,
                format!("{what}不存在。请先到「组织与岗位」或「数据字典」里新增，或勾选「库里没有的自动新增」"),
            );
        }
    }

    /// 一个字典取值的原文对到字典的取值上。`allow_new` 的字典在勾选了"自动新增"时登记一个将要新增的取值。
    fn dict(
        &mut self,
        type_code: &'static str,
        field: &'static str,
        raw: &str,
        allow_new: bool,
    ) -> Option<String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        if let Some(code) = self.ctx.names.code_of(type_code, raw) {
            return Some(code);
        }
        if allow_new {
            let taken: Vec<String> = self
                .ctx
                .names
                .items(type_code)
                .into_iter()
                .map(|item| item.code.clone())
                .chain(self.additions.iter().filter_map(|addition| match addition {
                    Addition::DictValue {
                        type_code: added_in,
                        code,
                        ..
                    } if *added_in == type_code => Some(code.clone()),
                    _ => None,
                }))
                .collect();
            let code = suggest_code(raw, &taken, "item");
            self.missing(
                Addition::DictValue {
                    type_code,
                    name: raw.to_string(),
                    code: code.clone(),
                },
                field,
                &format!("{}的取值「{raw}」", self.ctx.names.type_name(type_code)),
            );
            return self.options.add_missing.then_some(code);
        }
        self.error(
            field,
            format!(
                "「{raw}」不在「{}」里，请按字典里的写法填",
                self.ctx.names.type_name(type_code)
            ),
        );
        None
    }

    /// 单位：按名称或简称找。在职名册没有"所在单位"这一列，只有一个单位时默认它。
    fn unit(&mut self, conn: &Connection, raw: &str) -> Option<UnitId> {
        let raw = raw.trim();
        if raw.is_empty() {
            let ids = self.ctx.names.unit_ids();
            if ids.len() == 1 {
                return Some(UnitId(ids[0]));
            }
            // 表里没写所在单位：库里已经有单位时留空；一个单位都没有时，拿系统参数里的公司名称建一个
            let company = self.ctx.company.trim().to_string();
            if ids.is_empty() && self.options.add_missing && !company.is_empty() {
                self.additions.push(Addition::Unit(company));
            } else if ids.is_empty() {
                self.error(
                    "unit",
                    "表里没有写所在单位，库里也还没有单位。请先到「组织与岗位」里新增单位；或者填好系统参数里的公司名称，并勾选「库里没有的自动新增」",
                );
            }
            return None;
        }
        if let Some(id) = find_unit(conn, raw) {
            return Some(id);
        }
        self.missing(
            Addition::Unit(raw.to_string()),
            "unit",
            &format!("单位「{raw}」"),
        );
        None
    }

    fn department(&mut self, pending: &PendingText, unit: Option<UnitId>) -> Option<DepartmentId> {
        let raw = pending.department.trim();
        if raw.is_empty() {
            return None;
        }
        if let Some(id) = self.ctx.names.department_by_name(unit, raw) {
            return Some(id);
        }
        self.missing(
            Addition::Department {
                unit,
                name: raw.to_string(),
            },
            "department",
            &format!("部门「{raw}」"),
        );
        None
    }

    fn position(&mut self, raw: &str) -> Option<PositionId> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        if let Some(id) = self.ctx.names.position_by_name(raw) {
            return Some(id);
        }
        self.missing(
            Addition::Position(raw.to_string()),
            "position",
            &format!("职务「{raw}」"),
        );
        None
    }

    fn grade(&mut self, grade: &GradeText) -> Option<JobGradeId> {
        let code = grade.code.trim();
        if code.is_empty() {
            return None;
        }
        if let Some(id) = self.ctx.names.grade_by_code(code) {
            return Some(id);
        }
        self.missing(
            Addition::Grade(grade.clone()),
            "grade",
            &format!("职级「{code}」"),
        );
        None
    }
}

/// 校验一个工作表标准化之后的每一行。
pub(crate) fn check_sheet(
    conn: &Connection,
    ctx: &Context,
    people: &[ImportPerson],
    options: CheckOptions,
    state: &mut CheckState,
) -> Vec<CheckedPerson> {
    people
        .iter()
        .map(|person| check_person(conn, ctx, person, options, state))
        .collect()
}

fn check_person(
    conn: &Connection,
    ctx: &Context,
    person: &ImportPerson,
    options: CheckOptions,
    state: &mut CheckState,
) -> CheckedPerson {
    let text = &person.text;
    let mut additions: Vec<Addition> = Vec::new();
    let mut errors: Problems = text.notes.clone();
    let mut warnings: Problems = Vec::new();
    let mut checking = Checking {
        ctx,
        options,
        additions: &mut additions,
        errors: &mut errors,
        warnings: &mut warnings,
    };
    let pending = PendingText {
        unit: person.value("unit").trim().to_string(),
        department: person.value("department").trim().to_string(),
        position: person.value("position").trim().to_string(),
        grade: text.grade.clone(),
    };

    let mut input = EmployeeInput {
        name: text.name.trim().to_string(),
        native_place: text.native_place.clone(),
        id_number: text.id_number.clone(),
        birth_date: text.birth_date,
        work_start_date: text.work_start,
        group_entry_date: text.group_entry,
        company_entry_date: text.company_entry,
        address: text.address.clone(),
        emergency_contact_name: text.contact_name.clone(),
        emergency_contact_phone: text.contact_phones.join(" / "),
        remark: text.remark.clone(),
        id_type: (!text.id_number.is_empty()).then(|| codes::ID_TYPE_RESIDENT.to_string()),
        ..EmployeeInput::default()
    };

    // 字典取值：性别不对只能改表，其余的可以选"自动新增"
    input.gender = checking.dict(codes::dict::GENDER, "gender", person.value("gender"), false);
    input.ethnicity = checking.dict(
        codes::dict::ETHNICITY,
        "ethnicity",
        person.value("ethnicity"),
        true,
    );
    input.political_status = checking.dict(
        codes::dict::POLITICAL_STATUS,
        "political",
        person.value("political"),
        true,
    );
    input.category_code = checking.dict(
        codes::dict::PERSON_CATEGORY,
        "category",
        person.value("category"),
        true,
    );

    // 在岗状态：在职名册按表里写的，其余三张名册本身就是一种状态
    input.employment_status = match person.kind {
        RosterKind::Active => {
            let raw = person.value("status").trim();
            match ctx.names.code_of(codes::dict::EMPLOYMENT_STATUS, raw) {
                Some(code) => code,
                None if raw.is_empty() => {
                    checking.warn("status", "没有写在岗状态，按「在岗」处理");
                    codes::status::ON_DUTY.to_string()
                }
                None => {
                    checking.error(
                        "status",
                        format!("在岗状态「{raw}」不在字典里，请按「在岗状态」字典里的写法填"),
                    );
                    String::new()
                }
            }
        }
        RosterKind::NotJoined => codes::status::NOT_JOINED.to_string(),
        RosterKind::Left => {
            // 解除合同原因是"退休"的人是独立的"退休"状态（使用者 2026-12-21 定），仍归入离职人员花名册
            let reason = person.value("reason").trim();
            match ctx.names.code_of(codes::dict::DEPARTURE_REASON, reason) {
                Some(code) if code == codes::departure_reason::RETIRE => {
                    codes::status::RETIRED.to_string()
                }
                _ => codes::status::LEFT.to_string(),
            }
        }
        RosterKind::EarlyRetired => codes::status::EARLY_RETIRED.to_string(),
    };
    // 初次进入本公司的日期：导入时就是表里的进入本公司时间（复职过的历史数据没有这一项，只能这样）
    input.first_entry_date = input.company_entry_date;

    // 身份证号：从号码回填出生日期和性别
    if !input.id_number.is_empty()
        && let Err(error) = rules::fill_from_id_card(&mut input)
    {
        let mut message = error.to_string();
        if text.id_number_is_numeric {
            message.push_str(
                "。这一格在 Excel 里是数值格式，后几位可能已经被 Excel 改掉了；请把身份证号那一列设成文本格式后重新填写",
            );
        }
        checking.error("id_number", message);
    }

    // 单位、部门、职务、职级
    input.unit_id = checking.unit(conn, &pending.unit);
    input.department_id = checking.department(&pending, input.unit_id);
    input.position_id = checking.position(&pending.position);
    input.job_grade_id = checking.grade(&pending.grade);

    // 文件里的重复
    let has_id_number = !input.id_number.is_empty();
    let key = if has_id_number {
        input.id_number.clone()
    } else {
        input.name.clone()
    };
    if let Some(first) = state.remember(key, format!("{}第 {} 行", person.sheet, person.row_no)) {
        checking.error(
            if has_id_number { "id_number" } else { "name" },
            format!(
                "和{first}的{}重复，一个文件里一个人只能出现一次",
                if has_id_number {
                    "身份证号"
                } else {
                    "姓名"
                }
            ),
        );
    }

    // 库里已经有这个人
    let mut action = RowAction::Insert;
    let mut existing = None;
    match find_existing(conn, &input) {
        Some(found) => match options.on_existing {
            OnExisting::Reject => checking.error(
                "id_number",
                format!(
                    "这个人已经登记在库里（{}，工号 {}）。要更新这份档案，请在导入选项里选「更新已有档案」；不想动它就选「跳过」",
                    found.input.name, found.input.employee_no
                ),
            ),
            OnExisting::Skip => {
                action = RowAction::Skip;
                existing = Some(found);
            }
            OnExisting::Update => {
                action = RowAction::Update;
                input = merge_input(&found.input, &input);
                existing = Some(found);
            }
        },
        None => {
            // 工号是"进入本公司的年份 + 流水号"。离职、内退花名册没有进入本公司的时间，
            // 用首次签订合同的年份代替；都没有就用今年
            let year = input
                .company_entry_date
                .or_else(|| text.contracts.first().and_then(|contract| contract.start))
                .map_or(ctx.today.year(), |date| date.year());
            input.employee_no = state.next_employee_no(conn, year);
        }
    }

    // 各从表
    let records = build_records(&mut checking, person);

    // WP33：导入内退名册时，写入阶段会用税前数生成一段"固定月金额"的薪酬标准（import/write.rs）。
    // 这里预查"生成之后会不会重叠"，重叠算这一行的错误，免得走到写入阶段才把整个导入挡下。
    // 只查真正会生成的那几行：税前数有值、这一行会被写入（新增或更新），而且（更新已有档案时）
    // 这个人还没有内退记录——库里已有内退记录的更新不写内退记录，也就不会生成
    if person.kind == RosterKind::EarlyRetired
        && action != RowAction::Skip
        && records
            .early_retirement
            .as_ref()
            .is_some_and(|record| record.allowance_before_tax_cents.is_some())
        && (action == RowAction::Insert
            || existing.as_ref().is_none_or(|found| {
                repo::records::early_retirement(conn, found.id, false)
                    .is_ok_and(|record| record.is_none())
            }))
    {
        let start_date = records
            .early_retirement
            .as_ref()
            .map_or(ctx.today, |record| record.start_date);
        let month = hr_domain::dates::YearMonth::of(start_date);
        // 新增的人还没有档案，库里查不到他的标准，必然不重叠；更新的人按他档案的编号查。
        // 查库出错时不给这一行报错：真有重叠会在写入阶段被挡下，整个导入撤销
        let overlap = match existing.as_ref() {
            None => None,
            Some(found) => crate::pay::standards::early_retirement_overlap(conn, found.id, month)
                .unwrap_or_default(),
        };
        if let Some(overlap) = overlap {
            checking.error(
                "allowance_before_tax",
                format!("办内退要生成自 {} 起的薪酬标准：{overlap}", month.display()),
            );
        }
    }

    // 领域层的规则放在最后：这时部门等都有了着落，"将要新增"的档案先占一个编号
    if action != RowAction::Skip {
        let for_check = EmployeeInput {
            department_id: Some(input.department_id.unwrap_or(DepartmentId(PENDING_ID))),
            ..input.clone()
        };
        let found = match person.kind {
            RosterKind::Left | RosterKind::EarlyRetired => {
                rules::validate_history_employee(&for_check, ctx.today)
            }
            RosterKind::Active | RosterKind::NotJoined => {
                rules::validate_employee(&for_check, ctx.today)
            }
        };
        errors.extend(
            found
                .errors
                .into_iter()
                .map(|error| (error.field.unwrap_or(""), error.message)),
        );
        warnings.extend(
            found
                .warnings
                .into_iter()
                .map(|error| (error.field.unwrap_or(""), error.message)),
        );
    }

    CheckedPerson {
        sheet: person.sheet.clone(),
        row_no: person.row_no,
        action,
        existing,
        input,
        pending,
        additions,
        raw: person.raw.clone(),
        records,
        errors,
        warnings,
    }
}

/// 按名称或简称找单位。
pub(crate) fn find_unit(conn: &Connection, name: &str) -> Option<UnitId> {
    let wanted = name.trim();
    repo::org::units(conn)
        .ok()?
        .into_iter()
        .find(|unit| unit.name.trim() == wanted || unit.short_name.trim() == wanted)
        .map(|unit| unit.id)
}

/// 库里已经有这个人吗：有身份证号按身份证号找；离职、内退花名册没有身份证号，按姓名找。
fn find_existing(conn: &Connection, input: &EmployeeInput) -> Option<Employee> {
    if input.id_number.is_empty() {
        return repo::employee::employees(conn, &repo::employee::EmployeeQuery::default())
            .ok()?
            .into_iter()
            .find(|employee| employee.input.name.trim() == input.name.trim());
    }
    repo::employee::employee_by_id_number(conn, &input.id_number)
        .ok()
        .flatten()
}

/// 更新已有档案时，表里空着的项保留原值；工号和状态不因为导入而改变（状态要走状态变动）。
fn merge_input(existing: &EmployeeInput, fresh: &EmployeeInput) -> EmployeeInput {
    let mut merged = existing.clone();
    let keep_old = |old: &str, new: &str| {
        if new.trim().is_empty() {
            old.to_string()
        } else {
            new.to_string()
        }
    };
    merged.name = keep_old(&existing.name, &fresh.name);
    merged.id_number = keep_old(&existing.id_number, &fresh.id_number);
    merged.native_place = keep_old(&existing.native_place, &fresh.native_place);
    merged.address = keep_old(&existing.address, &fresh.address);
    merged.remark = keep_old(&existing.remark, &fresh.remark);
    merged.emergency_contact_name = keep_old(
        &existing.emergency_contact_name,
        &fresh.emergency_contact_name,
    );
    merged.emergency_contact_phone = keep_old(
        &existing.emergency_contact_phone,
        &fresh.emergency_contact_phone,
    );
    // 字典取值的编码
    overwrite(&mut merged.gender, fresh.gender.clone());
    overwrite(&mut merged.ethnicity, fresh.ethnicity.clone());
    overwrite(&mut merged.political_status, fresh.political_status.clone());
    overwrite(&mut merged.category_code, fresh.category_code.clone());
    overwrite(
        &mut merged.emergency_contact_relationship,
        fresh.emergency_contact_relationship.clone(),
    );
    // 日期和档案的编号
    overwrite(&mut merged.birth_date, fresh.birth_date);
    overwrite(&mut merged.work_start_date, fresh.work_start_date);
    overwrite(&mut merged.group_entry_date, fresh.group_entry_date);
    overwrite(&mut merged.company_entry_date, fresh.company_entry_date);
    overwrite(&mut merged.unit_id, fresh.unit_id);
    overwrite(&mut merged.department_id, fresh.department_id);
    overwrite(&mut merged.position_id, fresh.position_id);
    overwrite(&mut merged.job_grade_id, fresh.job_grade_id);
    merged
}

/// 表里填了的项才覆盖原值。
fn overwrite<T>(target: &mut Option<T>, value: Option<T>) {
    if value.is_some() {
        *target = value;
    }
}

/// "学历学位"一格里的占位写法：空、—、-、/、无。
fn is_placeholder(text: &str) -> bool {
    matches!(text.trim(), "" | "—" | "-" | "/" | "无")
}

/// 把一个人的合同、教育背景、职称资格、年度考核、离职或内退信息整理成系统的结构。
fn build_records(checking: &mut Checking<'_>, person: &ImportPerson) -> PersonRecords {
    let text = &person.text;
    let ctx = checking.ctx;
    let mut records = PersonRecords::default();

    // 劳动合同
    for (seq, contract) in text.contracts.iter().enumerate() {
        let Some(start) = contract.start else {
            checking.error("contract", format!("第 {} 份合同没有起始日期", seq + 1));
            continue;
        };
        if contract.end.is_some_and(|end| end < start) {
            checking.error(
                "contract",
                format!("第 {} 份合同的结束日期早于开始日期", seq + 1),
            );
            continue;
        }
        records.contracts.push(Contract {
            id: RecordId(0),
            employee_id: EmployeeId(0),
            seq: u32::try_from(seq).unwrap_or(u32::MAX),
            contract_type: if contract.open_ended {
                codes::contract_type::OPEN_ENDED.to_string()
            } else {
                codes::contract_type::FIXED.to_string()
            },
            start_date: start,
            end_date: contract.end,
            voided: false,
        });
    }
    if matches!(person.kind, RosterKind::Active | RosterKind::NotJoined) {
        let note = match records.contracts.len() {
            0 => Some("没有登记劳动合同"),
            1 => Some("只登记了一次合同"),
            _ => None,
        };
        if let Some(note) = note {
            checking.warn("contract", format!("{note}，请核对是不是漏登记了续签"));
        }
    }

    // 教育背景："学历学位"一格拆成学历和学位，"毕业院校和专业"一格拆成院校和专业
    let names = |type_code: &str| -> Vec<&str> {
        ctx.names
            .items(type_code)
            .into_iter()
            .map(|item| item.name.as_str())
            .collect()
    };
    let (level_names, degree_names) = (
        names(codes::dict::EDUCATION_LEVEL),
        names(codes::dict::DEGREE),
    );
    for (kind, education_key, school_key) in [
        (
            codes::education_mode::FULL_TIME,
            "full_time",
            "full_time_school",
        ),
        (
            codes::education_mode::IN_SERVICE,
            "in_service",
            "in_service_school",
        ),
    ] {
        let education_text = person.value(education_key).trim().to_string();
        let school_text = person.value(school_key).trim().to_string();
        if is_placeholder(&education_text) && school_text.is_empty() {
            continue;
        }
        let (level_name, degree_name) =
            text_split::split_level_degree(&education_text, &level_names, &degree_names);
        let level =
            level_name.and_then(|name| ctx.names.code_of(codes::dict::EDUCATION_LEVEL, &name));
        let degree = degree_name.and_then(|name| ctx.names.code_of(codes::dict::DEGREE, &name));
        if !is_placeholder(&education_text) && level.is_none() && degree.is_none() {
            checking.error(
                education_key,
                format!("「{education_text}」认不出是哪个学历或学位，请按数据字典里「学历」「学位」的写法填"),
            );
        }
        let (school, major) = match text_split::split_school_major(&school_text) {
            Some(parts) => parts,
            None => {
                if !school_text.is_empty() {
                    checking.warn(
                        school_key,
                        format!(
                            "「{school_text}」没有拆开院校和专业，整格记为院校；请到员工详情里核对"
                        ),
                    );
                }
                (school_text.clone(), String::new())
            }
        };
        records.education.push(Education {
            id: RecordId(0),
            employee_id: EmployeeId(0),
            kind: kind.to_string(),
            level,
            degree,
            school,
            major,
            voided: false,
        });
    }

    // 职称和职业资格：一格多行拆成多条
    for (names, kind) in [
        (&text.titles, codes::qualification_kind::TITLE),
        (&text.certificates, codes::qualification_kind::CERTIFICATE),
    ] {
        records
            .qualifications
            .extend(names.iter().map(|name| Qualification {
                id: RecordId(0),
                employee_id: EmployeeId(0),
                kind: kind.to_string(),
                name: name.clone(),
                level: None,
                obtained_date: None,
                expiry_date: None,
                voided: false,
            }));
    }

    // 年度考核：一段"年份 + 结果"
    for (year, grade) in &text.assessments {
        let Some(year) = year else {
            checking.warn(
                "assessments",
                format!("有一条考核「{grade}」没有写年份，没有导入"),
            );
            continue;
        };
        if let Some(code) = checking.dict(codes::dict::ASSESSMENT_GRADE, "assessments", grade, true)
        {
            records.assessments.push(Assessment {
                id: RecordId(0),
                employee_id: EmployeeId(0),
                year: *year,
                grade_code: code,
                voided: false,
            });
        }
    }

    // 离职、内退
    if person.kind == RosterKind::Left {
        let reason = checking.dict(
            codes::dict::DEPARTURE_REASON,
            "reason",
            person.value("reason"),
            true,
        );
        match text.leave_date {
            Some(leave_date) => {
                records.departure = Some(Departure {
                    id: RecordId(0),
                    employee_id: EmployeeId(0),
                    leave_date,
                    reason: reason.unwrap_or_default(),
                    severance_note: text.severance_note.trim().to_string(),
                    severance_amount_cents: text.severance_amount,
                    voided: false,
                })
            }
            None => checking.error("leave_date", "离职花名册要有解除合同的时间"),
        }
    }
    if person.kind == RosterKind::EarlyRetired {
        match text.early_retire_start {
            Some(start_date) => {
                records.early_retirement = Some(EarlyRetirement {
                    id: RecordId(0),
                    employee_id: EmployeeId(0),
                    start_date,
                    allowance_before_tax_cents: text.allowance_before_tax,
                    allowance_after_tax_cents: text.allowance_after_tax,
                    voided: false,
                })
            }
            None => checking.error("start_date", "内退花名册要有内退时间"),
        }
    }
    records
}
