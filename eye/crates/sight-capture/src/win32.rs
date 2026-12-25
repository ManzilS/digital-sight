#![cfg(windows)]

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{addr_of_mut, null, null_mut};
use std::sync::{Mutex, Once};

use sight_core::RawFrame;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};

use crate::dxgi::DxgiDuplicator;
use crate::wgc::WgcMonitorCapture;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, HMONITOR,
    MONITORINFO, MONITORINFOEXW, SRCCOPY,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    IsIconic, IsWindow, IsWindowVisible, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, WS_EX_TRANSPARENT,
    WS_POPUP,
};

use crate::{now_timestamp_ms, CaptureError, FrameSource, SourceDescriptor, SourceKind};

const MONITORINFOF_PRIMARY: u32 = 0x0000_0001;
const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;
const MAX_CAPTURE_PIXELS: u64 = 33_554_432;

static DPI_INIT: Once = Once::new();

fn ensure_dpi_awareness() {
    DPI_INIT.call_once(|| unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

#[derive(Clone)]
struct MonitorInfo {
    id: String,
    device_name: String,
    is_primary: bool,
    rect: RECT,
    hmonitor: isize,
}

impl MonitorInfo {
    fn width(&self) -> u32 {
        (self.rect.right - self.rect.left).max(0) as u32
    }

    fn height(&self) -> u32 {
        (self.rect.bottom - self.rect.top).max(0) as u32
    }

    fn to_descriptor(&self) -> SourceDescriptor {
        let suffix = if self.is_primary { " (Primary)" } else { "" };
        SourceDescriptor {
            id: self.id.clone(),
            kind: SourceKind::Screen,
            name: format!("{}{}", self.device_name, suffix),
            width: Some(self.width()),
            height: Some(self.height()),
        }
    }
}

#[derive(Debug, Clone)]
struct WindowInfo {
    hwnd_value: usize,
    id: String,
    title: String,
    width: u32,
    height: u32,
}

impl WindowInfo {
    fn to_descriptor(&self) -> SourceDescriptor {
        SourceDescriptor {
            id: self.id.clone(),
            kind: SourceKind::Window,
            name: self.title.clone(),
            width: Some(self.width),
            height: Some(self.height),
        }
    }
}

pub fn list_monitors() -> Vec<SourceDescriptor> {
    enumerate_monitors()
        .into_iter()
        .map(|m| m.to_descriptor())
        .collect()
}

pub fn list_windows() -> Vec<SourceDescriptor> {
    enumerate_windows()
        .into_iter()
        .map(|w| w.to_descriptor())
        .collect()
}

pub fn open_screen(monitor_id: Option<String>) -> Result<Box<dyn FrameSource>, CaptureError> {
    let monitors = enumerate_monitors();
    if monitors.is_empty() {
        return Err(CaptureError::NotFound(
            "no active display monitors were detected".to_string(),
        ));
    }

    let chosen = match monitor_id {
        None => monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| monitors.first())
            .cloned(),
        Some(ref requested) if requested.trim().is_empty() => monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| monitors.first())
            .cloned(),
        Some(ref requested) => {
            let needle = requested.trim();
            monitors
                .iter()
                .find(|m| {
                    m.id.eq_ignore_ascii_case(needle) || m.device_name.eq_ignore_ascii_case(needle)
                })
                .cloned()
        }
    };

    let monitor = chosen.ok_or_else(|| {
        CaptureError::NotFound(format!(
            "monitor '{}' not found",
            monitor_id.unwrap_or_default()
        ))
    })?;

    Ok(Box::new(Win32ScreenSource {
        monitor,
        wgc: Mutex::new(None),
        dxgi: Mutex::new(None),
    }))
}

pub fn open_window(target: String) -> Result<Box<dyn FrameSource>, CaptureError> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err(CaptureError::InvalidArgument(
            "window target cannot be empty".to_string(),
        ));
    }

    let windows = enumerate_windows();
    let needle_lower = trimmed.to_lowercase();

    let chosen = windows
        .iter()
        .find(|w| w.id.eq_ignore_ascii_case(trimmed))
        .or_else(|| {
            if let Some(hex_str) = trimmed
                .strip_prefix("hwnd:")
                .or_else(|| trimmed.strip_prefix("0x"))
                .or_else(|| trimmed.strip_prefix("0X"))
            {
                usize::from_str_radix(hex_str, 16)
                    .ok()
                    .and_then(|val| windows.iter().find(|w| w.hwnd_value == val))
            } else {
                None
            }
        })
        .or_else(|| {
            windows
                .iter()
                .find(|w| w.title.to_lowercase().contains(&needle_lower))
        })
        .cloned()
        .ok_or_else(|| CaptureError::NotFound(format!("window matching '{trimmed}' not found")))?;

    Ok(Box::new(Win32WindowSource { window: chosen }))
}

struct Win32ScreenSource {
    monitor: MonitorInfo,
    wgc: Mutex<Option<WgcMonitorCapture>>,
    dxgi: Mutex<Option<DxgiDuplicator>>,
}

impl FrameSource for Win32ScreenSource {
    fn kind(&self) -> SourceKind {
        SourceKind::Screen
    }

    fn description(&self) -> SourceDescriptor {
        self.monitor.to_descriptor()
    }

    fn capture_frame(&self) -> Result<RawFrame, CaptureError> {
        ensure_dpi_awareness();
        let ts = now_timestamp_ms();
        let backend_pref = std::env::var("SIGHT_CAPTURE_BACKEND")
            .ok()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let mut errors: Vec<String> = Vec::new();

        // 1. Primary: Windows.Graphics.Capture (WGC) — official Win10/11 GPU capture.
        if backend_pref.is_empty() || backend_pref == "wgc" {
            if let Ok(mut guard) = self.wgc.lock() {
                if guard.is_none() {
                    match WgcMonitorCapture::open_monitor(self.monitor.hmonitor) {
                        Ok(cap) => *guard = Some(cap),
                        Err(e) => errors.push(format!("wgc-open: {e}")),
                    }
                }
                if let Some(cap) = guard.as_ref() {
                    match cap.capture(ts) {
                        Ok(frame) => return Ok(frame),
                        Err(e) => {
                            errors.push(format!("wgc-capture: {e}"));
                            *guard = None;
                        }
                    }
                }
            }
            if backend_pref == "wgc" {
                return Err(CaptureError::CaptureFailed(errors.join(" | ")));
            }
        }

        // 2. Fallback 1: DXGI Desktop Duplication.
        if backend_pref.is_empty() || backend_pref == "dxgi" {
            if let Ok(mut guard) = self.dxgi.lock() {
                if guard.is_none() {
                    match DxgiDuplicator::open(&self.monitor.device_name) {
                        Ok(dup) => *guard = Some(dup),
                        Err(e) => errors.push(format!("dxgi-open: {e}")),
                    }
                }
                if let Some(dup) = guard.as_mut() {
                    match dup.capture(ts) {
                        Ok(frame) => return Ok(frame),
                        Err(e) => {
                            errors.push(format!("dxgi-capture: {e}"));
                            *guard = None;
                        }
                    }
                }
            }
            if backend_pref == "dxgi" {
                return Err(CaptureError::CaptureFailed(errors.join(" | ")));
            }
        }

        // 3. Fallback 2: GDI BitBlt.
        let rect = enumerate_monitors()
            .into_iter()
            .find(|m| m.id == self.monitor.id)
            .map(|m| m.rect)
            .unwrap_or(self.monitor.rect);

        match capture_desktop_rect(rect, ts) {
            Ok(frame) => Ok(frame),
            Err(e) => {
                errors.push(format!("gdi: {e}"));
                Err(CaptureError::CaptureFailed(errors.join(" | ")))
            }
        }
    }
}

struct Win32WindowSource {
    window: WindowInfo,
}

impl FrameSource for Win32WindowSource {
    fn kind(&self) -> SourceKind {
        SourceKind::Window
    }

    fn description(&self) -> SourceDescriptor {
        self.window.to_descriptor()
    }

    fn capture_frame(&self) -> Result<RawFrame, CaptureError> {
        ensure_dpi_awareness();
        let hwnd = self.window.hwnd_value as HWND;
        unsafe {
            if IsWindow(hwnd) == 0 {
                return Err(CaptureError::NotFound(format!(
                    "window '{}' is no longer open",
                    self.window.title
                )));
            }
            if IsIconic(hwnd) != 0 {
                return Err(CaptureError::CaptureFailed(format!(
                    "window '{}' is minimized and cannot be captured",
                    self.window.title
                )));
            }
        }

        let mut rect: RECT = unsafe { zeroed() };
        let ok = unsafe { GetWindowRect(hwnd, &mut rect) };
        if ok == 0 {
            return Err(CaptureError::CaptureFailed(
                "GetWindowRect failed for target window".to_string(),
            ));
        }

        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width <= 0 || height <= 0 {
            return Err(CaptureError::CaptureFailed(
                "target window has empty bounds".to_string(),
            ));
        }

        capture_window_hwnd(hwnd, rect, now_timestamp_ms())
    }
}

fn enumerate_monitors() -> Vec<MonitorInfo> {
    ensure_dpi_awareness();
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    let lparam = addr_of_mut!(monitors) as isize;
    unsafe {
        let _ = EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(monitor_enum_proc),
            lparam as LPARAM,
        );
    }
    monitors
}

unsafe extern "system" fn monitor_enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _lprect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let monitors = &mut *(lparam as *mut Vec<MonitorInfo>);
    let mut info: MONITORINFOEXW = zeroed();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;

    if GetMonitorInfoW(hmonitor, addr_of_mut!(info).cast::<MONITORINFO>()) != 0 {
        let len = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let device_name = String::from_utf16_lossy(&info.szDevice[..len]);
        let index = monitors.len();
        let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
        let rect = info.monitorInfo.rcMonitor;
        if rect.right > rect.left && rect.bottom > rect.top {
            monitors.push(MonitorInfo {
                id: format!("screen:{index}"),
                device_name: if device_name.is_empty() {
                    format!("Display {}", index + 1)
                } else {
                    device_name
                },
                is_primary,
                rect,
                hmonitor: hmonitor as isize,
            });
        }
    }
    1
}

fn enumerate_windows() -> Vec<WindowInfo> {
    ensure_dpi_awareness();
    let mut windows: Vec<WindowInfo> = Vec::new();
    let lparam = addr_of_mut!(windows) as isize;
    unsafe {
        let _ = EnumWindows(Some(window_enum_proc), lparam as LPARAM);
    }
    windows
}

unsafe extern "system" fn window_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return 1;
    }

    let text_len = GetWindowTextLengthW(hwnd);
    if text_len <= 0 {
        return 1;
    }

    let mut rect: RECT = zeroed();
    if GetWindowRect(hwnd, &mut rect) == 0 {
        return 1;
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return 1;
    }

    let mut buffer = vec![0u16; (text_len as usize) + 1];
    let copied = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
    if copied <= 0 {
        return 1;
    }

    let title = String::from_utf16_lossy(&buffer[..copied as usize])
        .trim()
        .to_string();
    if title.is_empty() {
        return 1;
    }

    let hwnd_value = hwnd as usize;
    let windows = &mut *(lparam as *mut Vec<WindowInfo>);
    windows.push(WindowInfo {
        hwnd_value,
        id: format!("hwnd:{hwnd_value:x}"),
        title,
        width: width as u32,
        height: height as u32,
    });
    1
}

struct DesktopDcGuard(HDC);
impl Drop for DesktopDcGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                ReleaseDC(null_mut(), self.0);
            }
        }
    }
}

struct MemDcGuard(HDC);
impl Drop for MemDcGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DeleteDC(self.0);
            }
        }
    }
}

struct BitmapGuard(HBITMAP);
impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DeleteObject(self.0 as HGDIOBJ);
            }
        }
    }
}

struct SelectGuard {
    hdc: HDC,
    previous: HGDIOBJ,
}
impl Drop for SelectGuard {
    fn drop(&mut self) {
        if !self.hdc.is_null() && !self.previous.is_null() {
            unsafe {
                SelectObject(self.hdc, self.previous);
            }
        }
    }
}

fn validate_capture_dims(width: i32, height: i32) -> Result<(u32, u32), CaptureError> {
    if width <= 0 || height <= 0 {
        return Err(CaptureError::CaptureFailed(
            "capture rectangle has non-positive dimensions".to_string(),
        ));
    }
    let w = width as u32;
    let h = height as u32;
    let pixels = (w as u64).saturating_mul(h as u64);
    if pixels > MAX_CAPTURE_PIXELS {
        return Err(CaptureError::CaptureFailed(format!(
            "capture dimensions {w}x{h} exceed {MAX_CAPTURE_PIXELS}-pixel limit"
        )));
    }
    Ok((w, h))
}

fn capture_desktop_rect(rect: RECT, timestamp_ms: u64) -> Result<RawFrame, CaptureError> {
    let (w, h) = validate_capture_dims(rect.right - rect.left, rect.bottom - rect.top)?;

    unsafe {
        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            return Err(CaptureError::CaptureFailed(
                "GetDC(NULL) failed; interactive desktop may be unavailable".to_string(),
            ));
        }
        let _screen_guard = DesktopDcGuard(screen_dc);

        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            return Err(CaptureError::CaptureFailed(
                "CreateCompatibleDC failed".to_string(),
            ));
        }
        let _mem_guard = MemDcGuard(mem_dc);

        let bitmap = CreateCompatibleBitmap(screen_dc, w as i32, h as i32);
        if bitmap.is_null() {
            return Err(CaptureError::CaptureFailed(
                "CreateCompatibleBitmap failed".to_string(),
            ));
        }
        let _bmp_guard = BitmapGuard(bitmap);

        let previous = SelectObject(mem_dc, bitmap as HGDIOBJ);
        if previous.is_null() {
            return Err(CaptureError::CaptureFailed(
                "SelectObject failed for screen bitmap".to_string(),
            ));
        }
        let _select_guard = SelectGuard {
            hdc: mem_dc,
            previous,
        };

        let mut blt_ok = BitBlt(
            mem_dc,
            0,
            0,
            w as i32,
            h as i32,
            screen_dc,
            rect.left,
            rect.top,
            SRCCOPY | CAPTUREBLT,
        );
        if blt_ok == 0 {
            // Retry without CAPTUREBLT in case a layered/DRM surface blocks it.
            blt_ok = BitBlt(
                mem_dc, 0, 0, w as i32, h as i32, screen_dc, rect.left, rect.top, SRCCOPY,
            );
        }
        if blt_ok == 0 {
            return Err(CaptureError::CaptureFailed(
                "BitBlt failed during desktop screen capture".to_string(),
            ));
        }

        extract_rgba_from_bitmap(mem_dc, bitmap, w, h, timestamp_ms)
    }
}

fn capture_window_hwnd(
    hwnd: HWND,
    rect: RECT,
    timestamp_ms: u64,
) -> Result<RawFrame, CaptureError> {
    let (w, h) = validate_capture_dims(rect.right - rect.left, rect.bottom - rect.top)?;

    unsafe {
        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            return Err(CaptureError::CaptureFailed(
                "GetDC(NULL) failed; interactive desktop may be unavailable".to_string(),
            ));
        }
        let _screen_guard = DesktopDcGuard(screen_dc);

        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            return Err(CaptureError::CaptureFailed(
                "CreateCompatibleDC failed".to_string(),
            ));
        }
        let _mem_guard = MemDcGuard(mem_dc);

        let bitmap = CreateCompatibleBitmap(screen_dc, w as i32, h as i32);
        if bitmap.is_null() {
            return Err(CaptureError::CaptureFailed(
                "CreateCompatibleBitmap failed".to_string(),
            ));
        }
        let _bmp_guard = BitmapGuard(bitmap);

        let previous = SelectObject(mem_dc, bitmap as HGDIOBJ);
        if previous.is_null() {
            return Err(CaptureError::CaptureFailed(
                "SelectObject failed for window bitmap".to_string(),
            ));
        }
        let _select_guard = SelectGuard {
            hdc: mem_dc,
            previous,
        };

        let printed = PrintWindow(hwnd, mem_dc, PW_RENDERFULLCONTENT) != 0
            || PrintWindow(hwnd, mem_dc, 0) != 0;
        if !printed {
            let blt_ok = BitBlt(
                mem_dc,
                0,
                0,
                w as i32,
                h as i32,
                screen_dc,
                rect.left,
                rect.top,
                SRCCOPY | CAPTUREBLT,
            );
            if blt_ok == 0 {
                return Err(CaptureError::CaptureFailed(
                    "PrintWindow and fallback BitBlt both failed".to_string(),
                ));
            }
        }

        for (popup, place) in owned_popups(hwnd, rect) {
            draw_popup(popup, place, rect, screen_dc, mem_dc);
        }

        extract_rgba_from_bitmap(mem_dc, bitmap, w, h, timestamp_ms)
    }
}

struct PopupSearch {
    owner: HWND,
    frame: RECT,
    found: Vec<(HWND, RECT)>,
}

/// The open lists and menus of a window, lowest first. A drop-down list is a window of its own
/// (Firefox, Chrome, Win32 menus of an app), which `PrintWindow` of its owner leaves out: the list
/// was open on the desktop and looked closed to the eye.
fn owned_popups(owner: HWND, frame: RECT) -> Vec<(HWND, RECT)> {
    let mut search = PopupSearch {
        owner,
        frame,
        found: Vec::new(),
    };
    // SAFETY: the callback only runs during this call, while `search` is alive.
    unsafe {
        EnumWindows(
            Some(popup_enum_proc),
            &mut search as *mut PopupSearch as LPARAM,
        );
    }
    search.found.reverse(); // EnumWindows starts at the top
    search.found
}

unsafe extern "system" fn popup_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let search = &mut *(lparam as *mut PopupSearch);
    let mut above = GetWindow(hwnd, GW_OWNER);
    let mut depth = 0;
    while !above.is_null() && above != search.owner && depth < 8 {
        above = GetWindow(above, GW_OWNER); // the list of a menu of the window
        depth += 1;
    }
    if above != search.owner || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return 1;
    }
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    // the mouse goes through a tooltip: nothing in it can be used
    if style & WS_POPUP == 0 || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0 {
        return 1;
    }
    let mut rect: RECT = zeroed();
    if GetWindowRect(hwnd, &mut rect) != 0 && is_popup_over(&search.frame, &rect) {
        search.found.push((hwnd, rect));
    }
    1
}

/// Large enough to hold a list and at least partly over the window.
fn is_popup_over(frame: &RECT, popup: &RECT) -> bool {
    popup.right - popup.left >= 40
        && popup.bottom - popup.top >= 30
        && popup.left < frame.right
        && popup.right > frame.left
        && popup.top < frame.bottom
        && popup.bottom > frame.top
}

/// Paints one popup over the picture of its owner. A popup that cannot be read is left out.
unsafe fn draw_popup(popup: HWND, place: RECT, frame: RECT, screen_dc: HDC, target: HDC) {
    let Ok((w, h)) = validate_capture_dims(place.right - place.left, place.bottom - place.top)
    else {
        return;
    };
    let dc = CreateCompatibleDC(screen_dc);
    if dc.is_null() {
        return;
    }
    let _dc_guard = MemDcGuard(dc);
    let bitmap = CreateCompatibleBitmap(screen_dc, w as i32, h as i32);
    if bitmap.is_null() {
        return;
    }
    let _bmp_guard = BitmapGuard(bitmap);
    let previous = SelectObject(dc, bitmap as HGDIOBJ);
    if previous.is_null() {
        return;
    }
    let _select_guard = SelectGuard { hdc: dc, previous };
    if PrintWindow(popup, dc, PW_RENDERFULLCONTENT) != 0 {
        BitBlt(
            target,
            place.left - frame.left,
            place.top - frame.top,
            w as i32,
            h as i32,
            dc,
            0,
            0,
            SRCCOPY,
        );
    }
}

unsafe fn extract_rgba_from_bitmap(
    mem_dc: HDC,
    bitmap: HBITMAP,
    width: u32,
    height: u32,
    timestamp_ms: u64,
) -> Result<RawFrame, CaptureError> {
    let mut bmi: BITMAPINFO = zeroed();
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width as i32,
        biHeight: -(height as i32), // top-down DIB
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: 0,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };

    let byte_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| CaptureError::CaptureFailed("pixel buffer size overflow".to_string()))?;
    let mut pixels = vec![0u8; byte_len];

    let lines = GetDIBits(
        mem_dc,
        bitmap,
        0,
        height,
        pixels.as_mut_ptr() as *mut c_void,
        &mut bmi,
        DIB_RGB_COLORS,
    );
    if lines == 0 {
        return Err(CaptureError::CaptureFailed(
            "GetDIBits failed to read bitmap pixels".to_string(),
        ));
    }

    // Convert BGRA -> RGBA and force opaque alpha (GDI leaves alpha channel undefined/0).
    for chunk in pixels.as_chunks_mut::<4>().0 {
        chunk.swap(0, 2);
        chunk[3] = 255;
    }

    RawFrame::new(width, height, pixels, timestamp_ms).map_err(CaptureError::from)
}

#[cfg(test)]
mod popup_tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn an_open_list_over_the_window_counts_and_specks_or_far_ones_do_not() {
        let frame = rect(140, 60, 1320, 920);
        assert!(is_popup_over(&frame, &rect(294, 279, 569, 438)));
        assert!(is_popup_over(&frame, &rect(300, 900, 500, 1100))); // hangs over the lower edge
        assert!(!is_popup_over(&frame, &rect(300, 300, 320, 310)));
        assert!(!is_popup_over(&frame, &rect(1400, 279, 1600, 438)));
    }
}
