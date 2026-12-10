//! WinV-plus 守护任务。
//!
//! 「开机启动」开着时，在 Windows 任务计划里登记一条每 5 分钟运行一次的任务：
//! `WinV-plus.exe --watchdog`。被守护任务拉起的进程会在 `main()` 最开头（加载任何界面之前）
//! 做两项检查，满足任一就立刻退出，几乎不占资源：
//!   1. 程序已在运行（单实例插件持有的命名互斥量存在）；
//!   2. 用户刚从托盘「退出应用」主动退出（`data\state\user-exited` 标记存在）。
//!
//! 都不满足时才正常、安静地启动（不弹设置窗口，等同开机自启）。
//!
//! 主动退出标记会在下次「非守护」启动（手动双击或开机自启）时清除。

use std::path::PathBuf;

/// 守护任务启动时带的参数。
pub const WATCHDOG_ARG: &str = "--watchdog";

/// 任务计划里的任务名（用 ASCII，避免不同代码页下乱码）。
pub const TASK_NAME: &str = "Winplus Watchdog";
/// 改名前（WinV-plus）的守护任务名，启动时顺手删掉。
pub const LEGACY_TASK_NAME: &str = "WinV-plus Watchdog";

/// 与 tauri.conf / tauri.windows.conf 中的 identifier 保持一致。
const APP_IDENTIFIER: &str = "com.winplus.app";

/// 守护检查间隔（分钟）。
const INTERVAL_MINUTES: u32 = 5;

pub fn launched_by_watchdog() -> bool {
    std::env::args().any(|arg| arg == WATCHDOG_ARG)
}

fn user_exit_flag() -> PathBuf {
    crate::core::paths::portable_root()
        .join("data")
        .join("state")
        .join("user-exited")
}

/// 托盘「退出应用」时调用：在下次手动启动/开机前，守护不再拉起程序。
pub fn mark_user_exit() {
    let flag = user_exit_flag();
    if let Some(parent) = flag.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(err) = std::fs::write(&flag, b"1") {
        log::warn!("watchdog: write user-exit flag failed: {err}");
    }
}

/// 非守护启动时调用：清除主动退出标记。
pub fn clear_user_exit() {
    let flag = user_exit_flag();
    if flag.exists() {
        let _ = std::fs::remove_file(flag);
    }
}

/// `main()` 最开头调用；返回 `true` 表示本进程应立即退出。
pub fn should_exit_early() -> bool {
    if !launched_by_watchdog() {
        return false;
    }
    if user_exit_flag().exists() {
        return true;
    }
    is_already_running()
}

#[cfg(target_os = "windows")]
fn is_already_running() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

    // tauri-plugin-single-instance 在 Windows 上持有名为 `{identifier}-sim` 的互斥量。
    let name: Vec<u16> = format!("{APP_IDENTIFIER}-sim")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) } {
        Ok(handle) => {
            let _ = unsafe { CloseHandle(handle) };
            true
        }
        Err(_) => false,
    }
}

#[cfg(not(target_os = "windows"))]
fn is_already_running() -> bool {
    false
}

/// 改名（WinV-plus → Winplus）后，删掉旧名字留下的守护任务和开机启动项。只做一次。
pub fn cleanup_legacy() {
    #[cfg(target_os = "windows")]
    {
        let marker = crate::core::paths::portable_root()
            .join("data")
            .join("state")
            .join("legacy-cleaned");
        if marker.exists() {
            return;
        }
        let _ = schtasks(&["/Delete", "/F", "/TN", LEGACY_TASK_NAME]);
        let hkcu = windows_registry::CURRENT_USER;
        for key in [
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
        ] {
            if let Ok(k) = hkcu.options().read().write().open(key) {
                let _ = k.remove_value("WinV-plus");
            }
        }
        if let Some(dir) = marker.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&marker, b"1");
        log::info!("legacy: removed old WinV-plus task / startup entries");
    }
}

/// 与「开机启动」开关同步：开 → 创建/更新任务；关 → 删除任务。
pub fn sync(enabled: bool) {
    #[cfg(target_os = "windows")]
    {
        let result = if enabled {
            create_task()
        } else {
            delete_task()
        };
        if let Err(err) = result {
            log::warn!("watchdog: sync(enabled={enabled}) failed: {err}");
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enabled;
    }
}

#[cfg(target_os = "windows")]
fn schtasks(args: &[&str]) -> std::io::Result<std::process::Output> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("schtasks")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
}

#[cfg(target_os = "windows")]
fn create_task() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|err| err.to_string())?;
    let action = format!("\"{}\" {WATCHDOG_ARG}", exe.display());
    let interval = INTERVAL_MINUTES.to_string();
    let output = schtasks(&[
        "/Create", "/F", "/TN", TASK_NAME, "/TR", &action, "/SC", "MINUTE", "/MO", &interval,
        "/RL", "LIMITED",
    ])
    .map_err(|err| err.to_string())?;
    if output.status.success() {
        log::info!("watchdog: task ensured ({action}, every {INTERVAL_MINUTES} min)");
        Ok(())
    } else {
        Err(format!(
            "schtasks /Create exit {:?}: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(target_os = "windows")]
fn delete_task() -> Result<(), String> {
    let output = schtasks(&["/Delete", "/F", "/TN", TASK_NAME]).map_err(|err| err.to_string())?;
    if output.status.success() {
        log::info!("watchdog: task removed");
    }
    // 任务本来就不存在时 schtasks 也会返回失败，忽略即可。
    Ok(())
}
