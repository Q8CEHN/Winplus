//! WinV-plus 桌面城市时钟。
//!
//! 每个城市一个小窗口（卡片）：
//! - 毛玻璃模糊（未激活也生效），透明度 = 白色底色的浓淡；
//! - 无边框、不进任务栏 / Alt+Tab、鼠标点击穿透（不挡桌面图标）；
//! - 窗口 owner 设为桌面（Progman），并子类化强制压在所有窗口最底层；
//! - Win11 圆角。
//!
//! 设置变化时整体重建所有卡片窗口，逻辑简单可靠。

use tauri::window::{Color, Effect, EffectsBuilder};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::settings::{ClockEffect, ClockLayout, ClockTheme, DesktopClock};

pub const LABEL_PREFIX: &str = "clock-";

/// 当前所有卡片窗口句柄（供“显示桌面”检测线程调整 Z 序）。
static CARD_HWNDS: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());
/// 是否处于“显示桌面”（Win+D）状态：此时卡片临时提到最上层，否则会被桌面层盖住。
static DESKTOP_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static MONITOR_STARTED: std::sync::Once = std::sync::Once::new();

/// 当前这批卡片的排布参数（逻辑像素），页面报告内容宽度后据此重新排布。
struct Arrangement {
    labels: Vec<String>,
    layout: ClockLayout,
    offset_x: f64,
    offset_y: f64,
    wa_x: f64,
    wa_y: f64,
    wa_w: f64,
    /// 手动拖动过的卡片位置（逻辑像素）。
    fixed: Vec<Option<(f64, f64)>>,
    widths: std::collections::HashMap<String, f64>,
}

static ARRANGEMENT: std::sync::Mutex<Option<Arrangement>> = std::sync::Mutex::new(None);

/// “调整位置”模式：卡片可点击、可拖动、置顶显示虚线框。
static EDIT_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn editing() -> bool {
    EDIT_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

/// 托盘菜单入口：进入或结束调整。放到后台线程执行，避免在 UI 线程上重建窗口。
pub fn toggle_edit_mode(app: &AppHandle) {
    let app = app.clone();
    let on = !editing();
    std::thread::spawn(move || set_edit_mode(&app, on));
}

/// 必须是 async 命令：同步命令跑在主线程，里面重建窗口会在 Windows 上死锁（卡片“未响应”）。
#[tauri::command]
pub async fn desktop_clock_edit(app: AppHandle, on: bool) {
    set_edit_mode(&app, on);
}

/// 进入：取消点击穿透、置顶、通知页面显示虚线框。
/// 结束：记下每张卡片当前位置写入设置，然后按新设置重建（恢复穿透、压到底层）。
fn set_edit_mode(app: &AppHandle, on: bool) {
    let labels = ARRANGEMENT
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|a| a.labels.clone()))
        .unwrap_or_default();
    if labels.is_empty() {
        return;
    }
    if on {
        EDIT_MODE.store(true, std::sync::atomic::Ordering::Relaxed);
        for label in &labels {
            if let Some(card) = app.get_webview_window(label) {
                let _ = card.set_ignore_cursor_events(false);
                #[cfg(target_os = "windows")]
                if let Ok(hwnd) = card.hwnd() {
                    raise_topmost(hwnd.0 as isize);
                }
                let _ = card.emit("clock://edit", true);
            }
        }
        return;
    }
    if !editing() {
        return;
    }
    let store = app.state::<crate::settings::SettingsStore>();
    let mut cities = store.snapshot().desktop_clock.cities;
    for (i, label) in labels.iter().enumerate() {
        let Some(card) = app.get_webview_window(label) else {
            continue;
        };
        let (Ok(pos), Ok(scale)) = (card.outer_position(), card.scale_factor()) else {
            continue;
        };
        if let Some(city) = cities.get_mut(i) {
            city.x = Some((f64::from(pos.x) / scale).round() as i32);
            city.y = Some((f64::from(pos.y) / scale).round() as i32);
        }
    }
    EDIT_MODE.store(false, std::sync::atomic::Ordering::Relaxed);
    save_cities(app, cities);
}

/// “恢复自动排列”：清掉所有手动位置。
#[tauri::command]
pub async fn desktop_clock_reset_positions(app: AppHandle) {
    EDIT_MODE.store(false, std::sync::atomic::Ordering::Relaxed);
    let store = app.state::<crate::settings::SettingsStore>();
    let mut cities = store.snapshot().desktop_clock.cities;
    for city in &mut cities {
        city.x = None;
        city.y = None;
    }
    save_cities(&app, cities);
}

fn save_cities(app: &AppHandle, cities: Vec<crate::settings::ClockCity>) {
    let store = app.state::<crate::settings::SettingsStore>();
    let patch = serde_json::json!({ "desktopClock": { "cities": cities } });
    match store.update(patch) {
        Ok(next) => {
            apply(app, &next.desktop_clock);
            crate::commands::settings::emit_settings_updated(app, &next);
        }
        Err(err) => log::warn!("desktop clock: save positions failed: {err}"),
    }
}

/// 第 i 张卡片的宽度：页面报告过就用报告值，否则用初始宽度。
fn card_width(a: &Arrangement, i: usize) -> f64 {
    a.labels
        .get(i)
        .and_then(|label| a.widths.get(label))
        .copied()
        .unwrap_or(CARD_WIDTH)
}

/// 第 i 张卡片的位置（逻辑像素）。每张卡片宽度各自贴合内容：竖排右边缘对齐，横排整体居中。
fn card_position(a: &Arrangement, i: usize) -> (f64, f64) {
    if let Some(Some(pos)) = a.fixed.get(i) {
        return *pos;
    }
    match a.layout {
        ClockLayout::Vertical => (
            a.wa_x + a.wa_w - a.offset_x - card_width(a, i),
            a.wa_y + a.offset_y + i as f64 * (CARD_HEIGHT + CARD_GAP),
        ),
        ClockLayout::Horizontal => {
            let count = a.labels.len();
            let total: f64 = (0..count).map(|k| card_width(a, k)).sum::<f64>()
                + (count as f64 - 1.0).max(0.0) * CARD_GAP;
            let before: f64 = (0..i).map(|k| card_width(a, k) + CARD_GAP).sum();
            (
                a.wa_x + (a.wa_w - total) / 2.0 + before,
                a.wa_y + a.offset_y,
            )
        }
    }
}

/// 页面量出内容宽度后调用：这张卡片收紧到内容宽度，并按排布重新定位所有卡片。
#[tauri::command]
pub fn desktop_clock_fit(app: AppHandle, window: tauri::WebviewWindow, width: f64) {
    let mut guard = match ARRANGEMENT.lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    let Some(arr) = guard.as_mut() else {
        return;
    };
    if !arr.labels.iter().any(|label| label == window.label()) {
        return;
    }
    arr.widths
        .insert(window.label().to_string(), width.clamp(120.0, 420.0).ceil());
    for (i, label) in arr.labels.iter().enumerate() {
        if let Some(card) = app.get_webview_window(label) {
            let (x, y) = card_position(arr, i);
            let _ = card.set_size(tauri::LogicalSize::new(card_width(arr, i), CARD_HEIGHT));
            let _ = card.set_position(tauri::LogicalPosition::new(x, y));
        }
    }
}

/// 每次重建用新的窗口标签：旧窗口的销毁是异步的，复用同名标签会创建失败。
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 磨砂模式下每张卡片的背景图（data URL），按窗口标签存放，页面加载时来取。
#[derive(Default)]
pub struct ClockBackdrops(std::sync::Mutex<std::collections::HashMap<String, String>>);

#[tauri::command]
pub fn desktop_clock_backdrop(app: AppHandle, window: tauri::WebviewWindow) -> Option<String> {
    let state = app.try_state::<ClockBackdrops>()?;
    let map = state.0.lock().ok()?;
    map.get(window.label()).cloned()
}

/// 卡片逻辑尺寸。
/// 卡片初始宽度；页面量出内容实际宽度后会收紧（见 desktop_clock_fit）。
const CARD_WIDTH: f64 = 180.0;
const CARD_HEIGHT: f64 = 92.0;
const CARD_GAP: f64 = 10.0;

fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 按设置（重新）创建所有卡片；关闭时只做清理。
pub fn apply(app: &AppHandle, cfg: &DesktopClock) {
    EDIT_MODE.store(false, std::sync::atomic::Ordering::Relaxed);
    for (label, window) in app.webview_windows() {
        if label.starts_with(LABEL_PREFIX) {
            let _ = window.destroy();
        }
    }

    if app.try_state::<ClockBackdrops>().is_none() {
        app.manage(ClockBackdrops::default());
    }
    if let Ok(mut map) = app.state::<ClockBackdrops>().0.lock() {
        map.clear();
    }
    if let Ok(mut hwnds) = CARD_HWNDS.lock() {
        hwnds.clear();
    }
    #[cfg(target_os = "windows")]
    MONITOR_STARTED.call_once(|| {
        std::thread::spawn(desktop_monitor::run);
    });

    let cities: Vec<_> = cfg
        .cities
        .iter()
        .filter(|city| !city.tz.trim().is_empty())
        .collect();
    if !cfg.enabled || cities.is_empty() {
        return;
    }

    // 主显示器的工作区（不含任务栏），换算成逻辑像素。
    let (wa_x, wa_y, wa_w, wa_h, scale, screen_w, screen_h) = match app.primary_monitor() {
        Ok(Some(monitor)) => {
            let scale = monitor.scale_factor();
            let area = monitor.work_area();
            (
                f64::from(area.position.x) / scale,
                f64::from(area.position.y) / scale,
                f64::from(area.size.width) / scale,
                f64::from(area.size.height) / scale,
                scale,
                monitor.size().width,
                monitor.size().height,
            )
        }
        _ => (0.0, 0.0, 1920.0, 1040.0, 1.0, 1920, 1080),
    };
    let wallpaper = if cfg.effect == ClockEffect::Frost {
        backdrop::load_wallpaper()
    } else {
        None
    };
    let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

    let offset_x = f64::from(cfg.offset_x);
    let offset_y = f64::from(cfg.offset_y);
    let arrangement = Arrangement {
        labels: (0..cities.len())
            .map(|index| format!("{LABEL_PREFIX}{generation}-{index}"))
            .collect(),
        // 面板已去掉排列选项：自动排列固定为右上角竖排，其余靠拖动。
        layout: ClockLayout::Vertical,
        offset_x,
        offset_y,
        wa_x,
        wa_y,
        wa_w,
        // 手动位置限制在主屏工作区内，换分辨率后不会跑到屏幕外。
        fixed: cities
            .iter()
            .map(|city| match (city.x, city.y) {
                (Some(x), Some(y)) => Some((
                    f64::from(x).clamp(wa_x, wa_x + wa_w - 80.0),
                    f64::from(y).clamp(wa_y, wa_y + wa_h - 40.0),
                )),
                _ => None,
            })
            .collect(),
        widths: std::collections::HashMap::new(),
    };
    let alpha = (f64::from(cfg.opacity.min(100)) / 100.0 * 255.0).round() as u8;
    // Acrylic 底色透明度为 0 时部分系统会退化成纯透明，保留一点点底色。
    let alpha = alpha.max(6);

    for (index, city) in cities.iter().enumerate() {
        let (x, y) = card_position(&arrangement, index);

        let mut url = format!(
            "index.html/#/clock?name={}&tz={}",
            encode_component(&city.name),
            encode_component(city.tz.trim())
        );
        let label = format!("{LABEL_PREFIX}{generation}-{index}");
        url.push_str(match cfg.theme {
            ClockTheme::Dark => "&t=dark",
            ClockTheme::Light => "&t=light",
            ClockTheme::Minimal => "&t=minimal",
        });
        match cfg.effect {
            ClockEffect::Clear => {
                // 纯半透明：底色由页面自己画。
                url.push_str(&format!("&bg={}", cfg.opacity.min(100)));
            }
            ClockEffect::Frost => {
                url.push_str(&format!("&fx=frost&bg={}", cfg.opacity.min(100)));
                if let Some(wp) = &wallpaper {
                    let rect = (
                        (x * scale).round() as i64,
                        (y * scale).round() as i64,
                        (CARD_WIDTH * scale).round() as u32,
                        (CARD_HEIGHT * scale).round() as u32,
                    );
                    if let Some(data) = backdrop::render(wp, (screen_w, screen_h), rect, scale) {
                        if let Ok(mut map) = app.state::<ClockBackdrops>().0.lock() {
                            map.insert(label.clone(), data);
                        }
                    }
                }
            }
            _ => {}
        }

        let mut builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
            .data_directory(crate::core::paths::webview_data_dir())
            .title("Winplus Clock")
            .decorations(false)
            .transparent(true)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .skip_taskbar(true)
            .focused(false)
            .focusable(false)
            .shadow(matches!(
                cfg.effect,
                ClockEffect::Acrylic | ClockEffect::Blur
            ))
            .visible(false)
            .inner_size(CARD_WIDTH, CARD_HEIGHT)
            .position(x, y);
        let effect = match cfg.effect {
            ClockEffect::Acrylic => Some(Effect::Acrylic),
            ClockEffect::Blur => Some(Effect::Blur),
            ClockEffect::Clear | ClockEffect::Frost => None,
        };
        if let Some(effect) = effect {
            builder = builder.effects(
                EffectsBuilder::new()
                    .effect(effect)
                    .color(if cfg.theme == ClockTheme::Dark {
                        Color(14, 18, 26, alpha)
                    } else {
                        Color(255, 255, 255, alpha)
                    })
                    .build(),
            );
        }
        let built = builder.build();

        let window = match built {
            Ok(window) => window,
            Err(err) => {
                log::warn!("desktop clock: create {label} failed: {err}");
                continue;
            }
        };

        // 原生窗口操作（子类化必须在窗口所属线程）统一放到主线程做。
        let win = window.clone();
        let _ = app.run_on_main_thread(move || {
            if let Err(err) = win.set_ignore_cursor_events(true) {
                log::warn!("desktop clock: click-through failed: {err}");
            }
            #[cfg(target_os = "windows")]
            if let Ok(hwnd) = win.hwnd() {
                attach_to_desktop(hwnd.0 as isize);
            }
            let _ = win.show();
            #[cfg(target_os = "windows")]
            if let Ok(hwnd) = win.hwnd() {
                keep_active_look(hwnd.0 as isize);
                send_to_bottom(hwnd.0 as isize);
                if let Ok(mut hwnds) = CARD_HWNDS.lock() {
                    hwnds.push(hwnd.0 as isize);
                }
            }
        });
    }
    if let Ok(mut guard) = ARRANGEMENT.lock() {
        *guard = Some(arrangement);
    }
}

/// 让系统按“已激活”绘制窗口背景（Win11 的亚克力在未激活时会变成纯色）。
#[cfg(target_os = "windows")]
fn keep_active_look(raw_hwnd: isize) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_NCACTIVATE};
    unsafe {
        SendMessageW(HWND(raw_hwnd), WM_NCACTIVATE, WPARAM(1), LPARAM(0));
    }
}

/// 调整位置时临时置顶，方便拖动。
#[cfg(target_os = "windows")]
fn raise_topmost(raw_hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };
    unsafe {
        let _ = SetWindowPos(
            HWND(raw_hwnd),
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// 放到最底层（仍在桌面之上），不激活。
#[cfg(target_os = "windows")]
fn send_to_bottom(raw_hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };
    unsafe {
        let _ = SetWindowPos(
            HWND(raw_hwnd),
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// 子类过程：任何 Z 序变化都强制压到底层，卡片永远不会盖住其他窗口。
#[cfg(target_os = "windows")]
unsafe extern "system" fn keep_bottom_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
    _id: usize,
    _data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::UI::Shell::DefSubclassProc;
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_BOTTOM, SWP_NOZORDER, WINDOWPOS, WM_NCACTIVATE, WM_WINDOWPOSCHANGING,
    };
    if msg == WM_NCACTIVATE {
        // 永远以“激活”状态处理，保持亚克力效果不褪色。
        return DefSubclassProc(hwnd, msg, WPARAM(1), lparam);
    }
    if msg == WM_WINDOWPOSCHANGING && lparam.0 != 0 {
        let pos = &mut *(lparam.0 as *mut WINDOWPOS);
        pos.hwndInsertAfter =
            if editing() || DESKTOP_SHOWN.load(std::sync::atomic::Ordering::Relaxed) {
                windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST
            } else {
                HWND_BOTTOM
            };
        pos.flags &= !SWP_NOZORDER;
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

/// 把卡片挂到桌面（owner = Progman）并设为 Win11 圆角。
#[cfg(target_os = "windows")]
fn attach_to_desktop(raw_hwnd: isize) {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetWindowLongPtrW, GWLP_HWNDPARENT,
    };

    let hwnd = HWND(raw_hwnd);
    unsafe {
        let progman = FindWindowW(w!("Progman"), PCWSTR::null());
        if progman.0 != 0 {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, progman.0);
        }
        let _ =
            windows::Win32::UI::Shell::SetWindowSubclass(hwnd, Some(keep_bottom_proc), 0x57C1, 0);
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&corner) as u32,
        );
    }
}

/// “显示桌面”检测：最上面的普通窗口如果是桌面本身（WorkerW / Progman），说明处于 Win+D 状态。
#[cfg(target_os = "windows")]
mod desktop_monitor {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible, SetWindowPos, GWL_EXSTYLE, HWND_BOTTOM, HWND_TOPMOST,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    };

    use super::{CARD_HWNDS, DESKTOP_SHOWN};

    struct Ctx {
        pid: u32,
        shown: bool,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == ctx.pid {
            // 只跳过时钟卡片本身；设置窗口等自己的普通窗口照常算作“有窗口在桌面之上”。
            let mut title = [0u16; 64];
            let len = GetWindowTextW(hwnd, &mut title).max(0) as usize;
            if String::from_utf16_lossy(&title[..len]) == "Winplus Clock" {
                return BOOL(1);
            }
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut class).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..len]);
        // 桌面窗口本身带 WS_EX_TOOLWINDOW，必须在跳过工具窗口之前判断。
        if class == "WorkerW" || class == "Progman" {
            ctx.shown = true;
            return BOOL(0);
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TOPMOST.0 != 0 || ex & WS_EX_TOOLWINDOW.0 != 0 {
            return BOOL(1);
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
        if class == "Shell_TrayWnd" || class == "Shell_SecondaryTrayWnd" {
            return BOOL(1);
        }
        ctx.shown = false;
        BOOL(0)
    }

    fn desktop_on_top() -> bool {
        let mut ctx = Ctx {
            pid: std::process::id(),
            shown: false,
        };
        unsafe {
            let _ = EnumWindows(Some(visit), LPARAM(&mut ctx as *mut Ctx as isize));
        }
        ctx.shown
    }

    pub fn run() {
        loop {
            std::thread::sleep(Duration::from_millis(400));
            let has_cards = CARD_HWNDS.lock().map(|h| !h.is_empty()).unwrap_or(false);
            if !has_cards || super::editing() {
                continue;
            }
            let shown = desktop_on_top();
            if shown == DESKTOP_SHOWN.swap(shown, Ordering::Relaxed) {
                continue;
            }
            let hwnds = CARD_HWNDS.lock().map(|h| h.clone()).unwrap_or_default();
            for raw in hwnds {
                unsafe {
                    let _ = SetWindowPos(
                        HWND(raw),
                        if shown { HWND_TOPMOST } else { HWND_BOTTOM },
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }
}

/// 自绘磨砂：取桌面壁纸中卡片背后的那一块，缩放 + 高斯模糊后当卡片背景。
mod backdrop {
    use base64::Engine;
    use image::{imageops, RgbaImage};

    pub struct Wallpaper {
        image: RgbaImage,
        /// WallpaperStyle：10 填充、6 适应、2 拉伸、0 居中/平铺、22 跨区。
        style: u32,
    }

    #[cfg(not(target_os = "windows"))]
    pub fn load_wallpaper() -> Option<Wallpaper> {
        None
    }

    #[cfg(target_os = "windows")]
    pub fn load_wallpaper() -> Option<Wallpaper> {
        use windows::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        };
        let mut buf = [0u16; 1024];
        let configured = unsafe {
            SystemParametersInfoW(
                SPI_GETDESKWALLPAPER,
                buf.len() as u32,
                Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .ok()
            .map(|_| {
                let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
                String::from_utf16_lossy(&buf[..len])
            })
        };
        let mut candidates = Vec::new();
        if let Some(path) = configured.filter(|p| !p.trim().is_empty()) {
            candidates.push(std::path::PathBuf::from(path));
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            candidates.push(
                std::path::Path::new(&appdata)
                    .join("Microsoft\\Windows\\Themes\\TranscodedWallpaper"),
            );
        }
        let image = candidates.iter().find_map(|path| {
            let bytes = std::fs::read(path).ok()?;
            image::load_from_memory(&bytes).ok()
        })?;
        let desktop = windows_registry::CURRENT_USER
            .open("Control Panel\\Desktop")
            .ok();
        let mut style = desktop
            .as_ref()
            .and_then(|key| key.get_string("WallpaperStyle").ok())
            .and_then(|value| value.trim().parse::<u32>().ok())
            .unwrap_or(10);
        let tiled = desktop
            .as_ref()
            .and_then(|key| key.get_string("TileWallpaper").ok())
            .is_some_and(|value| value.trim() == "1");
        if tiled {
            style = 0;
        }
        Some(Wallpaper {
            image: image.to_rgba8(),
            style,
        })
    }

    /// `rect` 为卡片在主显示器上的物理像素位置；返回 PNG data URL。
    pub fn render(
        wp: &Wallpaper,
        screen: (u32, u32),
        rect: (i64, i64, u32, u32),
        scale: f64,
    ) -> Option<String> {
        let (sw, sh) = (f64::from(screen.0), f64::from(screen.1));
        let (iw, ih) = (f64::from(wp.image.width()), f64::from(wp.image.height()));
        if iw < 1.0 || ih < 1.0 || rect.2 == 0 || rect.3 == 0 {
            return None;
        }
        // 壁纸在屏幕上的缩放与偏移。
        let (kx, ky) = match wp.style {
            2 => (sw / iw, sh / ih),
            6 => {
                let k = (sw / iw).min(sh / ih);
                (k, k)
            }
            0 => (1.0, 1.0),
            _ => {
                let k = (sw / iw).max(sh / ih);
                (k, k)
            }
        };
        let off_x = (sw - iw * kx) / 2.0;
        let off_y = (sh - ih * ky) / 2.0;

        // 多取一圈边距再模糊，避免边缘发暗。
        let margin = (24.0 * scale).round();
        let (rx, ry) = (rect.0 as f64 - margin, rect.1 as f64 - margin);
        let (rw, rh) = (
            f64::from(rect.2) + margin * 2.0,
            f64::from(rect.3) + margin * 2.0,
        );
        let x0 = ((rx - off_x) / kx).clamp(0.0, iw - 1.0);
        let y0 = ((ry - off_y) / ky).clamp(0.0, ih - 1.0);
        let x1 = ((rx + rw - off_x) / kx).clamp(x0 + 1.0, iw);
        let y1 = ((ry + rh - off_y) / ky).clamp(y0 + 1.0, ih);
        let crop = imageops::crop_imm(
            &wp.image,
            x0 as u32,
            y0 as u32,
            (x1 - x0).max(1.0) as u32,
            (y1 - y0).max(1.0) as u32,
        )
        .to_image();
        let resized = imageops::resize(&crop, rw as u32, rh as u32, imageops::FilterType::Triangle);
        let blurred = imageops::fast_blur(&resized, (14.0 * scale) as f32);
        let card =
            imageops::crop_imm(&blurred, margin as u32, margin as u32, rect.2, rect.3).to_image();

        let mut png = Vec::new();
        card.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        Some(format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_url_components() {
        assert_eq!(encode_component("Asia/Hong_Kong"), "Asia%2FHong_Kong");
        assert_eq!(encode_component("香港"), "%E9%A6%99%E6%B8%AF");
    }
}
