//! 识别要用的几个图像小工具：任意角度的旋转、二值化、找竖线、笔迹的范围。只给识别模块用。
//!
//! "暗"和"亮"的分界一律用大津法（Otsu）从图本身算，不写死灰度：手机照片里纸有明有暗，
//! 固定的阈值在暗处会把整张纸当成笔迹。

use image::{GrayImage, Rgb, RgbImage};

const WHITE: Rgb<u8> = Rgb([255, 255, 255]);

/// 灰度图（亮度按 BT.601 的权重算）。
pub(super) fn grayscale(img: &RgbImage) -> GrayImage {
    image::imageops::grayscale(img)
}

/// 顺时针旋转 `degrees` 度（画面坐标，y 向下）。画布放大到装得下整张图，空出来的地方是白色。
///
/// 拍歪了的表整页转正以后，各行各列才是横平竖直的，后面按行、按格取值才站得住。
pub(super) fn rotate_clockwise(img: &RgbImage, degrees: f32) -> RgbImage {
    if degrees.abs() < 0.05 {
        return img.clone();
    }
    let (width, height) = (img.width() as f32, img.height() as f32);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let out_width = (width * cos.abs() + height * sin.abs()).ceil() as u32;
    let out_height = (width * sin.abs() + height * cos.abs()).ceil() as u32;
    let mut out = RgbImage::from_pixel(out_width, out_height, WHITE);
    // 源图中心和目标图中心（像素中心在半像素处）
    let (source_center_x, source_center_y) = (width / 2., height / 2.);
    let (out_center_x, out_center_y) = (out_width as f32 / 2., out_height as f32 / 2.);
    for y in 0..out_height {
        for x in 0..out_width {
            let offset_x = x as f32 + 0.5 - out_center_x;
            let offset_y = y as f32 + 0.5 - out_center_y;
            // 从目标像素逆旋转回源图（顺时针转 degrees 的逆变换）
            let source_x = source_center_x + offset_x * cos + offset_y * sin;
            let source_y = source_center_y - offset_x * sin + offset_y * cos;
            out.put_pixel(x, y, sample(img, source_x - 0.5, source_y - 0.5));
        }
    }
    out
}

/// 双线性采样：`x`、`y` 是以像素中心为整数点的坐标；落在图外是白色。
fn sample(img: &RgbImage, x: f32, y: f32) -> Rgb<u8> {
    let (left, top) = (x.floor(), y.floor());
    if left < 0.0 || top < 0.0 || left + 2.0 > img.width() as f32 || top + 2.0 > img.height() as f32
    {
        return WHITE;
    }
    let (left, top) = (left as u32, top as u32);
    let (fx, fy) = (x - left as f32, y - top as f32);
    let corners = [
        img.get_pixel(left, top),
        img.get_pixel(left + 1, top),
        img.get_pixel(left, top + 1),
        img.get_pixel(left + 1, top + 1),
    ];
    let weights = [
        (1.0 - fx) * (1.0 - fy),
        fx * (1.0 - fy),
        (1.0 - fx) * fy,
        fx * fy,
    ];
    let mut blended = [0f32; 3];
    for (corner, weight) in corners.iter().zip(weights) {
        for channel in 0..3 {
            blended[channel] += f32::from(corner[channel]) * weight;
        }
    }
    Rgb(blended.map(|value| value.round().clamp(0.0, 255.0) as u8))
}

/// 大津法阈值：把图分成"亮"和"暗"两类的那个灰度，不比它亮的像素算暗。
///
/// 图里本来就没有明显的明暗两类（一片空白，或整块都是阴影）时返回 `None`，调用方按"没有笔迹"处理。
pub(super) fn otsu_threshold(gray: &GrayImage) -> Option<u8> {
    let mut histogram = [0u64; 256];
    for pixel in gray.pixels() {
        histogram[pixel[0] as usize] += 1;
    }
    let total = u64::from(gray.width()) * u64::from(gray.height());
    let sum_total: f64 = histogram
        .iter()
        .enumerate()
        .map(|(level, &count)| level as f64 * count as f64)
        .sum();
    let (mut dark_count, mut dark_sum) = (0f64, 0f64);
    let mut best: Option<(f64, u8, f64, f64)> = None;
    for (level, &count) in histogram.iter().enumerate() {
        dark_count += count as f64;
        if dark_count == 0.0 {
            continue;
        }
        let bright_count = total as f64 - dark_count;
        if bright_count == 0.0 {
            break;
        }
        dark_sum += level as f64 * count as f64;
        let dark_mean = dark_sum / dark_count;
        let bright_mean = (sum_total - dark_sum) / bright_count;
        let separation = dark_count * bright_count * (dark_mean - bright_mean).powi(2);
        if best.is_none_or(|(previous, ..)| separation > previous) {
            best = Some((separation, level as u8, dark_mean, bright_mean));
        }
    }
    let (_, threshold, dark_mean, bright_mean) = best?;
    // 两类差不多亮：分不出纸和笔迹
    (bright_mean - dark_mean >= 40.0).then_some(threshold)
}

/// 图里每一列暗像素占的高度；占比不低于 `min_fraction` 的连续几列算一条竖线，返回每条竖线中点所在的列。
pub(super) fn dark_columns(gray: &GrayImage, threshold: u8, min_fraction: f32) -> Vec<u32> {
    let (width, height) = (gray.width(), gray.height());
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let minimum = (min_fraction * height as f32).ceil().max(1.0) as u32;
    let raw = gray.as_raw();
    let mut lines = Vec::new();
    // 正在经过的一条竖线：起止列
    let mut run: Option<(u32, u32)> = None;
    for x in 0..width {
        let dark = (0..height)
            .filter(|&y| raw[(y * width + x) as usize] <= threshold)
            .count() as u32;
        if dark >= minimum {
            run = Some(match run {
                Some((start, _)) => (start, x),
                None => (x, x),
            });
        } else if let Some((start, end)) = run.take() {
            lines.push(start + (end - start) / 2);
        }
    }
    if let Some((start, end)) = run {
        lines.push(start + (end - start) / 2);
    }
    lines
}

/// 暗像素（笔迹）的外接矩形：左、上、右、下，右和下不含在内。没有暗像素时是 `None`。
pub(super) fn ink_bounds(gray: &GrayImage, threshold: u8) -> Option<(u32, u32, u32, u32)> {
    let width = gray.width();
    let mut bounds: Option<(u32, u32, u32, u32)> = None;
    for (index, value) in gray.as_raw().iter().enumerate() {
        if *value > threshold {
            continue;
        }
        let (x, y) = (index as u32 % width, index as u32 / width);
        bounds = Some(match bounds {
            None => (x, y, x + 1, y + 1),
            Some((left, top, right, bottom)) => {
                (left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1))
            }
        });
    }
    bounds
}

/// 暗像素占整块的比例。
pub(super) fn ink_ratio(gray: &GrayImage, threshold: u8) -> f32 {
    let total = u64::from(gray.width()) * u64::from(gray.height());
    if total == 0 {
        return 0.0;
    }
    let dark = gray
        .as_raw()
        .iter()
        .filter(|&&value| value <= threshold)
        .count();
    dark as f32 / total as f32
}

#[cfg(test)]
mod tests {
    use image::Luma;

    use super::*;

    fn gray_image(width: u32, height: u32, shade: impl Fn(u32, u32) -> u8) -> GrayImage {
        GrayImage::from_fn(width, height, |x, y| Luma([shade(x, y)]))
    }

    /// 图里最暗的那个像素在哪。
    fn darkest_pixel(img: &RgbImage) -> (u32, u32) {
        let mut darkest = (0, 0);
        let mut level = u32::MAX;
        for (x, y, pixel) in img.enumerate_pixels() {
            let luma = u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2]);
            if luma < level {
                level = luma;
                darkest = (x, y);
            }
        }
        darkest
    }

    #[test]
    fn a_tiny_rotation_is_a_copy_and_a_quarter_turn_moves_the_right_side_down() {
        let blank = RgbImage::from_pixel(40, 40, WHITE);
        assert_eq!(rotate_clockwise(&blank, 0.02), blank);
        let mut image = RgbImage::from_pixel(41, 41, WHITE);
        // 中心右边的一个点
        image.put_pixel(35, 20, Rgb([0, 0, 0]));
        let turned = rotate_clockwise(&image, 90.0);
        assert_eq!(turned.width(), 41);
        let (x, y) = darkest_pixel(&turned);
        assert!(
            x == 20 && y.abs_diff(35) <= 1,
            "中心右侧的点顺时针转 90° 应落在中心正下方，实际在 ({x}, {y})"
        );
    }

    #[test]
    fn otsu_separates_paper_from_ink_and_refuses_flat_images() {
        let paper = gray_image(20, 20, |_, _| 240);
        assert_eq!(otsu_threshold(&paper), None);
        let mut inked = paper.clone();
        for y in 5..15 {
            inked.put_pixel(7, y, Luma([30]));
        }
        let threshold = otsu_threshold(&inked).expect("有明暗两类就该有阈值");
        assert!((30..240).contains(&threshold));
        assert_eq!(dark_columns(&inked, threshold, 0.5), vec![7]);
        assert_eq!(ink_bounds(&inked, threshold), Some((7, 5, 8, 15)));
        assert!((ink_ratio(&inked, threshold) - 0.025).abs() < 1e-6);
    }
}
