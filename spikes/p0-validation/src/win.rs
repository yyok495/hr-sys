//! Windows 原生能力封装（仅技术验证用）：取 HWND、PrintWindow 截图、向本窗口投递字符消息。
//!
//! 本文件是整个验证程序里唯一允许 `unsafe` 的地方，只调用只读查询和针对本程序
//! 自己窗口的 Win32 接口。截图与 HWND 部分的写法沿用 `scan-gui-v2/rust/spikes/gpui-kit/src/win.rs`
//! （`windows` crate 0.62：`PrintWindow` 在 `Win32::Storage::Xps`）。

use std::path::Path;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, PW_RENDERFULLCONTENT, PostMessageW, WM_CHAR,
};

/// 从 GPUI 窗口取原生 HWND。
pub fn hwnd_of(window: &gpui_kit::Window) -> Result<isize, String> {
    // Window 有同名固有方法 window_handle() -> AnyWindowHandle，这里必须用完全限定语法调用 trait 方法
    let handle = <gpui_kit::Window as HasWindowHandle>::window_handle(window)
        .map_err(|error| format!("HasWindowHandle 失败: {error}"))?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Ok(win32.hwnd.get()),
        other => Err(format!("非 Win32 句柄: {other:?}")),
    }
}

/// 用 `PrintWindow(PW_RENDERFULLCONTENT)` 把窗口（含 DirectX 渲染内容）保存为 PNG。
pub fn capture_window(hwnd: isize, path: &Path) -> Result<(u32, u32), String> {
    let hwnd = HWND(hwnd as *mut _);
    let mut rect = RECT::default();
    // SAFETY: rect 指向有效的 RECT；句柄无效时 API 返回错误。
    unsafe { GetWindowRect(hwnd, &mut rect) }.map_err(|error| format!("GetWindowRect: {error}"))?;
    let width = (rect.right - rect.left).max(1) as u32;
    let height = (rect.bottom - rect.top).max(1) as u32;

    // SAFETY: 以下调用均使用由本函数创建或校验过的 GDI 与窗口句柄，并在离开前释放。
    unsafe {
        let hdc_window = GetDC(Some(hwnd));
        let hdc_mem = CreateCompatibleDC(Some(hdc_window));
        let bitmap = CreateCompatibleBitmap(hdc_window, width as i32, height as i32);
        let old = SelectObject(hdc_mem, bitmap.into());
        let printed = PrintWindow(hwnd, hdc_mem, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT));

        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // 自顶向下
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
        let lines = GetDIBits(
            hdc_mem,
            bitmap,
            0,
            height,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );

        SelectObject(hdc_mem, old);
        let _unused = DeleteObject(bitmap.into());
        let _unused = DeleteDC(hdc_mem);
        let _unused = ReleaseDC(Some(hwnd), hdc_window);

        if !printed.as_bool() {
            return Err("PrintWindow 返回 FALSE".to_owned());
        }
        if lines != height as i32 {
            return Err(format!("GetDIBits 只读取到 {lines}/{height} 行"));
        }
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2); // BGRA → RGBA
        }
        let image =
            image::RgbaImage::from_raw(width, height, pixels).ok_or("截图缓冲尺寸不合法")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        image
            .save_with_format(path, image::ImageFormat::Png)
            .map_err(|error| format!("保存 PNG 失败: {error}"))?;
        Ok((width, height))
    }
}

/// 向本程序自己的窗口投递一串 `WM_CHAR` 字符消息（按 UTF-16 码元）。
///
/// 这模拟的是"文字已经由输入法组好、以字符消息送达"的那一段链路，用来检查
/// GPUI 在 Windows 上接收中文（含多字节字符的排版）是否正常；它**不能**替代
/// 真实输入法的组合（composition）测试，后者必须人工完成。
pub fn post_chars(hwnd: isize, text: &str) -> usize {
    let hwnd = HWND(hwnd as *mut _);
    let mut count = 0;
    for unit in text.encode_utf16() {
        // SAFETY: 仅向本程序自己的窗口投递字符消息，lParam 填重复次数 1。
        let _unused = unsafe {
            PostMessageW(
                Some(hwnd),
                WM_CHAR,
                WPARAM(unit as usize),
                windows::Win32::Foundation::LPARAM(1),
            )
        };
        count += 1;
    }
    count
}
