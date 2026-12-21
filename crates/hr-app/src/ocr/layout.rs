//! 把整页认出的文字块整理成"哪一个标签对应哪一段手写的值"。只做位置和文字上的整理，不碰图像、不碰模型，
//! 所以能用构造出来的文字块做单元测试。
//!
//! 认两种版式：标签在左、值在右的同一行（身份证、住址、学历几行），以及标签在上、填写格在下一行
//! （系统打印的入职表的四栏部分）。标签和值粘成一个文字块的（"姓名张三"、"2010年5月进入上级体系"）也拆得开。
//!
//! 版式改动时要跟着改 `crates/hr-app/src/onboarding.rs`（打印的入职表）。

use std::sync::OnceLock;

/// 入职表上的一项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Name,
    Gender,
    BirthDate,
    Ethnicity,
    PoliticalStatus,
    Phone,
    EmergencyContact,
    Relationship,
    IdNumber,
    Address,
    WorkStartDate,
    GroupEntryDate,
    Category,
    EmploymentStatus,
    Education,
    School,
    EmployeeNo,
    CompanyEntryDate,
    Department,
    Position,
}

impl Field {
    /// 表上各项的先后顺序。
    pub const ALL: &[Field] = &[
        Field::Name,
        Field::Gender,
        Field::BirthDate,
        Field::Ethnicity,
        Field::PoliticalStatus,
        Field::Phone,
        Field::EmergencyContact,
        Field::Relationship,
        Field::IdNumber,
        Field::Address,
        Field::WorkStartDate,
        Field::GroupEntryDate,
        Field::Category,
        Field::EmploymentStatus,
        Field::Education,
        Field::School,
        Field::EmployeeNo,
        Field::CompanyEntryDate,
        Field::Department,
        Field::Position,
    ];

    /// 表上印的标签（系统打印的入职表上的写法）。
    pub const fn label(self) -> &'static str {
        match self {
            Field::Name => "姓名",
            Field::Gender => "性别",
            Field::BirthDate => "出生日期",
            Field::Ethnicity => "民族",
            Field::PoliticalStatus => "政治面貌",
            Field::Phone => "联系电话",
            Field::EmergencyContact => "紧急联系人",
            Field::Relationship => "与本人关系",
            Field::IdNumber => "居民身份证号",
            Field::Address => "现居住地址",
            Field::WorkStartDate => "参加工作时间",
            Field::GroupEntryDate => "进入上级体系",
            Field::Category => "人员类别",
            Field::EmploymentStatus => "在岗状态",
            Field::Education => "全日制学历",
            Field::School => "毕业院校及专业",
            Field::EmployeeNo => "工号",
            Field::CompanyEntryDate => "进入本公司",
            Field::Department => "部门",
            Field::Position => "职务",
        }
    }

    /// 登记表单里对应栏目的字段名（校验时用的那个）。档案里没有这一栏的是 `None`。
    pub const fn form_key(self) -> Option<&'static str> {
        Some(match self {
            Field::Name => "name",
            Field::Gender => "gender",
            Field::BirthDate => "birth_date",
            Field::Ethnicity => "ethnicity",
            Field::PoliticalStatus => "political_status",
            Field::EmergencyContact => "emergency_contact_name",
            Field::Relationship => "emergency_contact_relationship",
            Field::IdNumber => "id_number",
            Field::Address => "address",
            Field::WorkStartDate => "work_start_date",
            Field::GroupEntryDate => "group_entry_date",
            Field::Category => "category_code",
            Field::EmploymentStatus => "employment_status",
            Field::EmployeeNo => "employee_no",
            Field::CompanyEntryDate => "company_entry_date",
            Field::Department => "department",
            Field::Position => "position",
            Field::Phone | Field::Education | Field::School => return None,
        })
    }
}

/// 每一项在表上印的标签。第一种是系统打印的入职表上的写法，其余是人工画的表上常见的写法。
const LABELS: &[(Field, &[&str])] = &[
    (Field::Name, &["姓名"]),
    (Field::Gender, &["性别"]),
    (Field::BirthDate, &["出生日期", "出生年月"]),
    (Field::Ethnicity, &["民族"]),
    (Field::PoliticalStatus, &["政治面貌", "政治面目"]),
    (Field::Phone, &["联系电话", "手机号码", "手机", "电话"]),
    (Field::EmergencyContact, &["紧急联系人"]),
    (Field::Relationship, &["与本人关系", "关系"]),
    (Field::IdNumber, &["居民身份证号", "身份证号码", "身份证号"]),
    (
        Field::Address,
        &[
            "现居住地址",
            "现居住住址",
            "居住地址",
            "联系地址",
            "家庭住址",
            "住址",
            "地址",
        ],
    ),
    (
        Field::WorkStartDate,
        &["参加工作时间", "参加工作年月", "参加工作日期"],
    ),
    (
        Field::GroupEntryDate,
        &["进入上级体系", "进入集团时间", "进入集团"],
    ),
    (Field::Category, &["人员类别"]),
    (Field::EmploymentStatus, &["在岗状态", "人员状态"]),
    (Field::Education, &["全日制学历", "最高学历", "学历"]),
    (
        Field::School,
        &[
            "毕业院校及专业",
            "毕业院校专业",
            "毕业院校及所学专业",
            "毕业院校",
        ],
    ),
    (Field::EmployeeNo, &["工号", "员工编号"]),
    (
        Field::CompanyEntryDate,
        &["进入本公司", "进入本单位", "入职时间", "入职日期"],
    ),
    (Field::Department, &["部门"]),
    (Field::Position, &["职务"]),
];

/// 表名和填写说明这类印好的固定文字：不是哪一项的值，整理之前先丢掉。
const BOILERPLATE: &[&str] = &["入职信息表", "人事填写", "请勿填写", "签字笔", "本表由"];

/// 一块矩形，像素坐标；`right`、`bottom` 不含在内。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn width(self) -> i32 {
        self.right - self.left
    }

    pub fn height(self) -> i32 {
        self.bottom - self.top
    }

    pub fn center_x(self) -> i32 {
        (self.left + self.right) / 2
    }

    pub fn center_y(self) -> i32 {
        (self.top + self.bottom) / 2
    }

    /// 限制在 `width` × `height` 的图里。
    pub fn clipped_to(self, width: u32, height: u32) -> Rect {
        let left = self.left.clamp(0, width as i32);
        let top = self.top.clamp(0, height as i32);
        Rect {
            left,
            top,
            right: self.right.clamp(left, width as i32),
            bottom: self.bottom.clamp(top, height as i32),
        }
    }

    /// 按每一份的权重从左到右切开。
    fn split_by(self, weights: &[f32]) -> Vec<Rect> {
        let total: f32 = weights.iter().sum();
        let mut rects = Vec::with_capacity(weights.len());
        let mut used = 0f32;
        for (index, weight) in weights.iter().enumerate() {
            let start = if index == 0 {
                self.left
            } else {
                self.left + (self.width() as f32 * used / total).round() as i32
            };
            used += weight;
            let end = if index + 1 == weights.len() {
                self.right
            } else {
                self.left + (self.width() as f32 * used / total).round() as i32
            };
            rects.push(Rect {
                left: start,
                top: self.top,
                right: end,
                bottom: self.bottom,
            });
        }
        rects
    }
}

/// 整页识别出的一个文字块。
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub rect: Rect,
    /// 块里认出的文字（去掉首尾空白）。
    pub text: String,
    /// 识别把握，0 到 1；一个字都没认出是 0。
    pub score: f32,
    /// 块顶边的倾角（度，顺时针为正）：整页歪了多少用它估。
    pub angle: f32,
}

/// 一段手写（或印在填写格里的）内容。
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub text: String,
    pub score: f32,
    pub rect: Rect,
}

/// 表上的一个标签和它对应的值。
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub field: Field,
    /// 标签本身在图上的位置。
    pub label: Rect,
    /// 标签对应的值，从左到右；表上找到了这一项但没认出内容时是空的。
    pub pieces: Vec<Piece>,
}

/// 整张表整理出来的结果。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    /// 各项按表上的先后排列，每一项最多一条。
    pub readings: Vec<Reading>,
}

impl Layout {
    /// 某一项在表上的位置。
    pub fn reading(&self, field: Field) -> Option<&Reading> {
        self.readings.iter().find(|reading| reading.field == field)
    }

    /// 认出了多少个不同的标签。
    pub fn label_count(&self) -> usize {
        self.readings.len()
    }
}

/// 一块里的标签和值：标签带它是哪一项，值带文字和位置。
#[derive(Debug, Clone, PartialEq)]
enum Part {
    Label { field: Field, rect: Rect },
    Value(Piece),
}

impl Part {
    fn rect(&self) -> Rect {
        match self {
            Part::Label { rect, .. } => *rect,
            Part::Value(piece) => piece.rect,
        }
    }
}

/// 一行文字块。
struct Row {
    top: i32,
    bottom: i32,
    parts: Vec<Part>,
}

impl Row {
    fn has_label(&self) -> bool {
        self.parts
            .iter()
            .any(|part| matches!(part, Part::Label { .. }))
    }
}

/// 整页歪了多少度（顺时针为正）：取长条文字块倾角的中位数。长条太少估不出来时是 0。
pub fn page_angle(blocks: &[Block]) -> f32 {
    let mut angles: Vec<f32> = blocks
        .iter()
        .filter(|block| {
            !block.text.is_empty()
                && block.rect.height() > 0
                && block.rect.width() >= 5 * block.rect.height()
        })
        .map(|block| block.angle)
        .collect();
    if angles.len() < 2 {
        return 0.0;
    }
    angles.sort_by(f32::total_cmp);
    let middle = angles.len() / 2;
    if angles.len().is_multiple_of(2) {
        (angles[middle - 1] + angles[middle]) / 2.0
    } else {
        angles[middle]
    }
}

/// 把文字块整理成"标签 → 值"。
pub fn read(blocks: &[Block]) -> Layout {
    let rows = rows(blocks);
    let mut readings: Vec<Reading> = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        for position in 0..row.parts.len() {
            let Part::Label { field, rect } = row.parts[position] else {
                continue;
            };
            let next = row.parts[position + 1..]
                .iter()
                .find_map(|part| match part {
                    Part::Label { rect, .. } => Some(*rect),
                    Part::Value(_) => None,
                });
            let previous = row.parts[..position]
                .iter()
                .rev()
                .find_map(|part| match part {
                    Part::Label { rect, .. } => Some(*rect),
                    Part::Value(_) => None,
                });
            // 值先在标签右边找；右边没有，再看标签正下方的几行
            let mut pieces = values_to_the_right(row, position, rect, next, field);
            if pieces.is_empty() {
                pieces = values_below(&rows, row_index, rect, next, previous);
            }
            match readings.iter_mut().find(|reading| reading.field == field) {
                // 这一项已经有过带内容的记录：保留那条
                Some(found) if !found.pieces.is_empty() => {}
                // 之前只找到了空的标签，这次有内容：换成这次
                Some(found) if !pieces.is_empty() => {
                    found.label = rect;
                    found.pieces = pieces;
                }
                Some(_) => {}
                None => readings.push(Reading {
                    field,
                    label: rect,
                    pieces,
                }),
            }
        }
    }
    readings.sort_by_key(|reading| field_order(reading.field));
    Layout { readings }
}

/// 表上各项的先后顺序。
fn field_order(field: Field) -> usize {
    Field::ALL
        .iter()
        .position(|known| *known == field)
        .unwrap_or(usize::MAX)
}

/// 标签右边、下一个标签左边的值。
///
/// 碰到印着勾选框的那一行就停：那是旁边另一栏的选项，就算那一栏的标签没认出来，也不能算到这一栏头上。
/// 这一项自己就是勾选（性别、人员类别、在岗状态、学历）的除外。
fn values_to_the_right(
    row: &Row,
    position: usize,
    label: Rect,
    next: Option<Rect>,
    field: Field,
) -> Vec<Piece> {
    let choice_field = matches!(
        field,
        Field::Gender | Field::Category | Field::EmploymentStatus | Field::Education
    );
    let tolerance = (label.height() as f32 * 0.25).max(4.0) as i32;
    let mut pieces = Vec::new();
    for part in &row.parts[position + 1..] {
        match part {
            Part::Label { .. } => break,
            Part::Value(piece) => {
                if piece.text.contains('□') && !choice_field {
                    break;
                }
                if piece.rect.left >= label.right - tolerance
                    && next.is_none_or(|next| piece.rect.left < next.left)
                {
                    pieces.push(piece.clone());
                }
            }
        }
    }
    pieces
}

/// 标签正下方的值：只看紧挨着的、没有标签的那几行（一碰到有标签的行就停，那是别人的地盘），
/// 离标签太远的不算。
///
/// 横向范围：到左右两个相邻标签的中点为止（标签在格子里居中，手写的字靠左写，不能按标签的边框切）。
fn values_below(
    rows: &[Row],
    row_index: usize,
    label: Rect,
    next: Option<Rect>,
    previous: Option<Rect>,
) -> Vec<Piece> {
    let left_bound = previous.map_or(i32::MIN, |previous| (previous.right + label.left) / 2);
    let right_bound = next.map_or(i32::MAX, |next| (label.right + next.left) / 2);
    let mut pieces = Vec::new();
    for row in &rows[row_index + 1..] {
        if row.has_label() || row.top > label.bottom + 2 * label.height().max(1) {
            break;
        }
        pieces.extend(row.parts.iter().filter_map(|part| match part {
            Part::Value(piece) if (left_bound..right_bound).contains(&piece.rect.center_x()) => {
                Some(piece.clone())
            }
            _ => None,
        }));
    }
    pieces
}

/// 把文字块归成行，行内从左到右。
///
/// 按"竖向重叠"归行：一块和当前这一行的竖向范围重叠超过较矮者的四分之一，就算同一行。按中心点归的话，
/// 印刷的标签矮、手写的字又高又偏，同一行会被拆开；相邻的两行（标签行和它下面的填写行）并不重叠，不会混。
fn rows(blocks: &[Block]) -> Vec<Row> {
    let mut ordered: Vec<&Block> = blocks
        .iter()
        .filter(|block| !block.text.is_empty())
        .collect();
    ordered.sort_by_key(|block| (block.rect.center_y(), block.rect.left));
    let mut rows: Vec<Row> = Vec::new();
    for block in ordered {
        let parts = parts_of(block);
        let joins_last = rows.last().is_some_and(|row| {
            let overlap = row.bottom.min(block.rect.bottom) - row.top.max(block.rect.top);
            let shorter = row
                .bottom
                .saturating_sub(row.top)
                .min(block.rect.height())
                .max(1);
            overlap > 0 && overlap * 4 >= shorter
        });
        if joins_last {
            let row = rows.last_mut().expect("刚判断过有最后一行");
            row.top = row.top.min(block.rect.top);
            row.bottom = row.bottom.max(block.rect.bottom);
            row.parts.extend(parts);
        } else {
            rows.push(Row {
                top: block.rect.top,
                bottom: block.rect.bottom,
                parts,
            });
        }
    }
    for row in &mut rows {
        row.parts.sort_by_key(|part| part.rect().left);
    }
    rows
}

/// 一块里的标签和值。标签和值粘连、几个标签连成一块都按字拆开，位置按字的视觉宽度分摊。
fn parts_of(block: &Block) -> Vec<Part> {
    let text = squeeze(&block.text);
    if text.is_empty() || BOILERPLATE.iter().any(|fixed| text.contains(fixed)) {
        return Vec::new();
    }
    let segments = label_segments(&text);
    let weights: Vec<f32> = segments
        .iter()
        .map(|segment| visual_width(&segment.text))
        .collect();
    let rects = block.rect.split_by(&weights);
    segments
        .into_iter()
        .zip(rects)
        .map(|(segment, rect)| match segment.field {
            Some(field) => Part::Label { field, rect },
            None => Part::Value(Piece {
                text: segment.text,
                score: block.score,
                rect,
            }),
        })
        .collect()
}

/// 文字块切开后的一段：要么是一个标签，要么是一小段值。
struct Segment {
    text: String,
    field: Option<Field>,
}

/// 全部标签写法，长的在前（"居民身份证号"要先于"身份证号"对上）。
fn aliases() -> &'static [(Field, &'static str)] {
    static ALIASES: OnceLock<Vec<(Field, &'static str)>> = OnceLock::new();
    ALIASES.get_or_init(|| {
        let mut aliases: Vec<(Field, &'static str)> = LABELS
            .iter()
            .flat_map(|(field, names)| names.iter().map(move |name| (*field, *name)))
            .collect();
        aliases.sort_by_key(|(_, name)| std::cmp::Reverse(name.len()));
        aliases
    })
}

/// 从左到右把一块文字拆成标签和值。
///
/// 标签只认出现在一块开头的，或者三个字以上的：手写的值里碰巧带"民族""关系"这类字
/// （"李民族"、"母子关系"）不能被当成标签。开头的标签后面粘着值（"姓名张三"）、日期后面粘着
/// 长标签（"2010年5月进入上级体系"）是常见的情况，要认。
fn label_segments(text: &str) -> Vec<Segment> {
    let bytes = text.as_bytes();
    let mut segments: Vec<Segment> = Vec::new();
    let mut value: Option<String> = None;
    let mut at = 0;
    while at < bytes.len() {
        let found = aliases().iter().find_map(|(field, name)| {
            if !bytes[at..].starts_with(name.as_bytes()) {
                return None;
            }
            (at == 0 || name.chars().count() >= 3).then_some((*field, *name))
        });
        match found {
            Some((field, name)) => {
                if let Some(value) = value.take() {
                    segments.push(Segment {
                        text: value,
                        field: None,
                    });
                }
                segments.push(Segment {
                    text: name.to_string(),
                    field: Some(field),
                });
                at += name.len();
            }
            None => {
                let step = text[at..].chars().next().map_or(1, char::len_utf8);
                value
                    .get_or_insert_with(String::new)
                    .push_str(&text[at..at + step]);
                at += step;
            }
        }
    }
    if let Some(value) = value.take() {
        segments.push(Segment {
            text: value,
            field: None,
        });
    }
    // 整块都不像标签、又和某个标签只差一个字（印刷体偶尔认错一个字，或者认成繁体）：按那个标签算
    if let [single] = segments.as_slice()
        && single.field.is_none()
        && let Some(field) = fuzzy_field(&single.text)
    {
        segments[0].field = Some(field);
    }
    segments
}

/// 和 `text` 只差一个字的标签（标签本身至少四个字，短的不敢这么猜）。
fn fuzzy_field(text: &str) -> Option<Field> {
    LABELS
        .iter()
        .flat_map(|(field, names)| names.iter().map(move |name| (*field, *name)))
        .find(|(_, name)| {
            name.chars().count() >= 4
                && edit_distance(text, name).is_some_and(|distance| distance <= 1)
        })
        .map(|(field, _)| field)
}

/// 两个词的编辑距离；长度差得超过 `limit` 时不细算，直接 `None`。
fn edit_distance(left: &str, right: &str) -> Option<usize> {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    if left.len().abs_diff(right.len()) > 1 {
        return None;
    }
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    for (row, left_char) in left.iter().enumerate() {
        let mut current = vec![row + 1];
        for (column, right_char) in right.iter().enumerate() {
            let substitution = previous[column] + usize::from(left_char != right_char);
            current.push(
                substitution
                    .min(previous[column + 1] + 1)
                    .min(current[column] + 1),
            );
        }
        previous = current;
    }
    previous.get(right.len()).copied()
}

/// 去掉空白，全角的数字、字母、标点换成半角。
pub fn squeeze(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_whitespace())
        .map(|character| match character {
            '！'..='～' => char::from_u32(character as u32 - 0xFEE0).unwrap_or(character),
            other => other,
        })
        .collect()
}

/// 一个字在图上大概占多宽：汉字（和勾选框）算 1，数字字母算 0.55，半角标点算 0.35。
fn visual_width(text: &str) -> f32 {
    text.chars()
        .map(|character| {
            if character.is_ascii() {
                if character.is_ascii_alphanumeric() {
                    0.55
                } else {
                    0.35
                }
            } else {
                1.0
            }
        })
        .sum()
}

/// 身份证那一行的竖线（每条竖线中点所在的列）换成 18 个格子的左右边。格子数对不上是 `None`。
///
/// `min_gap` 是两条线至少隔多远才算两个格子的边：靠得比它近的线（粗线、双线）并成一条。
/// 线有缺的时候按平均格宽把首尾之间均分，所以少认出一两条线也能把 18 格摆正。
pub fn id_cell_edges(lines: &[u32], min_gap: u32) -> Option<Vec<(u32, u32)>> {
    let mut merged: Vec<u32> = Vec::new();
    for &line in lines {
        if merged
            .last()
            .is_none_or(|last| line.saturating_sub(*last) >= min_gap)
        {
            merged.push(line);
        }
    }
    if merged.len() < 2 {
        return None;
    }
    // 优先按前 19 条线（第一个格左边到最后一个格右边）来分；不够 19 条就用手头所有的
    let first_choice = merged.len().min(19);
    for candidate in [&merged[..first_choice], &merged[..]] {
        let mut gaps: Vec<u32> = candidate.windows(2).map(|pair| pair[1] - pair[0]).collect();
        gaps.sort_unstable();
        let Some(&pitch) = gaps.get(gaps.len() / 2) else {
            continue;
        };
        let span = candidate[candidate.len() - 1] - candidate[0];
        if pitch > 0 && (f64::from(span) / f64::from(pitch)).round() == 18.0 {
            let first = candidate[0];
            return Some(
                (0..18u32)
                    .map(|cell| (first + span * cell / 18, first + span * (cell + 1) / 18))
                    .collect(),
            );
        }
    }
    None
}

/// 身份证那一行里，整页识别认出的文字块按格子归位：一块盖住几个格子，就把它的数字依次分给这几个格子。
///
/// 逐格的限定识别和它各看一遍同一格，互相印证。`edges` 是每个格子的左右边，和 `blocks` 是同一套坐标；
/// `top`、`bottom` 是这一行的上下边。
pub fn digits_by_cell(
    blocks: &[Block],
    edges: &[(u32, u32)],
    top: i32,
    bottom: i32,
) -> Vec<Option<(char, f32)>> {
    let mut cells = vec![None; edges.len()];
    for block in blocks {
        let digits: Vec<char> = block
            .text
            .chars()
            .filter(|character| character.is_ascii_digit())
            .collect();
        if digits.is_empty() || !(top..=bottom).contains(&block.rect.center_y()) {
            continue;
        }
        let (left, right) = (block.rect.left, block.rect.right);
        // 这一块盖住了哪些格子（重叠要超过格子的三成）
        let covered: Vec<usize> = edges
            .iter()
            .enumerate()
            .filter(|(_, (cell_left, cell_right))| {
                let overlap = right.min(*cell_right as i32) - left.max(*cell_left as i32);
                overlap > 0 && overlap as f32 >= (*cell_right - *cell_left) as f32 * 0.3
            })
            .map(|(index, _)| index)
            .collect();
        match (digits.len(), covered.as_slice()) {
            // 数字和盖住的格子一样多：依次分
            (count, cells_covered) if count == cells_covered.len() => {
                for (index, digit) in covered.iter().zip(&digits) {
                    cells[*index] = Some((*digit, block.score));
                }
            }
            // 一个数字却盖住几个格子：放在块的正中心所在的那一格
            (1, _) => {
                let center = block.rect.center_x();
                if let Some(index) = edges.iter().position(|(cell_left, cell_right)| {
                    center >= *cell_left as i32 && center < *cell_right as i32
                }) {
                    cells[index] = Some((digits[0], block.score * 0.8));
                }
            }
            _ => {}
        }
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(left: i32, top: i32, right: i32, bottom: i32, text: &str) -> Block {
        Block {
            rect: Rect {
                left,
                top,
                right,
                bottom,
            },
            text: text.to_string(),
            score: 0.99,
            angle: 0.0,
        }
    }

    fn texts(layout: &Layout, field: Field) -> Vec<&str> {
        layout
            .reading(field)
            .map(|reading| {
                reading
                    .pieces
                    .iter()
                    .map(|piece| piece.text.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 系统打印的入职表：标签一行、填写格在下一行（标签居中，手写的字靠左写）。
    #[test]
    fn labels_above_their_values_take_the_row_below() {
        let blocks = vec![
            block(100, 100, 140, 118, "姓名"),
            block(300, 100, 340, 118, "性别"),
            block(500, 100, 560, 118, "出生日期"),
            block(700, 100, 740, 118, "民    族"),
            block(101, 135, 145, 165, "王芳"),
            block(301, 135, 365, 165, "□ 男    □ 女"),
            block(501, 135, 600, 165, "１988 年 4 月 12 日"),
            block(701, 135, 720, 165, "汉"),
        ];
        let layout = read(&blocks);
        assert_eq!(layout.label_count(), 4);
        assert_eq!(texts(&layout, Field::Name), ["王芳"]);
        assert_eq!(texts(&layout, Field::Gender), ["□男□女"]);
        assert_eq!(texts(&layout, Field::BirthDate), ["1988年4月12日"]);
        assert_eq!(texts(&layout, Field::Ethnicity), ["汉"]);
    }

    /// 标签在左、值在右的版式；下一行即使有内容也不会被算到上一行的标签上。
    #[test]
    fn labels_on_the_left_take_what_is_to_their_right() {
        let blocks = vec![
            block(30, 300, 200, 340, "居民身份证号"),
            block(310, 310, 340, 330, "53"),
            block(950, 310, 980, 330, "01"),
            block(30, 400, 160, 440, "现居住地址"),
            block(30, 500, 160, 540, "全日制学历"),
            block(330, 400, 650, 440, "某市某区示例路8号"),
            block(330, 500, 900, 540, "□ 博士 □ 本科"),
        ];
        let layout = read(&blocks);
        assert_eq!(texts(&layout, Field::IdNumber), ["53", "01"]);
        assert_eq!(texts(&layout, Field::Address), ["某市某区示例路8号"]);
        assert_eq!(texts(&layout, Field::Education), ["□博士□本科"]);
        // 没写的标签留着位置，内容是空的
        assert_eq!(
            layout
                .reading(Field::Address)
                .map(|reading| reading.label.of()),
            Some((30, 400))
        );
    }

    /// 标签和值粘成一个文字块：按字的位置拆开。
    #[test]
    fn a_value_glued_to_its_label_is_split_off() {
        let blocks = vec![
            block(35, 90, 180, 147, "姓名张三丰"),
            block(30, 200, 300, 250, "参加工作时间"),
            block(330, 200, 830, 250, "２０１０ 年 ５ 月进入上级体系"),
            block(860, 200, 1030, 250, "2014年9月"),
        ];
        let layout = read(&blocks);
        assert_eq!(texts(&layout, Field::Name), ["张三丰"]);
        assert_eq!(texts(&layout, Field::WorkStartDate), ["2010年5月"]);
        assert_eq!(texts(&layout, Field::GroupEntryDate), ["2014年9月"]);
        // 拆出来的标签在原来那块的右半边，不在左边
        let label = layout
            .reading(Field::GroupEntryDate)
            .expect("有这个标签")
            .label;
        assert!(
            label.left > 500 && label.right == 830,
            "标签的位置 {label:?}"
        );
        // 值在标签左边、上一个标签右边
        let value = layout
            .reading(Field::WorkStartDate)
            .expect("有这个标签")
            .pieces[0]
            .rect;
        assert!(
            value.left >= 330 && value.right <= label.left,
            "值的位置 {value:?}"
        );
    }

    /// 几个标签连成一块（标签挨得近的时候检测会连起来）：拆成几个标签。
    #[test]
    fn labels_glued_together_are_separated() {
        let blocks = vec![block(30, 100, 400, 120, "政治面貌联系电话")];
        let layout = read(&blocks);
        assert_eq!(layout.label_count(), 2);
        assert_eq!(texts(&layout, Field::PoliticalStatus), Vec::<&str>::new());
        assert_eq!(texts(&layout, Field::Phone), Vec::<&str>::new());
    }

    /// 表名、填写说明不是值；两个字碰巧像标签的名字也不是标签。
    #[test]
    fn boilerplate_and_values_that_look_like_labels_are_left_alone() {
        let blocks = vec![
            block(500, 20, 900, 70, "员工入职信息表"),
            block(
                100,
                70,
                1300,
                95,
                "请用黑色签字笔正楷填写；勾选项在对应的□里打√",
            ),
            block(30, 760, 400, 790, "以下由人事填写，员工请勿填写"),
            block(30, 100, 140, 118, "姓名"),
            block(30, 130, 140, 160, "李民族"),
            block(330, 600, 440, 630, "母子关系"),
        ];
        let layout = read(&blocks);
        assert_eq!(texts(&layout, Field::Name), ["李民族"]);
        assert_eq!(layout.reading(Field::Ethnicity), None);
        assert_eq!(layout.reading(Field::Relationship), None);
    }

    /// 印刷的标签偶尔认错一个字、认成繁体：按最像的标签算。
    #[test]
    fn a_slightly_misread_label_still_counts() {
        let blocks = vec![
            block(30, 100, 140, 118, "联系电話"),
            block(330, 100, 460, 118, "緊急联系人"),
            block(30, 200, 140, 218, "姓石"),
        ];
        let layout = read(&blocks);
        assert!(
            layout.reading(Field::Phone).is_some(),
            "繁体的“話”应按“联系电话”算"
        );
        assert!(layout.reading(Field::EmergencyContact).is_some());
        // 两个字的标签不敢猜：不是标签
        assert_eq!(layout.reading(Field::Name), None);
    }

    #[test]
    fn the_page_angle_is_the_median_of_the_long_blocks() {
        let mut blocks = vec![
            block(30, 100, 200, 120, "参加工作时间"),
            block(300, 100, 470, 120, "进入上级体系"),
            block(600, 100, 760, 122, "人员类别"),
            block(30, 300, 60, 330, "汉"),
        ];
        blocks[0].angle = 1.8;
        blocks[1].angle = 1.6;
        blocks[2].angle = -7.0;
        blocks[3].angle = 40.0;
        assert_eq!(page_angle(&blocks), 1.6);
        assert_eq!(page_angle(&[blocks[3].clone()]), 0.0, "长条太少估不出角度");
    }

    #[test]
    fn id_cells_need_eighteen_cells_worth_of_lines() {
        let even: Vec<u32> = (0..19).map(|index| index * 40).collect();
        let edges = id_cell_edges(&even, 10).expect("19 条等距的线");
        assert_eq!(edges.len(), 18);
        assert_eq!(edges[0], (0, 40));
        assert_eq!(edges[17], (680, 720));
        // 双线（隔 3 像素）并成一条；后面多出来的线不管
        let mut doubled = vec![0, 3];
        doubled.extend((1..19).map(|index| index * 40));
        doubled.extend([730, 733, 770]);
        let edges = id_cell_edges(&doubled, 10).expect("双线和多余的线都不碍事");
        assert_eq!(edges.len(), 18);
        assert_eq!(edges[17], (680, 720));
        // 中间少了两条线：按平均格宽把首尾之间均分
        let gappy: Vec<u32> = even
            .iter()
            .copied()
            .filter(|line| ![200, 400].contains(line))
            .collect();
        let edges = id_cell_edges(&gappy, 10).expect("缺线也能均分");
        assert_eq!(edges.len(), 18);
        assert_eq!(edges[17], (680, 720));
        assert_eq!(
            id_cell_edges(&even[..12], 10),
            None,
            "只有 12 条线不是 18 格"
        );
        assert_eq!(
            id_cell_edges(&[100, 140, 300], 10),
            None,
            "间距乱的对不上 18 格"
        );
    }

    #[test]
    fn page_digits_are_placed_into_their_cells() {
        // 18 格，每格 40 像素宽，从 x=400 起；这一行在 y=300 到 340 之间
        let edges: Vec<(u32, u32)> = (0..18u32)
            .map(|cell| (400 + cell * 40, 440 + cell * 40))
            .collect();
        let blocks = vec![
            // 单独一格的数字
            block(410, 305, 425, 335, "1"),
            // 一块盖住三格、三个数字：依次分
            block(715, 305, 830, 335, "988"),
            // 一个数字却盖住两三格：放在正中心所在的那一格（中心 620，在下标 5 的格子里）
            block(585, 305, 655, 335, "0"),
            // 不在这一行的数字不算
            block(410, 500, 425, 530, "7"),
            // 这一行里不是数字的文字不算
            block(200, 305, 380, 335, "居民身份证号"),
        ];
        let cells = digits_by_cell(&blocks, &edges, 300, 340);
        assert_eq!(cells.len(), 18);
        assert_eq!(cells[0], Some(('1', 0.99)));
        assert_eq!(cells[8], Some(('9', 0.99)));
        assert_eq!(cells[9], Some(('8', 0.99)));
        assert_eq!(cells[10], Some(('8', 0.99)));
        assert_eq!(cells[5].map(|(digit, _)| digit), Some('0'));
        assert_eq!(cells[4], None, "斜着盖到的邻格不拿数字");
        assert_eq!(cells[6], None);
        assert_eq!(cells.iter().filter(|cell| cell.is_some()).count(), 5);
    }

    #[test]
    fn squeezing_removes_spaces_and_unwraps_fullwidth_characters() {
        assert_eq!(squeeze(" 姓    名 １９８８ 年 ４ 月 "), "姓名1988年4月");
        assert_eq!(squeeze("ａｂｃ：ＤＥ"), "abc:DE");
        assert_eq!(squeeze("张\u{3000}三"), "张三");
        assert_eq!(visual_width("姓名"), 2.0);
        assert!((visual_width("2014") - 2.2).abs() < 1e-6);
    }

    impl Rect {
        fn of(self) -> (i32, i32) {
            (self.left, self.top)
        }
    }
}
