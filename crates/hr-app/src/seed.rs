//! 预置的数据字典（设计方案 6.5 节）。
//!
//! 三种维护方式：预置可改（来自现有表格的 8 个、参照国家标准的 5 个、系统建议的 3 个）、
//! 使用者自建（年度考核等次，取值已由使用者 2026-12-19 确认）、系统内置只读（3 个）。
//! 预置只执行一次：库里已经做过预置就不再写入，使用者后来改的名称、停用的取值都不会被覆盖。
//! 程序后来新增的预置取值（新状态、新变动类型）由 [`top_up`] 每次启动按编码补齐，同样不动已有的。
//! 国家标准的取值以现行有效版本为准，上线前请使用者核对一遍（设计方案的要求）。

use hr_domain::model::codes;
use hr_domain::model::{DictItem, DictType, DictionaryGroup, ItemAttrs, RosterKind};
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
