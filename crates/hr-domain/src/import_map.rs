//! 导入现有花名册时的对应规则：表头的每一列对应到名册的哪一列、重名的列怎么区分、职级文字怎么拆。
//!
//! 现有表格的列顺序和表头文字见设计方案 2.4 节、6.3 节。这里只做"认列"和"拆文字"，都是纯函数；
//! 读文件、查档案、写库在服务层。列的键和 [`crate::roster::columns`] 一致：导入认的列就是导出写的列。

use serde::{Deserialize, Serialize};

use crate::model::RosterKind;
use crate::roster::{self, RosterColumn};
use crate::text_split;

/// 表头文字的规范形式：去掉括号里的说明和所有空白。
/// `在岗状态 （在岗、内退、待岗）` 和 `在岗状态` 算同一个。
pub fn normalize_header(text: &str) -> String {
    text_split::strip_parentheses(text)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect()
}

/// 某种名册的列里，表头规范化后是这个文字的有哪些列。
fn candidates(columns: &[RosterColumn], header: &str) -> Vec<&'static str> {
    let wanted = normalize_header(header);
    if wanted.is_empty() {
        return Vec::new();
    }
    columns
        .iter()
        .filter(|column| normalize_header(&column.header) == wanted)
        .map(|column| column.key)
        .collect()
}

/// 保存下来的对应模板：表头文字 → 列键。使用者调整过对应关系后保存，下次导入先按它来。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderTemplate {
    /// 表头原文和对应的列键，顺序和文件里的列一致。
    pub pairs: Vec<(String, String)>,
}

impl HeaderTemplate {
    /// 从一次对应结果生成模板。
    pub fn from_mapping(headers: &[String], mapping: &[Option<&str>]) -> Self {
        Self {
            pairs: headers
                .iter()
                .zip(mapping)
                .filter_map(|(header, key)| {
                    key.map(|key| (header.trim().to_string(), key.to_string()))
                })
                .collect(),
        }
    }

    /// 表头是 `header` 的列对应的键；模板里没有时是 `None`。
    pub fn key_for(&self, header: &str) -> Option<&str> {
        let wanted = normalize_header(header);
        self.pairs
            .iter()
            .find(|(saved, _)| normalize_header(saved) == wanted)
            .map(|(_, key)| key.as_str())
    }
}

/// 自动对应：`headers` 是表头各列的文字，返回每一列对应的列键；认不出的列是 `None`。
pub fn map_headers(
    kind: RosterKind,
    headers: &[String],
    group_entry_label: &str,
) -> Vec<Option<&'static str>> {
    map_with_template(kind, headers, group_entry_label, None)
}

/// 先按保存的模板对应（表头文字相同的列），模板里没有的列再按表头文字自动对应。
///
/// 同一个表头在名册里对应两列时（两列都叫"毕业院校和专业"）：左边最近的已对应列是"全日制学历学位"
/// 就算全日制那一列，是"在职学历学位"就算在职那一列；分不出来按出现的先后（第一次、第二次）。
/// 同一个列键最后只会给一列：再次出现的列不再对应，免得同一项导两遍。
pub fn map_with_template(
    kind: RosterKind,
    headers: &[String],
    group_entry_label: &str,
    template: Option<&HeaderTemplate>,
) -> Vec<Option<&'static str>> {
    let columns = roster::columns(kind, group_entry_label);

    // 第一遍：每列的候选键
    let options: Vec<Vec<&'static str>> = headers
        .iter()
        .map(|header| {
            let from_template = template
                .and_then(|template| template.key_for(header))
                .and_then(|key| columns.iter().find(|column| column.key == key))
                .map(|column| column.key);
            match from_template {
                Some(key) => vec![key],
                None => candidates(&columns, header),
            }
        })
        .collect();

    // 第二遍：候选不止一个的，看左边最近的已对应列是什么学历
    let mut solved: Vec<Option<&'static str>> = vec![None; headers.len()];
    for index in 0..headers.len() {
        let choices = &options[index];
        solved[index] = match choices.as_slice() {
            [] => None,
            [only] => Some(*only),
            _ => {
                let left = solved[..index].iter().flatten().next_back().copied();
                let pick = |part: &str| {
                    choices
                        .iter()
                        .copied()
                        .find(|key| key.contains(part) && !key.ends_with(part))
                };
                let by_left = match left {
                    Some("full_time") => pick("full_time"),
                    Some("in_service") => pick("in_service"),
                    _ => None,
                };
                by_left.or_else(|| {
                    // 分不出来：这是同一个表头第几次出现就取第几个候选
                    let ordinal = headers[..=index]
                        .iter()
                        .filter(|earlier| {
                            normalize_header(earlier) == normalize_header(&headers[index])
                        })
                        .count()
                        .saturating_sub(1);
                    choices.get(ordinal).copied()
                })
            }
        };
    }

    // 第三遍：同一个键只给第一次出现的那一列
    let mut used: Vec<&'static str> = Vec::new();
    for slot in solved.iter_mut() {
        let duplicate = slot.is_some_and(|key| used.contains(&key));
        if duplicate {
            *slot = None;
        } else if let Some(key) = *slot {
            used.push(key);
        }
    }
    solved
}

/// 猜一个工作表是哪张名册：先看标题和工作表名里的字，再看表头和哪张名册的列对得最多。
/// 猜不出时返回 `None`，由使用者自己选。
pub fn guess_kind(
    sheet_name: &str,
    title: &str,
    headers: &[String],
    group_entry_label: &str,
) -> Option<RosterKind> {
    let words = |text: &str| {
        [
            ("离职", RosterKind::Left),
            ("内退", RosterKind::EarlyRetired),
            ("未正式", RosterKind::NotJoined),
            ("占编制", RosterKind::NotJoined),
            ("未入职", RosterKind::NotJoined),
            ("在职", RosterKind::Active),
        ]
        .into_iter()
        .find(|(word, _)| text.contains(word))
        .map(|(_, kind)| kind)
    };
    if let Some(kind) = words(title).or_else(|| words(sheet_name)) {
        return Some(kind);
    }
    RosterKind::ALL
        .into_iter()
        .map(|kind| {
            let matched = map_headers(kind, headers, group_entry_label)
                .into_iter()
                .flatten()
                .filter(|key| !is_derived(key))
                .count();
            (kind, matched)
        })
        .max_by_key(|(_, matched)| *matched)
        .filter(|(_, matched)| *matched >= 3)
        .map(|(kind, _)| kind)
}

/// 导出时算出来、导入时不用理会的列（序号、年龄、工龄、距离退休的月数）。
pub fn is_derived(key: &str) -> bool {
    matches!(
        key,
        "seq" | "age" | "tenure" | "system_tenure" | "months_to_retirement"
    )
}

/// 对应关系里有没有问题：同一个列键给了两列时返回提示（没有问题时是空的）。
pub fn mapping_problems(
    kind: RosterKind,
    headers: &[String],
    mapping: &[Option<&str>],
    group_entry_label: &str,
) -> Vec<String> {
    let mut problems = Vec::new();
    let columns = roster::columns(kind, group_entry_label);
    for column in &columns {
        let count = mapping
            .iter()
            .filter(|key| **key == Some(column.key))
            .count();
        if count > 1 {
            let names: Vec<String> = headers
                .iter()
                .zip(mapping)
                .filter(|(_, key)| **key == Some(column.key))
                .map(|(header, _)| format!("「{}」", header.trim()))
                .collect();
            problems.push(format!(
                "这几列都对应到「{}」：{}。每一项只能对应一列，请把多余的列改成「不导入」。",
                column.header,
                names.join("、")
            ));
        }
    }
    problems
}

/// 职级文字拆出来的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GradeText {
    /// 职级的编码，例如 `R7`；只有括号里的说明时为空。
    pub code: String,
    /// 括号里的说明，例如 `管理`、`非管理`。怎么解释由调用方按字典决定。
    pub note: Option<String>,
}

/// 拆职级文字：`R7（管理）` → 编码 `R7`、说明 `管理`；`R5` → 只有编码。
/// 括号里的通道说明是新建职级时的依据；库里已经有这个编码时以库里的档案为准。
pub fn parse_grade(text: &str) -> GradeText {
    let code = text_split::strip_parentheses(text).trim().to_string();
    let note = first_bracket(text)
        .map(|inner| inner.trim().to_string())
        .filter(|inner| !inner.is_empty());
    GradeText { code, note }
}

/// 第一对括号里的文字（中英文括号都算）。按字符找，全角括号占三个字节。
fn first_bracket(text: &str) -> Option<String> {
    let open = text
        .char_indices()
        .find(|(_, ch)| matches!(ch, '（' | '('))?;
    let rest = &text[open.0 + open.1.len_utf8()..];
    let end = rest
        .char_indices()
        .find(|(_, ch)| matches!(ch, '）' | ')'))
        .map_or(rest.len(), |(index, _)| index);
    Some(rest[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(kind: RosterKind) -> Vec<String> {
        roster::columns(kind, "进入上级体系时间")
            .into_iter()
            .map(|column| column.header)
            .collect()
    }

    fn keys<'a>(mapping: &[Option<&'a str>]) -> Vec<&'a str> {
        mapping.iter().copied().flatten().collect()
    }

    #[test]
    fn every_header_of_the_current_rosters_is_recognized() {
        for kind in RosterKind::ALL {
            let headers = headers(kind);
            let mapping = map_headers(kind, &headers, "进入上级体系时间");
            assert_eq!(
                mapping,
                roster::columns(kind, "进入上级体系时间")
                    .iter()
                    .map(|column| Some(column.key))
                    .collect::<Vec<_>>(),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn headers_are_matched_ignoring_notes_and_spacing() {
        let headers = [
            "  序号 ",
            "在岗状态 （在岗、内退、待岗）",
            "经济补偿金具体金额（单位：元)",
            " 进入上级体系时间",
            "不知道是什么的列",
            "",
        ]
        .map(str::to_string);
        let mapping = map_headers(RosterKind::Active, &headers, "进入上级体系时间");
        assert_eq!(mapping[0], Some("seq"));
        assert_eq!(mapping[1], Some("status"));
        assert_eq!(mapping[3], Some("group_entry"));
        assert_eq!(mapping[4..], [None, None], "认不出的列不对应");
        // 左离职名册才有的列
        let left = map_headers(RosterKind::Left, &headers[2..3], "进入上级体系时间");
        assert_eq!(left[0], Some("severance_amount"));
    }

    #[test]
    fn duplicate_headers_follow_the_education_column_on_their_left() {
        // 院校和专业两列同名，靠左边的学历列区分；学历列调换了位置也认得出
        let headers = [
            "姓名",
            "在职学历学位",
            "毕业院校和专业",
            "全日制学历学位",
            "毕业院校和专业",
        ]
        .map(str::to_string);
        let mapping = map_headers(RosterKind::Active, &headers, "进入上级体系时间");
        assert_eq!(mapping[2], Some("in_service_school"));
        assert_eq!(mapping[4], Some("full_time_school"));
    }

    #[test]
    fn duplicate_headers_without_a_guide_follow_their_order() {
        // 左边没有学历列时：第一次出现算全日制，第二次算在职
        let headers = ["毕业院校和专业", "毕业院校和专业"].map(str::to_string);
        let mapping = map_headers(RosterKind::Active, &headers, "进入上级体系时间");
        assert_eq!(keys(&mapping), ["full_time_school", "in_service_school"]);
    }

    #[test]
    fn a_key_is_never_mapped_twice() {
        let headers = ["姓名", " 姓名 ", "性别"].map(str::to_string);
        let mapping = map_headers(RosterKind::Active, &headers, "进入上级体系时间");
        assert_eq!(mapping, [Some("name"), None, Some("gender")]);
        assert_eq!(
            mapping_problems(RosterKind::Active, &headers, &mapping, "x"),
            Vec::<String>::new()
        );

        let twice = [Some("name"), Some("name"), Some("gender")];
        let problems = mapping_problems(RosterKind::Active, &headers, &twice, "x");
        assert_eq!(problems.len(), 1);
        assert!(
            problems[0].contains("「姓名」、「姓名」"),
            "{}",
            problems[0]
        );
    }

    #[test]
    fn templates_win_over_automatic_matching() {
        // 使用者把"备注"列改成对应"紧急联系人及联系方式"并存成模板，下次先按模板来
        let headers = ["姓名", "备注", "性别"].map(str::to_string);
        let adjusted = [Some("name"), Some("contact"), Some("gender")];
        let template = HeaderTemplate::from_mapping(&headers, &adjusted);
        assert_eq!(template.pairs.len(), 3);
        let mapping = map_with_template(RosterKind::Active, &headers, "x", Some(&template));
        assert_eq!(mapping, [Some("name"), Some("contact"), Some("gender")]);

        // 模板里出现了别的名册的键，或键已经不存在了：这一列回到自动对应
        let foreign = HeaderTemplate {
            pairs: vec![("性别".to_string(), "reason".to_string())],
        };
        let mapping = map_with_template(RosterKind::Active, &headers, "x", Some(&foreign));
        assert_eq!(mapping[2], Some("gender"));

        // 模板里没有的列照样自动对应
        let more = ["姓名", "备注", "性别", "民族"].map(str::to_string);
        let mapping = map_with_template(RosterKind::Active, &more, "x", Some(&template));
        assert_eq!(mapping[3], Some("ethnicity"));
    }

    #[test]
    fn grade_text_is_split_into_code_and_note() {
        let some = |code: &str, note: Option<&str>| GradeText {
            code: code.to_string(),
            note: note.map(str::to_string),
        };
        assert_eq!(parse_grade("R7（管理）"), some("R7", Some("管理")));
        assert_eq!(parse_grade(" R5（非管理） "), some("R5", Some("非管理")));
        assert_eq!(parse_grade("R5"), some("R5", None));
        assert_eq!(parse_grade("P3(M)"), some("P3", Some("M")));
        assert_eq!(parse_grade("（管理）"), some("", Some("管理")));
        assert_eq!(parse_grade(""), some("", None));
    }

    #[test]
    fn derived_columns_are_listed() {
        assert!(is_derived("seq"));
        assert!(is_derived("age"));
        assert!(is_derived("tenure"));
        assert!(is_derived("months_to_retirement"));
        assert!(!is_derived("birth_date"));
        assert!(!is_derived("allowance_after_tax"));
    }

    #[test]
    fn the_roster_kind_is_guessed_from_the_title_then_from_the_headers() {
        let guess = |sheet: &str, title: &str, kind: RosterKind| {
            guess_kind(sheet, title, &headers(kind), "进入上级体系时间")
        };
        // 标题里有字眼的，表头随便也不影响
        assert_eq!(
            guess(
                "Sheet1",
                "某公司离职人员花名册（2026年1月—9月）",
                RosterKind::Active
            ),
            Some(RosterKind::Left)
        );
        assert_eq!(
            guess(
                "Sheet1",
                "某公司内退人员花名册（截止2026年12月18日）",
                RosterKind::Active
            ),
            Some(RosterKind::EarlyRetired)
        );
        assert_eq!(
            guess(
                "Sheet1",
                "某公司占编制未正式办理入职人员花名册",
                RosterKind::Active
            ),
            Some(RosterKind::NotJoined)
        );
        assert_eq!(
            guess("Sheet1", "某公司在职人员名册", RosterKind::Active),
            Some(RosterKind::Active)
        );
        // 没有标题：按工作表名，再按表头对得上的列数
        assert_eq!(
            guess("离职", "", RosterKind::Active),
            Some(RosterKind::Left)
        );
        assert_eq!(
            guess("Sheet3", "", RosterKind::EarlyRetired),
            Some(RosterKind::EarlyRetired)
        );
        assert_eq!(
            guess("Sheet4", "", RosterKind::NotJoined),
            Some(RosterKind::NotJoined)
        );
        assert_eq!(
            guess("Sheet1", "", RosterKind::Left),
            Some(RosterKind::Left)
        );
        // 和哪张名册都对不上就不猜
        assert_eq!(
            guess_kind(
                "Sheet1",
                "明细",
                &["月份".to_string(), "金额".to_string()],
                "x"
            ),
            None
        );
    }
}
