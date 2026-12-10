//! WinV-plus 截图（参考微信截图）。
//!
//! 流程：按下快捷键 → 先把鼠标所在显示器整屏抓下来（GDI BitBlt）并枚举可见窗口矩形
//! → 创建全屏置顶的截图窗口，前端拿到像素后画出“冻结”的屏幕供框选、标注
//! → 完成时前端把裁剪好的 PNG 交回来：写入剪贴板（会被剪贴板历史收录），
//!   选择“保存”时同时存到 `<程序目录>\截图`。

use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder,
};

pub const LABEL: &str = "screenshot";

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CaptureInfo {
    pub width: u32,
    pub height: u32,
    /// 可见窗口矩形（相对截图左上角，物理像素），按 Z 序从上到下。
    pub windows: Vec<Rect>,
}

struct Capture {
    info: CaptureInfo,
    origin: (i32, i32),
    rgba: Vec<u8>,
}

#[derive(Default)]
pub struct ScreenshotState(Mutex<Option<Capture>>);

/// 本次截图从按下快捷键开始的时间，用于在日志里记录耗时。
static STARTED_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);

pub fn screenshots_dir() -> PathBuf {
    crate::core::paths::portable_root().join("截图")
}

/// 启动时预先建好隐藏的截图窗口，按快捷键时只需抓屏 + 显示，避免现建 WebView 的延迟。
pub fn prewarm(app: &AppHandle) {
    if app.get_webview_window(LABEL).is_none() {
        if let Err(err) = build_window(app) {
            log::warn!("screenshot: prewarm failed: {err}");
        }
    }
}

fn build_window(app: &AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    WebviewWindowBuilder::new(
        app,
        LABEL,
        WebviewUrl::App("index.html/#/screenshot".into()),
    )
    .data_directory(crate::core::paths::webview_data_dir())
    .title("Winplus 截图")
    .decorations(false)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .skip_taskbar(true)
    .always_on_top(true)
    .shadow(false)
    .visible(false)
    .focused(false)
    .transparent(true)
    .build()
}

/// 快捷键入口。
pub fn start(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        if window.is_visible().unwrap_or(false) {
            return;
        }
    }
    let t0 = std::time::Instant::now();
    if let Ok(mut started) = STARTED_AT.lock() {
        *started = Some(t0);
    }
    let capture = match capture_monitor_under_cursor() {
        Some(capture) => capture,
        None => {
            log::warn!("screenshot: capture failed");
            return;
        }
    };
    log::info!(
        "screenshot: captured {}x{} in {} ms",
        capture.info.width,
        capture.info.height,
        t0.elapsed().as_millis()
    );
    let (ox, oy) = capture.origin;
    let (w, h) = (capture.info.width, capture.info.height);
    *app.state::<ScreenshotState>()
        .0
        .lock()
        .expect("screenshot state") = Some(capture);

    // 预建窗口已在：挪到目标显示器并通知页面载入新画面；不在（预建失败）就现建，页面加载后自己来取。
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.set_position(PhysicalPosition::new(ox, oy));
        let _ = window.set_size(PhysicalSize::new(w, h));
        let _ = window.emit("screenshot://begin", ());
        return;
    }
    match build_window(app) {
        Ok(window) => {
            let _ = window.set_position(PhysicalPosition::new(ox, oy));
            let _ = window.set_size(PhysicalSize::new(w, h));
        }
        Err(err) => {
            log::warn!("screenshot: create window failed: {err}");
            clear(app);
        }
    }
}

fn clear(app: &AppHandle) {
    if let Some(state) = app.try_state::<ScreenshotState>() {
        *state.0.lock().expect("screenshot state") = None;
    }
}

/// 结束截图：隐藏窗口留作下次复用（不销毁）。
fn close(app: &AppHandle) {
    clear(app);
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.hide();
    }
}

#[tauri::command]
pub fn screenshot_info(app: AppHandle) -> Result<CaptureInfo, String> {
    let state = app.state::<ScreenshotState>();
    let guard = state.0.lock().expect("screenshot state");
    guard
        .as_ref()
        .map(|c| c.info.clone())
        .ok_or_else(|| "no capture".to_string())
}

/// 原始 RGBA 像素（二进制返回，避免编码开销）。
#[tauri::command]
pub fn screenshot_pixels(app: AppHandle) -> Result<Response, String> {
    let state = app.state::<ScreenshotState>();
    let mut guard = state.0.lock().expect("screenshot state");
    let capture = guard.as_mut().ok_or_else(|| "no capture".to_string())?;
    if let Some(t0) = STARTED_AT.lock().ok().and_then(|s| *s) {
        log::info!(
            "screenshot: pixels requested {} ms after hotkey",
            t0.elapsed().as_millis()
        );
    }
    Ok(Response::new(std::mem::take(&mut capture.rgba)))
}

/// 前端画好第一帧后调用，避免白屏闪烁。
#[tauri::command]
pub fn screenshot_show(app: AppHandle) {
    if let Some(t0) = STARTED_AT.lock().ok().and_then(|s| *s) {
        log::info!(
            "screenshot: shown {} ms after hotkey",
            t0.elapsed().as_millis()
        );
    }
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.show();
        let _ = window.set_always_on_top(true);
        let _ = window.set_focus();
    }
}

#[tauri::command]
pub fn screenshot_cancel(app: AppHandle) {
    close(&app);
}

/// 请求体是 PNG 字节；请求头 `x-action: save` 表示同时保存到截图文件夹。
#[tauri::command]
pub fn screenshot_finish(app: AppHandle, request: Request<'_>) -> Result<(), String> {
    let InvokeBody::Raw(png) = request.body() else {
        return Err("expected raw png body".into());
    };
    let save = request
        .headers()
        .get("x-action")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == "save");
    let png = png.clone();

    // 先关掉遮罩，让用户立即回到桌面。
    close(&app);

    if save {
        let dir = screenshots_dir();
        let name = format!("截图_{}.png", chrono::Local::now().format("%Y%m%d_%H%M%S"));
        if let Err(err) =
            std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(&name), &png))
        {
            log::warn!("screenshot: save {name} failed: {err}");
        }
    }

    use clipboard_rs::common::RustImage;
    use clipboard_rs::{Clipboard, ClipboardContext, RustImageData};
    let result = ClipboardContext::new()
        .map_err(|err| err.to_string())
        .and_then(|ctx| {
            let image = RustImageData::from_bytes(&png).map_err(|err| err.to_string())?;
            ctx.set_image(image).map_err(|err| err.to_string())
        });
    if let Err(err) = &result {
        log::warn!("screenshot: copy to clipboard failed: {err}");
    }
    result
}

#[cfg(not(target_os = "windows"))]
fn capture_monitor_under_cursor() -> Option<Capture> {
    None
}

#[cfg(target_os = "windows")]
fn capture_monitor_under_cursor() -> Option<Capture> {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    };
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, GetMonitorInfoW, MonitorFromPoint, ReleaseDC, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTONEAREST, SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetCursorPos, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible,
    };

    unsafe {
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let mon = info.rcMonitor;
        let (x, y) = (mon.left, mon.top);
        let (w, h) = (mon.right - mon.left, mon.bottom - mon.top);
        if w <= 0 || h <= 0 {
            return None;
        }

        // 1) 抓屏
        let screen_dc = GetDC(HWND(0));
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bitmap = CreateCompatibleBitmap(screen_dc, w, h);
        let old = SelectObject(mem_dc, bitmap);
        let blt = BitBlt(mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY);
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = GetDIBits(
            mem_dc,
            bitmap,
            0,
            h as u32,
            Some(pixels.as_mut_ptr() as *mut core::ffi::c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        SelectObject(mem_dc, old);
        let _ = DeleteObject(bitmap);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(HWND(0), screen_dc);
        if blt.is_err() || lines == 0 {
            return None;
        }
        // BGRA → RGBA，alpha 置满。
        for px in pixels.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }

        // 2) 枚举可见窗口（Z 序从上到下），用于框选时自动吸附。
        struct Ctx {
            pid: u32,
            mon: RECT,
            out: Vec<Rect>,
        }
        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut Ctx);
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == ctx.pid {
                // 自己的设置/剪贴板窗口可以截，桌面时钟卡片跳过。
                let mut title = [0u16; 64];
                let len = GetWindowTextW(hwnd, &mut title);
                if String::from_utf16_lossy(&title[..len.max(0) as usize]) == "Winplus Clock" {
                    return BOOL(1);
                }
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut _ as *mut core::ffi::c_void,
                4,
            );
            if cloaked != 0 {
                return BOOL(1);
            }
            let mut r = RECT::default();
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut r as *mut _ as *mut core::ffi::c_void,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_err()
            {
                return BOOL(1);
            }
            let left = r.left.max(ctx.mon.left);
            let top = r.top.max(ctx.mon.top);
            let right = r.right.min(ctx.mon.right);
            let bottom = r.bottom.min(ctx.mon.bottom);
            if right - left >= 40 && bottom - top >= 24 {
                ctx.out.push(Rect {
                    x: left - ctx.mon.left,
                    y: top - ctx.mon.top,
                    w: right - left,
                    h: bottom - top,
                });
            }
            BOOL(1)
        }
        let mut ctx = Ctx {
            pid: std::process::id(),
            mon,
            out: Vec::new(),
        };
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut Ctx as isize));
        // 去掉与整屏相同的窗口（桌面 / 全屏壳），整屏本身是兜底选项。
        let windows: Vec<Rect> = ctx
            .out
            .into_iter()
            .filter(|r| !(r.x == 0 && r.y == 0 && r.w == w && r.h == h))
            .take(200)
            .collect();

        Some(Capture {
            info: CaptureInfo {
                width: w as u32,
                height: h as u32,
                windows,
            },
            origin: (x, y),
            rgba: pixels,
        })
    }
}
