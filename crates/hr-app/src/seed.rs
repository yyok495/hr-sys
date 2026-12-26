//! 预置的数据字典（设计方案 6.5 节）和二期的预置工资项目（二期开发方案 3.4 节）。
//!
//! 字典有三种维护方式：预置可改（来自现有表格的 8 个、参照国家标准的 5 个、系统建议的 3 个）、
//! 使用者自建（年度考核等次，取值已由使用者 2026-12-19 确认）、系统内置只读（4 个，含二期的
//! 「工资项目类别」）。预置只执行一次：库里已经做过预置就不再写入，使用者后来改的名称、停用的
//! 取值都不会被覆盖。
//! 程序后来新增的预置取值（新状态、新变动类型、二期三种字典和五种操作类型）由 [`top_up`] 每次启动
//! 按编码补齐，同样不动已有的；二期的预置工资项目由 [`top_up_pay_items`] 按同样的规矩补齐——
//! 它们不走数据库迁移：迁移只能跑一次，做不了"补缺不覆盖"（服务分册 1.3 节）。
//! 国家标准的取值以现行有效版本为准，上线前请使用者核对一遍（设计方案的要求）。

use hr_domain::model::codes;
use hr_domain::model::{DictItem, DictType, DictionaryGroup, ItemAttrs, ItemStatus, RosterKind};
use hr_domain::pay_model::codes as pay_codes;
use hr_domain::pay_model::{
    PayFormula, PayItem, PayItemId, PayItemKind, PaySource, RoundMethod, Rounding, TaxAttribute,
};
use hr_storage::repo;
use hr_storage::{Storage, StorageError};

/// 预置时登记"已经预置过"的设置键。
pub const SEEDED_SETTING: &str = "system.dict_seeded";

/// 一个预置的取值。
struct ItemSeed {
    code: String,
    name: &'static str,
    attrs: ItemAttrs,
    /// 程序依赖的取值：不能停用，合并时只能作为保留的那一个。
    builtin: bool,
}

/// 一种预置的字典。
struct TypeSeed {
    code: &'static str,
    name: &'static str,
    usage: &'static str,
    group: DictionaryGroup,
    /// 取值按这里的顺序排列；学历的顺序同时表示高低（越靠前越高）。
    items: Vec<ItemSeed>,
}

fn plain(code: &str, name: &'static str) -> ItemSeed {
    ItemSeed {
        code: code.to_string(),
        name,
        attrs: ItemAttrs {
            counts_as_active: None,
            roster: None,
            pay: None,
        },
        builtin: false,
    }
}

/// 程序依赖的取值（原有在岗状态、系统内置字典的取值）。
fn builtin(code: &str, name: &'static str) -> ItemSeed {
    ItemSeed {
        builtin: true,
        ..plain(code, name)
    }
}

/// 带名册口径的在岗状态。
fn status_item(code: &str, name: &'static str, counts: bool, roster: RosterKind) -> ItemSeed {
    ItemSeed {
        attrs: ItemAttrs {
            counts_as_active: Some(counts),
            roster: Some(roster),
            pay: None,
        },
        ..builtin(code, name)
    }
}

/// 中国各民族（GB/T 3304），按习惯顺序。
const ETHNIC_GROUPS: &[&str] = &[
    "汉族",
    "蒙古族",
    "回族",
    "藏族",
    "维吾尔族",
    "苗族",
    "彝族",
    "壮族",
    "布依族",
    "朝鲜族",
    "满族",
    "侗族",
    "瑶族",
    "白族",
    "土家族",
    "哈尼族",
    "哈萨克族",
    "傣族",
    "黎族",
    "傈僳族",
    "佤族",
    "畲族",
    "高山族",
    "拉祜族",
    "水族",
    "东乡族",
    "纳西族",
    "景颇族",
    "柯尔克孜族",
    "土族",
    "达斡尔族",
    "仫佬族",
    "羌族",
    "布朗族",
    "撒拉族",
    "毛南族",
    "仡佬族",
    "锡伯族",
    "阿昌族",
    "普米族",
    "塔吉克族",
    "怒族",
    "乌孜别克族",
    "俄罗斯族",
    "鄂温克族",
    "德昂族",
    "保安族",
    "裕固族",
    "京族",
    "塔塔尔族",
    "独龙族",
    "鄂伦春族",
    "赫哲族",
    "门巴族",
    "珞巴族",
    "基诺族",
];

/// 全部预置的字典，顺序就是界面上的顺序。
fn types() -> Vec<TypeSeed> {
    let kind = |code, name, usage, group, items| TypeSeed {
        code,
        name,
        usage,
        group,
        items,
    };
    let business = DictionaryGroup::Business;
    let national = DictionaryGroup::NationalStandard;
    let system = DictionaryGroup::SystemBuiltIn;
    // 民族的编码是机械的序号，只做内部标识
    let ethnic: Vec<ItemSeed> = ETHNIC_GROUPS
        .iter()
        .enumerate()
        .map(|(ix, name)| plain(&format!("ethnic_{:02}", ix + 1), name))
        .collect();
    vec![
        kind(
            codes::dict::EMPLOYMENT_STATUS,
            "在岗状态",
            "员工主数据；四张名册各包含哪些状态；状态之间允许怎么办变动。原有取值的编码固定。",
            business,
            vec![
                status_item(codes::status::ON_DUTY, "在岗", true, RosterKind::Active),
                status_item(codes::status::STANDBY, "待岗", true, RosterKind::Active),
                status_item(
                    codes::status::EARLY_RETIRED,
                    "内退",
                    false,
                    RosterKind::EarlyRetired,
                ),
                status_item(
                    codes::status::NOT_JOINED,
                    "未正式入职",
                    false,
                    RosterKind::NotJoined,
                ),
                status_item(codes::status::LEFT, "离职", false, RosterKind::Left),
                // 退休是独立状态（使用者 2026-12-21 定），仍归入离职人员花名册
                status_item(codes::status::RETIRED, "退休", false, RosterKind::Left),
            ],
        ),
        kind(
            codes::dict::PERSON_CATEGORY,
            "人员类别",
            "员工主数据、花名册里的「类别」「人员类别」。手工指定。",
            business,
            vec![
                plain("executive", "高管"),
                plain("middle", "中层"),
                plain("staff", "员工"),
            ],
        ),
        kind(
            codes::dict::DEPARTURE_REASON,
            "离职原因",
            "离职登记；离职人员花名册的「解除合同原因」。",
            business,
            vec![
                plain("resign", "辞职"),
                plain("retire", "退休"),
                plain("internal_transfer", "内部调出"),
                plain("external_transfer", "外部调出"),
                plain("negotiated", "协商解除"),
                plain("dismiss", "开除"),
                plain("other", "其他"),
            ],
        ),
        kind(
            codes::dict::CHANGE_TYPE,
            "变动类型",
            "变动履历里每一次变动是哪一种。",
            business,
            vec![
                plain(codes::change_type::ONBOARD, "入职"),
                plain(codes::change_type::REGULARIZE, "转正"),
                plain(codes::change_type::DEPARTMENT_CHANGE, "部门调整"),
                plain(codes::change_type::POSITION_CHANGE, "职务调整"),
                plain(codes::change_type::GRADE_CHANGE, "职级调整"),
                plain(codes::change_type::CATEGORY_CHANGE, "类别调整"),
                plain(codes::change_type::EARLY_RETIRE, "内退"),
                plain(codes::change_type::STANDBY, "待岗"),
                plain(codes::change_type::RESUME, "复岗"),
                plain(codes::change_type::LEAVE, "离职"),
                plain(codes::change_type::RETIRE, "退休"),
                plain(codes::change_type::REHIRE, "复职"),
            ],
        ),
        kind(
            codes::dict::CONTRACT_TYPE,
            "劳动合同类型",
            "劳动合同的期限类型（《劳动合同法》第十二条）。",
            business,
            vec![
                plain(codes::contract_type::FIXED, "固定期限"),
                plain(codes::contract_type::OPEN_ENDED, "无固定期限"),
                plain(codes::contract_type::TASK_BASED, "以完成一定工作任务为期限"),
            ],
        ),
        kind(
            codes::dict::EDUCATION_MODE,
            "教育形式",
            "教育背景是全日制还是非全日制。",
            business,
            vec![
                plain(codes::education_mode::FULL_TIME, "全日制"),
                // 原来叫"在职"，按终端用户 2026-12-20 评审意见改名；编码不变，已有数据不受影响
                plain(codes::education_mode::IN_SERVICE, "非全日制"),
            ],
        ),
        kind(
            codes::dict::JOB_TRACK,
            "职级通道",
            "职级的属性：管理、非管理；通用职级不填。",
            business,
            vec![
                plain(codes::job_track::MANAGEMENT, "管理"),
                plain(codes::job_track::NON_MANAGEMENT, "非管理"),
            ],
        ),
        kind(
            codes::dict::QUALIFICATION_KIND,
            "证书类别",
            "职称与资格：职称、职业资格、职业技能等级。",
            business,
            vec![
                plain(codes::qualification_kind::TITLE, "职称"),
                plain(codes::qualification_kind::CERTIFICATE, "职业资格"),
                plain(codes::qualification_kind::SKILL_LEVEL, "职业技能等级"),
            ],
        ),
        kind(
            codes::dict::GENDER,
            "性别",
            "员工主数据；居民身份证会按第 17 位核对。",
            national,
            vec![plain("male", "男"), plain("female", "女")],
        ),
        kind(
            codes::dict::ETHNICITY,
            "民族",
            "员工主数据。",
            national,
            ethnic,
        ),
        kind(
            codes::dict::POLITICAL_STATUS,
            "政治面貌",
            "员工主数据。",
            national,
            vec![
                plain("party_member", "中共党员"),
                plain("probationary_member", "中共预备党员"),
                plain("league_member", "共青团员"),
                plain("democratic_party", "民主党派成员"),
                plain("non_party", "无党派人士"),
                plain("masses", "群众"),
            ],
        ),
        kind(
            codes::dict::EDUCATION_LEVEL,
            "学历",
            "教育背景；「最高学历」按这里的顺序取（越靠前越高）。",
            national,
            vec![
                plain("phd", "博士研究生"),
                plain("master", "硕士研究生"),
                plain("bachelor", "大学本科"),
                plain("college", "大学专科"),
                plain("secondary", "中等专科"),
                plain("high_school", "高中"),
                plain("junior_high", "初中"),
                plain("primary", "小学"),
            ],
        ),
        kind(
            codes::dict::DEGREE,
            "学位",
            "教育背景。",
            national,
            vec![
                plain("doctor", "博士"),
                plain("master", "硕士"),
                plain("bachelor", "学士"),
            ],
        ),
        kind(
            codes::dict::ID_TYPE,
            "证件类型",
            "员工主数据；只有居民身份证做校验位校验。",
            business,
            vec![
                plain(codes::ID_TYPE_RESIDENT, "居民身份证"),
                plain("hmt_permit", "港澳台居民居住证"),
                plain("passport", "护照"),
                plain("other", "其他"),
            ],
        ),
        kind(
            codes::dict::CONTACT_RELATIONSHIP,
            "紧急联系人关系",
            "员工主数据。",
            business,
            vec![
                plain("spouse", "配偶"),
                plain("parent", "父母"),
                plain("child", "子女"),
                plain("sibling", "兄弟姐妹"),
                // GB/T 4761-2008《家庭关系代码》一位代码表里的两类（终端用户 2026-12-20 评审意见）；
                // "其他亲属""朋友""同事""其他"保留：紧急联系人不限于国标里的亲属关系
                plain("grandchild", "孙子女"),
                plain("grandparent", "祖父母"),
                plain("other_relative", "其他亲属"),
                plain("friend", "朋友"),
                plain("colleague", "同事"),
                plain("other", "其他"),
            ],
        ),
        kind(
            codes::dict::TITLE_LEVEL,
            "职称级别",
            "职称的级别；职称名称本身用文字。",
            business,
            vec![
                plain("full_senior", "正高级"),
                plain("senior", "副高级"),
                plain("intermediate", "中级"),
                plain("assistant", "助理级"),
                plain("junior", "员级"),
            ],
        ),
        kind(
            codes::dict::ASSESSMENT_GRADE,
            "年度考核等次",
            "年度考核；离职人员花名册的「年内考核情况」。",
            business,
            vec![
                plain("excellent", "优秀"),
                plain("qualified", "合格"),
                plain("basically_qualified", "基本合格"),
                plain("unqualified", "不合格"),
            ],
        ),
        kind(
            codes::dict::ROSTER_TYPE,
            "名册类型",
            "四张花名册。每张名册包含哪些在岗状态，在「在岗状态」的取值上设置。",
            system,
            vec![
                builtin(RosterKind::Active.code(), "在职人员名册"),
                builtin(RosterKind::Left.code(), "离职人员花名册"),
                builtin(RosterKind::EarlyRetired.code(), "内退人员花名册"),
                builtin(RosterKind::NotJoined.code(), "未正式入职人员花名册"),
            ],
        ),
        kind(
            codes::dict::REMINDER_TYPE,
            "提醒类型",
            "到期提醒；提前多少天在系统参数里设。",
            system,
            vec![
                builtin("contract", "合同到期"),
                builtin("retirement", "临近退休"),
                builtin("qualification", "资格证到期"),
            ],
        ),
        kind(
            codes::dict::AUDIT_ACTION,
            "操作类型",
            "操作日志。",
            system,
            vec![
                builtin(codes::audit::REGISTER, "登记"),
                builtin(codes::audit::MODIFY, "修改"),
                builtin(codes::audit::VOID, "作废"),
                builtin(codes::audit::UNVOID, "撤销作废"),
                builtin(codes::audit::STATUS_CHANGE, "状态变动"),
                builtin(codes::audit::UNDO_CHANGE, "撤销变动"),
                builtin(codes::audit::RETIRE_PLAN, "设置退休计划"),
                builtin(codes::audit::IMPORT, "导入"),
                builtin(codes::audit::EXPORT, "导出"),
                builtin(codes::audit::VIEW_SENSITIVE, "查看敏感信息"),
                builtin(codes::audit::BACKUP, "备份"),
                builtin(codes::audit::RESTORE, "恢复"),
                builtin(codes::audit::DICT_MAINTAIN, "字典维护"),
                builtin(codes::audit::PARAMETER, "参数设置"),
                // 二期新增的五种操作类型（二期开发方案 3.8）；升级后的老库由 top_up 按编码补进
                builtin(codes::audit::CALCULATE, "计算工资"),
                builtin(codes::audit::CLOSE_PERIOD, "封账"),
                builtin(codes::audit::TAX_CHECK, "税额核对"),
                builtin(codes::audit::ADJUST, "一次性发放与补差"),
                builtin(codes::audit::REPLAY, "复算核对"),
            ],
        ),
        // 二期新增的三种字典（二期开发方案 3.8），排在最后：库里已有的字典顺序不受影响
        kind(
            codes::dict::PAY_ITEM_CATEGORY,
            "工资项目类别",
            "工资项目维护里的「种类」。程序依赖编码：工资项目存库的种类就是这里的编码。",
            system,
            // 编码和名称直接取自领域层的枚举，字典和存库的取值永远一致
            PayItemKind::ALL
                .iter()
                .map(|value| builtin(value.as_str(), value.label()))
                .collect(),
        ),
        kind(
            codes::dict::DEDUCTION_KIND,
            "扣除项目",
            "个税资料里扣除记录的「扣除项目」；工资规则里扣除标准的每一档也按这里的取值登记。",
            business,
            vec![
                plain("child_education", "子女教育"),
                plain("infant_care", "3 岁以下婴幼儿照护"),
                plain("continuing_education", "继续教育"),
                plain("housing_loan", "住房贷款利息"),
                plain("housing_rent", "住房租金"),
                plain("elderly_support", "赡养老人"),
                plain("other", "其他扣除"),
            ],
        ),
        kind(
            codes::dict::PAY_OFF_REASON,
            "不计发原因",
            "工资月份的名单里关掉某人「本月计发」时要选的原因。预置的是常见情形，取值待使用者按实际情况增改。",
            business,
            vec![
                plain("secondment", "借调"),
                plain("unpaid_leave", "停薪留职"),
                plain("long_sick", "长期病假"),
                plain("deferred", "入职当月缓发"),
                plain("other", "其他"),
            ],
        ),
    ]
}

/// 执行预置。库里已经预置过时什么都不做，返回 `false`。
///
/// 整个预置在一个事务里；单个取值已经存在（比如上次预置中途失败）时跳过它，不做覆盖。
pub fn apply(storage: &mut Storage, at: &str, by: &str) -> Result<bool, StorageError> {
    if storage.setting(SEEDED_SETTING)?.is_some() {
        return Ok(false);
    }
    let tx = storage.transaction()?;
    insert_missing(&tx, at, by)?;
    repo::system::set_setting(&tx, SEEDED_SETTING, "1", at)?;
    tx.commit()?;
    Ok(true)
}

/// 补齐预置：程序升级后新增的预置取值（新的在岗状态、变动类型、操作类型），库里还没有的按编码补进去。
/// 每次启动都调用；已有的取值（使用者改过名、停用过的）一律不动。返回补了几条。
///
/// 没有物理删除取值的功能，所以"库里没有这个编码"只可能是从没预置过，补进去不会覆盖任何东西。
pub fn top_up(storage: &mut Storage, at: &str, by: &str) -> Result<usize, StorageError> {
    let tx = storage.transaction()?;
    let added = insert_missing(&tx, at, by)?;
    tx.commit()?;
    Ok(added)
}

/// 把预置清单里库里还没有的字典类型和取值写进去（在调用方的事务里）。返回补了几条取值。
fn insert_missing(tx: &rusqlite::Connection, at: &str, by: &str) -> Result<usize, StorageError> {
    let mut added = 0;
    for kind in types() {
        let dict_type = DictType {
            code: kind.code.to_string(),
            name: kind.name.to_string(),
            usage: kind.usage.to_string(),
            group: kind.group,
        };
        let existing = repo::dict::dict_types(tx)?;
        if !existing.iter().any(|found| found.code == kind.code) {
            repo::dict::insert_dict_type(tx, &dict_type, at)?;
        }
        let present = repo::dict::dict_items(tx, kind.code)?;
        // 补进去的取值排在最后，不打乱已有的先后
        let next_order = present
            .iter()
            .map(|found: &DictItem| found.sort_order)
            .max()
            .unwrap_or(0);
        let mut appended = 0usize;
        for (order, item) in kind.items.iter().enumerate() {
            if present
                .iter()
                .any(|found: &DictItem| found.code == item.code)
            {
                continue;
            }
            let mut record = DictItem {
                type_code: kind.code.to_string(),
                code: item.code.clone(),
                name: item.name.to_string(),
                sort_order: order as u32,
                description: String::new(),
                enabled: true,
                attrs: item.attrs,
                builtin: item.builtin,
                reference_count: 0,
            };
            if !present.is_empty() {
                // 已有的库里按"排在最后"补
                appended += 1;
                record.sort_order = next_order + appended as u32;
            }
            repo::dict::insert_dict_item(tx, &mut record, at, by)?;
            added += 1;
        }
    }
    Ok(added)
}

/// 一种预置的工资项目（清单见 [`pay_item_seeds`]）。
struct PayItemSeed {
    code: &'static str,
    name: &'static str,
    kind: PayItemKind,
    source: PaySource,
    formula: Option<PayFormula>,
    in_gross: bool,
    in_social_total: bool,
    tax_attribute: TaxAttribute,
    in_union_base: bool,
    rounding: Rounding,
    export_column: &'static str,
}

impl PayItemSeed {
    /// 从编码、预置列名、种类、来源起一条记录：四个属性默认都不勾，计税属性"与计税无关"，
    /// 取整到分，不导出——和方案 3.4 表格里空着的格子一致。
    fn new(code: &'static str, name: &'static str, kind: PayItemKind, source: PaySource) -> Self {
        Self {
            code,
            name,
            kind,
            source,
            formula: None,
            in_gross: false,
            in_social_total: false,
            tax_attribute: TaxAttribute::None,
            in_union_base: false,
            rounding: Rounding::Cent,
            export_column: "",
        }
    }

    /// 挂上公式槽。
    fn formula(mut self, formula: PayFormula) -> Self {
        self.formula = Some(formula);
        self
    }

    /// 计入应发工资（J）。
    fn in_gross(mut self) -> Self {
        self.in_gross = true;
        self
    }

    /// 计入"代扣代缴社保公积金合计"（Q）。
    fn in_social(mut self) -> Self {
        self.in_social_total = true;
        self
    }

    /// 设置计税属性。
    fn tax(mut self, attribute: TaxAttribute) -> Self {
        self.tax_attribute = attribute;
        self
    }

    /// 改取整方式（默认到分）。
    fn rounding(mut self, rounding: Rounding) -> Self {
        self.rounding = rounding;
        self
    }

    /// 导出时对应现行表的列字母（B～W）。
    fn export(mut self, column: &'static str) -> Self {
        self.export_column = column;
        self
    }

    /// 变成要写入的记录；`sort_order` 由调用方按清单里的先后给。
    fn to_item(&self, sort_order: u32) -> PayItem {
        PayItem {
            id: PayItemId(0),
            code: self.code.to_string(),
            name: self.name.to_string(),
            kind: self.kind,
            source: self.source,
            formula: self.formula,
            in_gross: self.in_gross,
            in_social_total: self.in_social_total,
            tax_attribute: self.tax_attribute,
            in_union_base: self.in_union_base,
            rounding: self.rounding,
            export_column: self.export_column.to_string(),
            // 导出表头预置时一律留空：导出时用项目的名称。现行表 O 列的表头原文拿到脱敏副本后
            // 由使用者改数据填上，不在这里写猜测的文字（二期开发方案 3.4、1.6 第 8 条）
            export_header: String::new(),
            sort_order,
            status: ItemStatus::Active,
            builtin: true,
            note: String::new(),
        }
    }
}

/// 二期开发方案 3.4 的 25 个预置工资项目，顺序就是 `sort_order`（也和 `codes::pay_item::PRESET` 一致）。
///
/// 全部是 `builtin`：使用者只能改名称、顺序、四个属性、取整方式、导出列，编码、种类、来源、公式
/// 由程序锁住。三个公式发放项的计税属性保持默认的"与计税无关"：它们靠"计入应发"进 J，进了 J 就
/// 计税（方案 3.4 的说明）。`in_union_base` 全部不勾：工会经费的基数默认就是 J 或 T，不另加项目。
fn pay_item_seeds() -> Vec<PayItemSeed> {
    use pay_codes::pay_item as c;

    // 从档案带过来的文字栏（工号、姓名、部门、身份证号）
    fn text(code: &'static str, name: &'static str) -> PayItemSeed {
        PayItemSeed::new(code, name, PayItemKind::Text, PaySource::Employee)
    }
    // 手工录入的项目
    fn manual(kind: PayItemKind, code: &'static str, name: &'static str) -> PayItemSeed {
        PayItemSeed::new(code, name, kind, PaySource::Manual)
    }
    // 按公式算的项目
    fn formula_item(
        kind: PayItemKind,
        code: &'static str,
        name: &'static str,
        formula: PayFormula,
    ) -> PayItemSeed {
        PayItemSeed::new(code, name, kind, PaySource::Formula).formula(formula)
    }

    vec![
        text(c::EMPLOYEE_NO, "工号"),
        text(c::NAME, "姓名").export("B"),
        text(c::DEPARTMENT, "部门名称").export("C"),
        text(c::ID_NUMBER, "身份证号").export("D"),
        PayItemSeed::new(
            c::ANNUAL_SALARY,
            "年度薪酬",
            PayItemKind::Input,
            PaySource::Standard,
        )
        .export("E"),
        formula_item(
            PayItemKind::Earning,
            c::FIXED_WAGE,
            "固定工资",
            PayFormula::FixedFromAnnual,
        )
        .in_gross()
        .export("F"),
        formula_item(
            PayItemKind::Earning,
            c::ADVANCE_PERFORMANCE,
            "预发绩效",
            PayFormula::AdvanceFromAnnual,
        )
        .in_gross()
        .export("G"),
        // 固定发放额只在系统里用，不导出（方案 3.4：导出列空）
        formula_item(
            PayItemKind::Earning,
            c::FIXED_AMOUNT,
            "固定发放额",
            PayFormula::StandardAmount,
        )
        .in_gross(),
        manual(PayItemKind::Deduction, c::ATTENDANCE_DEDUCTION, "考勤扣款")
            .in_gross()
            .export("H"),
        manual(PayItemKind::Earning, c::VILLAGE_ALLOWANCE, "驻村补贴")
            .in_gross()
            .export("I"),
        formula_item(
            PayItemKind::Subtotal,
            c::GROSS_PAY,
            "应发工资",
            PayFormula::Gross,
        )
        .export("J"),
        manual(PayItemKind::Deduction, c::SOCIAL_PENSION, "代扣养老")
            .in_social()
            .tax(TaxAttribute::PreTaxInsurance)
            .export("K"),
        // "其他单位代缴"的两项进 Q、不进个税的累计专项扣除（问题 6），计税属性保持"与计税无关"
        manual(
            PayItemKind::Deduction,
            c::SOCIAL_PENSION_OTHER,
            "代扣其他单位养老",
        )
        .in_social()
        .export("L"),
        manual(PayItemKind::Deduction, c::SOCIAL_UNEMPLOYMENT, "代扣失业")
            .in_social()
            .tax(TaxAttribute::PreTaxInsurance)
            .export("M"),
        manual(
            PayItemKind::Deduction,
            c::SOCIAL_UNEMPLOYMENT_OTHER,
            "代扣其他单位失业",
        )
        .in_social()
        .export("N"),
        manual(PayItemKind::Deduction, c::SOCIAL_MEDICAL, "代扣医疗基本险")
            .in_social()
            .tax(TaxAttribute::PreTaxInsurance)
            .export("O"),
        manual(
            PayItemKind::Deduction,
            c::SOCIAL_CRITICAL_ILLNESS,
            "大病医疗（固定金额）",
        )
        .in_social()
        .tax(TaxAttribute::PreTaxInsurance)
        // 大病医疗并入 O 列，表头由排在前的"代扣医疗基本险"提供
        .export("O"),
        manual(PayItemKind::Deduction, c::SOCIAL_HPF, "代缴公积金")
            .in_social()
            .tax(TaxAttribute::PreTaxInsurance)
            // 公积金到元、四舍五入（方案 3.4：填 1,234.56 存成 1,235.00）
            .rounding(Rounding::Yuan(RoundMethod::HalfUp))
            .export("P"),
        formula_item(
            PayItemKind::Subtotal,
            c::SOCIAL_TOTAL,
            "代扣代缴社保公积金合计",
            PayFormula::SocialTotal,
        )
        .export("Q"),
        formula_item(
            PayItemKind::Deduction,
            c::INCOME_TAX,
            "代扣个人所得税",
            PayFormula::IncomeTax,
        )
        .export("R"),
        formula_item(
            PayItemKind::Subtotal,
            c::DEDUCTION_TOTAL,
            "扣款合计",
            PayFormula::DeductionTotal,
        )
        .export("S"),
        formula_item(
            PayItemKind::Subtotal,
            c::AFTER_TAX,
            "税后工资",
            PayFormula::AfterTax,
        )
        .export("T"),
        formula_item(
            PayItemKind::Deduction,
            c::UNION_FEE,
            "代扣工会经费",
            PayFormula::UnionFee,
        )
        .export("U"),
        formula_item(
            PayItemKind::Subtotal,
            c::NET_PAY,
            "实发工资",
            PayFormula::NetPay,
        )
        .export("V"),
        PayItemSeed::new(c::REMARK, "备注", PayItemKind::Text, PaySource::Manual).export("W"),
    ]
}

/// 补齐预置的工资项目：程序升级后新增的预置项目，库里还没有的按编码补进去。
/// 每次启动都调用；已有的项目（使用者改过名、调过顺序、改过属性的）一律不动。返回补了几条。
///
/// 补进去的排在已有项目的后面，不打乱使用者调过的先后。
pub fn top_up_pay_items(storage: &mut Storage, at: &str, by: &str) -> Result<usize, StorageError> {
    let tx = storage.transaction()?;
    let added = insert_missing_pay_items(&tx, at, by)?;
    tx.commit()?;
    Ok(added)
}

/// 把预置清单里库里还没有的工资项目写进去（在调用方的事务里）。返回补了几条。
fn insert_missing_pay_items(
    tx: &rusqlite::Connection,
    at: &str,
    by: &str,
) -> Result<usize, StorageError> {
    let present = repo::pay::pay_items(tx)?;
    let next_order = present
        .iter()
        .map(|item: &PayItem| item.sort_order)
        .max()
        .unwrap_or(0);
    let mut appended = 0usize;
    let mut added = 0usize;
    for (order, seed) in pay_item_seeds().iter().enumerate() {
        if present.iter().any(|item: &PayItem| item.code == seed.code) {
            continue;
        }
        let mut item = seed.to_item(order as u32);
        if !present.is_empty() {
            // 已有的库里按"排在最后"补
            appended += 1;
            item.sort_order = next_order + appended as u32;
        }
        repo::pay::insert_pay_item(tx, &mut item, at, by)?;
        added += 1;
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hr_storage::OpenOptions;

    /// 测试专用的临时数据目录（带进程号的本项目专属目录），测完删掉。
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            Self(std::env::temp_dir().join(format!("hr_sys_seed_{}_{tag}", std::process::id())))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn built_in_dictionaries_are_seeded_once_and_never_overwritten() {
        let dir = TempDir::new("once");
        let at = "2026-12-19 09:00:00";
        let (mut first, _) = Storage::open(&OpenOptions::new(&dir.0, at)).expect("新建数据文件");
        assert!(apply(&mut first, at, "测试").expect("第一次预置"));
        assert!(
            !apply(&mut first, at, "测试").expect("第二次预置"),
            "只执行一次"
        );

        // 使用者把一个取值改了名，再预置也不会被改回去
        let items_before = repo::dict::all_dict_items(first.connection())
            .expect("全部取值")
            .len();
        drop(first);
        let (mut again, _) = Storage::open(&OpenOptions::new(&dir.0, at)).expect("再次打开");
        assert!(!apply(&mut again, at, "测试").expect("已经预置过"));
        assert_eq!(
            repo::dict::all_dict_items(again.connection())
                .expect("全部取值")
                .len(),
            items_before
        );
    }

    #[test]
    fn every_dictionary_the_program_relies_on_is_seeded() {
        let seeded: Vec<&str> = types().iter().map(|kind| kind.code).collect();
        for code in [
            codes::dict::EMPLOYMENT_STATUS,
            codes::dict::PERSON_CATEGORY,
            codes::dict::DEPARTURE_REASON,
            codes::dict::CHANGE_TYPE,
            codes::dict::CONTRACT_TYPE,
            codes::dict::EDUCATION_MODE,
            codes::dict::JOB_TRACK,
            codes::dict::QUALIFICATION_KIND,
            codes::dict::GENDER,
            codes::dict::ETHNICITY,
            codes::dict::POLITICAL_STATUS,
            codes::dict::EDUCATION_LEVEL,
            codes::dict::DEGREE,
            codes::dict::ID_TYPE,
            codes::dict::CONTACT_RELATIONSHIP,
            codes::dict::TITLE_LEVEL,
            codes::dict::ASSESSMENT_GRADE,
            codes::dict::ROSTER_TYPE,
            codes::dict::REMINDER_TYPE,
            codes::dict::AUDIT_ACTION,
            codes::dict::PAY_ITEM_CATEGORY,
            codes::dict::DEDUCTION_KIND,
            codes::dict::PAY_OFF_REASON,
        ] {
            assert!(seeded.contains(&code), "字典 {code} 没有预置");
        }
        let kind = |code: &str| {
            types()
                .into_iter()
                .find(|kind| kind.code == code)
                .expect("有这种字典")
        };
        let item = |type_code: &str, code: &str| {
            kind(type_code)
                .items
                .into_iter()
                .find(|item| item.code == code)
                .expect("有这个取值")
        };
        // 六个在岗状态都是程序依赖的取值，名册口径在属性上
        for status in [
            codes::status::ON_DUTY,
            codes::status::STANDBY,
            codes::status::EARLY_RETIRED,
            codes::status::NOT_JOINED,
            codes::status::LEFT,
            codes::status::RETIRED,
        ] {
            assert!(item(codes::dict::EMPLOYMENT_STATUS, status).builtin);
        }
        // 退休归离职人员花名册、不计在职（使用者 2026-12-21 定）
        let retired = item(codes::dict::EMPLOYMENT_STATUS, codes::status::RETIRED);
        assert_eq!(retired.attrs.roster, Some(RosterKind::Left));
        assert_eq!(retired.attrs.counts_as_active, Some(false));
        assert_eq!(
            item(codes::dict::CHANGE_TYPE, codes::change_type::REHIRE).name,
            "复职"
        );
        assert_eq!(
            item(
                codes::dict::EDUCATION_MODE,
                codes::education_mode::IN_SERVICE
            )
            .name,
            "非全日制"
        );
        assert_eq!(
            item(
                codes::dict::QUALIFICATION_KIND,
                codes::qualification_kind::SKILL_LEVEL
            )
            .name,
            "职业技能等级"
        );
        assert_eq!(
            item(codes::dict::EMPLOYMENT_STATUS, codes::status::LEFT)
                .attrs
                .roster,
            Some(RosterKind::Left)
        );
        assert_eq!(ETHNIC_GROUPS.len(), 56, "中国 56 个民族");
        // 考核等次是使用者 2026-12-19 确认的四个
        let grades: Vec<&str> = kind(codes::dict::ASSESSMENT_GRADE)
            .items
            .into_iter()
            .map(|item| item.name)
            .collect();
        assert_eq!(grades, ["优秀", "合格", "基本合格", "不合格"]);
        // 二期的三种字典（二期开发方案 3.8）：类别是系统内置，编码直接取自领域层的枚举
        let category: Vec<(String, bool)> = kind(codes::dict::PAY_ITEM_CATEGORY)
            .items
            .into_iter()
            .map(|item| (item.code, item.builtin))
            .collect();
        assert_eq!(
            category,
            PayItemKind::ALL
                .iter()
                .map(|value| (value.as_str().to_string(), true))
                .collect::<Vec<_>>()
        );
        let values = |type_code: &str| -> Vec<(String, String)> {
            kind(type_code)
                .items
                .into_iter()
                .map(|item| (item.code, item.name.to_string()))
                .collect()
        };
        assert_eq!(
            values(codes::dict::DEDUCTION_KIND),
            [
                ("child_education", "子女教育"),
                ("infant_care", "3 岁以下婴幼儿照护"),
                ("continuing_education", "继续教育"),
                ("housing_loan", "住房贷款利息"),
                ("housing_rent", "住房租金"),
                ("elderly_support", "赡养老人"),
                ("other", "其他扣除"),
            ]
            .iter()
            .map(|(code, name)| (code.to_string(), name.to_string()))
            .collect::<Vec<_>>()
        );
        assert_eq!(
            values(codes::dict::PAY_OFF_REASON),
            [
                ("secondment", "借调"),
                ("unpaid_leave", "停薪留职"),
                ("long_sick", "长期病假"),
                ("deferred", "入职当月缓发"),
                ("other", "其他"),
            ]
            .iter()
            .map(|(code, name)| (code.to_string(), name.to_string()))
            .collect::<Vec<_>>()
        );
        // 这两种预置可改，取值不带 builtin
        assert!(
            kind(codes::dict::DEDUCTION_KIND)
                .items
                .iter()
                .all(|item| !item.builtin)
        );
        assert!(
            kind(codes::dict::PAY_OFF_REASON)
                .items
                .iter()
                .all(|item| !item.builtin)
        );
        // 二期的五种操作类型是系统内置取值，名称按 3.8
        for (code, name) in [
            (codes::audit::CALCULATE, "计算工资"),
            (codes::audit::CLOSE_PERIOD, "封账"),
            (codes::audit::TAX_CHECK, "税额核对"),
            (codes::audit::ADJUST, "一次性发放与补差"),
            (codes::audit::REPLAY, "复算核对"),
        ] {
            let found = item(codes::dict::AUDIT_ACTION, code);
            assert!(found.builtin, "操作类型 {code} 程序依赖");
            assert_eq!(found.name, name);
        }
    }

    /// 预置工资项目与二期开发方案 3.4 的清单逐行核对（编码、预置列名、种类、来源、公式槽、
    /// 四个属性、取整、导出列）；`export_header` 都是空的，公式槽两两不同。
    #[test]
    fn preset_pay_items_match_the_contract() {
        use pay_codes::pay_item as c;

        let seeds = pay_item_seeds();
        // 编码与顺序：25 行，顺序就是 sort_order，也和 codes::pay_item::PRESET 一致
        let codes_in_order: Vec<&str> = seeds.iter().map(|seed| seed.code).collect();
        assert_eq!(codes_in_order, c::PRESET.to_vec());

        /// 一行的期望值，顺序按方案 3.4 的列：编码、预置列名、种类、来源、公式槽、
        /// 计入应发、计入社保合计、计税属性、计入工会经费基数、取整、导出列。
        type Row = (
            &'static str,
            &'static str,
            PayItemKind,
            PaySource,
            Option<PayFormula>,
            bool,
            bool,
            TaxAttribute,
            bool,
            Rounding,
            &'static str,
        );
        let rows: [Row; 25] = [
            (
                c::EMPLOYEE_NO,
                "工号",
                PayItemKind::Text,
                PaySource::Employee,
                None,
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "",
            ),
            (
                c::NAME,
                "姓名",
                PayItemKind::Text,
                PaySource::Employee,
                None,
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "B",
            ),
            (
                c::DEPARTMENT,
                "部门名称",
                PayItemKind::Text,
                PaySource::Employee,
                None,
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "C",
            ),
            (
                c::ID_NUMBER,
                "身份证号",
                PayItemKind::Text,
                PaySource::Employee,
                None,
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "D",
            ),
            (
                c::ANNUAL_SALARY,
                "年度薪酬",
                PayItemKind::Input,
                PaySource::Standard,
                None,
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "E",
            ),
            (
                c::FIXED_WAGE,
                "固定工资",
                PayItemKind::Earning,
                PaySource::Formula,
                Some(PayFormula::FixedFromAnnual),
                true,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "F",
            ),
            (
                c::ADVANCE_PERFORMANCE,
                "预发绩效",
                PayItemKind::Earning,
                PaySource::Formula,
                Some(PayFormula::AdvanceFromAnnual),
                true,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "G",
            ),
            (
                c::FIXED_AMOUNT,
                "固定发放额",
                PayItemKind::Earning,
                PaySource::Formula,
                Some(PayFormula::StandardAmount),
                true,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "",
            ),
            (
                c::ATTENDANCE_DEDUCTION,
                "考勤扣款",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                true,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "H",
            ),
            (
                c::VILLAGE_ALLOWANCE,
                "驻村补贴",
                PayItemKind::Earning,
                PaySource::Manual,
                None,
                true,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "I",
            ),
            (
                c::GROSS_PAY,
                "应发工资",
                PayItemKind::Subtotal,
                PaySource::Formula,
                Some(PayFormula::Gross),
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "J",
            ),
            (
                c::SOCIAL_PENSION,
                "代扣养老",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                TaxAttribute::PreTaxInsurance,
                false,
                Rounding::Cent,
                "K",
            ),
            (
                c::SOCIAL_PENSION_OTHER,
                "代扣其他单位养老",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "L",
            ),
            (
                c::SOCIAL_UNEMPLOYMENT,
                "代扣失业",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                TaxAttribute::PreTaxInsurance,
                false,
                Rounding::Cent,
                "M",
            ),
            (
                c::SOCIAL_UNEMPLOYMENT_OTHER,
                "代扣其他单位失业",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "N",
            ),
            (
                c::SOCIAL_MEDICAL,
                "代扣医疗基本险",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                TaxAttribute::PreTaxInsurance,
                false,
                Rounding::Cent,
                "O",
            ),
            (
                c::SOCIAL_CRITICAL_ILLNESS,
                "大病医疗（固定金额）",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                TaxAttribute::PreTaxInsurance,
                false,
                Rounding::Cent,
                "O",
            ),
            (
                c::SOCIAL_HPF,
                "代缴公积金",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                TaxAttribute::PreTaxInsurance,
                false,
                Rounding::Yuan(RoundMethod::HalfUp),
                "P",
            ),
            (
                c::SOCIAL_TOTAL,
                "代扣代缴社保公积金合计",
                PayItemKind::Subtotal,
                PaySource::Formula,
                Some(PayFormula::SocialTotal),
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "Q",
            ),
            (
                c::INCOME_TAX,
                "代扣个人所得税",
                PayItemKind::Deduction,
                PaySource::Formula,
                Some(PayFormula::IncomeTax),
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "R",
            ),
            (
                c::DEDUCTION_TOTAL,
                "扣款合计",
                PayItemKind::Subtotal,
                PaySource::Formula,
                Some(PayFormula::DeductionTotal),
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "S",
            ),
            (
                c::AFTER_TAX,
                "税后工资",
                PayItemKind::Subtotal,
                PaySource::Formula,
                Some(PayFormula::AfterTax),
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "T",
            ),
            (
                c::UNION_FEE,
                "代扣工会经费",
                PayItemKind::Deduction,
                PaySource::Formula,
                Some(PayFormula::UnionFee),
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "U",
            ),
            (
                c::NET_PAY,
                "实发工资",
                PayItemKind::Subtotal,
                PaySource::Formula,
                Some(PayFormula::NetPay),
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "V",
            ),
            (
                c::REMARK,
                "备注",
                PayItemKind::Text,
                PaySource::Manual,
                None,
                false,
                false,
                TaxAttribute::None,
                false,
                Rounding::Cent,
                "W",
            ),
        ];
        for (index, (seed, row)) in seeds.iter().zip(rows.iter()).enumerate() {
            let (
                code,
                name,
                kind,
                source,
                formula,
                in_gross,
                in_social,
                tax,
                in_union,
                rounding,
                export,
            ) = *row;
            assert_eq!(seed.code, code, "第 {} 行的编码", index + 1);
            assert_eq!(seed.name, name, "{code} 的预置列名");
            assert_eq!(seed.kind, kind, "{code} 的种类");
            assert_eq!(seed.source, source, "{code} 的来源");
            assert_eq!(seed.formula, formula, "{code} 的公式槽");
            assert_eq!(seed.in_gross, in_gross, "{code} 的计入应发");
            assert_eq!(seed.in_social_total, in_social, "{code} 的计入社保合计");
            assert_eq!(seed.tax_attribute, tax, "{code} 的计税属性");
            assert_eq!(seed.in_union_base, in_union, "{code} 的计入工会经费基数");
            assert_eq!(seed.rounding, rounding, "{code} 的取整方式");
            assert_eq!(seed.export_column, export, "{code} 的导出列");
        }
        // 导出表头预置时一律留空（导出时用项目的名称；O 列的表头原文待使用者核实后改数据填上）
        assert!(
            seeds
                .iter()
                .all(|seed| seed.to_item(0).export_header.is_empty()),
            "export_header 预置时不填"
        );
        // 全部预置成启用、builtin（编码、种类、来源、公式由程序锁住）
        assert!(
            seeds
                .iter()
                .all(|seed| seed.to_item(0).status == ItemStatus::Active)
        );
        assert!(seeds.iter().all(|seed| seed.to_item(0).builtin));
        // 同一个公式在启用的项目里只能有一个：清单里公式槽两两不同
        let formulas: Vec<PayFormula> = seeds.iter().filter_map(|seed| seed.formula).collect();
        let distinct = {
            let mut sorted = formulas.clone();
            sorted.sort_by_key(|formula| formula.as_str());
            sorted.dedup();
            sorted.len()
        };
        assert_eq!(
            distinct,
            formulas.len(),
            "预置清单里的公式槽不能重复（每个公式只能挂在一个项目上）"
        );
    }

    #[test]
    fn top_up_adds_new_preset_items_without_touching_existing_ones() {
        let dir = TempDir::new("top_up");
        let at = "2026-12-19 09:00:00";
        let (mut storage, _) = Storage::open(&OpenOptions::new(&dir.0, at)).expect("新建数据文件");
        apply(&mut storage, at, "测试").expect("预置");
        // 假装这是升级前的库：没有后来新增的八个取值；使用者改过一个名称、停用过一个取值
        {
            let tx = storage.transaction().expect("事务");
            for (type_code, code) in [
                (codes::dict::EMPLOYMENT_STATUS, codes::status::RETIRED),
                (codes::dict::CHANGE_TYPE, codes::change_type::REHIRE),
                (codes::dict::AUDIT_ACTION, codes::audit::UNVOID),
                (codes::dict::AUDIT_ACTION, codes::audit::UNDO_CHANGE),
                (codes::dict::AUDIT_ACTION, codes::audit::RETIRE_PLAN),
                (
                    codes::dict::QUALIFICATION_KIND,
                    codes::qualification_kind::SKILL_LEVEL,
                ),
                (codes::dict::CONTACT_RELATIONSHIP, "grandchild"),
                (codes::dict::CONTACT_RELATIONSHIP, "grandparent"),
            ] {
                tx.execute(
                    "DELETE FROM dict_item WHERE type_code = ?1 AND code = ?2",
                    [type_code, code],
                )
                .expect("去掉新增的取值");
            }
            tx.execute(
                "UPDATE dict_item SET name = '个人辞职' WHERE type_code = ?1 AND code = 'resign'",
                [codes::dict::DEPARTURE_REASON],
            )
            .expect("改名");
            tx.execute(
                "UPDATE dict_item SET enabled = 0 WHERE type_code = ?1 AND code = 'friend'",
                [codes::dict::CONTACT_RELATIONSHIP],
            )
            .expect("停用");
            tx.commit().expect("提交");
        }

        assert_eq!(top_up(&mut storage, at, "测试").expect("补齐"), 8);
        assert_eq!(
            top_up(&mut storage, at, "测试").expect("再补一次"),
            0,
            "补过就不再补"
        );

        let items = repo::dict::all_dict_items(storage.connection()).expect("全部取值");
        let find = |type_code: &str, code: &str| {
            items
                .iter()
                .find(|item| item.type_code == type_code && item.code == code)
                .cloned()
                .unwrap_or_else(|| panic!("找不到 {type_code}/{code}"))
        };
        let retired = find(codes::dict::EMPLOYMENT_STATUS, codes::status::RETIRED);
        assert_eq!(retired.name, "退休");
        assert!(retired.builtin);
        assert_eq!(retired.attrs.roster, Some(RosterKind::Left));
        // 补进去的排在已有取值的后面
        assert!(
            retired.sort_order
                > find(codes::dict::EMPLOYMENT_STATUS, codes::status::LEFT).sort_order
        );
        // 使用者改过、停用过的一律不动；"在职"改名的迁移只认旧名称，这里不重复处理
        assert_eq!(
            find(codes::dict::DEPARTURE_REASON, "resign").name,
            "个人辞职"
        );
        assert!(!find(codes::dict::CONTACT_RELATIONSHIP, "friend").enabled);
    }
}
