//! 「这次剪贴板变更来自哪个应用」的探测：在剪贴板事件回调里调用，
//! 返回稳定 id（macOS bundle id / Windows exe 绝对路径）、显示名、可选的 icon PNG 字节。
//!
//! 必须**同步**在监听回调一发生时立即抓——延后到 await 之后再问，前台应用很可能已经切走。
//! 探测失败（无前台应用 / 自身复制 / 平台 API 错误）一律返回 `None`，不阻断入库。
//!
//! 平台 API：macOS 走 `NSWorkspace.frontmostApplication`，Windows 走 `GetForegroundWindow`
//! + `QueryFullProcessImageNameW`。图标统一交给 `crate::clipboard::icon` 跨平台抽取。

use crate::db::models::Platform;

#[derive(Debug, Clone)]
pub struct FrontmostApp {
    /// 稳定主键。macOS = bundle id（如 `com.apple.Safari`），Windows = exe 绝对路径。
    pub id: String,
    /// 显示名（localizedName / FileDescription / exe stem 的优先回落）。
    pub name: String,
    pub platform: Platform,
    /// 应用图标的 PNG 字节；提取失败则 `None`。
    pub icon_png: Option<Vec<u8>>,
}

/// 这次剪贴板内容是否来自远程电脑（主控或被控都算）：
/// 剪贴板所有者进程或当前前台进程是远程桌面 / 远程控制 / 虚拟机客户端时返回命中的进程名。
/// 命中时整条内容不读取、不入库、不写历史。
pub fn remote_origin() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        windows::remote_origin()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// 远程桌面、远程控制、虚拟机相关进程（小写文件名）。这些进程写入的剪贴板内容来自另一台电脑。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const REMOTE_PROCESSES: &[&str] = &[
    // Windows 远程桌面：主控端客户端、被控端剪贴板同步进程、管理工具
    "mstsc.exe",
    "msrdc.exe",
    "msrdcw.exe",
    "rdpclip.exe",
    "rdcman.exe",
    "mremoteng.exe",
    "royalts.exe",
    "quickassist.exe",
    // 国内常用远程控制
    "todesk.exe",
    "todesk_service.exe",
    "todesk_session.exe",
    "sunloginclient.exe",
    "sunloginremote.exe",
    "sunloginservice.exe",
    "uuremote.exe",
    // 国际常用远程控制
    "anydesk.exe",
    "teamviewer.exe",
    "teamviewer_desktop.exe",
    "tv_w32.exe",
    "tv_x64.exe",
    "rustdesk.exe",
    "parsecd.exe",
    "remoting_host.exe",
    "remoting_desktop.exe",
    "strwinclt.exe",
    "srserver.exe",
    "srmanager.exe",
    "ultraviewer_desktop.exe",
    "ultraviewer_service.exe",
    // VNC
    "vncviewer.exe",
    "tvnviewer.exe",
    "tvnserver.exe",
    "winvnc.exe",
    "vncserver.exe",
    // 虚拟机（宿主机 ↔ 虚拟机剪贴板共享）
    "vmconnect.exe",
    "vmware.exe",
    "vmware-vmx.exe",
    "vmtoolsd.exe",
    "virtualboxvm.exe",
    "vboxtray.exe",
    "prl_cc.exe",
];

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_remote_process(exe_path: &str) -> bool {
    let name = exe_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe_path)
        .to_ascii_lowercase();
    REMOTE_PROCESSES.contains(&name.as_str())
}

/// 探测当前前台应用。失败不报错，只在 trace 级别记日志（监听回调高频，避免噪声）。
pub fn detect_frontmost() -> Option<FrontmostApp> {
    #[cfg(target_os = "macos")]
    {
        macos::detect()
    }
    #[cfg(target_os = "windows")]
    {
        windows::detect()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{FrontmostApp, Platform};
    use crate::clipboard::icon;

    use std::path::PathBuf;

    use objc2::msg_send;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2_app_kit::{NSRunningApplication, NSWorkspace};
    use objc2_foundation::{NSString, NSURL};

    pub(super) fn detect() -> Option<FrontmostApp> {
        autoreleasepool(|_| {
            let workspace = NSWorkspace::sharedWorkspace();
            let app = workspace.frontmostApplication()?;

            // 没 bundle id 的进程（命令行子进程等）不入表，避免主键不稳定。
            let id = app.bundleIdentifier().map(|s| s.to_string())?;
            let name = app
                .localizedName()
                .map(|s| s.to_string())
                .unwrap_or_else(|| id.clone());

            let icon_png =
                unsafe { bundle_path(&app) }.and_then(|path| icon::icon_png(&path, None));

            Some(FrontmostApp {
                id,
                name,
                platform: Platform::Macos,
                icon_png,
            })
        })
    }

    /// 通过 NSRunningApplication.bundleURL 拿到 .app 路径。objc2-app-kit 当前 feature 没生成
    /// 该 getter，只能 msg_send!；返回 NSURL 后用 path 取 NSString → Rust String。
    unsafe fn bundle_path(app: &NSRunningApplication) -> Option<PathBuf> {
        let url: Option<Retained<NSURL>> = msg_send![app, bundleURL];
        let url = url?;
        let path: Option<Retained<NSString>> = msg_send![&*url, path];
        Some(PathBuf::from(path?.to_string()))
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::{FrontmostApp, Platform};
    use crate::clipboard::icon;

    use std::path::Path;

    use winapi::shared::minwindef::{DWORD, FALSE};
    use winapi::shared::windef::HWND;
    use winapi::um::handleapi::CloseHandle;
    use winapi::um::processthreadsapi::OpenProcess;
    use winapi::um::winbase::QueryFullProcessImageNameW;
    use winapi::um::winnt::PROCESS_QUERY_LIMITED_INFORMATION;
    use winapi::um::winuser::{GetForegroundWindow, GetWindowThreadProcessId};

    pub(super) fn detect() -> Option<FrontmostApp> {
        let exe_path = unsafe { foreground_exe_path() }?;
        // 自身写回事件依赖 WritebackGuard 的 content_hash 判定，这里不过滤自身——
        // 与 macOS 行为一致：哪怕拿到的是 EcoPaste 自己，guard 也会在下游 short-circuit。
        let name = Path::new(&exe_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&exe_path)
            .to_owned();
        let icon_png = icon::icon_png(Path::new(&exe_path), None);

        Some(FrontmostApp {
            id: exe_path,
            name,
            platform: Platform::Windows,
            icon_png,
        })
    }

    pub(super) fn remote_origin() -> Option<String> {
        use winapi::um::winuser::GetClipboardOwner;
        let owner = unsafe { exe_path_of_window(GetClipboardOwner()) };
        let foreground = unsafe { foreground_exe_path() };
        [owner, foreground]
            .into_iter()
            .flatten()
            .find(|path| super::is_remote_process(path))
            .map(|path| {
                Path::new(&path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&path)
                    .to_owned()
            })
    }

    unsafe fn foreground_exe_path() -> Option<String> {
        exe_path_of_window(GetForegroundWindow())
    }

    unsafe fn exe_path_of_window(hwnd: HWND) -> Option<String> {
        if hwnd.is_null() {
            return None;
        }
        let mut pid: DWORD = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return None;
        }
        // PROCESS_QUERY_LIMITED_INFORMATION 足够 QueryFullProcessImageNameW，且不需要管理员权限。
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
        if handle.is_null() {
            return None;
        }

        let mut buf = [0u16; 1024];
        let mut size: DWORD = buf.len() as DWORD;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
        CloseHandle(handle);

        if ok == 0 || size == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..size as usize]))
    }
}
