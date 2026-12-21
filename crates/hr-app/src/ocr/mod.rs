//! 手填《员工入职信息表》的离线识别：一张照片或扫描图 → 按印刷的标签找到每一项 → 能直接填进
//! 登记表单的内容。识别完全在本机进行，不联网，不需要另装任何东西。
//!
//! 识别只是预填：每一项都带着把握，把握不够大的写明原因，由使用者核对后再保存。
//! 流程：整页找文字块 → 表倒着放就转正 → 表拍歪了就按文字块的倾角转正 → 按标签取值 →
//! 身份证的格子、日期栏再做一遍"只在数字里选"的识别 → 整理成表单要的内容。

mod engine;
mod image_ops;
pub mod layout;
mod runtime;
mod values;

pub use layout::{Field, Rect};
pub use runtime::{
    RUNTIME_FILE_NAME, ensure_runtime_file, init_runtime, load_runtime, runtime_dir,
};
pub use values::{Recognition, RecognizedField};

use image::RgbImage;
use image::imageops::FilterType;

use crate::error::AppError;

/// 送进检测模型的图最长边不超过这个数（像素）：图小时按原样，图大时放大一些，小字才找得到。
const DETECT_SMALL: u32 = 1024;
const DETECT_LARGE: u32 = 1600;
/// 图最长边超过这个数（像素）就用上面的大一档。
const DETECT_LARGE_FROM: u32 = 2000;
/// 整页歪过这个角度（度）才转正；歪得太多（`MAX_SKEW` 以上）多半不是拍歪了，不动它。
const MIN_SKEW: f32 = 0.4;
const MAX_SKEW: f32 = 25.0;
/// 最长边超过这个数（像素）的照片先缩小：识别用不上那么细，占内存还慢。
const MAX_IMAGE_SIDE: u32 = 3200;
/// 认出的标签少于这个数，就不认为是入职表。
const MIN_LABELS: usize = 5;
/// 要再读一遍日期的几项。
const DATE_FIELDS: [Field; 4] = [
    Field::BirthDate,
    Field::WorkStartDate,
    Field::GroupEntryDate,
    Field::CompanyEntryDate,
];

/// 识别一张入职表的照片或扫描图。`image_bytes` 是图片文件的字节（JPG、PNG、BMP、TIF）。
///
/// 第一次调用会把内嵌的识别组件释放到本机（见 [`runtime_dir`]）并加载，要花不到一秒；
/// 之后每次一两秒。不是入职表、图片认不出、组件出问题时返回给使用者看的一句话。
pub fn recognize(image_bytes: &[u8]) -> Result<Recognition, AppError> {
    inspect(image_bytes).map(|(recognition, _)| recognition)
}

/// 太大的照片缩小到最长边 [`MAX_IMAGE_SIDE`]。
fn shrink(image: RgbImage) -> RgbImage {
    let longest = image.width().max(image.height());
    if longest <= MAX_IMAGE_SIDE {
        return image;
    }
    let ratio = f64::from(MAX_IMAGE_SIDE) / f64::from(longest);
    image::imageops::resize(
        &image,
        (f64::from(image.width()) * ratio).round() as u32,
        (f64::from(image.height()) * ratio).round() as u32,
        FilterType::Triangle,
    )
}

/// 识别过程的中间结果：排查"为什么这一项没认对"时看，界面不用。
#[derive(Debug, Clone, PartialEq)]
pub struct Inspection {
    /// 为了把表转正，整张图被逆时针转了几次 90°。
    pub quarter_turns: u8,
    /// 按文字块的倾角把整页转正的角度（度，顺时针为正）；没转是 0。
    pub deskew_degrees: f32,
    /// 转正之后图上的文字块：位置、认出的文字、把握。
    pub blocks: Vec<(Rect, String, f32)>,
    /// 身份证那一行找到的竖线（相对这一行左边的列号）。
    pub id_lines: Vec<u32>,
    /// 身份证的格子逐格认出的数字和把握；没认出是 `None`。
    pub id_cells: Vec<Option<(char, f32)>>,
    /// 整页识别认出的数字按格子归位的结果（印证上面那个）；没按格读到是空的。
    pub id_cells_by_page: Vec<Option<(char, f32)>>,
}

/// 识别一张入职表，同时给出过程的中间结果（[`Inspection`]，排查用）。
pub fn inspect(image_bytes: &[u8]) -> Result<(Recognition, Inspection), AppError> {
    runtime::init_runtime()?;
    let decoded = super::photo::decode(image_bytes)?;
    let image = shrink(decoded.to_rgb8());
    // 识别库内部有几处会崩溃的断言：崩了按出错处理，不能把整个程序带下去
    std::panic::catch_unwind(|| run(&image)).unwrap_or_else(|_| {
        Err(AppError::message(
            "识别组件出了内部错误，请换一张更端正、更清楚的照片再试",
        ))
    })
}

fn run(image: &RgbImage) -> Result<(Recognition, Inspection), AppError> {
    let mut recognizer = engine::Recognizer::load()?;
    let max_side = if image.width().max(image.height()) <= DETECT_LARGE_FROM {
        DETECT_SMALL
    } else {
        DETECT_LARGE
    };
    // 表放倒了（倒着、横着）也认得出来：认不出栏目就把整张图转一下再认
    let (mut work, mut blocks, mut layout, quarter_turns) =
        upright(image, max_side, &mut recognizer)?;
    // 表拍歪了：按文字块的倾角把整页转正，再认一遍
    let angle = layout::page_angle(&blocks);
    let mut deskew_degrees = 0.0;
    if angle.abs() >= MIN_SKEW && angle.abs() <= MAX_SKEW {
        deskew_degrees = -angle;
        work = image_ops::rotate_clockwise(&work, deskew_degrees);
        blocks = recognizer.detect(&work, max_side)?;
        layout = layout::read(&blocks);
    }
    let mut inspection = Inspection {
        quarter_turns,
        deskew_degrees,
        blocks: blocks
            .iter()
            .map(|block| (block.rect, block.text.clone(), block.score))
            .collect(),
        id_lines: Vec::new(),
        id_cells: Vec::new(),
        id_cells_by_page: Vec::new(),
    };

    let mut rereads = values::Rereads::default();
    // 身份证：从标签右边开始，在标签这一行里找格子的竖线
    if let Some(id) = layout.reading(Field::IdNumber) {
        let height = id.label.height().max(1) as u32;
        let band = Rect {
            left: id.label.right + (height / 5) as i32,
            top: id.label.top - (height / 4) as i32,
            right: work.width() as i32,
            bottom: id.label.bottom + (height / 4) as i32,
        };
        let id_row = recognizer.read_id_cells(&work, band, (height * 3 / 10).max(3))?;
        inspection.id_lines = id_row.lines;
        inspection.id_cells = id_row.cells.clone();
        rereads.id_cells = id_row.cells;
        // 整页识别认出的数字按格子归位，和逐格读的结果互相印证
        if !id_row.edges.is_empty() {
            let edges: Vec<(u32, u32)> = id_row
                .edges
                .iter()
                .map(|(left, right)| {
                    (
                        (band.left + *left as i32).max(0) as u32,
                        (band.left + *right as i32).max(0) as u32,
                    )
                })
                .collect();
            rereads.id_cells_by_page =
                layout::digits_by_cell(&blocks, &edges, band.top, band.bottom);
            inspection.id_cells_by_page = rereads.id_cells_by_page.clone();
        }
    }
    // 日期：把这一项的值整块再读一遍，只认数字和年、月、日
    let date_classes = recognizer.date_classes().to_vec();
    for field in DATE_FIELDS {
        let Some(reading) = layout.reading(field) else {
            continue;
        };
        let Some(area) = area_of(reading) else {
            continue;
        };
        let area = area.clipped_to(work.width(), work.height());
        if area.width() <= 0 || area.height() <= 0 {
            continue;
        }
        let crop = image::imageops::crop_imm(
            &work,
            area.left as u32,
            area.top as u32,
            area.width() as u32,
            area.height() as u32,
        )
        .to_image();
        rereads.dates.push((
            field,
            vec![recognizer.read_restricted(&crop, &date_classes)?],
        ));
    }
    Ok((values::finalize(&layout, &rereads), inspection))
}

/// 把表转正：先按原样认；认不出入职表的栏目，就把整张图逆时针转 90° 再认，最多转三次
/// （倒着放、横着放都试得到）。返回转正后的图、它的文字块、整理结果和转了几次。
fn upright(
    image: &RgbImage,
    max_side: u32,
    recognizer: &mut engine::Recognizer,
) -> Result<(RgbImage, Vec<layout::Block>, layout::Layout, u8), AppError> {
    let mut work = image.clone();
    for turn in 0..4u8 {
        if turn > 0 {
            work = image::imageops::rotate90(&work);
        }
        let blocks = recognizer.detect(&work, max_side)?;
        let layout = layout::read(&blocks);
        if layout.label_count() >= MIN_LABELS {
            return Ok((work, blocks, layout, turn));
        }
    }
    Err(AppError::message(
        "没认出入职表上的栏目。请把整张表拍全、拍清楚（印着的字要能看清），再试一次。",
    ))
}

/// 一项的值在图上占的范围：各段的外接框，上下各放宽一点（手写的字常常比印刷的标签大）。
fn area_of(reading: &layout::Reading) -> Option<Rect> {
    let first = reading.pieces.first()?.rect;
    let mut area = first;
    for piece in &reading.pieces[1..] {
        area.left = area.left.min(piece.rect.left);
        area.top = area.top.min(piece.rect.top);
        area.right = area.right.max(piece.rect.right);
        area.bottom = area.bottom.max(piece.rect.bottom);
    }
    let margin = (area.height() as f32 * 0.15) as i32;
    Some(Rect {
        top: area.top - margin,
        bottom: area.bottom + margin,
        ..area
    })
}

/// 认出来的名称对应下拉里的哪一项（返回编码）。
///
/// 认法和人一样：完全一样，或者一方是另一方的前缀（手写的"汉"对字典里的"汉族"、写全的"汉族"对
/// 字典里只印的"汉"），或者字典的名称包含手写的那几个字（"党员"对"中共党员"）。对不上、或者对得上
/// 不止一项（"党员"同时对得上"中共党员"和"中共预备党员"）时是 `None`，留给使用者手工选。
pub fn unique_option(options: &[(String, String)], recognized: &str) -> Option<String> {
    let recognized = layout::squeeze(recognized);
    if recognized.is_empty() {
        return None;
    }
    let names: Vec<&str> = options.iter().map(|(_, name)| name.as_str()).collect();
    let single = |matches: Vec<usize>| match matches.as_slice() {
        [only] => Some(options[*only].0.clone()),
        _ => None,
    };
    for tier in 0..3 {
        let matches: Vec<usize> = names
            .iter()
            .enumerate()
            .filter(|(_, name)| {
                let name = layout::squeeze(name);
                match tier {
                    0 => name == recognized,
                    1 => name.starts_with(&recognized) || recognized.starts_with(&name),
                    _ => name.contains(&recognized) || recognized.contains(&name),
                }
            })
            .map(|(index, _)| index)
            .collect();
        if let Some(code) = single(matches) {
            return Some(code);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(code, name)| (code.to_string(), name.to_string()))
            .collect()
    }

    #[test]
    fn a_recognized_name_is_matched_to_one_option() {
        let ethnicity = options(&[("han", "汉族"), ("hui", "回族"), ("yi", "彝族")]);
        assert_eq!(unique_option(&ethnicity, "汉"), Some("han".to_string()));
        assert_eq!(unique_option(&ethnicity, " 汉族 "), Some("han".to_string()));
        assert_eq!(unique_option(&ethnicity, "维"), None, "字典里没有就不猜");
        let political = options(&[
            ("01", "中共党员"),
            ("02", "中共预备党员"),
            ("03", "共青团员"),
            ("04", "群众"),
        ]);
        assert_eq!(unique_option(&political, "群众"), Some("04".to_string()));
        assert_eq!(unique_option(&political, "党员"), None, "对得上两项就不选");
        assert_eq!(unique_option(&political, "团员"), Some("03".to_string()));
        assert_eq!(unique_option(&political, ""), None);
    }

    #[test]
    fn big_images_are_shrunk_and_small_ones_kept() {
        let small = RgbImage::new(100, 50);
        assert_eq!(shrink(small.clone()), small);
        let wide = RgbImage::new(MAX_IMAGE_SIDE * 2, MAX_IMAGE_SIDE);
        let shrunk = shrink(wide);
        assert_eq!(
            (shrunk.width(), shrunk.height()),
            (MAX_IMAGE_SIDE, MAX_IMAGE_SIDE / 2)
        );
    }
}
