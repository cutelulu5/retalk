use super::{frame_bounds, window_bounds};
use crate::{PlatformResult, RgbaImage};
use ::windows::{
    core::Error,
    Win32::{
        Foundation::HWND,
        Graphics::Gdi::{
            BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits,
            GetWindowDC, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
            DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, SRCCOPY,
        },
        Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS},
        UI::WindowsAndMessaging::{GetForegroundWindow, IsHungAppWindow, PW_RENDERFULLCONTENT},
    },
};
use std::mem::size_of;

struct WindowDc(HWND, HDC);
struct MemoryDc(HDC);
struct Bitmap(HBITMAP);

impl Drop for WindowDc {
    fn drop(&mut self) {
        // SAFETY: This is the same HWND/DC pair returned by GetWindowDC on this thread.
        unsafe { ReleaseDC(Some(self.0), self.1) };
    }
}

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: This guard owns the DC from CreateCompatibleDC.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: The original bitmap has been selected back before this guard drops.
        let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
    }
}

pub(super) fn capture(hwnd: HWND) -> PlatformResult<RgbaImage> {
    let bounds = window_bounds(hwnd)?;
    let frame = frame_bounds(hwnd)?;
    let width = bounds.right.checked_sub(bounds.left).ok_or("invalid capture width")?;
    let height = bounds.bottom.checked_sub(bounds.top).ok_or("invalid capture height")?;
    if width <= 0 || height <= 0 {
        return Err("empty Win32 window".into());
    }
    let len = (width as usize).checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4)).ok_or("capture too large")?;
    if len > 512 * 1024 * 1024 {
        return Err("活动窗口过大，请缩小后重试".into());
    }
    // SAFETY: Query only the window supplied by the caller. PrintWindow is
    // synchronous, so do not start it on an already unresponsive process.
    if unsafe { IsHungAppWindow(hwnd) }.as_bool() {
        return Err("当前窗口未响应，请稍后重试".into());
    }
    let mut bytes = Vec::<u8>::new();
    bytes.try_reserve_exact(len)?;
    bytes.resize(len, 0);

    // SAFETY: hwnd was revalidated by the caller. Each returned handle is
    // checked before being moved into its corresponding cleanup guard.
    let dc = unsafe { GetWindowDC(Some(hwnd)) };
    if dc.0.is_null() {
        return Err(Error::from_thread().into());
    }
    let source = WindowDc(hwnd, dc);
    // SAFETY: The source DC remains alive for the entire capture.
    let dc = unsafe { CreateCompatibleDC(Some(source.1)) };
    if dc.0.is_null() {
        return Err(Error::from_thread().into());
    }
    let memory = MemoryDc(dc);
    // SAFETY: Dimensions are positive and the source DC is valid.
    let handle = unsafe { CreateCompatibleBitmap(source.1, width, height) };
    if handle.0.is_null() {
        return Err(Error::from_thread().into());
    }
    let bitmap = Bitmap(handle);
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // Top-down rows, no vertical flip.
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // Some composited windows report success yet paint an all-black or
    // all-white bitmap. In that case retry using this same window's DC.
    // Never capture the desktop or a new foreground window.
    for print in [true, false] {
        // SAFETY: The selected bitmap and both DCs remain live. Deselect it
        // even on failure before reading pixels with GetDIBits.
        unsafe {
            if GetForegroundWindow() != hwnd {
                return Err("当前窗口已切换，请重新触发".into());
            }
            let previous = SelectObject(memory.0, HGDIOBJ(bitmap.0.0));
            if previous.0.is_null() || previous.0 as isize == -1 {
                return Err(Error::from_thread().into());
            }
            let painted = if print {
                PrintWindow(hwnd, memory.0, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool()
            } else {
                BitBlt(memory.0, 0, 0, width, height, Some(source.1), 0, 0, SRCCOPY).is_ok()
            };
            SelectObject(memory.0, previous);
            if !painted {
                if print { continue; }
                return Err("无法读取当前窗口画面".into());
            }
            // A 32-bpp row has no extra padding. bytes owns height * width * 4 bytes.
            let rows = GetDIBits(
                memory.0, bitmap.0, 0, height as u32, Some(bytes.as_mut_ptr().cast()),
                &mut info, DIB_RGB_COLORS,
            );
            if rows != height {
                return Err("无法获取完整窗口画面".into());
            }
        }
        if bytes.as_chunks::<4>().0.iter().any(|p| p[..3] != bytes[..3]) {
            break;
        }
        if !print {
            return Err("未获取到可识别的窗口画面，请检查应用是否允许截图".into());
        }
    }

    // PrintWindow includes invisible resize borders. Crop in place to match
    // the DWM origin used by ActiveWindowInfo::to_screen.
    let left = frame.left.saturating_sub(bounds.left).clamp(0, width) as usize;
    let right = frame.right.saturating_sub(bounds.left).clamp(0, width) as usize;
    let top = frame.top.saturating_sub(bounds.top).clamp(0, height) as usize;
    let bottom = frame.bottom.saturating_sub(bounds.top).clamp(0, height) as usize;
    if right <= left || bottom <= top {
        return Err("window moved during capture".into());
    }
    let row_bytes = (right - left) * 4;
    for y in top..bottom {
        let start = (y * width as usize + left) * 4;
        bytes.copy_within(start..start + row_bytes, (y - top) * row_bytes);
    }
    bytes.truncate((bottom - top) * row_bytes);
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    RgbaImage::from_raw((right - left) as u32, (bottom - top) as u32, bytes)
        .ok_or_else(|| "invalid Win32 image size".into())
}
