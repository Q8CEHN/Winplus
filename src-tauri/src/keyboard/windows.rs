use std::collections::HashSet;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use serde_json::json;
use tauri::{AppHandle, Emitter};
use winapi::shared::minwindef::{LPARAM, LRESULT, UINT, WPARAM};
use winapi::um::processthreadsapi::GetCurrentThreadId;
use winapi::um::winuser::{
    CallNextHookEx, GetAsyncKeyState, GetForegroundWindow, GetMessageW, PostThreadMessageW,
    SendInput, SetWindowsHookExW, UnhookWindowsHookEx, INPUT, INPUT_KEYBOARD, KBDLLHOOKSTRUCT,
    KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, LLKHF_EXTENDED, MSG, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LCONTROL, VK_LEFT, VK_LWIN, VK_MENU, VK_RCONTROL,
    VK_RETURN, VK_RIGHT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use super::NAV_EVENT;

/// 剪贴板窗口显示时直接打字：前端收到此事件后聚焦搜索框。
const TYPE_TO_SEARCH_EVENT: &str = "clipboard://type-to-search";
/// 本模块补发按键时打的标记，钩子见到后直接放行，避免自己拦自己。
const INJECT_TAG: usize = 0x5749_4E50;

/// 打字转搜索的过渡状态：是否正在切换焦点 + 切换期间按下的键（vk, scan, extended）。
struct TypeToSearch {
    active: bool,
    keys: Vec<(u16, u16, bool)>,
}

fn type_to_search() -> &'static Mutex<TypeToSearch> {
    static STATE: OnceLock<Mutex<TypeToSearch>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(TypeToSearch {
            active: false,
            keys: Vec::new(),
        })
    })
}

/// 可打印字符键：字母、数字、小键盘数字与运算符、标点（空格留给预览）。
fn is_printable_key(vk: u32) -> bool {
    matches!(vk, 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2)
}

fn key_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16) & 0x8000 != 0 }
}

/// 聚焦搜索框后把切换期间按下的键原样补发，交给已获得焦点的搜索框（含输入法）处理。
fn run_type_to_search() {
    let Some(app) = APP_HANDLE.get() else {
        let mut state = type_to_search().lock().expect("type to search poisoned");
        state.active = false;
        state.keys.clear();
        return;
    };

    let clipboard_hwnd = {
        use tauri::Manager;
        app.get_webview_window(crate::window::CLIPBOARD_WINDOW_LABEL)
            .and_then(|window| window.hwnd().ok())
            .map(|hwnd| hwnd.0 as isize)
    };

    if let Err(err) = app.emit(TYPE_TO_SEARCH_EVENT, ()) {
        log::warn!("emit type-to-search failed: {err:?}");
    }

    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(800);
    let focused = loop {
        let foreground = unsafe { GetForegroundWindow() } as isize;
        if clipboard_hwnd.is_some_and(|hwnd| hwnd == foreground) {
            break true;
        }
        if std::time::Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    // 给 WebView 一点时间把键盘焦点落到输入框上。
    std::thread::sleep(std::time::Duration::from_millis(40));

    let keys = {
        let mut state = type_to_search().lock().expect("type to search poisoned");
        state.active = false;
        std::mem::take(&mut state.keys)
    };

    if !focused {
        log::warn!("type-to-search: clipboard window did not take focus; dropped {} key(s)", keys.len());
        return;
    }

    let mut inputs: Vec<INPUT> = Vec::with_capacity(keys.len() * 2);
    for (vk, scan, extended) in keys {
        for up in [false, true] {
            let mut input: INPUT = unsafe { std::mem::zeroed() };
            input.type_ = INPUT_KEYBOARD;
            let mut flags = 0;
            if extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if up {
                flags |= KEYEVENTF_KEYUP;
            }
            unsafe {
                *input.u.ki_mut() = KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: INJECT_TAG,
                };
            }
            inputs.push(input);
        }
    }
    if inputs.is_empty() {
        return;
    }
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_mut_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    if sent as usize != inputs.len() {
        log::warn!("type-to-search: SendInput injected {sent}/{}", inputs.len());
    }
}

static NAV_ENABLED: AtomicBool = AtomicBool::new(false);
static HOOK_THREAD_ID: Mutex<Option<u32>> = Mutex::new(None);
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

fn consumed_keys() -> &'static Mutex<HashSet<u32>> {
    static SET: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

/// 仅放行当前前端需要的 Ctrl 快捷键：C、D、F、K、M、N、O、P、Q、T、Enter、Backspace、Delete、逗号与数字 0-9。
fn ctrl_shortcut_key(vk: u32) -> Option<String> {
    match vk as i32 {
        0x43 => Some("c".to_string()),
        0x44 => Some("d".to_string()),
        0x46 => Some("f".to_string()),
        0x4B => Some("k".to_string()),
        0x4D => Some("m".to_string()),
        0x4E => Some("n".to_string()),
        0x4F => Some("o".to_string()),
        0x50 => Some("p".to_string()),
        0x51 => Some("q".to_string()),
        0x54 => Some("t".to_string()),
        0xBC => Some(",".to_string()),
        0x30..=0x39 => Some(((vk as u8) as char).to_string()),
        VK_RETURN => Some("Enter".to_string()),
        VK_BACK => Some("Backspace".to_string()),
        VK_DELETE => Some("Delete".to_string()),
        _ => None,
    }
}

fn nav_key(vk: u32) -> Option<&'static str> {
    match vk as i32 {
        VK_LEFT => Some("ArrowLeft"),
        VK_RIGHT => Some("ArrowRight"),
        VK_UP => Some("ArrowUp"),
        VK_DOWN => Some("ArrowDown"),
        VK_RETURN => Some("Enter"),
        VK_ESCAPE => Some("Escape"),
        VK_TAB => Some("Tab"),
        _ => None,
    }
}

/// 预览按键需要 keydown / keyup 配对发送，供前端按住显示、松开关闭。
fn preview_key(vk: u32) -> Option<&'static str> {
    match vk as i32 {
        VK_SPACE => Some(" "),
        _ => None,
    }
}

pub fn enable_navigation_keys(app: &AppHandle) {
    let _ = APP_HANDLE.set(app.clone());
    NAV_ENABLED.store(true, Ordering::Relaxed);

    // 已有钩子线程时不再起新线程；NAV_ENABLED 的恢复就够了。
    if HOOK_THREAD_ID
        .lock()
        .expect("hook thread id poisoned")
        .is_some()
    {
        return;
    }

    std::thread::spawn(|| unsafe {
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), null_mut(), 0);
        if hook.is_null() {
            log::error!("SetWindowsHookExW failed");
            return;
        }

        *HOOK_THREAD_ID.lock().expect("hook thread id poisoned") = Some(GetCurrentThreadId());

        let mut msg: MSG = std::mem::zeroed();
        // GetMessageW 收到 WM_QUIT 返回 0 → 消息泵自然退出。
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {}

        UnhookWindowsHookEx(hook);
        *HOOK_THREAD_ID.lock().expect("hook thread id poisoned") = None;
        consumed_keys()
            .lock()
            .expect("consumed keys poisoned")
            .clear();
    });
}

pub fn disable_navigation_keys() {
    NAV_ENABLED.store(false, Ordering::Relaxed);

    // 隐藏窗口时主动通知前端 Ctrl 已松开：隐藏后钩子线程随即退出，
    // 此后真实的 Ctrl keyup 不会再被捕获，否则前端会残留"Ctrl 按下"状态。
    if let Some(app) = APP_HANDLE.get() {
        if let Err(err) = app.emit(
            NAV_EVENT,
            json!({ "type": "keyup", "key": "Control", "ctrlKey": false }),
        ) {
            log::warn!("emit nav event failed: {err:?}");
        }
    }

    let tid = HOOK_THREAD_ID
        .lock()
        .expect("hook thread id poisoned")
        .take();
    if let Some(tid) = tid {
        unsafe {
            PostThreadMessageW(tid, WM_QUIT, 0, 0);
        }
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 || !NAV_ENABLED.load(Ordering::Relaxed) {
        return CallNextHookEx(null_mut(), code, wparam, lparam);
    }

    let kbd = &*(lparam as *const KBDLLHOOKSTRUCT);
    if kbd.dwExtraInfo == INJECT_TAG {
        return CallNextHookEx(null_mut(), code, wparam, lparam);
    }
    let vk = kbd.vkCode;
    let msg = wparam as UINT;
    let ctrl_down = (GetAsyncKeyState(VK_CONTROL) as u16) & 0x8000 != 0;

    let is_ctrl = matches!(vk as i32, VK_CONTROL | VK_LCONTROL | VK_RCONTROL);

    if is_ctrl {
        if let Some(app) = APP_HANDLE.get() {
            let event_type = if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                Some("keydown")
            } else if msg == WM_KEYUP || msg == WM_SYSKEYUP {
                Some("keyup")
            } else {
                None
            };

            if let Some(event_type) = event_type {
                if let Err(err) = app.emit(
                    NAV_EVENT,
                    json!({ "type": event_type, "key": "Control", "ctrlKey": event_type == "keydown" }),
                ) {
                    log::warn!("emit nav event failed: {err:?}");
                }
            }
        }

        // Ctrl 状态只用于前端展示与组合键识别，不在此处吞键，避免影响系统行为。
        return CallNextHookEx(null_mut(), code, wparam, lparam);
    }

    // 直接打字 → 转给搜索框：吞掉这个键，聚焦搜索框后再补发。
    if msg == WM_KEYDOWN
        && is_printable_key(vk)
        && !ctrl_down
        && !key_down(VK_MENU)
        && !key_down(VK_LWIN)
        && !key_down(VK_RWIN)
    {
        let start = {
            let mut state = type_to_search().lock().expect("type to search poisoned");
            state.keys.push((
                vk as u16,
                kbd.scanCode as u16,
                kbd.flags & LLKHF_EXTENDED != 0,
            ));
            let start = !state.active;
            state.active = true;
            start
        };
        consumed_keys()
            .lock()
            .expect("consumed keys poisoned")
            .insert(vk);
        if start {
            std::thread::spawn(run_type_to_search);
        }
        return 1;
    }

    let nav_key = nav_key(vk);
    let preview_key = preview_key(vk);
    let shortcut_key = if ctrl_down {
        ctrl_shortcut_key(vk)
    } else {
        None
    };

    if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
        if let Some(shortcut_key) = shortcut_key {
            if let Some(app) = APP_HANDLE.get() {
                if let Err(err) = app.emit(
                    NAV_EVENT,
                    json!({ "type": "keydown", "key": shortcut_key, "ctrlKey": true }),
                ) {
                    log::warn!("emit nav event failed: {err:?}");
                }
            }

            consumed_keys()
                .lock()
                .expect("consumed keys poisoned")
                .insert(vk);
            return 1;
        }

        if let Some(preview_key) = preview_key {
            let mut consumed = consumed_keys().lock().expect("consumed keys poisoned");
            if consumed.contains(&vk) {
                return 1;
            }

            consumed.insert(vk);
            drop(consumed);

            if let Some(app) = APP_HANDLE.get() {
                if let Err(err) = app.emit(
                    NAV_EVENT,
                    json!({ "type": "keydown", "key": preview_key, "code": "Space" }),
                ) {
                    log::warn!("emit nav event failed: {err:?}");
                }
            }

            return 1;
        }

        if let Some(nav_key) = nav_key {
            if let Some(app) = APP_HANDLE.get() {
                let shift_down = if nav_key == "Tab" {
                    (GetAsyncKeyState(VK_SHIFT) as u16) & 0x8000 != 0
                } else {
                    false
                };

                if let Err(err) = app.emit(
                    NAV_EVENT,
                    json!({ "type": "keydown", "key": nav_key, "shiftKey": shift_down }),
                ) {
                    log::warn!("emit nav event failed: {err:?}");
                }
            }
            // 记下 KEYDOWN 的 VK，配对的 KEYUP 也要吞——
            // 否则背后被聚焦的应用会收到孤立 KEYUP，造成奇怪行为。
            consumed_keys()
                .lock()
                .expect("consumed keys poisoned")
                .insert(vk);
            return 1;
        }
    } else if msg == WM_KEYUP || msg == WM_SYSKEYUP {
        if let Some(preview_key) = preview_key {
            if consumed_keys()
                .lock()
                .expect("consumed keys poisoned")
                .remove(&vk)
            {
                if let Some(app) = APP_HANDLE.get() {
                    if let Err(err) = app.emit(
                        NAV_EVENT,
                        json!({ "type": "keyup", "key": preview_key, "code": "Space" }),
                    ) {
                        log::warn!("emit nav event failed: {err:?}");
                    }
                }

                return 1;
            }
        }

        if consumed_keys()
            .lock()
            .expect("consumed keys poisoned")
            .remove(&vk)
        {
            return 1;
        }
    }

    CallNextHookEx(null_mut(), code, wparam, lparam)
}
