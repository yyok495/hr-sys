//! 识别引擎：整页找出文字块，以及把一小块图当一行字来认（可以限定候选字符）。
//!
//! 检测模型（图上哪里有字）用 paddle-ocr-rs 的 `DbNet`；识别模型自己开 `ort` 会话，因为要拿到
//! "每个字符的把握"才能做限定字符的识别：已知这里只可能是数字（身份证的格子）或日期时，候选限定在
//! 这几个字符里，比在一万八千多个汉字里挑要准得多。
//!
//! 不用库里的方向模型：它按旧版模型写死了输入尺寸，和这里的模型对不上。表放倒了的情况在总流程里
//! 靠"转 90° / 180° / 270° 各试一次"处理（见 `super::run`）。

use image::RgbImage;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use paddle_ocr_rs::base_net::BaseNet;
use paddle_ocr_rs::db_net::DbNet;
use paddle_ocr_rs::ocr_error::OcrError;
use paddle_ocr_rs::ocr_utils::OcrUtils;
use paddle_ocr_rs::scale_param::ScaleParam;

use super::image_ops;
use super::layout::{Block, Rect};
use super::runtime;
use crate::error::AppError;

/// 识别模型的输入高度（PP-OCR 的固定要求）。
const REC_HEIGHT: u32 = 48;
/// 整页检测时给图四周留的白边（检测模型对贴边的文字不敏感）。
const DETECT_PADDING: u32 = 50;
/// 日期栏里允许出现的字符：数字和年、月、日，外加几种常见的分隔符。
const DATE_CHARACTERS: &[char] = &[
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '年', '月', '日', '.', '-', '/', ':',
];
/// 一个格子里笔迹少于这个比例，当作没写字（纸上的一个黑点不算）。
const MIN_CELL_INK: f32 = 0.012;

/// 身份证那一行按格读的结果（位置都相对这一行的左边）。
#[derive(Debug, Default, PartialEq)]
pub(super) struct IdRow {
    /// 找到的竖线。
    pub lines: Vec<u32>,
    /// 18 个格子的左右边。竖线找不齐时是空的。
    pub edges: Vec<(u32, u32)>,
    /// 逐格只认数字的结果：每格认出的数字和把握；空格子、认不出是 `None`。
    pub cells: Vec<Option<(char, f32)>>,
}

/// 身份证那一行裁下来的图，逐格认数字时用：彩色图送进模型，灰度图和门槛用来找笔迹。
struct IdBand {
    image: RgbImage,
    gray: image::GrayImage,
    threshold: u8,
}

pub(super) struct Recognizer {
    /// 检测模型：找出图上哪里有字。
    det: DbNet,
    /// 识别模型：一块里写的是什么。
    rec: Session,
    rec_input: String,
    /// 识别模型的字符表：下标和模型输出的编号一致，0 是"空白"位（不写成字）。
    keys: Vec<String>,
    /// 数字 0 到 9 在字符表里的下标。
    digit_classes: Vec<usize>,
    /// [`DATE_CHARACTERS`] 在字符表里的下标。
    date_classes: Vec<usize>,
}

impl Recognizer {
    /// 加载两个模型。要先 [`runtime::load_runtime`]。
    pub(super) fn load() -> Result<Self, AppError> {
        if !runtime::is_loaded() {
            return Err(AppError::message("识别组件还没准备好"));
        }
        let threads = thread_count();
        let mut det = DbNet::new();
        det.init_model_from_memory(runtime::DET_MODEL, threads, None)
            .map_err(ocr_error)?;
        let rec = Session::builder()
            .and_then(|builder| builder.with_optimization_level(GraphOptimizationLevel::Level2))
            .and_then(|builder| builder.with_intra_threads(threads))
            .and_then(|builder| builder.commit_from_memory(runtime::REC_MODEL))
            .map_err(|error| AppError::message(format!("识别模型加载失败：{error}")))?;
        let rec_input = rec.inputs[0].name.clone();
        let keys = character_keys(&rec)?;
        let digit_classes = classes_of(&keys, '0'..='9')?;
        let date_classes = classes_of(&keys, DATE_CHARACTERS.iter().copied())?;
        Ok(Self {
            det,
            rec,
            rec_input,
            keys,
            digit_classes,
            date_classes,
        })
    }

    /// 整页识别：找出文字块并认出每一块里的文字。`max_side` 是检测时最长边缩到的像素数。
    pub(super) fn detect(
        &mut self,
        image: &RgbImage,
        max_side: u32,
    ) -> Result<Vec<Block>, AppError> {
        let longest = image.width().max(image.height());
        let target = if max_side == 0 || max_side > longest {
            longest
        } else {
            max_side
        } + 2 * DETECT_PADDING;
        let padded = OcrUtils::make_padding(image, DETECT_PADDING).map_err(ocr_error)?;
        let scale = ScaleParam::get_scale_param(&padded, target);
        let boxes = self
            .det
            .get_text_boxes(&padded, &scale, 0.5, 0.3, 1.6)
            .map_err(ocr_error)?;
        let crops = OcrUtils::get_part_images(&padded, &boxes);
        let (width, height) = (image.width() as i32, image.height() as i32);
        let mut blocks = Vec::new();
        for (found, crop) in boxes.iter().zip(crops) {
            let Some((rect, angle)) = outline(&found.points, width, height) else {
                continue;
            };
            let (text, score) = self.read(&crop, None)?;
            blocks.push(Block {
                rect,
                text: text.trim().to_string(),
                score,
                angle,
            });
        }
        Ok(blocks)
    }

    /// 把 `crop` 当一行文字来认，但只在 `allowed` 这些字符里选（"空白"位始终可选）。
    /// 返回认出的文字和把握（认出的每个字符的把握的平均值；一个都没认出是 0）。
    pub(super) fn read_restricted(
        &mut self,
        crop: &RgbImage,
        allowed: &[usize],
    ) -> Result<(String, f32), AppError> {
        self.read(crop, Some(allowed))
    }

    /// 日期里允许出现的字符的下标（给 [`Self::read_restricted`] 用）。
    pub(super) fn date_classes(&self) -> &[usize] {
        &self.date_classes
    }

    /// 身份证号那一行：在 `band` 里找格子的竖线，按格切开，逐格只认数字。
    pub(super) fn read_id_cells(
        &mut self,
        image: &RgbImage,
        band: Rect,
        min_line_gap: u32,
    ) -> Result<IdRow, AppError> {
        let band = band.clipped_to(image.width(), image.height());
        if band.width() <= 2 || band.height() <= 2 {
            return Ok(IdRow::default());
        }
        let row = image::imageops::crop_imm(
            image,
            band.left as u32,
            band.top as u32,
            band.width() as u32,
            band.height() as u32,
        )
        .to_image();
        let gray = image_ops::grayscale(&row);
        let Some(threshold) = image_ops::otsu_threshold(&gray) else {
            return Ok(IdRow::default());
        };
        let band = IdBand {
            gray,
            threshold,
            image: row,
        };
        let lines = image_ops::dark_columns(&band.gray, band.threshold, 0.6);
        let Some(edges) = super::layout::id_cell_edges(&lines, min_line_gap) else {
            return Ok(IdRow {
                lines,
                ..IdRow::default()
            });
        };
        let digits = self.digit_classes.clone();
        let cells = edges
            .iter()
            .map(|(left, right)| self.read_cell(&band, *left, *right, &digits))
            .collect::<Result<_, AppError>>()?;
        Ok(IdRow {
            lines,
            edges,
            cells,
        })
    }

    /// 一个格子里写的数字：只裁笔迹那一块（四周留些白边）去认，格子边框不进去。
    fn read_cell(
        &mut self,
        band: &IdBand,
        left: u32,
        right: u32,
        digits: &[usize],
    ) -> Result<Option<(char, f32)>, AppError> {
        let (height, threshold) = (band.image.height(), band.threshold);
        // 格子的里面：去掉边框线
        let inset_x = ((right - left) as f32 * 0.18).max(1.0) as u32;
        let inset_y = (height as f32 * 0.12).max(1.0) as u32;
        let inner_left = left + inset_x;
        let inner_width = right
            .saturating_sub(inset_x)
            .saturating_sub(inner_left)
            .max(1);
        let inner_height = height.saturating_sub(2 * inset_y).max(1);
        let inner =
            image::imageops::crop_imm(&band.gray, inner_left, inset_y, inner_width, inner_height)
                .to_image();
        let Some((ink_left, ink_top, ink_right, ink_bottom)) =
            image_ops::ink_bounds(&inner, threshold)
        else {
            return Ok(None);
        };
        if image_ops::ink_ratio(&inner, threshold) < MIN_CELL_INK {
            return Ok(None);
        }
        // 以笔迹为准，四周留笔迹四成那么宽的白边；不出格子的里面
        let padding = ((ink_bottom - ink_top).max(ink_right - ink_left) as f32 * 0.4).ceil() as u32;
        let crop_left = inner_left + ink_left.saturating_sub(padding);
        let crop_top = inset_y + ink_top.saturating_sub(padding);
        let crop_right = (inner_left + ink_right + padding).min(inner_left + inner_width);
        let crop_bottom = (inset_y + ink_bottom + padding).min(inset_y + inner_height);
        let crop = image::imageops::crop_imm(
            &band.image,
            crop_left,
            crop_top,
            crop_right.saturating_sub(crop_left).max(1),
            crop_bottom.saturating_sub(crop_top).max(1),
        )
        .to_image();
        let (text, score) = self.read_restricted(&crop, digits)?;
        // 一格里只写了一个数字：认出来的全是同一个数字才算数（模型有时把一个数字断成两截、各认一次）；
        // 认出不止一种数字就当没认出，交给整页识别的结果去印证
        let mut distinct: Vec<char> = text.chars().filter(char::is_ascii_digit).collect();
        distinct.sort_unstable();
        distinct.dedup();
        Ok(match distinct.as_slice() {
            [digit] => Some((*digit, score)),
            _ => None,
        })
    }

    /// 把一小块图送进识别模型并读出来。`allowed` 是 `None` 时不限定字符。
    fn read(
        &mut self,
        crop: &RgbImage,
        allowed: Option<&[usize]>,
    ) -> Result<(String, f32), AppError> {
        if crop.width() == 0 || crop.height() == 0 {
            return Ok((String::new(), 0.0));
        }
        let (steps, data) = self.rec_run(crop)?;
        let classes = self.keys.len();
        let mut text = String::new();
        let mut probabilities = Vec::new();
        let mut previous = 0;
        for step in data.chunks_exact(classes).take(steps) {
            let (index, probability) = match allowed {
                // 限定时只在候选里挑把握最大的那个，再和"空白"比
                Some(allowed) => allowed.iter().fold((0, 0f32), |best, &index| {
                    if step[index] > best.1 {
                        (index, step[index])
                    } else {
                        best
                    }
                }),
                None => step
                    .iter()
                    .enumerate()
                    .fold((0, 0f32), |best, (index, &value)| {
                        if value > best.1 { (index, value) } else { best }
                    }),
            };
            let (index, probability) = if step[0] >= probability {
                (0, 0.0)
            } else {
                (index, probability)
            };
            // 连续几步认出同一个字算一个（识别模型输出的规矩）
            if index != 0 && index != previous {
                text.push_str(&self.keys[index]);
                probabilities.push(probability);
            }
            previous = index;
        }
        let score = probabilities.iter().sum::<f32>() / probabilities.len().max(1) as f32;
        Ok((text, score))
    }

    /// 把一小块图送进识别模型，输出是"每一步、每个字符的把握"，摊平成一维。
    fn rec_run(&mut self, crop: &RgbImage) -> Result<(usize, Vec<f32>), AppError> {
        let scale = REC_HEIGHT as f32 / crop.height() as f32;
        let width = ((crop.width() as f32 * scale) as u32).max(1);
        let resized = image::imageops::resize(
            crop,
            width,
            REC_HEIGHT,
            image::imageops::FilterType::Triangle,
        );
        // 取值归一到 -1 到 1，按 [批, 通道, 行, 列] 排（和 paddle-ocr-rs 的做法一致）
        let mut input = Vec::with_capacity((resized.width() * resized.height() * 3) as usize);
        for channel in 0..3 {
            for pixel in resized.pixels() {
                input.push((f32::from(pixel[channel]) - 127.5) / 127.5);
            }
        }
        let tensor = Tensor::from_array(([1usize, 3, REC_HEIGHT as usize, width as usize], input))
            .map_err(|error| AppError::message(format!("识别失败：{error}")))?;
        let outputs = self
            .rec
            .run(ort::inputs![self.rec_input.clone() => tensor])
            .map_err(|error| AppError::message(format!("识别失败：{error}")))?;
        let (_, value) = outputs
            .iter()
            .next()
            .ok_or_else(|| AppError::message("识别模型没有输出"))?;
        let (shape, data) = value
            .try_extract_tensor::<f32>()
            .map_err(|error| AppError::message(format!("识别失败：{error}")))?;
        Ok((shape[1] as usize, data.to_vec()))
    }
}

/// 识别用的线程数：多了没有好处，还占着界面要用的那几个核。
fn thread_count() -> usize {
    std::thread::available_parallelism().map_or(2, |count| count.get().clamp(2, 4))
}

fn ocr_error(error: OcrError) -> AppError {
    AppError::message(format!("识别失败：{error}"))
}

/// 模型文件里自带的字符表：和 paddle-ocr-rs 的取法一致，最前面补一个"空白"位，最后补一个空格。
fn character_keys(session: &Session) -> Result<Vec<String>, AppError> {
    let characters = session
        .metadata()
        .and_then(|metadata| metadata.custom("character"))
        .map_err(|error| AppError::message(format!("识别模型加载失败：{error}")))?
        .ok_or_else(|| AppError::message("识别模型里没有字符表"))?;
    let mut keys = vec!["#".to_string()];
    keys.extend(characters.split('\n').map(|line| line.trim().to_string()));
    keys.push(" ".to_string());
    Ok(keys)
}

/// 这些字符在字符表里的下标；少了哪一个都说明模型和预期的不一样。
fn classes_of(
    keys: &[String],
    characters: impl IntoIterator<Item = char>,
) -> Result<Vec<usize>, AppError> {
    characters
        .into_iter()
        .map(|character| {
            keys.iter()
                .position(|key| *key == character.to_string())
                .ok_or_else(|| AppError::message(format!("识别模型的字符表里没有“{character}”")))
        })
        .collect()
}

/// 检测给的四个角（加了白边之后的坐标）换算成图上的外接框和顶边的倾角。
/// 四个角不全、压成一条线的丢掉。
fn outline(
    points: &[paddle_ocr_rs::ocr_result::Point],
    width: i32,
    height: i32,
) -> Option<(Rect, f32)> {
    if points.len() != 4 {
        return None;
    }
    // 四个角依次是左上、右上、右下、左下
    let inside = |value: u32, limit: i32| {
        (value.min(i32::MAX as u32) as i32 - DETECT_PADDING as i32).clamp(0, limit.max(0))
    };
    let left = points.iter().map(|point| inside(point.x, width)).min()?;
    let right = points.iter().map(|point| inside(point.x, width)).max()?;
    let top = points.iter().map(|point| inside(point.y, height)).min()?;
    let bottom = points.iter().map(|point| inside(point.y, height)).max()?;
    if right <= left || bottom <= top {
        return None;
    }
    let mut angle = f32::atan2(
        (points[1].y.min(i32::MAX as u32) as i32 - points[0].y.min(i32::MAX as u32) as i32) as f32,
        (points[1].x.min(i32::MAX as u32) as i32 - points[0].x.min(i32::MAX as u32) as i32) as f32,
    )
    .to_degrees();
    // 边的方向可能是从右往左的，换算成 -90 到 90 度之间
    if angle > 90.0 {
        angle -= 180.0;
    } else if angle < -90.0 {
        angle += 180.0;
    }
    Some((
        Rect {
            left,
            top,
            right,
            bottom,
        },
        angle,
    ))
}
