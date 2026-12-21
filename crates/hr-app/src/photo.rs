//! 员工照片：选图、压缩、存取。
//!
//! 照片是附件不是业务记录（使用者 2026-12-20 决定）：换新直接覆盖旧的，清掉就删掉附件本身，
//! 都记进操作日志；员工档案的作废不受照片影响。图片字节存在数据库里，随备份、恢复一起走。
//!
//! 使用者给到的图可能是手机拍的几 MB 大图，也可能是剪贴板里的截图：入库前统一压成
//! JPEG（原图最长边 [`PHOTO_MAX_EDGE`]、缩略图 [`THUMB_MAX_EDGE`]），列表和详情只显示
//! 库里这份压缩版，原始文件不留。

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageDecoder, ImageFormat};

use hr_domain::model::{Employee, EmployeeId, codes};
use hr_storage::repo;
use hr_storage::repo::employee::EmployeePhoto;

use crate::error::AppError;
use crate::service::HrService;

/// 操作日志里的对象种类：和员工档案是同一种。
const ENTITY_EMPLOYEE: &str = "employee";

/// 展示用的原图最长边（像素）。手机拍的人像照压到这个大小足够详情页显示。
pub const PHOTO_MAX_EDGE: u32 = 800;
/// 列表小图最长边（像素）。列表里画 32px 的圆标，两倍屏留余量。
pub const THUMB_MAX_EDGE: u32 = 160;
/// JPEG 压缩质量（0–100）。85 在人像照片上体积和质量比较均衡。
const JPEG_QUALITY: u8 = 85;
/// 入库前的大小上限（压缩后）。压不到说明图异常，拒绝它。
pub const PHOTO_MAX_BYTES: usize = 512 * 1024;

/// 压缩给库用的两张图：`(原图字节, 缩略图字节)`，都是 JPEG。
///
/// PNG 带透明通道时垫白底——人像照片不该有透明区域，JPEG 也没有透明。
pub fn compress(raw: &DynamicImage) -> Result<(Vec<u8>, Vec<u8>), AppError> {
    let base = if raw.color().has_alpha() {
        // 垫白底：先铺一张白图，再把原图盖上去
        let mut flattened = DynamicImage::new_rgb8(raw.width(), raw.height());
        image::imageops::overlay(&mut flattened, raw, 0, 0);
        flattened
    } else {
        raw.clone()
    };
    let photo = shrink_to_jpeg(&base, PHOTO_MAX_EDGE)?;
    let thumb = shrink_to_jpeg(&base, THUMB_MAX_EDGE)?;
    if photo.len() > PHOTO_MAX_BYTES {
        return Err(AppError::message(
            "这张照片压完还是太大，请换一张小一些的照片",
        ));
    }
    Ok((photo, thumb))
}

/// 最长边缩到 `edge`（只缩小不放大），再编码成 JPEG 字节。
fn shrink_to_jpeg(image: &DynamicImage, edge: u32) -> Result<Vec<u8>, AppError> {
    let shrunk = if image.width().max(image.height()) > edge {
        image.resize(edge, edge, image::imageops::FilterType::Lanczos3)
    } else {
        image.clone()
    };
    let mut bytes = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
    shrunk
        .to_rgb8()
        .write_with_encoder(encoder)
        .map_err(|_| AppError::message("这张照片处理不了，请换一张"))?;
    Ok(bytes)
}

/// 从图片文件字节认格式并解码；认不出时给出使用者看得懂的提示。
///
/// 手机照片常靠 EXIF 里的方向标记表示"竖着拍"——像素本身是横的。这里按标记把像素转正：
/// 之后压成 JPEG 入库、在表单里预览都不再依赖方向信息（JPEG 编码器不会把它带上）。
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, AppError> {
    // Windows 手机照片常见 HEIC：image 库不支持，单独点名，让人知道要先转成 JPG
    if bytes.starts_with(b"\0\0\0 ftypheic") || bytes.starts_with(b"\0\0\0 ftypheix") {
        return Err(AppError::message(
            "这是 iPhone 的 HEIC 照片，系统读不了：请在手机上转成 JPG 再发过来",
        ));
    }
    turn_upright(bytes).map_err(|_| unreadable(bytes))
}

/// 解不开一张图时说的话：认得出格式就点名格式，让人知道该怎么转。
///
/// 以前一律说"这不是能认的图片文件"，选了 WebP、HEIC 之类的人不知道是格式的问题。
fn unreadable(bytes: &[u8]) -> AppError {
    match image::guess_format(bytes) {
        Ok(format) if READABLE.contains(&format) => AppError::message(
            "这张图片文件坏了，或者用了少见的编码，系统解不开：请重新导出成 JPG 再选",
        ),
        // `ImageFormat` 没有 Display，Debug 打出来就是格式的名字（WebP、Avif、Qoi …）
        Ok(format) => AppError::message(format!(
            "这是 {format:?} 格式的图片，系统读不了：请先转成 JPG 或 PNG 再选"
        )),
        Err(_) => {
            AppError::message("这不是能认的图片文件（支持 JPG、PNG、BMP、TIF），请重新选一张")
        }
    }
}

/// 系统能读的图片格式。
const READABLE: [ImageFormat; 4] = [
    ImageFormat::Jpeg,
    ImageFormat::Png,
    ImageFormat::Bmp,
    ImageFormat::Tiff,
];

/// 认格式、解码，再按 EXIF 的方向标记把像素转正。
fn turn_upright(bytes: &[u8]) -> Result<DynamicImage, image::ImageError> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// 给界面预览用：解码后按入库规则压成 JPEG，和保存后库里那份一样——选好还没保存时就看得到效果，
/// PNG、剪贴板截图这些也有一份能直接画的 JPEG（界面画图只按 JPEG 解码）。
pub fn preview(raw: &[u8]) -> Result<Vec<u8>, AppError> {
    let image = decode(raw)?;
    Ok(compress(&image)?.0)
}

impl HrService {
    /// 一名员工的现行照片；还没设过时是 `None`。
    pub fn employee_photo(&self, id: EmployeeId) -> Result<Option<EmployeePhoto>, AppError> {
        self.read(|storage| Ok(repo::employee::employee_photo(storage, id)?))
    }

    /// 一批员工的列表小图：`(员工编号, JPEG 字节)`。
    pub fn employee_thumbs(
        &self,
        ids: &[EmployeeId],
    ) -> Result<Vec<(EmployeeId, Vec<u8>)>, AppError> {
        self.read(|storage| Ok(repo::employee::employee_thumbs(storage, ids)?))
    }

    /// 设置一名员工的现行照片（覆盖旧的）。`raw` 是使用者给的原始图片文件字节。
    pub fn set_employee_photo(&self, id: EmployeeId, raw: &[u8]) -> Result<(), AppError> {
        let image = decode(raw)?;
        let (photo, thumb) = compress(&image)?;
        let name = self.live_employee_name(id)?;
        self.transaction(|tx| {
            let entry = EmployeePhoto {
                employee_id: id,
                photo,
                thumb,
                updated_at: hr_domain::clock::now_text(),
                updated_by: self.operator.clone(),
            };
            hr_storage::repo::employee::set_employee_photo(
                tx,
                &entry,
                &entry.updated_at,
                &entry.updated_by,
            )?;
            self.audit(
                tx,
                codes::audit::MODIFY,
                ENTITY_EMPLOYEE,
                &id.0.to_string(),
                format!(
                    "设置员工 {}（{}）的照片",
                    name.input.name, name.input.employee_no
                ),
                "照片",
            )
        })
    }

    /// 清掉一名员工的现行照片。
    pub fn clear_employee_photo(&self, id: EmployeeId) -> Result<(), AppError> {
        let name = self.live_employee_name(id)?;
        self.transaction(|tx| {
            hr_storage::repo::employee::clear_employee_photo(tx, id)?;
            self.audit(
                tx,
                codes::audit::MODIFY,
                ENTITY_EMPLOYEE,
                &id.0.to_string(),
                format!(
                    "清除员工 {}（{}）的照片",
                    name.input.name, name.input.employee_no
                ),
                "照片",
            )
        })
    }

    /// 取一名没作废的员工（照片操作前核对用）。
    fn live_employee_name(&self, id: EmployeeId) -> Result<Employee, AppError> {
        self.read(|storage| {
            hr_storage::repo::employee::employee(storage, id)?
                .filter(|employee| !employee.voided)
                .ok_or_else(|| AppError::message("这名员工不存在或已作废"))
        })
    }
}

/// 图片格式是不是界面能直接选的那几种（选择文件的过滤器说明用）。
pub fn is_supported_format(bytes: &[u8]) -> bool {
    matches!(
        image::guess_format(bytes),
        Ok(ImageFormat::Jpeg) | Ok(ImageFormat::Png) | Ok(ImageFormat::Ico) | Ok(ImageFormat::Bmp)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一张横着的纯色 JPEG（40 × 20，编造内容）；`with_orientation` 为真时在文件头里写上
    /// EXIF 方向标记 6（"顺时针转 90 度才是正的"，手机竖着拍的照片就是这样存的）。
    fn sideways_jpeg(with_orientation: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        DynamicImage::new_rgb8(40, 20)
            .write_to(&mut std::io::Cursor::new(&mut bytes), ImageFormat::Jpeg)
            .expect("编码 JPEG");
        if !with_orientation {
            return bytes;
        }
        // APP1 段：长度 34；"Exif\0\0" 之后是小端的 TIFF 头和一条 IFD（方向 = 6）
        let exif = [
            0xFF, 0xE1, 0x00, 0x22, b'E', b'x', b'i', b'f', 0, 0, // 段头和 "Exif"
            0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00,
            0x00, // TIFF 头，第一张 IFD 在第 8 字节
            0x01, 0x00, // 这张 IFD 有一条
            0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00,
            0x00, // 方向 = 6
            0x00, 0x00, 0x00, 0x00, // 没有下一张 IFD
        ];
        let mut with_exif = Vec::new();
        with_exif.extend_from_slice(&bytes[..2]);
        with_exif.extend_from_slice(&exif);
        with_exif.extend_from_slice(&bytes[2..]);
        with_exif
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        DynamicImage::new_rgb8(width, height)
            .write_to(&mut std::io::Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("编码 PNG");
        bytes
    }

    #[test]
    fn a_phone_photo_taken_sideways_is_turned_upright() {
        let plain = decode(&sideways_jpeg(false)).expect("解码");
        assert_eq!((plain.width(), plain.height()), (40, 20));
        // 带 EXIF 方向标记 6 的：像素转正，变成竖图
        let upright = decode(&sideways_jpeg(true)).expect("解码");
        assert_eq!((upright.width(), upright.height()), (20, 40));
        // 转正之后再入库：库里那份不靠方向信息也是竖的
        let (stored, _thumb) = compress(&upright).expect("压缩");
        let reloaded = image::load_from_memory(&stored).expect("读回 JPEG");
        assert_eq!((reloaded.width(), reloaded.height()), (20, 40));
    }

    #[test]
    fn the_preview_is_the_jpeg_that_will_be_stored_whatever_the_input() {
        // PNG、带方向标记的 JPEG 进去，出来的都是最长边不超过入库尺寸的 JPEG
        for raw in [png(1600, 400), sideways_jpeg(true)] {
            let preview = preview(&raw).expect("预览");
            assert!(matches!(
                image::guess_format(&preview),
                Ok(ImageFormat::Jpeg)
            ));
            let image = image::load_from_memory(&preview).expect("读回预览");
            assert!(image.width().max(image.height()) <= PHOTO_MAX_EDGE);
            // 和入库那份逐字节一样：预览看到的就是保存后的样子
            let stored = compress(&decode(&raw).expect("解码")).expect("压缩").0;
            assert_eq!(preview, stored);
        }
    }

    #[test]
    fn text_is_not_a_photo() {
        let error = preview(b"not an image at all").expect_err("不是图片");
        assert!(error.to_string().contains("不是能认的图片"));
    }

    #[test]
    fn an_unreadable_format_is_named() {
        // 认得出是 GIF、但读不了：点名格式，告诉人怎么转
        let error = preview(b"GIF89a not really a gif").expect_err("读不了");
        assert!(error.to_string().contains("这是 Gif 格式的图片"), "{error}");
        assert!(error.to_string().contains("请先转成 JPG 或 PNG"));
    }
}
