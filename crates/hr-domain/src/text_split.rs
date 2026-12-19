//! 导入时把一格里的文字拆成结构化的值。
//!
//! 现有表格里有不少"一格装多条信息"的写法（设计方案 2.4 节）：合同起止是一段文字、
//! 紧急联系人和电话写在一起、年内考核情况是一段"年份 + 结果"、经济补偿金的情况里夹着金额。
//! 这里的拆法都是启发式的，拆不开的返回 `None` 或空结果，由导入预览提示使用者手工确认。

use jiff::civil::Date;

use crate::dates::{self, ParsedDate};
use crate::error::DomainError;
use crate::money;

/// 一段合同文本拆出来的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedContract {
    pub start: Option<Date>,
    pub end: Option<Date>,
    /// 是否无固定期限。
    pub open_ended: bool,
}

/// 全角数字换成半角。
pub fn half_width(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '０'..='９' => (ch as u32 - '０' as u32 + '0' as u32) as u8 as char,
            other => other,
        })
        .collect()
}

/// 文本里各段数字的起止位置（字节偏移），按出现顺序。
fn digit_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = None;
    for (ix, ch) in text.char_indices() {
        if ch.is_ascii_digit() {
            start.get_or_insert(ix);
        } else if let Some(from) = start.take() {
            spans.push((from, ix));
        }
    }
    if let Some(from) = start {
        spans.push((from, text.len()));
    }
    spans
}

fn parse_day(text: &str) -> Option<Date> {
    match dates::parse_date_text(text)? {
        ParsedDate::Day(day) => Some(day),
        ParsedDate::Month(_) => None,
    }
}

/// 拆合同起止文本。空白返回 `None`。
///
/// 认得这些写法：`2020-01-01--2022-12-31`、`2020-01-01-2022-12-31`、`2020-01-01----2022-12-31`、
/// `2020.1.1至2022.12.31`、`20200101-20221231`、`2020年1月1日—2022年12月31日`；
/// 无固定期限的：`无固定期限`、`2020-01-01--无固定期限`、`2020.01.01起无固定期限`。
/// 括号里的说明（如"（三年）"）忽略。
pub fn parse_contract_text(text: &str) -> Result<Option<ParsedContract>, DomainError> {
    let trimmed = half_width(&strip_parentheses(text)).trim().to_string();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let unrecognizable = || {
        DomainError::new(
            "contract",
            format!(
                "合同起止时间「{trimmed}」认不出来，请写成 2020-01-01--2022-12-31，或写无固定期限"
            ),
        )
    };

    if trimmed.contains("无固定") {
        let head: String = trimmed
            .chars()
            .take_while(|ch| !matches!(ch, '无'))
            .collect();
        let head = head.trim_end_matches(|ch: char| {
            ch.is_whitespace() || matches!(ch, '-' | '—' | '–' | '－' | '至' | '起' | ':')
        });
        let start = if head.is_empty() {
            None
        } else {
            Some(dates::parse_day(head, "contract_start")?)
        };
        return Ok(Some(ParsedContract {
            start,
            end: None,
            open_ended: true,
        }));
    }

    let groups: Vec<&str> = digit_spans(&trimmed)
        .into_iter()
        .map(|(from, to)| &trimmed[from..to])
        .collect();
    let pair = match groups.as_slice() {
        [a, b, c, d, e, f] => (
            parse_day(&format!("{a}-{b}-{c}")),
            parse_day(&format!("{d}-{e}-{f}")),
        ),
        [a, b] if a.len() == 8 && b.len() == 8 => (parse_day(a), parse_day(b)),
        _ => return Err(unrecognizable()),
    };
    match pair {
        (Some(start), Some(end)) => Ok(Some(ParsedContract {
            start: Some(start),
            end: Some(end),
            open_ended: false,
        })),
        _ => Err(unrecognizable()),
    }
}

/// 去掉括号和括号里的说明（中英文括号都算）。
pub fn strip_parentheses(text: &str) -> String {
    let mut depth = 0usize;
    text.chars()
        .filter(|ch| match ch {
            '（' | '(' => {
                depth += 1;
                false
            }
            '）' | ')' => {
                depth = depth.saturating_sub(1);
                false
            }
            _ => depth == 0,
        })
        .collect()
}

/// 紧急联系人和联系方式拆出来的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContactText {
    pub name: String,
    /// 电话可能不止一个。
    pub phones: Vec<String>,
}

fn is_phone_char(ch: char) -> bool {
    ch.is_ascii_digit()
        || ch == '*'
        || ch == '-'
        || ch == '('
        || ch == ')'
        || ch == '（'
        || ch == '）'
}

/// 拆"紧急联系人及联系方式"：姓名在前、电话在后，中间可以有也可以没有分隔符。
/// 例：`李某某 13800001111`、`王某某，139****0000、0571-88888888`。
pub fn split_contact(text: &str) -> ContactText {
    let text = text.trim();
    if text.is_empty() {
        return ContactText::default();
    }
    // 第一个电话片段的起点：连续的数字 / * / 括号 / - 里，数字和 * 至少 7 个
    let chars: Vec<char> = text.chars().collect();
    let mut phone_start = None;
    let mut ix = 0;
    while ix < chars.len() {
        if chars[ix].is_ascii_digit() {
            let mut end = ix;
            let mut digits = 0usize;
            while end < chars.len() && is_phone_char(chars[end]) {
                if chars[end].is_ascii_digit() || chars[end] == '*' {
                    digits += 1;
                }
                end += 1;
            }
            if digits >= 7 {
                phone_start = Some(ix);
                break;
            }
            ix = end;
        } else {
            ix += 1;
        }
    }
    let Some(start) = phone_start else {
        return ContactText {
            name: text.to_string(),
            phones: Vec::new(),
        };
    };
    let name: String = chars[..start]
        .iter()
        .collect::<String>()
        .trim()
        .trim_end_matches([' ', '：', ':', '，', ',', '、'])
        .to_string();
    let rest: String = chars[start..].iter().collect();
    let phones: Vec<String> = rest
        .split([' ', '、', '，', ',', '；', ';', '/'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    ContactText { name, phones }
}

/// 去掉一段文字开头的年份和"年度考核""："这类连接词，只留结果。
fn assessment_result(piece: &str) -> String {
    let piece = piece.trim();
    let digits = piece.chars().take_while(char::is_ascii_digit).count();
    piece
        .get(digits..)
        .unwrap_or(piece)
        .trim_start_matches(['年', '度', '：', ':', ' '])
        .trim_start_matches("考核")
        .trim()
        .trim_end_matches(['；', ';', '，', ',', '。', ' '])
        .to_string()
}

/// 拆"年内考核情况"：一段"年份 + 结果"的文字，按年份拆成逐年的考核记录。
/// 认得 `2023年合格；2024年优秀`、`2023年度考核合格,2024年度考核优秀`、`2023：合格 2024：优秀`。
/// 整段都没有年份时返回一条年份为空的记录。
pub fn split_assessments(text: &str) -> Vec<(Option<i16>, String)> {
    let text = half_width(text);
    let chars: Vec<char> = text.chars().collect();
    let mut year_positions: Vec<(usize, i16)> = Vec::new();
    let mut ix = 0;
    while ix + 4 <= chars.len() {
        let head: String = chars[ix..ix + 4].iter().collect();
        let is_year = head.chars().all(|ch| ch.is_ascii_digit())
            && chars
                .get(ix + 4)
                .is_some_and(|ch| matches!(ch, '年' | '：' | ':' | ' ' | '-'))
            && (ix == 0 || !chars[ix - 1].is_ascii_digit())
            && head
                .parse::<i16>()
                .is_ok_and(|year| (1900..=2100).contains(&year));
        if is_year {
            year_positions.push((ix, head.parse().expect("刚检查过是年份")));
            ix += 4;
        } else {
            ix += 1;
        }
    }
    if chars.is_empty() {
        return Vec::new();
    }
    if year_positions.is_empty() {
        let result = assessment_result(&text);
        return if result.is_empty() {
            Vec::new()
        } else {
            vec![(None, result)]
        };
    }
    year_positions
        .iter()
        .enumerate()
        .map(|(index, (start, year))| {
            let end = year_positions
                .get(index + 1)
                .map_or(chars.len(), |(next, _)| *next);
            (
                Some(*year),
                assessment_result(&chars[*start..end].iter().collect::<String>()),
            )
        })
        .filter(|(_, result)| !result.is_empty())
        .collect()
}

/// 把一格里的多行、多条拆开：按换行、顿号、分号拆，去掉首尾空白和括号说明。
/// 职称、职业资格常常一格多行。
pub fn split_items(text: &str) -> Vec<String> {
    text.split(['\r', '\n', '、', '；', ';', '|'])
        .map(|item| strip_parentheses(item).trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

/// 拆"毕业院校和专业"：院校在前、专业在后。拆不开返回 `None`，调用方把整格当院校并提示。
pub fn split_school_major(text: &str) -> Option<(String, String)> {
    let text = text.trim();
    for separator in [' ', '　', '，', ',', '、', '；', '：', ':'] {
        if let Some((school, major)) = text.split_once(separator) {
            let (school, major) = (school.trim(), major.trim());
            if !school.is_empty() && !major.is_empty() {
                return Some((school.to_string(), major.to_string()));
            }
        }
    }
    let (school, rest) = text.split_once('（')?;
    let major = rest.trim_end_matches('）').trim();
    if school.trim().is_empty() || major.is_empty() {
        return None;
    }
    Some((school.trim().to_string(), major.to_string()))
}

/// 在文字里找已知的名称（长的先找）。
fn find_known<'a>(text: &str, known: &[&'a str]) -> Option<&'a str> {
    known
        .iter()
        .copied()
        .filter(|name| text.contains(*name))
        .max_by_key(|name| name.chars().count())
}

/// 拆"学历学位"一格：按分隔符拆开后，含学历名称的是学历，含学位名称的是学位。
/// `levels` 是学历的全部名称，`degrees` 是学位的名称。都没有就都是 `None`。
pub fn split_level_degree(
    text: &str,
    levels: &[&str],
    degrees: &[&str],
) -> (Option<String>, Option<String>) {
    let text = strip_parentheses(text);
    let parts: Vec<&str> = text
        .split(['/', '、', '，', ',', '；', ';', ' ', '　'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    let whole = if parts.is_empty() { text.trim() } else { "" };
    let haystacks = parts.iter().copied().chain(std::iter::once(whole));
    let mut level = None;
    let mut degree = None;
    for part in haystacks {
        level = level.or_else(|| find_known(part, levels));
        degree = degree.or_else(|| find_known(part, degrees));
    }
    (level.map(str::to_string), degree.map(str::to_string))
}

/// 从"经济补偿金情况"里把金额抠出来：`支付 12345.60 元`、`补偿金3.5万元`、`¥12,000`。
/// 返回去掉金额后的说明和金额（"分"）；"无"这类没有数字的说明金额为空。
pub fn extract_amount(text: &str) -> (String, Option<i64>) {
    let text = text.trim();
    let chars: Vec<char> = text.chars().collect();
    let is_number_char = |ch: char| ch.is_ascii_digit() || matches!(ch, '.' | ',' | '，');
    let mut ix = 0;
    while ix < chars.len() {
        if !chars[ix].is_ascii_digit() {
            ix += 1;
            continue;
        }
        let mut end = ix;
        while end < chars.len() && is_number_char(chars[end]) {
            end += 1;
        }
        let number: String = chars[ix..end].iter().collect();
        let mut after = end;
        while chars.get(after).is_some_and(|ch| ch.is_whitespace()) {
            after += 1;
        }
        let mut multiplier = 1i64;
        let mut has_unit = false;
        if chars.get(after) == Some(&'万') {
            multiplier = 10_000;
            has_unit = true;
            after += 1;
        }
        if chars.get(after) == Some(&'元') {
            has_unit = true;
            after += 1;
        }
        // "工作3年"这类不是金额：后面必须跟着元 / 万，或者是整格只有一个数
        let only_symbols_before = chars[..ix]
            .iter()
            .all(|ch| ch.is_whitespace() || matches!(ch, '¥' | '￥'));
        let standalone = only_symbols_before && after >= chars.len();
        if !has_unit && !standalone {
            ix = end;
            continue;
        }
        let amount = money::parse_cents(&number)
            .ok()
            .flatten()
            .map(|cents| cents * multiplier);
        let mut note = String::new();
        note.extend(chars[..ix].iter());
        note.extend(chars[after..].iter());
        let note: Vec<String> = note
            .split(['，', ',', '；', ';', '。'])
            .map(|piece| piece.trim().trim_matches(['¥', '￥', '元']).trim())
            .filter(|piece| !piece.is_empty())
            .map(str::to_string)
            .collect();
        return (note.join("，"), amount);
    }
    (text.to_string(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("测试日期有效")
    }

    fn contract(text: &str) -> ParsedContract {
        parse_contract_text(text)
            .expect("认得出")
            .expect("不是空白")
    }

    #[test]
    fn contract_text_with_every_separator_is_split() {
        let expected = ParsedContract {
            start: Some(date(2020, 1, 1)),
            end: Some(date(2022, 12, 31)),
            open_ended: false,
        };
        for text in [
            "2020-01-01--2022-12-31",
            "2020-01-01-2022-12-31",
            "2020-01-01----2022-12-31",
            "2020.1.1-2022.12.31",
            "2020年1月1日—2022年12月31日",
            "20200101-20221231",
            "2020-01-01 至 2022-12-31",
            "2020-01-01--2022-12-31（三年）",
            " 2020/1/1--2022/12/31 ",
            "２０２０－０１－０１－－２０２２－１２－３１",
        ] {
            assert_eq!(contract(text), expected, "{text}");
        }
    }

    #[test]
    fn open_ended_contracts_are_recognized() {
        let expected = |start: Option<Date>| ParsedContract {
            start,
            end: None,
            open_ended: true,
        };
        assert_eq!(contract("无固定期限"), expected(None));
        assert_eq!(
            contract("2020-01-01--无固定期限"),
            expected(Some(date(2020, 1, 1)))
        );
        assert_eq!(
            contract("2020.01.01起无固定期限"),
            expected(Some(date(2020, 1, 1)))
        );
        assert_eq!(
            contract("2020-01-01 无固定期限"),
            expected(Some(date(2020, 1, 1)))
        );
    }

    #[test]
    fn blank_is_none_and_garbage_is_an_error() {
        assert_eq!(parse_contract_text("  ").unwrap(), None);
        assert_eq!(parse_contract_text("（三年）").unwrap(), None);
        for text in ["2020-01-01", "三年", "2020-01-01--2022-13-31", "abc"] {
            let error = parse_contract_text(text).expect_err("认不出");
            assert!(
                error.message.contains("合同起止时间"),
                "{text}: {}",
                error.message
            );
        }
    }

    #[test]
    fn contacts_split_into_name_and_phones() {
        assert_eq!(
            split_contact("李某某 13800001111"),
            ContactText {
                name: "李某某".to_string(),
                phones: vec!["13800001111".to_string()],
            }
        );
        let two = split_contact("王某某，139****0000、0571-88888888");
        assert_eq!(two.name, "王某某");
        assert_eq!(two.phones, vec!["139****0000", "0571-88888888"]);
        assert_eq!(split_contact("赵某某: 13700002222").name, "赵某某");
        assert_eq!(split_contact("赵某某13700002222").name, "赵某某");
        assert_eq!(
            split_contact("赵某某13700002222").phones,
            vec!["13700002222"]
        );
        assert!(split_contact("只有姓名").phones.is_empty());
        assert_eq!(split_contact(""), ContactText::default());
    }

    #[test]
    fn assessments_split_by_year() {
        let expected = vec![
            (Some(2023), "合格".to_string()),
            (Some(2024), "优秀".to_string()),
        ];
        assert_eq!(split_assessments("2023年合格；2024年优秀"), expected);
        assert_eq!(
            split_assessments("2023年度考核合格,2024年度考核优秀"),
            expected
        );
        assert_eq!(split_assessments("2023：合格 2024：优秀"), expected);
        assert_eq!(split_assessments("2023年合格2024年优秀"), expected);
        assert_eq!(split_assessments("合格"), vec![(None, "合格".to_string())]);
        assert!(split_assessments(" ").is_empty());
        assert!(
            split_assessments("2024年").is_empty(),
            "只有年份没有结果的丢掉"
        );
    }

    #[test]
    fn multi_entry_cells_are_split_into_items() {
        assert_eq!(
            split_items("高级经济师\n中级会计师"),
            vec!["高级经济师", "中级会计师"]
        );
        assert_eq!(split_items(" CPA、CFA；FRM "), vec!["CPA", "CFA", "FRM"]);
        assert_eq!(split_items("高级经济师（2020年取得）"), vec!["高级经济师"]);
        assert!(split_items("").is_empty());
    }

    #[test]
    fn school_and_major_are_split_when_a_separator_exists() {
        let expected = Some(("示例大学".to_string(), "金融学".to_string()));
        assert_eq!(split_school_major("示例大学 金融学"), expected);
        assert_eq!(split_school_major("示例大学，金融学"), expected);
        assert_eq!(split_school_major("示例大学（金融学）"), expected);
        assert_eq!(
            split_school_major("示例大学金融学"),
            None,
            "拆不开就让使用者确认"
        );
    }

    #[test]
    fn level_and_degree_are_found_by_known_names() {
        let levels = [
            "博士研究生",
            "硕士研究生",
            "大学本科",
            "大学专科",
            "中等专科",
            "高中",
        ];
        let degrees = ["博士", "硕士", "学士"];
        let some = |text: &str| Some(text.to_string());
        assert_eq!(
            split_level_degree("大学本科/经济学学士", &levels, &degrees),
            (some("大学本科"), some("学士"))
        );
        assert_eq!(
            split_level_degree("硕士研究生 管理学硕士", &levels, &degrees),
            (some("硕士研究生"), some("硕士"))
        );
        assert_eq!(
            split_level_degree("大学本科", &levels, &degrees),
            (some("大学本科"), None)
        );
        assert_eq!(
            split_level_degree("大学本科（无学位）", &levels, &degrees),
            (some("大学本科"), None)
        );
        assert_eq!(
            split_level_degree("在职硕士研究生", &levels, &degrees),
            (some("硕士研究生"), some("硕士")),
            "没有分隔符时整格里找"
        );
        assert_eq!(split_level_degree("—", &levels, &degrees), (None, None));
    }

    #[test]
    fn amounts_are_pulled_out_of_the_note() {
        assert_eq!(
            extract_amount("支付 12345.60 元"),
            ("支付".to_string(), Some(1_234_560))
        );
        assert_eq!(
            extract_amount("补偿金3.5万元"),
            ("补偿金".to_string(), Some(3_500_000))
        );
        assert_eq!(extract_amount("¥12,000"), (String::new(), Some(1_200_000)));
        assert_eq!(extract_amount("无"), ("无".to_string(), None));
        assert_eq!(
            extract_amount("工作3年，补偿 5000 元"),
            ("工作3年，补偿".to_string(), Some(500_000))
        );
        assert_eq!(
            extract_amount("5000"),
            (String::new(), Some(500_000)),
            "整格只有一个数"
        );
        assert_eq!(extract_amount("工作3年"), ("工作3年".to_string(), None));
    }

    #[test]
    fn parentheses_are_stripped_for_display() {
        assert_eq!(strip_parentheses("固定期限（三年）"), "固定期限");
        assert_eq!(strip_parentheses("a(b)c"), "ac");
        assert_eq!(strip_parentheses("没有括号"), "没有括号");
    }
}
