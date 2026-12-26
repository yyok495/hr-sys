//! 四张花名册：口径（哪些状态归哪张表）、标题与文件名、把一名员工的档案变成名册上的一行。
//!
//! 名册按指定的截止日计算：工龄、年龄、体系内工作时间都算到截止日，同一天、同一截止日
//! 导出的结果完全一样（设计方案 6.4 节）。列的顺序和表头文字与现有表格一致。

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::dates::{self, YearMonth};
use crate::mask::MaskRules;
use crate::model::codes::dict;
use crate::model::codes::education_mode;
use crate::model::codes::qualification_kind;
use crate::model::codes::status;
use crate::model::{
    Assessment, Contract, Departure, DictItem, EarlyRetirement, Education, Employee, JobGrade,
    Qualification, RosterKind,
};
use crate::money;
use crate::tenure::{TenureCutoff, age_at, tenure_months};

/// 一个在岗状态的口径：算不算在职、归哪张名册。挂在数据字典「在岗状态」的取值上。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusRule {
    pub counts_as_active: bool,
    pub roster: RosterKind,
}

/// 四张名册的口径。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RosterRules {
    rules: Vec<(String, StatusRule)>,
}

impl RosterRules {
    /// 默认口径（使用者 2026-12-19 确认）：在职名册含在岗和待岗，内退人员单独成表、不计入在职人数。
    /// 退休是独立状态（使用者 2026-12-21 定），仍归入离职人员花名册，上报的表格不变。
    pub fn default_rules() -> Self {
        let rule = |code: &str, counts_as_active, roster| {
            (
                code.to_string(),
                StatusRule {
                    counts_as_active,
                    roster,
                },
            )
        };
        Self {
            rules: vec![
                rule(status::ON_DUTY, true, RosterKind::Active),
                rule(status::STANDBY, true, RosterKind::Active),
                rule(status::EARLY_RETIRED, false, RosterKind::EarlyRetired),
                rule(status::NOT_JOINED, false, RosterKind::NotJoined),
                rule(status::LEFT, false, RosterKind::Left),
                rule(status::RETIRED, false, RosterKind::Left),
            ],
        }
    }

    /// 从数据字典「在岗状态」的取值里读出口径。
    ///
    /// 取值上没挂属性的，以及字典里没有的状态，都按默认口径补；使用者新加并挂了属性的状态按字典来。
    pub fn from_dict_items(items: &[DictItem]) -> Self {
        let defaults = Self::default_rules();
        let mut rules: Vec<(String, StatusRule)> = Vec::new();
        for item in items
            .iter()
            .filter(|item| item.type_code == dict::EMPLOYMENT_STATUS)
        {
            let fallback = defaults.rule(&item.code);
            let roster = item
                .attrs
                .roster
                .or_else(|| fallback.map(|rule| rule.roster));
            let Some(roster) = roster else {
                continue;
            };
            rules.push((
                item.code.clone(),
                StatusRule {
                    counts_as_active: item
                        .attrs
                        .counts_as_active
                        .unwrap_or_else(|| fallback.is_some_and(|rule| rule.counts_as_active)),
                    roster,
                },
            ));
        }
        for (code, rule) in defaults.rules {
            if !rules.iter().any(|(existing, _)| *existing == code) {
                rules.push((code, rule));
            }
        }
        Self { rules }
    }

    /// 某个状态的口径；使用者新加、还没挂属性的状态没有口径。
    pub fn rule(&self, status: &str) -> Option<StatusRule> {
        self.rules
            .iter()
            .find(|(code, _)| code == status)
            .map(|(_, rule)| *rule)
    }

    /// 某个状态的人算不算在职人数。
    pub fn counts_as_active(&self, status: &str) -> bool {
        self.rule(status).is_some_and(|rule| rule.counts_as_active)
    }

    /// 某个状态的人归哪张名册。
    pub fn roster_of(&self, status: &str) -> Option<RosterKind> {
        self.rule(status).map(|rule| rule.roster)
    }

    /// 归进某张名册的全部状态编码。
    pub fn statuses_for(&self, kind: RosterKind) -> Vec<String> {
        self.rules
            .iter()
            .filter(|(_, rule)| rule.roster == kind)
            .map(|(code, _)| code.clone())
            .collect()
    }
}

/// 法定退休年龄表的一条：某一个退休年龄类别。由使用者按现行政策录入，系统不预置。
///
/// 2026-12-21 起一行除了性别和岁数，还可以带渐进式延迟的规则和一个编码、名称（见 [`crate::retirement`]）。
/// 升级前录入的表只有性别和岁数：缺的几项按"不延迟、没有编码和名称"读出来，照样能用。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetirementRule {
    /// 类别的编码（如 `male`、`female_55`），员工的"退休年龄类别"指它；旧格式的表没有编码，见 [`Self::key`]。
    #[serde(default)]
    pub code: String,
    /// 类别的名称，如"男职工""女职工（原法定 55 岁）"；旧格式的表没有名称，见 [`Self::label`]。
    #[serde(default)]
    pub name: String,
    /// 性别编码（数据字典「性别」）。
    pub gender: String,
    /// 改革前的法定退休年龄：岁。
    pub years: i32,
    /// 改革前的法定退休年龄里不足一年的月数。
    #[serde(default)]
    pub months: i32,
    /// 渐进式延迟：每几个月出生的人，法定退休年龄推迟 1 个月；0 表示不延迟（旧格式的表都是 0）。
    #[serde(default)]
    pub delay_step: i32,
    /// 最多推迟多少个月；0 表示不延迟。
    #[serde(default)]
    pub max_delay: i32,
}

impl RetirementRule {
    /// 这一行的标识：有编码用编码，旧格式的行按"性别-岁-月"现算一个（同一张表里不重复即可）。
    pub fn key(&self) -> String {
        if !self.code.trim().is_empty() {
            return self.code.trim().to_string();
        }
        let months = if self.months > 0 {
            format!("-{}m", self.months)
        } else {
            String::new()
        };
        format!("{}-{}{}", self.gender, self.years, months)
    }

    /// 这一行的名称：没有名称时按性别和岁数现写一个（"female 55 岁"）。
    pub fn label(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        let gender = match self.gender.as_str() {
            "male" => "男",
            "female" => "女",
            other => other,
        };
        if self.months > 0 {
            format!(
                "{gender} {years} 岁 {months} 个月",
                years = self.years,
                months = self.months
            )
        } else {
            format!("{gender} {years} 岁", years = self.years)
        }
    }

    /// 改革前的法定退休年龄，折成月数。
    pub fn original_months(&self) -> i32 {
        self.years * 12 + self.months
    }
}

/// 按退休年龄表里的第一行同性别规则，算改革前的法定退休日期（不含渐进式延迟）。
/// 出生日期加上退休年龄；出生日在月末（如 31 日）而退休当月没那么多天时，取当月最后一天。
///
/// 现行的法定退休日期（含延迟）按人算，见 [`crate::retirement`]；这里只给还没有类别和延迟规则的场合用
/// （单元测试和一些只要"原法定"日期的地方）。
pub fn retirement_date(birth: Date, gender: &str, rules: &[RetirementRule]) -> Option<Date> {
    let rule = rules.iter().find(|rule| rule.gender == gender)?;
    crate::retirement::original_date(birth, rule)
}

/// 名册要用到的字典信息，由调用方按库里的字典提供。
pub trait RosterContext {
    /// 字典取值的名称；查不到时返回编码本身。
    fn dict_name(&self, type_code: &str, code: &str) -> String;
    /// 学历的高低顺序（越小越高），取"最高学历"和同一教育形式下最高的一条用。
    fn level_rank(&self, level_code: &str) -> Option<u32>;
}

/// 一名员工出名册那一行要用的全部材料。
pub struct RosterPerson<'a> {
    pub employee: &'a Employee,
    pub unit_name: &'a str,
    pub department_name: &'a str,
    pub position_name: &'a str,
    pub job_grade: Option<&'a JobGrade>,
    /// 职级通道的名称（管理 / 非管理），通用职级为空。
    pub track_name: Option<&'a str>,
    pub contracts: &'a [Contract],
    pub education: &'a [Education],
    pub qualifications: &'a [Qualification],
    pub departure: Option<&'a Departure>,
    pub early_retirement: Option<&'a EarlyRetirement>,
    /// 内退名册"税前金额"列：这个人现行薪酬标准的每月金额（WP33 起生活费由薪酬标准维护，
    /// 内退信息表上的两个金额只是"办内退时的标准"，不再参与计算）。没有现行标准时是 `None`。
    pub early_retirement_amount_cents: Option<i64>,
    /// 内退名册"税后金额"列：最近一期已封账工资表里算出来的实发；没有已封账的工资表时是 `None`。
    pub early_retirement_net_cents: Option<i64>,
    pub assessments: &'a [Assessment],
}

/// 出名册时的各种设置。
pub struct RosterOptions<'a> {
    /// 截止日，工龄和年龄都算到这一天。
    pub cutoff: Date,
    pub tenure_cutoff: TenureCutoff,
    pub mask: MaskRules,
    /// 是否导出敏感列的完整值（导出完整值要单独勾选、二次确认并记日志）。
    pub reveal_sensitive: bool,
    pub retirement_rules: &'a [RetirementRule],
    /// 延迟退休政策的起始年月（算法定退休日期用）。
    pub policy_start: YearMonth,
    /// 内退名册"距离退休时间"按改革前的法定年龄算；默认按改革后的（含延迟）。
    pub retirement_age_original: bool,
}

impl Default for RosterOptions<'_> {
    fn default() -> Self {
        Self {
            cutoff: crate::clock::today(),
            tenure_cutoff: TenureCutoff::default(),
            mask: MaskRules::default(),
            reveal_sensitive: false,
            retirement_rules: &[],
            policy_start: crate::retirement::CURRENT_POLICY_START,
            retirement_age_original: false,
        }
    }
}

/// 名册的一列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterColumn {
    pub key: &'static str,
    /// 表头文字。
    pub header: String,
    /// 两层表头时上一层合并单元格的文字（内退名册的"内退月生活费"）。
    pub group: Option<&'static str>,
    /// 敏感列：默认掩码，导出完整值要单独勾选。
    pub sensitive: bool,
}

/// 名册的一格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RosterCell {
    Text(String),
    /// 整数（序号、年龄、月数）。
    Integer(i64),
    /// 金额，单位"分"。
    Cents(i64),
}

impl RosterCell {
    pub fn text(value: impl Into<String>) -> Self {
        RosterCell::Text(value.into())
    }

    /// 预览时显示的文字。
    pub fn display(&self) -> String {
        match self {
            RosterCell::Text(text) => text.clone(),
            RosterCell::Integer(number) => number.to_string(),
            RosterCell::Cents(cents) => money::format_cents(*cents),
        }
    }
}

/// 某张名册的列，顺序和表头与现有表格一致。
///
/// 在职名册和未入职名册用同一组列；`group_entry_label` 是「进入上级体系时间」这一列的表头，
/// 各单位的叫法不同，按系统参数填。括号里的说明文字照现有表格原样保留。
pub fn columns(kind: RosterKind, group_entry_label: &str) -> Vec<RosterColumn> {
    let column = |key, header: &str| RosterColumn {
        key,
        header: header.to_string(),
        group: None,
        sensitive: false,
    };
    let sensitive = |key, header: &str| RosterColumn {
        sensitive: true,
        ..column(key, header)
    };
    match kind {
        RosterKind::Active | RosterKind::NotJoined => vec![
            column("seq", "序号"),
            column("department", "部门"),
            column("position", "职务"),
            column("grade", "职级"),
            column("category", "类别"),
            column("name", "姓名"),
            column("gender", "性别"),
            column("ethnicity", "民族"),
            column("native_place", "籍贯"),
            sensitive("id_number", "身份证号"),
            column("birth_date", "出生日期"),
            column("age", "年龄"),
            column("work_start", "参加工作时间"),
            column("tenure", "工龄"),
            column("group_entry", group_entry_label),
            column("company_entry", "进入现公司时间"),
            column("system_tenure", "体系内工作时间"),
            column("political", "政治面貌"),
            column("top_education", "最高学历"),
            column("full_time", "全日制学历学位"),
            column("full_time_school", "毕业院校和专业"),
            column("in_service", "在职学历学位"),
            column("in_service_school", "毕业院校和专业"),
            column("titles", "职称"),
            column("certificates", "职业资格"),
            column("status", "在岗状态 （在岗、内退、待岗）"),
            column("contract_0", "首次签订劳动合同起止时间"),
            column("contract_1", "第一次续签劳动合同起止时间"),
            column("contract_2", "第二次续签劳动合同起止时间"),
            sensitive("address", "联系地址"),
            sensitive("contact", "紧急联系人及联系方式"),
            column("remark", "备注"),
        ],
        RosterKind::Left => vec![
            column("seq", "序号"),
            column("unit", "所在单位"),
            column("department", "部门"),
            column("position", "职务"),
            column("name", "姓名"),
            column("category", "人员类别 （高管、中层、职工）"),
            column(
                "reason",
                "解除合同原因 （辞职、退休、内部调出、外部调出、协商解除、开除、其他）",
            ),
            column("first_contract", "首次签订合同时间"),
            column("leave_date", "解除合同时间"),
            column("assessments", "年内考核情况"),
            sensitive("severance_note", "经济补偿金情况"),
            // 括号照现有表格的原样（右括号是半角），列的位置靠表头文字对应
            sensitive("severance_amount", "经济补偿金具体金额（单位：元)"),
            column("remark", "备注"),
        ],
        RosterKind::EarlyRetired => {
            let grouped = |key, header: &str| RosterColumn {
                header: header.to_string(),
                group: Some("内退月生活费"),
                sensitive: true,
                ..column(key, "")
            };
            vec![
                column("seq", "序号"),
                column("unit", "所在单位"),
                column("department", "部门"),
                column("position", "职务"),
                column("name", "姓名"),
                column("start_date", "内退时间"),
                column("months_to_retirement", "距离原法定退休时间 （？个月）"),
                grouped("allowance_before_tax", "税前金额"),
                grouped("allowance_after_tax", "税后金额"),
                column("remark", "备注"),
            ]
        }
    }
}

/// 员工的从表记录（合同、教育背景等）在名册里共用的两点：是否作废、录入先后。
trait SubRecord {
    fn is_voided(&self) -> bool;
    fn recorded_order(&self) -> i64;
}

macro_rules! impl_sub_record {
    ($($ty:ty),* $(,)?) => {
        $(
            impl SubRecord for $ty {
                fn is_voided(&self) -> bool {
                    self.voided
                }

                fn recorded_order(&self) -> i64 {
                    self.id.0
                }
            }
        )*
    };
}

impl_sub_record!(Assessment, Contract, Education, Qualification);

/// 去掉作废的记录，按录入先后排好。
fn live_sorted<T: SubRecord>(records: &[T]) -> Vec<&T> {
    let mut live: Vec<&T> = records
        .iter()
        .filter(|record| !record.is_voided())
        .collect();
    live.sort_by_key(|record| record.recorded_order());
    live
}

fn month_text(month: Option<YearMonth>) -> String {
    month.map_or_else(String::new, YearMonth::display_dot)
}

fn day_text(date: Option<Date>) -> String {
    date.map_or_else(String::new, dates::format_day)
}

/// 合同起止的文字：`2020-01-01--2022-12-31`、`2020-01-01--无固定期限`；
/// 只登记了签订时间的历史合同写成 `2018-03-01--结束日期未登记`。
pub fn contract_text(contract: &Contract) -> String {
    let start = dates::format_day(contract.start_date);
    match contract.end_date {
        Some(end) => format!("{start}--{}", dates::format_day(end)),
        None if contract.is_open_ended() => format!("{start}--无固定期限"),
        None => format!("{start}--结束日期未登记"),
    }
}

/// 同一种教育形式下最高的那条记录；分不出高低的按录入先后取第一条。
fn best_education<'a>(
    person: &RosterPerson<'a>,
    ctx: &dyn RosterContext,
    kind: &str,
) -> Option<&'a Education> {
    live_sorted(person.education)
        .into_iter()
        .filter(|record| record.kind == kind)
        .min_by_key(|record| {
            // 分不出高低的排到最后，再按录入先后
            let rank = record
                .level
                .as_deref()
                .and_then(|level| ctx.level_rank(level));
            (rank.unwrap_or(u32::MAX), record.id.0)
        })
}

/// 学历和学位用"/"连起来，例如 `大学本科/经济学学士`；缺一项时只写另一项。
fn level_degree_text(ctx: &dyn RosterContext, record: &Education) -> String {
    let level = record
        .level
        .as_deref()
        .map(|code| ctx.dict_name(dict::EDUCATION_LEVEL, code));
    let degree = record
        .degree
        .as_deref()
        .map(|code| ctx.dict_name(dict::DEGREE, code));
    [level, degree]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("/")
}

/// 毕业院校和专业用空格分开。
fn school_major_text(record: &Education) -> String {
    [record.school.trim(), record.major.trim()]
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ")
}

/// 全部教育经历里学历最高的那个名称。
fn top_education(person: &RosterPerson, ctx: &dyn RosterContext) -> String {
    live_sorted(person.education)
        .into_iter()
        .filter_map(|record| {
            let level = record.level.as_deref()?;
            Some((record, ctx.level_rank(level)?))
        })
        .min_by_key(|(record, rank)| (*rank, record.id.0))
        .and_then(|(record, _)| record.level.as_deref())
        .map(|code| ctx.dict_name(dict::EDUCATION_LEVEL, code))
        .unwrap_or_default()
}

/// 某一类（职称 / 职业资格）的名称，顿号分开。
fn qualifications_text(person: &RosterPerson, kind: &str) -> String {
    live_sorted(person.qualifications)
        .into_iter()
        .filter(|record| record.kind == kind)
        .map(|record| record.name.trim())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join("、")
}

/// 离职当年和上一年度的考核，写成 `2025年合格；2026年优秀`（按年度先后，等次用字典里的名称）。
pub fn assessment_text(
    assessments: &[Assessment],
    leave_year: i16,
    ctx: &dyn RosterContext,
) -> String {
    let mut years: Vec<i16> = live_sorted(assessments)
        .into_iter()
        .map(|record| record.year)
        .filter(|year| *year == leave_year - 1 || *year == leave_year)
        .collect();
    years.sort_unstable();
    years.dedup();
    years
        .iter()
        .map(|year| {
            let grades: Vec<String> = live_sorted(assessments)
                .into_iter()
                .filter(|record| record.year == *year)
                .map(|record| ctx.dict_name(dict::ASSESSMENT_GRADE, &record.grade_code))
                .collect();
            format!("{year}年{}", grades.join("、"))
        })
        .collect::<Vec<_>>()
        .join("；")
}

/// 金额格：有金额、勾选了导出完整值才是数字；没勾选写 `***`；没登记留空。
fn amount_cell(cents: Option<i64>, reveal: bool) -> RosterCell {
    match (cents, reveal) {
        (Some(cents), true) => RosterCell::Cents(cents),
        (Some(_), false) => RosterCell::text("***"),
        (None, _) => RosterCell::text(String::new()),
    }
}

/// 把一名员工变成名册上的一行。`seq` 是序号；行里的格子和 [`columns`] 一一对应。
pub fn build_row(
    kind: RosterKind,
    person: &RosterPerson,
    ctx: &dyn RosterContext,
    options: &RosterOptions,
    seq: u32,
) -> Vec<RosterCell> {
    use RosterCell::{Integer, Text};
    let input = &person.employee.input;
    // 敏感列默认掩码；勾选了"导出完整值"才写全。没填内容的留空，不打掩码
    let masked = |text: &str, masked_text: String| {
        if text.trim().is_empty() {
            Text(String::new())
        } else if options.reveal_sensitive {
            Text(text.trim().to_string())
        } else {
            Text(masked_text)
        }
    };
    let name = |type_code: &str, code: &str| Text(ctx.dict_name(type_code, code));
    let option_name = |type_code: &str, code: &Option<String>| {
        Text(
            code.as_deref()
                .map_or_else(String::new, |code| ctx.dict_name(type_code, code)),
        )
    };
    let tenure = |start: Option<YearMonth>| {
        Text(start.map_or_else(String::new, |start| {
            tenure_months(start, options.cutoff, options.tenure_cutoff).to_string()
        }))
    };
    let grade = person
        .job_grade
        .map_or_else(String::new, |grade| match person.track_name {
            Some(track) if !track.is_empty() => format!("{}（{track}）", grade.code),
            _ => grade.code.clone(),
        });

    match kind {
        RosterKind::Active | RosterKind::NotJoined => {
            let contracts = live_sorted(person.contracts);
            let contract_cell = |ix: usize| {
                Text(
                    contracts
                        .get(ix)
                        .map_or_else(String::new, |contract| contract_text(contract)),
                )
            };
            // 现有表格只有三列合同，续签次数更多的在备注里说明
            let extra = contracts.len().saturating_sub(3);
            let remark = if extra == 0 {
                input.remark.clone()
            } else if input.remark.trim().is_empty() {
                format!("另有 {extra} 次续签合同，详见系统")
            } else {
                format!("{}；另有 {extra} 次续签合同，详见系统", input.remark.trim())
            };
            let contact = [
                input.emergency_contact_name.trim(),
                input.emergency_contact_phone.trim(),
            ]
            .iter()
            .filter(|part| !part.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
            let full_time = best_education(person, ctx, education_mode::FULL_TIME);
            let in_service = best_education(person, ctx, education_mode::IN_SERVICE);
            let degree_cell = |record: Option<&Education>| {
                Text(record.map_or_else(String::new, |record| level_degree_text(ctx, record)))
            };
            let school_cell = |record: Option<&Education>| {
                Text(record.map_or_else(String::new, school_major_text))
            };
            vec![
                Integer(i64::from(seq)),
                Text(person.department_name.to_string()),
                Text(person.position_name.to_string()),
                Text(grade),
                name(
                    dict::PERSON_CATEGORY,
                    input.category_code.as_deref().unwrap_or_default(),
                ),
                Text(input.name.clone()),
                option_name(dict::GENDER, &input.gender),
                option_name(dict::ETHNICITY, &input.ethnicity),
                Text(input.native_place.clone()),
                masked(&input.id_number, options.mask.mask_id(&input.id_number)),
                Text(day_text(input.birth_date)),
                Integer(
                    input
                        .birth_date
                        .and_then(|birth| age_at(birth, options.cutoff))
                        .map_or(0, i64::from),
                ),
                Text(month_text(input.work_start_date)),
                tenure(input.work_start_date),
                Text(month_text(input.group_entry_date)),
                Text(day_text(input.company_entry_date)),
                tenure(input.group_entry_date),
                option_name(dict::POLITICAL_STATUS, &input.political_status),
                Text(top_education(person, ctx)),
                degree_cell(full_time),
                school_cell(full_time),
                degree_cell(in_service),
                school_cell(in_service),
                Text(qualifications_text(person, qualification_kind::TITLE)),
                Text(qualifications_text(person, qualification_kind::CERTIFICATE)),
                name(dict::EMPLOYMENT_STATUS, &input.employment_status),
                contract_cell(0),
                contract_cell(1),
                contract_cell(2),
                masked(&input.address, options.mask.mask_address(&input.address)),
                masked(&contact, options.mask.mask_phone(&contact)),
                Text(remark),
            ]
        }
        RosterKind::Left => {
            let departure = person.departure.filter(|record| !record.voided);
            let first_contract = live_sorted(person.contracts)
                .first()
                .map(|contract| dates::format_day(contract.start_date));
            let assessments = departure.map_or_else(String::new, |departure| {
                assessment_text(person.assessments, departure.leave_date.year(), ctx)
            });
            let note = departure.map_or_else(String::new, |departure| {
                departure.severance_note.trim().to_string()
            });
            vec![
                Integer(i64::from(seq)),
                Text(person.unit_name.to_string()),
                Text(person.department_name.to_string()),
                Text(person.position_name.to_string()),
                Text(input.name.clone()),
                name(
                    dict::PERSON_CATEGORY,
                    input.category_code.as_deref().unwrap_or_default(),
                ),
                Text(departure.map_or_else(String::new, |departure| {
                    ctx.dict_name(dict::DEPARTURE_REASON, &departure.reason)
                })),
                Text(first_contract.unwrap_or_default()),
                Text(departure.map_or_else(String::new, |departure| {
                    dates::format_day(departure.leave_date)
                })),
                Text(assessments),
                masked(&note, "***".to_string()),
                amount_cell(
                    departure.and_then(|departure| departure.severance_amount_cents),
                    options.reveal_sensitive,
                ),
                Text(input.remark.clone()),
            ]
        }
        RosterKind::EarlyRetired => {
            let early = person.early_retirement.filter(|record| !record.voided);
            // 距离退休还有多少个月：按这个人的退休年龄类别（没设置时按性别估算的那一行）算，
            // 改革前还是改革后的法定年龄由参数决定；表头沿用现有表格的写法
            let months = input.birth_date.and_then(|birth| {
                let (rule, _) = crate::retirement::resolve_rule(
                    input.retirement_category.as_deref(),
                    birth,
                    input.gender.as_deref(),
                    options.retirement_rules,
                    options.policy_start,
                )?;
                let dates = crate::retirement::dates(birth, rule, options.policy_start)?;
                let retire_on = if options.retirement_age_original {
                    dates.original_on
                } else {
                    dates.statutory_on
                };
                Some(YearMonth::of(options.cutoff).months_until(YearMonth::of(retire_on)))
            });
            vec![
                Integer(i64::from(seq)),
                Text(person.unit_name.to_string()),
                Text(person.department_name.to_string()),
                Text(person.position_name.to_string()),
                Text(input.name.clone()),
                Text(early.map_or_else(String::new, |early| dates::format_day(early.start_date))),
                match months {
                    Some(months) => Integer(i64::from(months)),
                    None => Text(String::new()),
                },
                // 两个金额不再读内退信息表：税前是现行薪酬标准的每月金额，税后是最近一期已封账
                // 工资表的实发，都由服务层从外面传进来（WP33）
                amount_cell(
                    person.early_retirement_amount_cents,
                    options.reveal_sensitive,
                ),
                amount_cell(person.early_retirement_net_cents, options.reveal_sensitive),
                Text(input.remark.clone()),
            ]
        }
    }
}

/// 把模板里的占位符换掉：`{company}`、`{short}`、`{roster}`、`{date}`、`{period}`、`{yyyymmdd}`。
pub fn render_template(template: &str, values: &[(&str, &str)]) -> String {
    values
        .iter()
        .fold(template.to_string(), |text, (key, value)| {
            text.replace(&format!("{{{key}}}"), value)
        })
}

/// 标题里的截止日：`2026年12月18日`。
pub fn date_value(date: Date) -> String {
    dates::format_day_chinese(date)
}

/// 标题里的统计期间：同一年写成 `2026年1月—9月`，跨年写成 `2025年10月—2026年3月`。
pub fn period_value(start: Date, end: Date) -> String {
    if start.year() == end.year() {
        format!("{}年{}月—{}月", start.year(), start.month(), end.month())
    } else {
        format!(
            "{}年{}月—{}年{}月",
            start.year(),
            start.month(),
            end.year(),
            end.month()
        )
    }
}

/// `YYYYMMDD`，文件名里的日期不带分隔符。
pub fn compact_date(date: Date) -> String {
    format!("{}{:02}{:02}", date.year(), date.month(), date.day())
}

/// 名册文件名：按系统参数里的规则（默认 `{short}{roster}{yyyymmdd}`）生成，不含扩展名。
pub fn file_name(kind: RosterKind, short_name: &str, rule: &str, date: Date) -> String {
    let compact = compact_date(date);
    render_template(
        rule,
        &[
            ("short", short_name),
            ("roster", kind.name()),
            ("yyyymmdd", &compact),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EmployeeInput, ItemAttrs, ItemStatus, JobGradeId, RecordId, UnitId};

    /// 编造的测试数据用的字典名称。
    struct FakeContext;

    impl RosterContext for FakeContext {
        fn dict_name(&self, _type_code: &str, code: &str) -> String {
            match code {
                "male" => "男",
                "han" => "汉族",
                "member" => "中共党员",
                "staff" => "员工",
                "on_duty" => "在岗",
                "left" => "离职",
                "early_retired" => "内退",
                "resign" => "辞职",
                "bachelor" => "大学本科",
                "master" => "硕士研究生",
                "econ_bachelor" => "经济学学士",
                "mgmt_master" => "管理学硕士",
                _ => code,
            }
            .to_string()
        }

        fn level_rank(&self, level_code: &str) -> Option<u32> {
            match level_code {
                "master" => Some(2),
                "bachelor" => Some(4),
                _ => None,
            }
        }
    }

    fn date(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("测试日期有效")
    }

    fn ym(year: i16, month: i8) -> YearMonth {
        YearMonth::new(year, month).expect("测试月份有效")
    }

    fn retirement(gender: &str, years: i32, months: i32) -> RetirementRule {
        RetirementRule {
            gender: gender.to_string(),
            years,
            months,
            ..RetirementRule::default()
        }
    }

    /// 编造的测试员工：1988 年出生，2010 年参加工作。
    fn input(employment_status: &str) -> EmployeeInput {
        EmployeeInput {
            employee_no: "20260007".to_string(),
            unit_id: Some(UnitId(1)),
            name: "测试甲".to_string(),
            gender: Some("male".to_string()),
            ethnicity: Some("han".to_string()),
            native_place: "江苏南京".to_string(),
            birth_date: Some(date(1988, 4, 12)),
            id_number: "320102198804120016".to_string(),
            political_status: Some("member".to_string()),
            work_start_date: Some(ym(2010, 5)),
            group_entry_date: Some(ym(2014, 9)),
            company_entry_date: Some(date(2022, 3, 15)),
            category_code: Some("staff".to_string()),
            employment_status: employment_status.to_string(),
            address: "某市某区示例路 11 号".to_string(),
            emergency_contact_name: "李某某".to_string(),
            emergency_contact_phone: "13800001111".to_string(),
            ..EmployeeInput::default()
        }
    }

    fn grade() -> JobGrade {
        JobGrade {
            id: JobGradeId(1),
            code: "R7".to_string(),
            name: "R7".to_string(),
            track: Some("management".to_string()),
            sort_order: 7,
            status: ItemStatus::Active,
        }
    }

    fn contract(seq: u32, start: Date, end: Option<Date>) -> Contract {
        Contract {
            id: RecordId(i64::from(seq)),
            employee_id: crate::model::EmployeeId(1),
            seq,
            contract_type: if end.is_some() {
                crate::model::codes::contract_type::FIXED.to_string()
            } else {
                crate::model::codes::contract_type::OPEN_ENDED.to_string()
            },
            start_date: start,
            end_date: end,
            voided: false,
        }
    }

    fn education(
        id: i64,
        kind: &str,
        level: Option<&str>,
        degree: Option<&str>,
        school: &str,
        major: &str,
    ) -> Education {
        Education {
            id: RecordId(id),
            employee_id: crate::model::EmployeeId(1),
            kind: kind.to_string(),
            level: level.map(str::to_string),
            degree: degree.map(str::to_string),
            school: school.to_string(),
            major: major.to_string(),
            voided: false,
        }
    }

    fn qualification(id: i64, kind: &str, name: &str) -> Qualification {
        Qualification {
            id: RecordId(id),
            employee_id: crate::model::EmployeeId(1),
            kind: kind.to_string(),
            name: name.to_string(),
            level: None,
            obtained_date: None,
            expiry_date: None,
            voided: false,
        }
    }

    fn assessment(year: i16, grade_code: &str) -> Assessment {
        Assessment {
            id: RecordId(i64::from(year)),
            employee_id: crate::model::EmployeeId(1),
            year,
            grade_code: grade_code.to_string(),
            voided: false,
        }
    }

    fn options_at_cutoff<'a>(retirement_rules: &'a [RetirementRule]) -> RosterOptions<'a> {
        RosterOptions {
            cutoff: date(2026, 12, 18),
            retirement_rules,
            ..RosterOptions::default()
        }
    }

    fn texts(row: &[RosterCell]) -> Vec<String> {
        row.iter().map(RosterCell::display).collect()
    }

    /// 在职名册的测试材料：两段合同、全日制本科加在职硕士、职称和资格各一项。
    fn active_row(reveal_sensitive: bool) -> Vec<String> {
        let employee = Employee::new(input(status::ON_DUTY));
        let grade = grade();
        let contracts = vec![
            contract(0, date(2022, 3, 15), Some(date(2025, 3, 14))),
            contract(1, date(2025, 3, 15), Some(date(2028, 3, 14))),
        ];
        let education = vec![
            education(
                1,
                education_mode::FULL_TIME,
                Some("bachelor"),
                Some("econ_bachelor"),
                "示例大学",
                "金融学",
            ),
            education(
                2,
                education_mode::IN_SERVICE,
                Some("master"),
                Some("mgmt_master"),
                "示例财经大学",
                "会计学",
            ),
        ];
        let qualifications = vec![
            qualification(1, qualification_kind::TITLE, "高级会计师"),
            qualification(2, qualification_kind::CERTIFICATE, "注册会计师"),
        ];
        let person = RosterPerson {
            employee: &employee,
            unit_name: "示例单位",
            department_name: "财务部",
            position_name: "部门经理",
            job_grade: Some(&grade),
            track_name: Some("管理"),
            contracts: &contracts,
            education: &education,
            qualifications: &qualifications,
            departure: None,
            early_retirement: None,
            early_retirement_amount_cents: None,
            early_retirement_net_cents: None,
            assessments: &[],
        };
        let options = RosterOptions {
            reveal_sensitive,
            ..options_at_cutoff(&[])
        };
        texts(&build_row(
            RosterKind::Active,
            &person,
            &FakeContext,
            &options,
            7,
        ))
    }

    #[test]
    fn default_rules_match_the_confirmed_reading() {
        let rules = RosterRules::default_rules();
        assert!(rules.counts_as_active(status::ON_DUTY));
        assert!(rules.counts_as_active(status::STANDBY));
        assert!(!rules.counts_as_active(status::EARLY_RETIRED));
        assert_eq!(rules.roster_of(status::ON_DUTY), Some(RosterKind::Active));
        assert_eq!(rules.roster_of(status::STANDBY), Some(RosterKind::Active));
        assert_eq!(
            rules.roster_of(status::EARLY_RETIRED),
            Some(RosterKind::EarlyRetired)
        );
        assert_eq!(
            rules.roster_of(status::NOT_JOINED),
            Some(RosterKind::NotJoined)
        );
        assert_eq!(rules.roster_of(status::LEFT), Some(RosterKind::Left));
        assert_eq!(rules.rule("使用者新加的"), None);
        assert_eq!(
            rules.statuses_for(RosterKind::Active),
            vec![status::ON_DUTY.to_string(), status::STANDBY.to_string()]
        );
    }

    #[test]
    fn rules_can_be_read_from_dictionary_items() {
        let item = |code: &str, counts: Option<bool>, roster: Option<RosterKind>| DictItem {
            type_code: dict::EMPLOYMENT_STATUS.to_string(),
            code: code.to_string(),
            name: code.to_string(),
            sort_order: 0,
            description: String::new(),
            enabled: true,
            attrs: ItemAttrs {
                counts_as_active: counts,
                roster,
                pay: None,
            },
            builtin: false,
            reference_count: 0,
        };
        // 字典是空的时候全部按默认补
        let rules = RosterRules::from_dict_items(&[]);
        assert_eq!(rules, RosterRules::default_rules());
        // 使用者改了在岗状态的口径，按字典来；没出现的待岗按默认
        let rules = RosterRules::from_dict_items(&[item(
            status::ON_DUTY,
            Some(false),
            Some(RosterKind::Left),
        )]);
        assert!(!rules.counts_as_active(status::ON_DUTY));
        assert_eq!(rules.roster_of(status::ON_DUTY), Some(RosterKind::Left));
        assert_eq!(rules.roster_of(status::STANDBY), Some(RosterKind::Active));
        // 没挂属性的在岗状态也按默认
        let rules = RosterRules::from_dict_items(&[item(status::STANDBY, None, None)]);
        assert_eq!(rules.roster_of(status::STANDBY), Some(RosterKind::Active));
        assert!(rules.counts_as_active(status::STANDBY));
        // 使用者新加、但还没挂属性的状态没有口径
        let rules = RosterRules::from_dict_items(&[item("seconded", Some(true), None)]);
        assert_eq!(rules.rule("seconded"), None);
    }

    #[test]
    fn retirement_date_lands_on_the_birthday_or_the_month_end() {
        let rules = [retirement("male", 60, 0), retirement("female", 55, 3)];
        assert_eq!(
            retirement_date(date(1988, 4, 12), "male", &rules),
            Some(date(2048, 4, 12))
        );
        // 带月数的退休年龄
        assert_eq!(
            retirement_date(date(1988, 4, 12), "female", &rules),
            Some(date(2043, 7, 12))
        );
        // 1 月 31 日出生，退休当月是 2 月：取当月最后一天（闰年）
        assert_eq!(
            retirement_date(date(2000, 1, 31), "male", &[retirement("male", 1, 1)]),
            Some(date(2001, 2, 28))
        );
        assert_eq!(
            retirement_date(date(2000, 1, 31), "male", &[retirement("male", 4, 1)]),
            Some(date(2004, 2, 29))
        );
        // 表里没有这个性别就算不出来
        assert_eq!(retirement_date(date(1988, 4, 12), "unknown", &rules), None);
    }

    #[test]
    fn early_retired_months_follow_the_policy_and_the_person_s_category() {
        // 1988-04-12 出生的男职工，内退；截止到 2026-12-18
        let mut data = input(status::EARLY_RETIRED);
        let employee = Employee::new(data.clone());
        let person = RosterPerson {
            employee: &employee,
            unit_name: "示例单位",
            department_name: "财务部",
            position_name: "部门经理",
            job_grade: None,
            track_name: None,
            contracts: &[],
            education: &[],
            qualifications: &[],
            departure: None,
            early_retirement: None,
            early_retirement_amount_cents: None,
            early_retirement_net_cents: None,
            assessments: &[],
        };
        let policy = crate::retirement::current_policy_rules();
        let options = |original: bool| RosterOptions {
            cutoff: date(2026, 12, 18),
            retirement_rules: &policy,
            retirement_age_original: original,
            ..RosterOptions::default()
        };
        let months = |person: &RosterPerson, options: &RosterOptions| {
            texts(&build_row(
                RosterKind::EarlyRetired,
                person,
                &FakeContext,
                options,
                1,
            ))[6]
                .clone()
        };
        // 默认按改革后的法定年龄：63 岁，2051-04-12 退休，292 个月
        assert_eq!(months(&person, &options(false)), "292");
        // 参数选了"改革前"：60 岁，2048-04-12 退休，256 个月
        assert_eq!(months(&person, &options(true)), "256");
        // 明确设置了类别"原 50 岁的女职工"：按那一行算（55 岁，2043-04-12，196 个月），不看性别
        data.retirement_category = Some("female_50".to_string());
        let employee = Employee::new(data);
        let person = RosterPerson {
            employee: &employee,
            ..person
        };
        assert_eq!(months(&person, &options(false)), "196");
    }

    #[test]
    fn active_roster_row_is_calculated_at_the_cutoff() {
        let row = active_row(false);
        assert_eq!(
            row.len(),
            columns(RosterKind::Active, "进入上级体系时间").len()
        );
        let expected = [
            "7",
            "财务部",
            "部门经理",
            "R7（管理）",
            "员工",
            "测试甲",
            "男",
            "汉族",
            "江苏南京",
            // 身份证号默认掩码
            "320102********0016",
            "1988-04-12",
            "38",
            "2010.05",
            // 工龄截止到上月末（2026-11）
            "16年零6个月",
            "2014.09",
            "2022-03-15",
            "12年零2个月",
            "中共党员",
            // 最高学历取两条里高的那条
            "硕士研究生",
            "大学本科/经济学学士",
            "示例大学 金融学",
            "硕士研究生/管理学硕士",
            "示例财经大学 会计学",
            "高级会计师",
            "注册会计师",
            "在岗",
            "2022-03-15--2025-03-14",
            "2025-03-15--2028-03-14",
            "",
            // 地址只留前 6 个字；联系人整格按电话的规则掩码，只留后 4 位
            "某市某区示例******",
            "***********1111",
            "",
        ];
        assert_eq!(row, expected);
    }

    #[test]
    fn sensitive_columns_are_masked_unless_reveal_is_checked() {
        let masked = active_row(false);
        let revealed = active_row(true);
        assert_eq!(revealed[9], "320102198804120016");
        assert_eq!(revealed[29], "某市某区示例路 11 号");
        assert_eq!(revealed[30], "李某某 13800001111");
        // 除敏感列外其余完全一样
        for (ix, (masked, revealed)) in masked.iter().zip(&revealed).enumerate() {
            if ![9, 29, 30].contains(&ix) {
                assert_eq!(masked, revealed, "第 {ix} 格");
            }
        }
        let sensitive_keys: Vec<_> = columns(RosterKind::Active, "进入上级体系时间")
            .iter()
            .filter(|column| column.sensitive)
            .map(|column| column.key)
            .collect();
        assert_eq!(sensitive_keys, ["id_number", "address", "contact"]);
    }

    #[test]
    fn more_than_three_contracts_are_noted_in_the_remark() {
        let employee = Employee::new(input(status::ON_DUTY));
        let contracts = vec![
            contract(0, date(2016, 1, 1), Some(date(2018, 12, 31))),
            contract(1, date(2019, 1, 1), Some(date(2020, 12, 31))),
            // 录入顺序和签订顺序不一致时按签订次数排
            contract(3, date(2023, 1, 1), None),
            contract(2, date(2021, 1, 1), Some(date(2022, 12, 31))),
        ];
        let person = RosterPerson {
            employee: &employee,
            unit_name: "示例单位",
            department_name: "财务部",
            position_name: "部门经理",
            job_grade: None,
            track_name: None,
            contracts: &contracts,
            education: &[],
            qualifications: &[],
            departure: None,
            early_retirement: None,
            early_retirement_amount_cents: None,
            early_retirement_net_cents: None,
            assessments: &[],
        };
        let options = options_at_cutoff(&[]);
        let row = texts(&build_row(
            RosterKind::Active,
            &person,
            &FakeContext,
            &options,
            1,
        ));
        assert_eq!(row[3], "", "没有职级");
        assert_eq!(row[26], "2016-01-01--2018-12-31");
        assert_eq!(row[27], "2019-01-01--2020-12-31");
        assert_eq!(row[28], "2021-01-01--2022-12-31");
        assert_eq!(row[31], "另有 1 次续签合同，详见系统");
    }

    #[test]
    fn contract_text_marks_open_ended_contracts() {
        let open = contract(0, date(2020, 1, 1), None);
        assert_eq!(contract_text(&open), "2020-01-01--无固定期限");
    }

    #[test]
    fn left_roster_row_shows_reason_assessments_and_severance() {
        let employee = Employee::new(input(status::LEFT));
        let contracts = vec![contract(0, date(2022, 3, 15), Some(date(2025, 3, 14)))];
        let departure = Departure {
            id: RecordId(1),
            employee_id: crate::model::EmployeeId(1),
            leave_date: date(2026, 9, 30),
            reason: "resign".to_string(),
            severance_note: "按工作年限支付".to_string(),
            severance_amount_cents: Some(3_650_000),
            voided: false,
        };
        // 只有离职当年和上一年度的考核进名册；作废的不算
        let mut assessments = vec![
            assessment(2024, "合格"),
            assessment(2025, "合格"),
            assessment(2026, "优秀"),
        ];
        assessments[0].voided = true;
        // 离职记录作废后的那份材料，下面接着用
        let mut voided_departure = departure.clone();
        voided_departure.voided = true;
        let person = RosterPerson {
            employee: &employee,
            unit_name: "示例单位",
            department_name: "财务部",
            position_name: "部门经理",
            job_grade: Some(&grade()),
            track_name: None,
            contracts: &contracts,
            education: &[],
            qualifications: &[],
            departure: Some(&departure),
            early_retirement: None,
            early_retirement_amount_cents: None,
            early_retirement_net_cents: None,
            assessments: &assessments,
        };
        let options = options_at_cutoff(&[]);
        let masked = build_row(RosterKind::Left, &person, &FakeContext, &options, 3);
        assert_eq!(
            masked.len(),
            columns(RosterKind::Left, "进入上级体系时间").len()
        );
        let expected = [
            "3",
            "示例单位",
            "财务部",
            "部门经理",
            "测试甲",
            "员工",
            "辞职",
            "2022-03-15",
            "2026-09-30",
            "2025年合格；2026年优秀",
            "***",
            "***",
            "",
        ];
        assert_eq!(texts(&masked), expected);
        let options = RosterOptions {
            reveal_sensitive: true,
            ..options_at_cutoff(&[])
        };
        let revealed = build_row(RosterKind::Left, &person, &FakeContext, &options, 3);
        assert_eq!(revealed[10], RosterCell::text("按工作年限支付"));
        // 金额是数字格，单位"分"
        assert_eq!(revealed[11], RosterCell::Cents(3_650_000));
        assert_eq!(revealed[11].display(), "36,500.00");
        // 离职记录作废后，离职相关的格子全部留空
        let person = RosterPerson {
            departure: Some(&voided_departure),
            ..person
        };
        let row = texts(&build_row(
            RosterKind::Left,
            &person,
            &FakeContext,
            &options_at_cutoff(&[]),
            3,
        ));
        assert_eq!(&row[6..10], ["", "2022-03-15", "", ""]);
        assert_eq!(&row[10..12], ["", ""]);
    }

    #[test]
    fn early_retired_roster_row_shows_allowances_and_months() {
        let employee = Employee::new(input(status::EARLY_RETIRED));
        let early = EarlyRetirement {
            id: RecordId(1),
            employee_id: crate::model::EmployeeId(1),
            start_date: date(2024, 5, 1),
            // 内退信息表上的两个金额只是"办内退时的标准"（WP33 起名册不再读它们）：
            // 故意给一个和下面外面传进来的不同的数，证明名册读的是外面传的那份
            allowance_before_tax_cents: Some(420_000),
            allowance_after_tax_cents: Some(410_000),
            voided: false,
        };
        // 名册的两个金额从外面传：税前是现行薪酬标准的每月金额，税后是最近一期已封账工资表的实发
        let person = RosterPerson {
            employee: &employee,
            unit_name: "示例单位",
            department_name: "财务部",
            position_name: "部门经理",
            job_grade: None,
            track_name: None,
            contracts: &[],
            education: &[],
            qualifications: &[],
            departure: None,
            early_retirement: Some(&early),
            early_retirement_amount_cents: Some(380_000),
            early_retirement_net_cents: Some(310_000),
            assessments: &[],
        };
        let rules = [retirement("male", 60, 0)];
        let masked = build_row(
            RosterKind::EarlyRetired,
            &person,
            &FakeContext,
            &options_at_cutoff(&rules),
            2,
        );
        assert_eq!(
            masked.len(),
            columns(RosterKind::EarlyRetired, "进入上级体系时间").len()
        );
        // 1988-04-12 出生，2048-04-12 退休；截止到 2026-12-18 是 256 个月
        let expected = [
            "2",
            "示例单位",
            "财务部",
            "部门经理",
            "测试甲",
            "2024-05-01",
            "256",
            "***",
            "***",
            "",
        ];
        assert_eq!(texts(&masked), expected);
        let options = RosterOptions {
            reveal_sensitive: true,
            ..options_at_cutoff(&rules)
        };
        let revealed = build_row(RosterKind::EarlyRetired, &person, &FakeContext, &options, 2);
        assert_eq!(revealed[7], RosterCell::Cents(380_000));
        assert_eq!(revealed[7].display(), "3,800.00");
        assert_eq!(revealed[8], RosterCell::Cents(310_000));
        // 没录退休年龄表时月数留空
        let row = texts(&build_row(
            RosterKind::EarlyRetired,
            &person,
            &FakeContext,
            &options_at_cutoff(&[]),
            2,
        ));
        assert_eq!(row[6], "");
        // 两笔数都没有时（升级前登记的内退、还没有工资表），两列留空
        let without = RosterPerson {
            early_retirement_amount_cents: None,
            early_retirement_net_cents: None,
            ..person
        };
        let empty = texts(&build_row(
            RosterKind::EarlyRetired,
            &without,
            &FakeContext,
            &options,
            2,
        ));
        assert_eq!(&empty[7..9], ["", ""]);
    }

    #[test]
    fn columns_follow_the_existing_sheets() {
        let active = columns(RosterKind::Active, "进入上级体系时间");
        assert_eq!(active.len(), 32);
        // 「进入上级体系时间」的表头按参数填
        assert_eq!(active[14].header, "进入上级体系时间");
        assert_eq!(active[14].key, "group_entry");
        let custom = columns(RosterKind::NotJoined, "自定义的表头");
        assert_eq!(custom[14].header, "自定义的表头");
        assert_eq!(custom[25].header, "在岗状态 （在岗、内退、待岗）");
        let left = columns(RosterKind::Left, "进入上级体系时间");
        assert_eq!(left.len(), 13);
        assert_eq!(
            left[6].header,
            "解除合同原因 （辞职、退休、内部调出、外部调出、协商解除、开除、其他）"
        );
        let early = columns(RosterKind::EarlyRetired, "进入上级体系时间");
        assert_eq!(early.len(), 10);
        // 内退月生活费是两层表头：上一层合并，下层分税前、税后
        assert_eq!(early[7].group, Some("内退月生活费"));
        assert_eq!(early[7].header, "税前金额");
        assert_eq!(early[8].header, "税后金额");
        assert_eq!(early[6].group, None);
    }

    #[test]
    fn templates_periods_and_file_names() {
        let title = render_template(
            "{company}在职人员名册（截止{date}）",
            &[
                ("company", "示例公司"),
                ("date", &date_value(date(2026, 12, 18))),
            ],
        );
        assert_eq!(title, "示例公司在职人员名册（截止2026年12月18日）");
        // 认不出的占位符原样留着，免得悄悄变成空白
        assert_eq!(render_template("{unknown}名册", &[]), "{unknown}名册");
        assert_eq!(
            period_value(date(2026, 1, 1), date(2026, 9, 30)),
            "2026年1月—9月"
        );
        assert_eq!(
            period_value(date(2025, 10, 1), date(2026, 3, 31)),
            "2025年10月—2026年3月"
        );
        assert_eq!(compact_date(date(2026, 12, 18)), "20261218");
        assert_eq!(
            file_name(
                RosterKind::Active,
                "示例",
                "{short}{roster}{yyyymmdd}",
                date(2026, 12, 18)
            ),
            "示例在职人员名册20261218"
        );
    }
}
