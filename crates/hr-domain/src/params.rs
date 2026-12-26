//! 系统参数：带生效日期的数值和规则都放在这里，由使用者维护，不写死在代码里。
//!
//! 字典是"取值列表"，参数是"一条规则或一个数"，两者分开（设计方案 6.5 节）。
//! 每个参数在这里登记：键、名称、默认值、种类和给使用者看的说明；界面照这份清单生成编辑项。

use crate::error::DomainError;
use crate::mask::MaskRules;

/// 参数的取值种类，决定界面上怎么编辑、怎么校验。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    /// 一行文字。
    Text,
    /// 整数。
    Integer,
    /// 逗号分隔的整数（例如提前天数 `60,30`）。
    IntegerList,
    /// 从几个选项里选一个。
    Choice(&'static [(&'static str, &'static str)]),
    /// 结构化的规则（JSON），界面上用专门的编辑器。
    Structured,
}

/// 一个参数的登记信息。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamSpec {
    /// 存库用的键。
    pub key: &'static str,
    /// 界面上的名称。
    pub label: &'static str,
    /// 没有设置时用的值；空串表示"没有默认值，需要使用者设置"。
    pub default: &'static str,
    pub kind: ParamKind,
    /// 给使用者看的说明。
    pub description: &'static str,
    /// 属于哪一组（界面上分块显示）。
    pub group: &'static str,
}

const CUTOFF_CHOICES: &[(&str, &str)] = &[
    ("previous_month_end", "截止到上月末（现有表格的做法）"),
    ("as_of", "截止到当天"),
];

/// 内退名册"距离退休时间"按哪个年龄算。
pub const RETIREMENT_AGE_BASIS_CHOICES: &[(&str, &str)] = &[
    ("reform", "改革后的法定退休年龄（含延迟）"),
    ("original", "改革前的法定退休年龄"),
];

/// 全部系统参数。
pub const PARAMS: &[ParamSpec] = &[
    ParamSpec {
        key: "company.name",
        label: "公司名称",
        default: "",
        kind: ParamKind::Text,
        description: "用在花名册的标题里，例如「××公司人员名册」里的「××公司」。",
        group: "单位与报表",
    },
    ParamSpec {
        key: "company.short_name",
        label: "公司简称",
        default: "",
        kind: ParamKind::Text,
        description: "用在导出文件名的开头。",
        group: "单位与报表",
    },
    ParamSpec {
        key: "report.title.active",
        label: "在职人员名册的标题模板",
        default: "{company}在职人员名册（截止{date}）",
        kind: ParamKind::Text,
        description: "可用占位符：{company} 公司名称、{date} 截止日期（2026年12月18日）。",
        group: "单位与报表",
    },
    ParamSpec {
        key: "report.title.left",
        label: "离职人员花名册的标题模板",
        default: "{company}离职人员花名册（{period}）",
        kind: ParamKind::Text,
        description: "可用占位符：{company}、{period} 统计期间（2026年1月—9月）、{date} 截止日期。",
        group: "单位与报表",
    },
    ParamSpec {
        key: "report.title.early_retired",
        label: "内退人员花名册的标题模板",
        default: "{company}内退人员花名册（截止{date}）",
        kind: ParamKind::Text,
        description: "可用占位符：{company}、{date}。",
        group: "单位与报表",
    },
    ParamSpec {
        key: "report.title.not_joined",
        label: "未正式入职人员花名册的标题模板",
        default: "{company}占编制未正式办理入职人员花名册（截止{date}）",
        kind: ParamKind::Text,
        description: "可用占位符：{company}、{date}。",
        group: "单位与报表",
    },
    ParamSpec {
        key: "report.file_name_rule",
        label: "导出文件名规则",
        default: "{short}{roster}{yyyymmdd}",
        kind: ParamKind::Text,
        description: "可用占位符：{short} 公司简称、{roster} 花名册名称、{yyyymmdd} 导出当天的日期。",
        group: "单位与报表",
    },
    ParamSpec {
        key: "label.group_entry",
        label: "「进入上级体系时间」在界面上的名称",
        default: "进入上级体系时间",
        kind: ParamKind::Text,
        description: "花名册里这一列的表头各单位叫法不同，按你们的写法填；导入和导出都用它。",
        group: "单位与报表",
    },
    ParamSpec {
        key: "tenure.cutoff",
        label: "工龄计算截止规则",
        default: "previous_month_end",
        kind: ParamKind::Choice(CUTOFF_CHOICES),
        description: "工龄、体系内工作时间算到哪个月为止。",
        group: "计算规则",
    },
    ParamSpec {
        key: "reminder.contract_days",
        label: "合同到期提前提醒天数",
        default: "60,30",
        kind: ParamKind::IntegerList,
        description: "用逗号隔开，每一档提醒一次；落在最小的一档以内算紧急。留空则不提醒。",
        group: "到期提醒",
    },
    ParamSpec {
        key: "reminder.qualification_days",
        label: "资格证到期提前提醒天数",
        default: "",
        kind: ParamKind::IntegerList,
        description: "用逗号隔开。留空则不提醒。",
        group: "到期提醒",
    },
    ParamSpec {
        key: "reminder.retirement_days",
        label: "临近退休提前提醒天数",
        default: "",
        kind: ParamKind::IntegerList,
        description: "用逗号隔开。按这个人的计划退休日期算（没设置计划的按现行法定退休日期）；需要先在下面录入法定退休年龄表，否则算不出退休日期。",
        group: "到期提醒",
    },
    ParamSpec {
        key: "retirement.age_table",
        label: "法定退休年龄表",
        default: "",
        kind: ParamKind::Structured,
        description: "每一行是一个退休年龄类别：适用的性别、改革前的退休年龄，以及渐进式延迟的规则。由使用者按现行政策录入（可以点「按现行政策填入」），系统不预置。",
        group: "计算规则",
    },
    ParamSpec {
        key: "retirement.policy_start",
        label: "延迟退休政策起始年月",
        default: "2025-01",
        kind: ParamKind::Text,
        description: "写成 2025-01 这样的年月。法定退休年龄表里有延迟规则的行，从这个年月起按出生年月逐月推迟。",
        group: "计算规则",
    },
    ParamSpec {
        key: "roster.retirement_age_basis",
        label: "内退名册「距离退休时间」按哪个年龄算",
        default: "reform",
        kind: ParamKind::Choice(RETIREMENT_AGE_BASIS_CHOICES),
        description: "现有表格的表头写的是「原法定退休时间」。默认按改革后的法定退休年龄（含延迟）算；上报要求和原表一致时改成改革前的。",
        group: "计算规则",
    },
    ParamSpec {
        key: "status_flow.transitions",
        label: "在岗状态的流转表",
        default: "",
        kind: ParamKind::Structured,
        description: "哪些状态之间允许办变动。界面上用表格维护。",
        group: "计算规则",
    },
    ParamSpec {
        key: "mask.rules",
        label: "敏感信息的掩码规则",
        default: "",
        kind: ParamKind::Structured,
        description: "身份证号、电话、地址默认显示几位。",
        group: "保密",
    },
    ParamSpec {
        key: "backup.dir",
        label: "备份目录",
        default: "",
        kind: ParamKind::Text,
        description: "留空表示放在数据目录下的 backups 文件夹里。",
        group: "备份",
    },
    ParamSpec {
        key: "backup.keep",
        label: "备份保留份数",
        default: "10",
        kind: ParamKind::Integer,
        description: "超过份数时删掉最旧的备份。退出时、升级和恢复前自动做的备份共用这个上限；手动备份不受限制。",
        group: "备份",
    },
];

/// 按键找参数的登记信息。
pub fn spec(key: &str) -> Option<&'static ParamSpec> {
    PARAMS.iter().find(|spec| spec.key == key)
}

/// 参数的默认值。没有登记过的键没有默认值。
pub fn default_value(key: &str) -> Option<&'static str> {
    match key {
        "status_flow.transitions" => Some(STATUS_FLOW_JSON),
        "mask.rules" => Some(MASK_RULES_JSON),
        _ => spec(key).map(|spec| spec.default),
    }
}

/// 流转表参数的默认内容（[`crate::status_flow::default_transitions`] 的 JSON）。
pub const STATUS_FLOW_JSON: &str = r#"[{"from":"not_joined","to":"on_duty","change_types":["onboard"]},{"from":"on_duty","to":"early_retired","change_types":["early_retire"]},{"from":"on_duty","to":"standby","change_types":["standby"]},{"from":"on_duty","to":"left","change_types":["leave"]},{"from":"on_duty","to":"retired","change_types":["retire"]},{"from":"standby","to":"on_duty","change_types":["resume"]},{"from":"standby","to":"left","change_types":["leave"]},{"from":"standby","to":"retired","change_types":["retire"]},{"from":"early_retired","to":"left","change_types":["leave"]},{"from":"early_retired","to":"retired","change_types":["retire"]},{"from":"left","to":"on_duty","change_types":["rehire"]},{"from":"retired","to":"on_duty","change_types":["rehire"]}]"#;

/// 升级前的默认流转表（[`crate::status_flow::previous_transitions`] 的 JSON）。
/// 迁移 003 用它识别"库里存的还是没改过的旧默认值"的流转表，把它换成新的；测试核对两处一字不差。
pub const PREVIOUS_STATUS_FLOW_JSON: &str = r#"[{"from":"not_joined","to":"on_duty","change_types":["onboard"]},{"from":"on_duty","to":"early_retired","change_types":["early_retire"]},{"from":"on_duty","to":"standby","change_types":["standby"]},{"from":"on_duty","to":"left","change_types":["leave","retire"]},{"from":"standby","to":"on_duty","change_types":["resume"]},{"from":"standby","to":"left","change_types":["leave","retire"]},{"from":"early_retired","to":"left","change_types":["retire","leave"]}]"#;

/// 掩码规则参数的默认内容。
pub const MASK_RULES_JSON: &str =
    r#"{"id_head":6,"id_tail":4,"phone_tail":4,"address_head":6,"card_tail":4}"#;

/// 掩码规则写错时的提示。
const MASK_RULES_HINT: &str = r#"掩码规则格式不对，应该形如 {"id_head":6,"id_tail":4,"phone_tail":4,"address_head":6,"card_tail":4}"#;

/// 一个参数此刻生效的值：使用者设过的值，否则是默认值。没有登记过的键返回 `None`。
pub fn effective_value<'a>(key: &str, stored: Option<&'a str>) -> Option<&'a str> {
    match stored {
        Some(value) => Some(value),
        None => default_value(key),
    }
}

/// 解析逗号或顿号分隔的整数列表（提前天数）。空白表示没设置，返回空列表。
pub fn parse_integer_list(value: &str) -> Result<Vec<i64>, DomainError> {
    let mut numbers = Vec::new();
    for part in value.split([',', '，', '、', ';', '；']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let number: i64 = part.parse().map_err(|_| {
            DomainError::general(format!("「{part}」不是整数，请写成 60,30 这样的形式"))
        })?;
        if number < 0 {
            return Err(DomainError::general("提前天数不能是负数"));
        }
        numbers.push(number);
    }
    Ok(numbers)
}

/// 把整数列表写回参数值的形式（逗号分隔），和 [`parse_integer_list`] 相对。
pub fn format_integer_list(numbers: &[i64]) -> String {
    numbers
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// 掩码规则写成参数值（JSON），和 [`parse_mask_rules`] 相对。
pub fn mask_rules_json(rules: &MaskRules) -> String {
    serde_json::to_string(rules).unwrap_or_default()
}

/// 法定退休年龄表写成参数值（JSON），和 [`parse_retirement_rules`] 相对。
pub fn retirement_rules_json(rules: &[crate::roster::RetirementRule]) -> String {
    serde_json::to_string(rules).unwrap_or_default()
}

/// 状态流转表写成参数值（JSON），和 [`parse_transitions`] 相对。
pub fn transitions_json(transitions: &[crate::status_flow::Transition]) -> String {
    serde_json::to_string(transitions).unwrap_or_default()
}

/// 从参数值里读出掩码规则；没有设置或格式不对时用默认规则。
pub fn parse_mask_rules(value: &str) -> MaskRules {
    serde_json::from_str(value.trim()).unwrap_or_default()
}

/// 从参数值里读出法定退休年龄表；没有设置或格式不对时是空表（这时不算退休提醒）。
pub fn parse_retirement_rules(value: &str) -> Vec<crate::roster::RetirementRule> {
    if value.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str(value).unwrap_or_default()
}

/// 从参数值里读出状态流转表；没有设置或格式不对时用默认的那张。
pub fn parse_transitions(value: &str) -> crate::status_flow::TransitionTable {
    let parsed = serde_json::from_str::<Vec<crate::status_flow::Transition>>(value.trim());
    parsed.map_or_else(
        |_| crate::status_flow::TransitionTable::default_table(),
        crate::status_flow::TransitionTable::new,
    )
}

/// 检查一个参数值写得对不对，存进去之前调用。
pub fn validate_value(key: &str, value: &str) -> Result<(), DomainError> {
    let Some(spec) = spec(key) else {
        return Err(DomainError::general(format!("没有名为「{key}」的系统参数")));
    };
    let value = value.trim();
    match spec.kind {
        ParamKind::Integer => {
            value
                .parse::<i64>()
                .map_err(|_| DomainError::general(format!("「{}」要填整数", spec.label)))?;
        }
        ParamKind::IntegerList => {
            parse_integer_list(value)?;
        }
        ParamKind::Choice(choices) => {
            if !value.is_empty() && !choices.iter().any(|(code, _)| *code == value) {
                return Err(DomainError::general(format!(
                    "「{}」不在可选的范围内",
                    spec.label
                )));
            }
        }
        ParamKind::Text => {
            if key == "retirement.policy_start" && !value.is_empty() {
                crate::dates::YearMonth::parse(value).ok_or_else(|| {
                    DomainError::general("延迟退休政策起始年月要写成 2025-01 这样的年月")
                })?;
            }
        }
        ParamKind::Structured => match key {
            "mask.rules" if !value.is_empty() => {
                // 先要求是一个对象：serde 对结构体也接受数组（按位置取值），"[]" 会被当成"全用默认"
                let object: serde_json::Map<String, serde_json::Value> =
                    serde_json::from_str(value)
                        .map_err(|_| DomainError::general(MASK_RULES_HINT))?;
                serde_json::from_value::<MaskRules>(serde_json::Value::Object(object))
                    .map_err(|_| DomainError::general(MASK_RULES_HINT))?;
            }
            "status_flow.transitions" if !value.is_empty() => {
                let transitions: Vec<crate::status_flow::Transition> = serde_json::from_str(value)
                    .map_err(|_| DomainError::general("状态流转表的格式不对"))?;
                for transition in &transitions {
                    if transition.from.is_empty() || transition.to.is_empty() {
                        return Err(DomainError::general(
                            "状态流转表里有没填完整的行：变动前、变动后都要选状态",
                        ));
                    }
                }
            }
            "retirement.age_table" if !value.is_empty() => {
                let rules: Vec<crate::roster::RetirementRule> = serde_json::from_str(value)
                    .map_err(|_| DomainError::general("法定退休年龄表的格式不对"))?;
                let mut keys = Vec::new();
                for rule in &rules {
                    if rule.gender.trim().is_empty() {
                        return Err(DomainError::general("法定退休年龄表里有没选性别的行"));
                    }
                    if !(0..=120).contains(&rule.years) || !(0..=11).contains(&rule.months) {
                        return Err(DomainError::general(
                            "法定退休年龄表里的岁数要在 0 到 120 之间、月数要在 0 到 11 之间",
                        ));
                    }
                    if rule.delay_step < 0 || rule.max_delay < 0 {
                        return Err(DomainError::general("法定退休年龄表里的延迟规则不能是负数"));
                    }
                    // 有编码的行之间不能重复（员工的退休年龄类别按编码指过来）
                    if !rule.code.trim().is_empty() {
                        let code = rule.code.trim().to_string();
                        if keys.contains(&code) {
                            return Err(DomainError::general(format!(
                                "法定退休年龄表里编码「{code}」出现了两次"
                            )));
                        }
                        keys.push(code);
                    }
                }
            }
            _ => {}
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_parameter_is_registered_once_with_a_group() {
        let mut keys: Vec<&str> = PARAMS.iter().map(|spec| spec.key).collect();
        keys.sort_unstable();
        let mut unique = keys.clone();
        unique.dedup();
        assert_eq!(keys, unique, "参数的键不能重复");
        for spec in PARAMS {
            assert!(
                !spec.label.is_empty() && !spec.description.is_empty() && !spec.group.is_empty()
            );
            assert!(!spec.key.is_empty() && spec.key.contains('.'));
        }
        assert_eq!(spec("tenure.cutoff").unwrap().label, "工龄计算截止规则");
        assert!(spec("no.such.key").is_none());
    }

    #[test]
    fn defaults_come_back_for_unset_parameters() {
        assert_eq!(default_value("reminder.contract_days"), Some("60,30"));
        assert_eq!(default_value("reminder.qualification_days"), Some(""));
        assert_eq!(default_value("backup.keep"), Some("10"));
        assert_eq!(default_value("no.such.key"), None);
        assert_eq!(effective_value("backup.keep", None), Some("10"));
        assert_eq!(effective_value("backup.keep", Some("5")), Some("5"));
        let transitions: Vec<crate::status_flow::Transition> =
            serde_json::from_str(STATUS_FLOW_JSON).unwrap();
        assert_eq!(
            transitions,
            crate::status_flow::default_transitions(),
            "默认 JSON 与代码里的表一致"
        );
        let previous: Vec<crate::status_flow::Transition> =
            serde_json::from_str(PREVIOUS_STATUS_FLOW_JSON).unwrap();
        assert_eq!(
            previous,
            crate::status_flow::previous_transitions(),
            "旧默认 JSON 与代码里的旧表一致（迁移 003 靠它逐字比对）"
        );
        assert_eq!(parse_mask_rules(""), MaskRules::default());
        assert_eq!(parse_mask_rules(MASK_RULES_JSON), MaskRules::default());
        assert_eq!(parse_mask_rules("坏的 json"), MaskRules::default());
    }

    #[test]
    fn integer_lists_accept_common_separators_and_reject_garbage() {
        assert_eq!(parse_integer_list("60,30").unwrap(), vec![60, 30]);
        assert_eq!(parse_integer_list(" 90 ").unwrap(), vec![90]);
        assert_eq!(parse_integer_list("60，30、45").unwrap(), vec![60, 30, 45]);
        assert_eq!(parse_integer_list("").unwrap(), Vec::<i64>::new());
        assert_eq!(parse_integer_list(" , ").unwrap(), Vec::<i64>::new());
        assert!(parse_integer_list("60,abc").is_err());
        assert!(parse_integer_list("-1").is_err());
        assert_eq!(format_integer_list(&[90, 60, 30]), "90,60,30");
        assert_eq!(format_integer_list(&[]), "");
    }

    #[test]
    fn structured_rules_survive_a_round_trip_through_their_json_form() {
        let rules = MaskRules {
            id_head: 6,
            id_tail: 4,
            phone_tail: 4,
            address_head: 8,
            card_tail: 6,
        };
        assert_eq!(parse_mask_rules(&mask_rules_json(&rules)), rules);
        assert!(
            validate_value("mask.rules", &mask_rules_json(&rules)).is_ok(),
            "写出来的形式要能通过参数校验"
        );
        // 老库里存的规则没有 card_tail 这一项：校验照常通过，读出来按默认值
        let old_json = r#"{"id_head":6,"id_tail":4,"phone_tail":4,"address_head":6}"#;
        assert!(validate_value("mask.rules", old_json).is_ok());
        assert_eq!(parse_mask_rules(old_json).card_tail, 4);

        let retirement = [crate::roster::RetirementRule {
            gender: "male".to_string(),
            years: 60,
            months: 3,
            ..crate::roster::RetirementRule::default()
        }];
        assert_eq!(
            parse_retirement_rules(&retirement_rules_json(&retirement)),
            retirement
        );
        assert!(
            validate_value("retirement.age_table", &retirement_rules_json(&retirement)).is_ok()
        );

        let transitions = crate::status_flow::default_transitions();
        assert_eq!(
            parse_transitions(&transitions_json(&transitions)).transitions(),
            transitions.as_slice()
        );
        assert!(validate_value("status_flow.transitions", &transitions_json(&transitions)).is_ok());
    }

    #[test]
    fn values_are_checked_against_their_kind() {
        assert!(validate_value("backup.keep", "20").is_ok());
        assert!(validate_value("backup.keep", "很多").is_err());
        assert!(validate_value("reminder.contract_days", "60,30").is_ok());
        assert!(validate_value("reminder.contract_days", "").is_ok());
        assert!(validate_value("tenure.cutoff", "as_of").is_ok());
        assert!(validate_value("tenure.cutoff", "someday").is_err());
        assert!(validate_value("company.name", "任何文字").is_ok());
        assert!(validate_value("mask.rules", MASK_RULES_JSON).is_ok());
        assert!(validate_value("mask.rules", "[]").is_err());
        // 键名拼错不能悄悄按默认值存进去
        assert!(validate_value("mask.rules", r#"{"id_heed":6}"#).is_err());
        assert!(validate_value("status_flow.transitions", STATUS_FLOW_JSON).is_ok());
        assert!(
            validate_value(
                "status_flow.transitions",
                r#"[{"from":"","to":"left","change_types":[]}]"#
            )
            .is_err()
        );
        assert!(
            validate_value(
                "retirement.age_table",
                r#"[{"gender":"male","years":60,"months":0}]"#
            )
            .is_ok()
        );
        assert!(validate_value("retirement.age_table", r#"[{"gender":"male"}]"#).is_err());
        assert!(validate_value("no.such.key", "1").is_err());
    }

    #[test]
    fn retirement_parameters_are_checked() {
        // "按现行政策填入"的三行能通过校验；延迟规则、编码都写进去
        let rules = crate::retirement::current_policy_rules();
        assert!(validate_value("retirement.age_table", &retirement_rules_json(&rules)).is_ok());
        assert_eq!(
            parse_retirement_rules(&retirement_rules_json(&rules)),
            rules
        );
        // 编码重复、没选性别、岁数离谱、延迟规则是负数：都拒绝并说明原因
        let duplicated = r#"[{"code":"male","gender":"male","years":60},{"code":"male","gender":"female","years":55}]"#;
        let error = validate_value("retirement.age_table", duplicated).unwrap_err();
        assert!(error.to_string().contains("出现了两次"), "{error}");
        let error =
            validate_value("retirement.age_table", r#"[{"gender":"","years":60}]"#).unwrap_err();
        assert!(error.to_string().contains("没选性别"), "{error}");
        let error = validate_value("retirement.age_table", r#"[{"gender":"male","years":150}]"#)
            .unwrap_err();
        assert!(error.to_string().contains("0 到 120"), "{error}");
        let error = validate_value(
            "retirement.age_table",
            r#"[{"gender":"male","years":60,"delay_step":-1}]"#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("不能是负数"), "{error}");

        // 政策起始年月写成年月
        assert_eq!(default_value("retirement.policy_start"), Some("2025-01"));
        assert!(validate_value("retirement.policy_start", "2025-01").is_ok());
        assert!(validate_value("retirement.policy_start", "2025年1月").is_ok());
        assert!(validate_value("retirement.policy_start", "2025/13").is_err());
        let error = validate_value("retirement.policy_start", "2025-01-01").unwrap_err();
        assert!(error.to_string().contains("2025-01 这样的年月"), "{error}");
        // 内退名册的口径只能二选一，默认按改革后的年龄
        assert_eq!(default_value("roster.retirement_age_basis"), Some("reform"));
        assert!(validate_value("roster.retirement_age_basis", "original").is_ok());
        assert!(validate_value("roster.retirement_age_basis", "before").is_err());
    }
}
