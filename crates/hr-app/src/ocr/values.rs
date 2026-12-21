//! 把整理出来的"标签 → 值"变成能直接填进登记表单的内容：日期、身份证号按规矩整理，
//! 把握不够大、前后对不上的写明原因，让人核对。
//!
//! 和 `layout` 一样不碰图像和模型，用构造的数据做单元测试。

use hr_domain::dates::{self, ParsedDate, YearMonth};
use hr_domain::id_card::{self, IdCard, Sex};

use super::layout::{Field, Layout, Reading, squeeze};

/// 把握到了这个数就不逐项提醒核对（整体上仍要让使用者过目一遍）。
const SURE: f32 = 0.9;
/// 身份证号的每一格把握到了这个数、号码又通过了校验位，就当作读对了。
///
/// 校验位本身能拦住绝大多数认错的数字，所以这里比别的项敢放权：细笔画的"0"模型常常只给两三成的把握，
/// 按一般的门槛每一张表都要人逐位核对，提醒就失去了意义。
const TRUSTED_CELL: f32 = 0.2;

/// 可以直接填进登记表单的一项。
#[derive(Debug, Clone, PartialEq)]
pub struct RecognizedField {
    pub field: Field,
    /// 要填进表单的文字：文字栏是认出来的原文；日期是 YYYY-MM-DD 或 YYYY-MM；性别是字典编码。
    pub text: String,
    /// 把握，0 到 1。
    pub confidence: f32,
    /// 要提醒使用者核对的原因；有就是把握不够大。
    pub note: Option<String>,
}

/// 识别一张入职表的结果。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recognition {
    /// 填进表单的各项，按表上的顺序。
    pub fields: Vec<RecognizedField>,
    /// 认出了多少个标签。
    pub labels_found: usize,
    /// 表上找到了、但没认出内容的栏目。
    pub missing: Vec<String>,
    /// 认出来了、但登记表单里没有对应栏目的内容（联系电话、学历、毕业院校）。
    pub unplaced: Vec<(String, String)>,
    /// 给使用者的整体说明。
    pub notes: Vec<String>,
}

impl Recognition {
    /// 某一项的结果。
    pub fn field(&self, field: Field) -> Option<&RecognizedField> {
        self.fields.iter().find(|found| found.field == field)
    }

    /// 把握不够大、要重点核对的项数。
    pub fn unsure_count(&self) -> usize {
        self.fields
            .iter()
            .filter(|field| field.note.is_some())
            .count()
    }
}

/// 引擎对图又读一遍的结果（限定字符的识别，比整页识别准）。
#[derive(Debug, Default, PartialEq)]
pub(super) struct Rereads {
    /// 逐格只认数字读出的身份证 18 个格子：每格的数字和把握；空格子、认不出是 `None`。没按格读到是空的。
    pub id_cells: Vec<Option<(char, f32)>>,
    /// 整页识别认出的数字按格子归位的结果（和 [`Self::id_cells`] 印证）。没按格读到是空的。
    pub id_cells_by_page: Vec<Option<(char, f32)>>,
    /// 日期栏逐段重读：哪一项、每段认出的文字和把握。
    pub dates: Vec<(Field, Vec<(String, f32)>)>,
}

/// 身份证号这一项的读法：除了填进表单的文字，还带着校验通过后从号码里读出的信息。
#[derive(Default)]
struct IdReading {
    field: Option<RecognizedField>,
    card: Option<IdCard>,
    confidence: f32,
}

pub(super) fn finalize(layout: &Layout, rereads: &Rereads) -> Recognition {
    let mut result = Recognition {
        labels_found: layout.label_count(),
        ..Recognition::default()
    };
    let id = read_id_number(layout, rereads);
    let mut unchecked_boxes = Vec::new();
    for reading in &layout.readings {
        let field = reading.field;
        let label = field.label().to_string();
        let text = joined(reading);
        match field {
            // 号码的结果在循环之后统一放进去（出生日期、性别都要先用它）
            Field::IdNumber => {
                if id.field.is_none() {
                    result.missing.push(label);
                }
            }
            // 性别以身份证号为准（勾选框上的勾常常认不出是什么样）；号码靠不住时才看勾选框
            Field::Gender => {
                if let Some(card) = &id.card {
                    result.fields.push(RecognizedField {
                        field,
                        text: card.sex.code().to_string(),
                        confidence: id.confidence,
                        note: note_unless_sure(id.confidence, "按身份证号推出的性别"),
                    });
                } else if let Some(found) = gender_from_boxes(&text) {
                    result.fields.push(found);
                } else {
                    result.missing.push(label);
                }
            }
            Field::BirthDate => match birth_date(reading, rereads, &id) {
                Some(found) => result.fields.push(found),
                None => result.missing.push(label),
            },
            Field::Category | Field::EmploymentStatus => {
                let options = choice_options(field);
                match ticked_option(&text, options) {
                    // 勾是明确的符号（☑ √ ✓），还是靠"这一项的方框和别的不一样"推的
                    Some((option, explicit)) => result.fields.push(RecognizedField {
                        field,
                        text: option.to_string(),
                        confidence: if explicit { 0.7 } else { 0.5 },
                        note: Some(choice_note(option, explicit)),
                    }),
                    None if !text.is_empty() => unchecked_boxes.push(label),
                    None => {}
                }
            }
            // 学历也是勾选行。档案里的学历另有地方登记、这个表单里没有这一栏，所以勾在哪一项只列进
            // "没有对应栏目"；印出来一个勾都没有的那一行不算内容
            Field::Education => {
                let options = choice_options(field);
                let value = match ticked_option(&text, options) {
                    Some((option, true)) => Some(option.to_string()),
                    Some((option, false)) => {
                        Some(format!("{option}（{}）", choice_note(option, false)))
                    }
                    None if text.is_empty() || is_blank_choice_row(&text, options) => None,
                    None => Some(text),
                };
                if let Some(value) = value {
                    result.unplaced.push((label, value));
                }
            }
            Field::Phone | Field::School => {
                if !text.is_empty() {
                    result.unplaced.push((label, text));
                }
            }
            Field::WorkStartDate | Field::GroupEntryDate | Field::CompanyEntryDate => {
                let month_only = field != Field::CompanyEntryDate;
                match read_date(reading, rereads, month_only) {
                    Some(found) => result.fields.push(found),
                    None => result.missing.push(label),
                }
            }
            _ => {
                if text.is_empty() {
                    result.missing.push(label);
                } else {
                    let confidence = confidence_of(reading);
                    result.fields.push(RecognizedField {
                        field,
                        text,
                        confidence,
                        note: note_unless_sure(confidence, ""),
                    });
                }
            }
        }
    }
    if let Some(field) = id.field {
        result.fields.push(field);
    }
    result
        .fields
        .sort_by_key(|field| Field::ALL.iter().position(|known| *known == field.field));
    result.notes = overall_notes(&result, &unchecked_boxes);
    result
}

/// 给使用者的几句整体说明。
fn overall_notes(result: &Recognition, unchecked_boxes: &[String]) -> Vec<String> {
    let mut notes = Vec::new();
    if !unchecked_boxes.is_empty() {
        notes.push(format!(
            "{}是勾选项，没认出勾在哪一项，请手工选择。",
            unchecked_boxes.join("、")
        ));
    }
    if !result.unplaced.is_empty() {
        let listed: Vec<String> = result
            .unplaced
            .iter()
            .map(|(label, text)| format!("{label} {text}"))
            .collect();
        notes.push(format!(
            "这些内容认出来了，但登记表单里没有对应的栏目，需要的话请另外记下：{}。",
            listed.join("；")
        ));
    }
    // 一项都没填：没有"请核对"可说，没认出内容的栏目由界面一句话说明
    if result.fields.is_empty() {
        return notes;
    }
    let unsure = result.unsure_count();
    if unsure > 0 {
        notes.push(format!(
            "有 {unsure} 项把握不够大（那一栏下面有橙色提示），请对照原件重点核对；其余填入的项也请过目一遍。"
        ));
    } else {
        notes.push("填入的每一项都请对照原件过目一遍再保存。".to_string());
    }
    notes
}

/// 一项的值：各段拼起来，去掉空白。
fn joined(reading: &Reading) -> String {
    reading
        .pieces
        .iter()
        .map(|piece| squeeze(&piece.text))
        .collect()
}

/// 一项的把握：按字的多少加权平均，哪一段认得差都会拉低。
fn confidence_of(reading: &Reading) -> f32 {
    let chars = |piece: &super::layout::Piece| piece.text.chars().count();
    let total: usize = reading.pieces.iter().map(chars).sum();
    if total == 0 {
        return 0.0;
    }
    let weighted: f32 = reading
        .pieces
        .iter()
        .map(|piece| piece.score * chars(piece) as f32)
        .sum();
    weighted / total as f32
}

/// 把握够大就不提醒；不够大写明原因（`why` 说明这个值是怎么来的，没有就只说把握不大）。
fn note_unless_sure(confidence: f32, why: &str) -> Option<String> {
    (confidence < SURE).then(|| {
        let lead = if why.is_empty() {
            "识别的把握不大".to_string()
        } else {
            format!("{why}，把握不大")
        };
        format!(
            "{lead}（约 {}%），请对照原件核对",
            (confidence * 100.0).round() as u32
        )
    })
}

/// 每一项勾选在系统打印的入职表上的选项，按印刷的先后（"中专/高中"按印出来的样子整个记着）。
fn choice_options(field: Field) -> &'static [&'static str] {
    match field {
        Field::Category => &["员工", "中层", "高管"],
        Field::EmploymentStatus => &["在岗", "待岗", "内退"],
        Field::Education => &["博士", "硕士", "本科", "大专", "中专/高中", "其他"],
        _ => &[],
    }
}

/// 没打勾的方框被认成的样子：方框本身，或者被认成"口"。
const CLEAN_BOXES: &[char] = &['□', '口', '囗'];
/// 打了勾的方框有时被原样认出来。
const TICK_GLYPHS: &[char] = &['☑', '√', '✓'];

/// 勾选项的核对说明：看到了明确的勾，还是靠"这一项的方框和别的不一样"推的。
fn choice_note(option: &str, explicit: bool) -> String {
    if explicit {
        format!("识别到勾的是“{option}”，请对照原件核对")
    } else {
        format!("别的选项前面都是方框、只有“{option}”不是，可能是勾在这里，请核对")
    }
}

/// 身份证号靠不住（缺几位、校验对不上）的时候，性别只好看勾选框。
fn gender_from_boxes(text: &str) -> Option<RecognizedField> {
    const OPTIONS: &[&str] = &["男", "女"];
    let (option, explicit) = ticked_option(text, OPTIONS)?;
    let sex = [Sex::Male, Sex::Female][OPTIONS.iter().position(|known| *known == option)?];
    Some(RecognizedField {
        field: Field::Gender,
        text: sex.code().to_string(),
        confidence: if explicit { 0.7 } else { 0.5 },
        note: Some(choice_note(option, explicit)),
    })
}

/// 一行勾选项是不是干干净净一个勾都没有：把选项的名字去掉之后，剩下的只有没勾的方框和分隔的斜杠。
/// 方框常常整个认不出来，所以不能指望"每一项前面都是方框"。
fn is_blank_choice_row(text: &str, options: &[&'static str]) -> bool {
    let mut rest = squeeze(text);
    for option in options {
        // 认出来时"/高中"常被丢掉，只剩"中专"：带斜杠的和斜杠前面的都去掉
        rest = rest
            .replace(option, "")
            .replace(option.split('/').next().unwrap_or(option), "");
    }
    rest.chars()
        .all(|character| CLEAN_BOXES.contains(&character) || character == '/')
}

/// 一个选项前面的符号是什么样。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoxMark {
    /// 干净的方框：没勾。
    Clean,
    /// 明确的勾（☑ √ ✓）。
    Ticked,
    /// 别的字（文、团……）：方框上画了东西。
    Marked,
    /// 这一行的开头就是它，前面没有方框；或者这个选项整段没认出来。
    Bare,
}

/// 勾选行里勾的是哪一项。返回（选项，是不是看到了明确的勾）。
///
/// 印出来的每个选项前面都是一个方框，打了勾的那个方框变了样：模型把它认成别的字（☑、文、团……），
/// 或者干脆认不出来。所以看哪一项前面的符号"不一样"：恰好只有一项不是干净的方框，就是勾在那；
/// 干干净净全没勾、或者说不清的，不猜。
fn ticked_option(text: &str, options: &[&'static str]) -> Option<(&'static str, bool)> {
    let text = squeeze(text);
    let mut marks = Vec::with_capacity(options.len());
    let mut cursor = 0;
    for option in options {
        // "中专/高中"这一项印的是带斜杠的，只按"中专"找
        let printed = option.split('/').next().unwrap_or(option);
        let Some(offset) = text.get(cursor..).and_then(|rest| rest.find(printed)) else {
            marks.push(BoxMark::Bare);
            continue;
        };
        let at = cursor + offset;
        marks.push(match text[..at].chars().next_back() {
            Some(character) if CLEAN_BOXES.contains(&character) => BoxMark::Clean,
            Some(character) if TICK_GLYPHS.contains(&character) => BoxMark::Ticked,
            Some(_) => BoxMark::Marked,
            None => BoxMark::Bare,
        });
        cursor = at + printed.len();
    }
    let single = |wanted: BoxMark| -> Option<usize> {
        let found: Vec<usize> = marks
            .iter()
            .enumerate()
            .filter(|(_, mark)| **mark == wanted)
            .map(|(index, _)| index)
            .collect();
        match found.as_slice() {
            [only] => Some(*only),
            _ => None,
        }
    };
    // 先找明确的勾；没有的话，恰好只有一项的方框不干净也算
    if let Some(only) = single(BoxMark::Ticked) {
        return Some((options[only], true));
    }
    let odd = marks.iter().filter(|mark| **mark != BoxMark::Clean).count();
    let clean = marks.iter().filter(|mark| **mark == BoxMark::Clean).count();
    (odd == 1 && clean >= 1)
        .then(|| marks.iter().position(|mark| *mark != BoxMark::Clean))
        .flatten()
        .map(|only| (options[only], false))
}

/// 日期栏：先用限定字符重读的结果，认不出再用整页认出的文字。`month_only` 的项只要年月。
fn read_date(reading: &Reading, rereads: &Rereads, month_only: bool) -> Option<RecognizedField> {
    let reread = rereads
        .dates
        .iter()
        .find(|(field, _)| *field == reading.field)
        .map(|(_, reads)| reads.as_slice())
        .unwrap_or_default();
    let mut candidates: Vec<(String, f32)> = reread
        .iter()
        .map(|(text, score)| (squeeze(text), *score))
        .collect();
    candidates.extend(
        reading
            .pieces
            .iter()
            .map(|piece| (squeeze(&piece.text), piece.score)),
    );
    for (text, score) in candidates {
        if text.is_empty() {
            continue;
        }
        match dates::parse_date_text(&text) {
            Some(ParsedDate::Day(date)) if month_only => {
                let month = YearMonth::of(date).display();
                return Some(date_field(reading.field, month, score));
            }
            Some(ParsedDate::Day(date)) => {
                return Some(date_field(reading.field, dates::format_day(date), score));
            }
            Some(ParsedDate::Month(month)) if month_only => {
                return Some(date_field(reading.field, month.display(), score));
            }
            // 只认出到月，可是这一栏要完整的一天：不填
            Some(ParsedDate::Month(_)) => {}
            None => {}
        }
    }
    None
}

fn date_field(field: Field, text: String, score: f32) -> RecognizedField {
    RecognizedField {
        field,
        text,
        confidence: score,
        note: note_unless_sure(score, ""),
    }
}

/// 出生日期：表上写的和身份证号上的都有时以身份证号为准，两边不一致要提醒。
fn birth_date(reading: &Reading, rereads: &Rereads, id: &IdReading) -> Option<RecognizedField> {
    let from_id = id.card.as_ref().map(|card| card.birth_date);
    let written = read_date(reading, rereads, false);
    match (from_id, written) {
        (Some(from_id), Some(written)) => {
            let same = written.text == dates::format_day(from_id);
            Some(RecognizedField {
                field: Field::BirthDate,
                text: dates::format_day(from_id),
                confidence: if same {
                    written.confidence.max(id.confidence)
                } else {
                    0.6
                },
                note: (!same).then(|| {
                    format!(
                        "表上写的出生日期认出来是 {}，和身份证号上的不一样，已按身份证号填，请核对",
                        written.text
                    )
                }),
            })
        }
        (Some(from_id), None) => Some(RecognizedField {
            field: Field::BirthDate,
            text: dates::format_day(from_id),
            confidence: id.confidence,
            note: note_unless_sure(
                id.confidence,
                "表上写的日期没认出来，按身份证号填的出生日期",
            ),
        }),
        (None, written) => written,
    }
}

/// 身份证号：两个读法（逐格只认数字、整页认出的数字按格子归位）逐位印证之后整理。缺一位按校验位推；
/// 恰好只有一位把握小、又对不上校验位时试着改这一位。每一步推断都在说明里写清楚，让人核对——
/// 号码认错了，出生日期和性别会跟着错，所以这里的门槛比别的项高。
fn read_id_number(layout: &Layout, rereads: &Rereads) -> IdReading {
    let read_at = |cells: &[Option<(char, f32)>], index: usize| -> Option<(char, f32)> {
        cells.get(index).copied().flatten()
    };
    // 两个读法逐格印证
    let merged: Vec<Option<(char, f32)>> = (0..18)
        .map(|index| {
            merge_cell(
                read_at(&rereads.id_cells, index),
                read_at(&rereads.id_cells_by_page, index),
            )
        })
        .collect();
    if merged.iter().all(Option::is_none) {
        return id_from_line(layout);
    }
    let mut slots: Vec<Option<char>> = merged
        .iter()
        .map(|cell| cell.map(|(digit, _)| digit))
        .collect();
    let mut scores: Vec<f32> = merged
        .iter()
        .map(|cell| cell.map_or(0.0, |(_, score)| score))
        .collect();
    // 只看读出来的格子：空格子不算"把握不大"，它另有说法
    let all_sure = scores.iter().all(|score| *score == 0.0 || *score >= SURE);
    let mut confidence: f32 = if all_sure { 1.0 } else { 0.8 };
    let mut notes: Vec<String> = Vec::new();
    // 有没有哪一位不是读出来的、是推出来的
    let mut inferred = false;

    // 缺一位：校验位能把这一位定出来
    if let [index] = blanks(&slots).as_slice()
        && let [digit] = fixes_for(&slots, *index).as_slice()
    {
        slots[*index] = Some(*digit);
        // 推出来的这一位把握低，记下来：后面判断"用不用逐位提醒"要看它
        scores[*index] = 0.3;
        inferred = true;
        confidence = confidence.min(0.8);
        notes.push(format!("第 {} 位没认出来，是按校验位推出来的", index + 1));
    }
    let unread = blanks(&slots).len();
    if unread > 0 {
        notes.insert(0, format!("有 {unread} 位认不出来，请对照原件补上"));
    } else if !all_sure {
        notes.push("有几位把握不大，请逐位核对".to_string());
    }

    let mut number = spell(&slots);
    let card = if unread > 0 {
        None
    } else {
        match id_card::validate(&number) {
            Ok(card) => Some(card),
            Err(id_card::IdCardError::Checksum) => {
                let doubt: Vec<usize> = scores
                    .iter()
                    .enumerate()
                    .filter(|(_, score)| **score < SURE)
                    .map(|(index, _)| index)
                    .collect();
                let fixes: Vec<(usize, char)> = doubt
                    .iter()
                    .flat_map(|index| {
                        fixes_for(&slots, *index)
                            .into_iter()
                            .map(move |digit| (*index, digit))
                    })
                    .collect();
                if let [(index, digit)] = fixes.as_slice() {
                    let mistaken = slots[*index].unwrap_or('_');
                    slots[*index] = Some(*digit);
                    scores[*index] = 0.3;
                    inferred = true;
                    number = spell(&slots);
                    notes.insert(
                        0,
                        format!(
                            "第 {} 位认成 {mistaken}，和校验位对不上，已改成 {digit}，请核对",
                            index + 1
                        ),
                    );
                    confidence = confidence.min(0.7);
                    id_card::validate(&number).ok()
                } else {
                    notes.insert(
                        0,
                        "和身份证的校验位对不上，说明至少有一位认错了，请逐位核对".to_string(),
                    );
                    None
                }
            }
            Err(_) => {
                notes.insert(0, "凑不成一个 18 位的身份证号，请核对".to_string());
                None
            }
        }
    };
    // 号码通过了校验位（它拦得住绝大多数认错的数字）、每一格又都不是瞎猜的、也没有哪一位是推出来的：
    // 不用再逐位提醒
    let weakest = scores.iter().cloned().fold(f32::MAX, f32::min);
    if card.is_some() && !inferred && weakest >= TRUSTED_CELL {
        notes.retain(|note| !note.starts_with("有几位把握不大"));
        confidence = 1.0;
    }
    // 表单里只放认出来的数字，空位不占地方
    let text: String = number
        .chars()
        .filter(|character| *character != '_')
        .collect();
    IdReading {
        field: Some(RecognizedField {
            field: Field::IdNumber,
            text,
            confidence,
            note: (!notes.is_empty()).then(|| notes.join("；")),
        }),
        card,
        confidence,
    }
}

/// 同一格的两个读法合在一起：一致就取把握大的那个；不一致取把握大的、并把把握压低（会提醒核对）；
/// 只有一边读出来就用它。
fn merge_cell(
    restricted: Option<(char, f32)>,
    by_page: Option<(char, f32)>,
) -> Option<(char, f32)> {
    match (restricted, by_page) {
        (Some((first, first_score)), Some((second, second_score))) if first == second => {
            Some((first, first_score.max(second_score)))
        }
        (Some((first, first_score)), Some((second, second_score))) => {
            let (digit, score) = if first_score >= second_score {
                (first, first_score)
            } else {
                (second, second_score)
            };
            Some((digit, score * 0.6))
        }
        (Some(only), None) | (None, Some(only)) => Some(only),
        (None, None) => None,
    }
}

/// 没按格读到（竖线没找齐）：把整行认出的文字里的数字凑起来。
fn id_from_line(layout: &Layout) -> IdReading {
    let digits: String = layout
        .reading(Field::IdNumber)
        .map(joined)
        .unwrap_or_default()
        .chars()
        .filter(|character| character.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        return IdReading::default();
    }
    IdReading {
        field: Some(RecognizedField {
            field: Field::IdNumber,
            text: digits,
            confidence: 0.4,
            note: Some(
                "身份证的格子没对齐，这个号码是从整行文字里凑出来的，请逐位核对".to_string(),
            ),
        }),
        card: None,
        confidence: 0.4,
    }
}

/// 哪几格没有数字。
fn blanks(slots: &[Option<char>]) -> Vec<usize> {
    slots
        .iter()
        .enumerate()
        .filter(|(_, slot)| slot.is_none())
        .map(|(index, _)| index)
        .collect()
}

/// 把第 `index` 位换成哪个数字，号码就能通过校验。
fn fixes_for(slots: &[Option<char>], index: usize) -> Vec<char> {
    ('0'..='9')
        .chain(['X'])
        .filter(|digit| {
            let mut candidate = slots.to_vec();
            candidate[index] = Some(*digit);
            candidate.iter().all(Option::is_some) && id_card::validate(&spell(&candidate)).is_ok()
        })
        .collect()
}

/// 18 个格子拼成号码；没认出来的位先记成下划线。
fn spell(slots: &[Option<char>]) -> String {
    slots.iter().map(|slot| slot.unwrap_or('_')).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::layout::{Piece, Rect};

    /// 用领域层的算法给 17 位编一个校验位，得到能通过校验的号码（号码本身是编造的）。
    fn fake_id(body: &str) -> String {
        let check = id_card::check_digit(body).expect("17 位");
        format!("{body}{check}")
    }

    fn reading(field: Field, texts: &[(&str, f32)]) -> Reading {
        Reading {
            field,
            label: Rect::default(),
            pieces: texts
                .iter()
                .map(|(text, score)| Piece {
                    text: text.to_string(),
                    score: *score,
                    rect: Rect::default(),
                })
                .collect(),
        }
    }

    fn layout_with(readings: Vec<Reading>) -> Layout {
        Layout { readings }
    }

    fn cells_of(number: &str, score: f32) -> Vec<Option<(char, f32)>> {
        number.chars().map(|digit| Some((digit, score))).collect()
    }

    fn text_of(result: &Recognition, field: Field) -> String {
        result
            .field(field)
            .map(|found| found.text.clone())
            .unwrap_or_default()
    }

    /// 18 格都认清楚、号码通过校验：出生日期和性别直接从号码里来，不用提醒。
    #[test]
    fn a_fully_read_id_number_supplies_the_birth_date_and_gender() {
        let number = fake_id("11010119880412001");
        let layout = layout_with(vec![
            reading(Field::Gender, &[("□男□女", 0.9)]),
            reading(Field::BirthDate, &[("年月日", 0.6)]),
            reading(Field::IdNumber, &[]),
        ]);
        let result = finalize(
            &layout,
            &Rereads {
                id_cells: cells_of(&number, 0.99),
                id_cells_by_page: Vec::new(),
                dates: Vec::new(),
            },
        );
        let id = result.field(Field::IdNumber).expect("有身份证号");
        assert_eq!(id.text, number);
        assert_eq!(id.note, None);
        assert_eq!(text_of(&result, Field::Gender), "male", "第 17 位是奇数");
        assert_eq!(text_of(&result, Field::BirthDate), "1988-04-12");
        assert_eq!(
            result.field(Field::BirthDate).unwrap().note,
            None,
            "号码靠得住时，按号码填的日期不用特别提醒"
        );
    }

    /// 缺一位：按校验位把这一位推出来，并提醒核对。
    #[test]
    fn one_unread_digit_is_derived_from_the_check_digit() {
        let number = fake_id("11010119900520002");
        let mut cells = cells_of(&number, 0.99);
        cells[9] = None;
        let layout = layout_with(vec![
            reading(Field::Gender, &[("□男□女", 0.9)]),
            reading(Field::IdNumber, &[]),
        ]);
        let result = finalize(
            &layout,
            &Rereads {
                id_cells: cells,
                id_cells_by_page: Vec::new(),
                dates: Vec::new(),
            },
        );
        let id = result.field(Field::IdNumber).expect("有身份证号");
        assert_eq!(id.text, number, "缺的那一位应按校验位补上");
        assert_eq!(
            id.note.as_deref(),
            Some("第 10 位没认出来，是按校验位推出来的")
        );
        assert_eq!(text_of(&result, Field::Gender), "female", "第 17 位是偶数");
    }

    /// 有一位认错、恰好只有它把握小：改成能对上校验位的数字，并说明改了哪一位。
    #[test]
    fn a_single_doubtful_digit_that_breaks_the_check_digit_is_corrected() {
        let number = fake_id("11010119880412001");
        let mut cells = cells_of(&number, 0.99);
        cells[6] = Some(('9', 0.6));
        let wrong: String = cells.iter().map(|cell| cell.unwrap().0).collect();
        assert!(matches!(
            id_card::validate(&wrong),
            Err(id_card::IdCardError::Checksum)
        ));
        let layout = layout_with(vec![
            reading(Field::BirthDate, &[("年月日", 0.6)]),
            reading(Field::IdNumber, &[]),
        ]);
        let result = finalize(
            &layout,
            &Rereads {
                id_cells: cells,
                id_cells_by_page: Vec::new(),
                dates: Vec::new(),
            },
        );
        let id = result.field(Field::IdNumber).expect("有身份证号");
        assert_eq!(id.text, number, "应改成能对上校验位的数字");
        assert_eq!(
            id.note.as_deref(),
            Some("第 7 位认成 9，和校验位对不上，已改成 1，请核对；有几位把握不大，请逐位核对")
        );
        assert_eq!(text_of(&result, Field::BirthDate), "1988-04-12");
    }

    /// 缺好几位：只放认出来的数字，提醒补上；出生日期、性别不从残缺的号码里取。
    #[test]
    fn several_unread_digits_are_reported_not_guessed() {
        let number = fake_id("11010119880412001");
        let mut cells = cells_of(&number, 0.99);
        cells[3] = None;
        cells[14] = None;
        let expected: String = number
            .chars()
            .enumerate()
            .filter(|(index, _)| *index != 3 && *index != 14)
            .map(|(_, digit)| digit)
            .collect();
        let layout = layout_with(vec![
            reading(Field::Gender, &[("□男□女", 0.9)]),
            reading(Field::IdNumber, &[]),
        ]);
        let result = finalize(
            &layout,
            &Rereads {
                id_cells: cells,
                id_cells_by_page: Vec::new(),
                dates: Vec::new(),
            },
        );
        let id = result.field(Field::IdNumber).expect("有身份证号");
        assert_eq!(id.text, expected, "空位不占地方");
        assert_eq!(id.note.as_deref(), Some("有 2 位认不出来，请对照原件补上"));
        assert_eq!(result.field(Field::Gender), None);
    }

    /// 没按格读到：从整行文字里把数字凑出来，提醒逐位核对。
    #[test]
    fn without_cells_the_digits_are_gathered_from_the_line() {
        let layout = layout_with(vec![reading(
            Field::IdNumber,
            &[("1101 0119", 0.8), ("880412001", 0.8)],
        )]);
        let result = finalize(&layout, &Rereads::default());
        let id = result.field(Field::IdNumber).expect("有身份证号");
        assert_eq!(id.text, "11010119880412001");
        assert!(id.note.as_deref().unwrap().contains("格子没对齐"));
    }

    /// 表上写的出生日期和身份证号上的不一样：按号码填，并提醒。
    #[test]
    fn a_birth_date_that_disagrees_with_the_id_number_is_flagged() {
        let number = fake_id("11010119880412001");
        let layout = layout_with(vec![reading(Field::BirthDate, &[("1988年4月13日", 0.95)])]);
        let result = finalize(
            &layout,
            &Rereads {
                id_cells: cells_of(&number, 0.99),
                id_cells_by_page: Vec::new(),
                dates: vec![(Field::BirthDate, vec![("1988年4月13日".to_string(), 0.95)])],
            },
        );
        let birth = result.field(Field::BirthDate).expect("有出生日期");
        assert_eq!(birth.text, "1988-04-12");
        assert!(
            birth
                .note
                .as_deref()
                .unwrap()
                .contains("和身份证号上的不一样")
        );
    }

    /// 日期栏：限定字符重读的结果优先；只到月的栏认出整日也只取年月；要整日的栏只认出年月就不填。
    #[test]
    fn dates_come_from_the_restricted_reading_first() {
        let layout = layout_with(vec![
            reading(Field::WorkStartDate, &[("２01o年5月", 0.6)]),
            reading(Field::GroupEntryDate, &[("2014.9", 0.7)]),
            reading(Field::CompanyEntryDate, &[("2026年3月", 0.9)]),
        ]);
        let result = finalize(
            &layout,
            &Rereads {
                id_cells: Vec::new(),
                id_cells_by_page: Vec::new(),
                dates: vec![(Field::WorkStartDate, vec![("2010年5月".to_string(), 0.98)])],
            },
        );
        assert_eq!(text_of(&result, Field::WorkStartDate), "2010-05");
        assert_eq!(
            result.field(Field::WorkStartDate).unwrap().note,
            None,
            "重读的把握够大就不用提醒"
        );
        assert_eq!(text_of(&result, Field::GroupEntryDate), "2014-09");
        assert!(
            result
                .field(Field::GroupEntryDate)
                .unwrap()
                .note
                .as_deref()
                .unwrap()
                .contains("70%")
        );
        assert_eq!(
            result.field(Field::CompanyEntryDate),
            None,
            "只认出到月，不填要整日的栏"
        );
        assert_eq!(result.missing, ["进入本公司"]);
    }

    /// 勾选：认出勾在哪儿才填；认不出就留给使用者手工选，并在说明里点出来。
    #[test]
    fn checkboxes_are_filled_only_when_the_tick_is_read() {
        let layout = layout_with(vec![
            reading(Field::Category, &[("□员工 ☑中层 □高管", 0.95)]),
            reading(Field::EmploymentStatus, &[("□在岗 □待岗 □内退", 0.95)]),
        ]);
        let result = finalize(&layout, &Rereads::default());
        assert_eq!(text_of(&result, Field::Category), "中层");
        assert!(
            result
                .field(Field::Category)
                .unwrap()
                .note
                .as_deref()
                .unwrap()
                .contains("识别到勾的是“中层”")
        );
        assert_eq!(result.field(Field::EmploymentStatus), None);
        assert_eq!(
            result.notes[0],
            "在岗状态是勾选项，没认出勾在哪一项，请手工选择。"
        );
    }

    /// 档案里没有的栏目不填，列在说明里；把握小的文字项带提醒；没写的栏目列进“没认出内容”。
    #[test]
    fn unplaced_weak_and_missing_items_are_listed() {
        let layout = layout_with(vec![
            reading(Field::Name, &[("王芳", 0.6)]),
            reading(Field::Phone, &[("13800002222", 0.95)]),
            reading(Field::School, &[("示例大学", 0.95)]),
            reading(Field::Ethnicity, &[]),
            reading(Field::Address, &[("某市", 0.95), ("某区示例路8号", 0.97)]),
        ]);
        let result = finalize(&layout, &Rereads::default());
        assert_eq!(text_of(&result, Field::Name), "王芳");
        assert!(
            result
                .field(Field::Name)
                .unwrap()
                .note
                .as_deref()
                .unwrap()
                .contains("60%")
        );
        assert_eq!(result.field(Field::Address).unwrap().note, None);
        assert_eq!(
            result.unplaced,
            [
                ("联系电话".to_string(), "13800002222".to_string()),
                ("毕业院校及专业".to_string(), "示例大学".to_string())
            ]
        );
        assert_eq!(result.missing, ["民族"]);
        assert_eq!(result.labels_found, 5);
        assert_eq!(result.unsure_count(), 1);
        assert!(result.notes.iter().any(|note| note.contains("13800002222")));
        assert!(
            result
                .notes
                .iter()
                .any(|note| note.contains("有 1 项把握不够大"))
        );
    }

    #[test]
    fn tick_marks_are_found_by_whose_box_is_different() {
        let options = ["员工", "中层", "高管"];
        // 明确的勾
        assert_eq!(
            ticked_option("□员工☑中层□高管", &options),
            Some(("中层", true))
        );
        assert_eq!(
            ticked_option("√员工□中层□高管", &options),
            Some(("员工", true))
        );
        assert_eq!(
            ticked_option("☑ 本科", &["博士", "本科"]),
            Some(("本科", true))
        );
        // 打了勾的方框被认成别的字，或者整段没认出来：只有它和别的不一样
        assert_eq!(
            ticked_option("团员工□中层□高管", &options),
            Some(("员工", false))
        );
        assert_eq!(
            ticked_option("员工口中层□高管", &options),
            Some(("员工", false))
        );
        assert_eq!(
            ticked_option("文男口女", &["男", "女"]),
            Some(("男", false))
        );
        assert_eq!(
            ticked_option("在岗 □待岗 □内退", &["在岗", "待岗", "内退"]),
            Some(("在岗", false))
        );
        // 全是干净的方框、或者说不清是哪一项：不猜
        assert_eq!(ticked_option("□员工□中层□高管", &options), None);
        assert_eq!(ticked_option("", &options), None);
        assert_eq!(
            ticked_option(
                "博士硕士本科□大专□中专/高中其他",
                &["博士", "硕士", "本科", "大专", "中专", "其他"]
            ),
            None,
            "好几个选项前面都没有方框，说不清"
        );
    }

    /// 学历那一行：印出来没勾的勾选行不算内容；勾在哪一项就列进"没有对应栏目"，不往表单里填。
    #[test]
    fn the_education_row_only_counts_when_a_box_is_ticked() {
        let blank = layout_with(vec![reading(
            Field::Education,
            &[("博士硕士本科其他大专中专/高中□", 0.9)],
        )]);
        let result = finalize(&blank, &Rereads::default());
        assert!(result.unplaced.is_empty(), "空着的勾选行不是填写的内容");
        assert!(
            result
                .notes
                .iter()
                .all(|note| !note.contains("没有对应的栏目"))
        );

        let ticked = layout_with(vec![reading(
            Field::Education,
            &[("□博士 □硕士 ☑本科 □大专 □中专/高中 □其他", 0.9)],
        )]);
        let result = finalize(&ticked, &Rereads::default());
        assert_eq!(
            result.unplaced,
            [("全日制学历".to_string(), "本科".to_string())]
        );
        assert!(result.fields.is_empty(), "登记表单里没有学历这一栏");
    }

    /// 身份证号缺了好几位：性别不再从号码里取，勾选框上认出勾在哪一项就按哪一项填；都是干净的方框就不猜。
    #[test]
    fn gender_comes_from_the_boxes_when_the_id_number_is_unreliable() {
        let ticked = layout_with(vec![reading(Field::Gender, &[("□男 ☑女", 0.9)])]);
        let result = finalize(&ticked, &Rereads::default());
        assert_eq!(text_of(&result, Field::Gender), "female");
        assert!(
            result
                .field(Field::Gender)
                .unwrap()
                .note
                .as_deref()
                .unwrap()
                .contains("识别到勾的是“女”")
        );

        let clean = layout_with(vec![reading(Field::Gender, &[("□男□女", 0.9)])]);
        let result = finalize(&clean, &Rereads::default());
        assert_eq!(result.field(Field::Gender), None);
        assert!(result.missing.contains(&"性别".to_string()));
    }

    /// 身份证的两个读法：一致就放心，不一致取把握大的并压低把握，只有一边读出来就用它。
    #[test]
    fn the_two_readings_of_an_id_cell_back_each_other_up() {
        assert_eq!(
            merge_cell(Some(('5', 0.8)), Some(('5', 0.99))),
            Some(('5', 0.99))
        );
        assert_eq!(
            merge_cell(Some(('5', 0.6)), Some(('9', 0.9))),
            Some(('9', 0.54))
        );
        assert_eq!(merge_cell(Some(('5', 0.8)), None), Some(('5', 0.8)));
        assert_eq!(merge_cell(None, Some(('5', 0.7))), Some(('5', 0.7)));
        assert_eq!(merge_cell(None, None), None);
    }

    /// 逐格只认数字时有的格子没认出来：用整页认出的数字按格归位补上，号码照样完整。
    #[test]
    fn page_readings_fill_the_cells_the_restricted_reading_missed() {
        let number = fake_id("11010119880412001");
        let mut restricted: Vec<Option<(char, f32)>> = cells_of(&number, 0.99);
        restricted[3] = None;
        restricted[9] = None;
        let layout = layout_with(vec![reading(Field::IdNumber, &[])]);
        let result = finalize(
            &layout,
            &Rereads {
                id_cells: restricted,
                id_cells_by_page: cells_of(&number, 0.9),
                dates: Vec::new(),
            },
        );
        let id = result.field(Field::IdNumber).expect("有身份证号");
        assert_eq!(id.text, number);
        assert_eq!(
            id.note, None,
            "另一个读法把缺的格子补齐了，而且全部一致，就不用提醒"
        );
    }
}
