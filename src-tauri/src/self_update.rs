//! Winplus 自更新（设置页「检查更新」按钮）。
//!
//! 流程：
//! 1. 读公开仓库最新 Release 里的 `latest.json`（版本号、更新说明、下载地址、大小、SHA-256）；
//! 2. 版本比当前新时，下载 `Winplus.exe` 到程序目录的 `Winplus.new.exe`，校验大小 + SHA-256 + PE 头；
//! 3. 把正在运行的 exe 改名为 `Winplus.old.exe`（Windows 允许给运行中的 exe 改名），新文件放到原位置；
//! 4. 用 `--wait-pid <旧进程>` 启动新 exe 后退出；新进程等旧进程完全退出后再初始化（避开单实例拦截），
//!    启动成功后才删除 `Winplus.old.exe`。任何一步失败都把文件改回去，旧版本继续可用；
//!    新版本如果启动失败（例如数据库打不开），也会自动换回旧版本并重新打开。
//!
//! 网络请求走系统 WinHTTP（系统证书 + 系统代理），不引入额外 HTTP/TLS 依赖。

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::core::{AppError, Result};

/// 最新版本清单的固定下载地址（GitHub 会重定向到最新 Release 的同名附件）。
pub const LATEST_MANIFEST_URL: &str =
    "https://github.com/Q8CEHN/Winplus/releases/latest/download/latest.json";
/// 下载地址只接受这个前缀，防止清单被改成指向别处。
const ALLOWED_DOWNLOAD_PREFIX: &str = "https://github.com/Q8CEHN/Winplus/releases/download/";
const PROGRESS_EVENT: &str = "update://progress";
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_EXE_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
    url: String,
    sha256: String,
    size: u64,
}

#[derive(Default)]
pub struct SelfUpdateState {
    pending: std::sync::Mutex<Option<Manifest>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub current_version: String,
    pub latest_version: String,
    pub available: bool,
    pub notes: Option<String>,
    pub pub_date: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    downloaded: u64,
    total: u64,
}

fn err(message: impl Into<String>) -> AppError {
    AppError::Other(anyhow::anyhow!(message.into()))
}

pub fn init(app: &AppHandle) {
    app.manage(SelfUpdateState::default());
}

fn launched_by_update() -> bool {
    std::env::args().any(|a| a == "--wait-pid")
}

/// 启动流程全部成功后调用：删掉更新留下的旧版本文件。
pub fn confirm_started() {
    cleanup_previous_version();
}

/// 启动失败时调用：如果这次是更新后第一次启动、旧版本还在，就换回旧版本并重新打开它。
pub fn rollback_after_failed_start(reason: &str) {
    if !launched_by_update() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent().map(|d| d.to_path_buf()) else {
        return;
    };
    let old_path = dir.join("Winplus.old.exe");
    let new_path = dir.join("Winplus.new.exe");
    if !old_path.exists() {
        return;
    }
    log::error!("self update: new version failed to start ({reason}); rolling back");
    let _ = std::fs::remove_file(&new_path);
    if let Err(e) = std::fs::rename(&exe, &new_path) {
        log::error!("self update: rollback failed, cannot move new version aside: {e}");
        return;
    }
    if let Err(e) = std::fs::rename(&old_path, &exe) {
        log::error!("self update: rollback failed, cannot restore old version: {e}");
        let _ = std::fs::rename(&new_path, &exe);
        return;
    }
    match std::process::Command::new(&exe)
        .arg("--wait-pid")
        .arg(std::process::id().to_string())
        .current_dir(&dir)
        .spawn()
    {
        Ok(_) => log::warn!("self update: previous version restored and restarted"),
        Err(e) => log::error!("self update: previous version restored but not started: {e}"),
    }
}

/// 检查更新：拉取清单并与当前版本比较；有新版本时记下清单供 `install` 使用。
pub async fn check(app: &AppHandle) -> Result<UpdateCheck> {
    let current = app.package_info().version.clone();
    let manifest = tauri::async_runtime::spawn_blocking(fetch_manifest)
        .await
        .map_err(|e| err(format!("检查更新失败：{e}")))??;

    let latest = semver::Version::parse(manifest.version.trim_start_matches('v'))
        .map_err(|_| err(format!("版本号格式不对：{}", manifest.version)))?;
    let current_semver =
        semver::Version::parse(&current.to_string()).map_err(|_| err("当前版本号无法识别"))?;
    let available = latest > current_semver;

    let result = UpdateCheck {
        current_version: current.to_string(),
        latest_version: latest.to_string(),
        available,
        notes: manifest.notes.clone(),
        pub_date: manifest.pub_date.clone(),
    };
    let state = app.state::<SelfUpdateState>();
    *state.pending.lock().expect("update state poisoned") = available.then_some(manifest);
    Ok(result)
}

/// 下载、校验、替换并重启。成功时当前进程随即退出，不会返回。
pub async fn install(app: &AppHandle) -> Result<()> {
    let manifest = app
        .state::<SelfUpdateState>()
        .pending
        .lock()
        .expect("update state poisoned")
        .clone()
        .ok_or_else(|| err("请先检查更新"))?;

    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || download_and_swap(&handle, &manifest))
        .await
        .map_err(|e| err(format!("更新失败：{e}")))??;

    log::info!("self update: new version in place, restarting");
    app.exit(0);
    Ok(())
}

fn fetch_manifest() -> Result<Manifest> {
    let mut body = Vec::new();
    platform::http_get(LATEST_MANIFEST_URL, |chunk, _| {
        body.extend_from_slice(chunk);
        if body.len() > MAX_MANIFEST_BYTES {
            return Err(err("版本清单过大"));
        }
        Ok(())
    })?;
    let manifest: Manifest =
        serde_json::from_slice(&body).map_err(|e| err(format!("版本清单格式错误：{e}")))?;
    if !manifest.url.starts_with(ALLOWED_DOWNLOAD_PREFIX) {
        return Err(err("下载地址不在 Winplus 官方发布页，已拒绝"));
    }
    if manifest.size == 0 || manifest.size > MAX_EXE_BYTES {
        return Err(err("新版本文件大小异常"));
    }
    if manifest.sha256.len() != 64 || !manifest.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(err("新版本校验值格式错误"));
    }
    Ok(manifest)
}

fn download_and_swap(app: &AppHandle, manifest: &Manifest) -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::io::Write;

    let exe = std::env::current_exe().map_err(|e| err(format!("找不到当前程序：{e}")))?;
    let dir = exe
        .parent()
        .ok_or_else(|| err("找不到程序所在文件夹"))?
        .to_path_buf();
    let new_path = dir.join("Winplus.new.exe");
    let old_path = dir.join("Winplus.old.exe");

    // 1) 下载到临时文件，边下边算 SHA-256，并汇报进度。
    let mut file = std::fs::File::create(&new_path)
        .map_err(|e| err(format!("无法写入程序文件夹（{}）：{e}", dir.display())))?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_emit = std::time::Instant::now();
    let total = manifest.size;
    let download = platform::http_get(&manifest.url, |chunk, _| {
        downloaded += chunk.len() as u64;
        if downloaded > total {
            return Err(err("下载内容比预期大，已中止"));
        }
        hasher.update(chunk);
        file.write_all(chunk)
            .map_err(|e| err(format!("写入新版本失败：{e}")))?;
        if last_emit.elapsed().as_millis() >= 150 {
            last_emit = std::time::Instant::now();
            let _ = app.emit(PROGRESS_EVENT, Progress { downloaded, total });
        }
        Ok(())
    });
    drop(file);
    let cleanup_new = || {
        let _ = std::fs::remove_file(&new_path);
    };
    if let Err(error) = download {
        cleanup_new();
        return Err(error);
    }
    let _ = app.emit(PROGRESS_EVENT, Progress { downloaded, total });

    // 2) 校验：大小、SHA-256、PE 文件头。
    if downloaded != total {
        cleanup_new();
        return Err(err(format!("下载不完整（{downloaded}/{total} 字节）")));
    }
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if !digest.eq_ignore_ascii_case(&manifest.sha256) {
        cleanup_new();
        return Err(err("新版本校验失败（SHA-256 不一致），已删除下载的文件"));
    }
    let mut head = [0u8; 2];
    let is_pe = std::fs::File::open(&new_path)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
        .map(|_| &head == b"MZ")
        .unwrap_or(false);
    if !is_pe {
        cleanup_new();
        return Err(err("下载的文件不是 Windows 程序，已删除"));
    }

    // 3) 原地替换：运行中的 exe 先改名让位，失败时全部改回。
    let _ = std::fs::remove_file(&old_path);
    std::fs::rename(&exe, &old_path).map_err(|e| {
        cleanup_new();
        err(format!("无法替换当前程序：{e}"))
    })?;
    if let Err(e) = std::fs::rename(&new_path, &exe) {
        let _ = std::fs::rename(&old_path, &exe);
        cleanup_new();
        return Err(err(format!("无法放入新版本：{e}")));
    }

    // 4) 启动新版本（等当前进程退出后再初始化），失败则回滚到旧版本。
    let spawned = std::process::Command::new(&exe)
        .arg("--wait-pid")
        .arg(std::process::id().to_string())
        .current_dir(&dir)
        .spawn();
    if let Err(e) = spawned {
        let _ = std::fs::rename(&exe, &new_path);
        let _ = std::fs::rename(&old_path, &exe);
        cleanup_new();
        return Err(err(format!("新版本启动失败，已恢复旧版本：{e}")));
    }
    Ok(())
}

/// 启动参数里带 `--wait-pid <pid>` 时（由更新流程拉起），先等旧进程退出再继续，最多等 20 秒。
pub fn wait_for_previous_instance() {
    let args: Vec<String> = std::env::args().collect();
    let Some(index) = args.iter().position(|a| a == "--wait-pid") else {
        return;
    };
    let Some(pid) = args.get(index + 1).and_then(|p| p.parse::<u32>().ok()) else {
        return;
    };
    platform::wait_for_process_exit(pid, 20_000);
}

/// 更新后启动时删掉旧版本文件（旧进程可能还没完全释放，后台重试几次）。
fn cleanup_previous_version() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };
    let old_path = dir.join("Winplus.old.exe");
    let new_path = dir.join("Winplus.new.exe");
    if !old_path.exists() && !new_path.exists() {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..20 {
            let _ = std::fs::remove_file(&new_path);
            if !old_path.exists() || std::fs::remove_file(&old_path).is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        log::warn!("self update: could not remove {}", old_path.display());
    });
}

#[cfg(target_os = "windows")]
mod platform {
    use super::err;
    use crate::core::Result;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::Networking::WinHttp::*;
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    struct Handle(*mut core::ffi::c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn split_https(url: &str) -> Result<(String, String)> {
        let rest = url
            .strip_prefix("https://")
            .ok_or_else(|| err("只支持 https 地址"))?;
        let (host, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        if host.is_empty() {
            return Err(err("下载地址无效"));
        }
        Ok((host.to_owned(), path.to_owned()))
    }

    /// GET 一个 https 地址，按块回调（自动跟随重定向、使用系统代理与证书）。
    pub fn http_get(
        url: &str,
        mut on_chunk: impl FnMut(&[u8], Option<u64>) -> Result<()>,
    ) -> Result<()> {
        let (host, path) = split_https(url)?;
        unsafe {
            let session = Handle(WinHttpOpen(
                &HSTRING::from("Winplus-Updater"),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ));
            if session.0.is_null() {
                return Err(err("无法初始化网络连接"));
            }
            let _ = WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 60_000);
            let connect = Handle(WinHttpConnect(
                session.0,
                &HSTRING::from(host.as_str()),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ));
            if connect.0.is_null() {
                return Err(err("无法连接 GitHub"));
            }
            let request = Handle(WinHttpOpenRequest(
                connect.0,
                &HSTRING::from("GET"),
                &HSTRING::from(path.as_str()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ));
            if request.0.is_null() {
                return Err(err("无法创建网络请求"));
            }
            WinHttpSendRequest(request.0, None, None, 0, 0, 0)
                .map_err(|e| err(format!("连接 GitHub 失败（请检查网络或代理）：{e}")))?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut())
                .map_err(|e| err(format!("GitHub 没有响应：{e}")))?;

            let mut status: u32 = 0;
            let mut len = std::mem::size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut core::ffi::c_void),
                &mut len,
                std::ptr::null_mut(),
            )
            .map_err(|e| err(format!("读取响应失败：{e}")))?;
            if status == 404 {
                return Err(err("还没有可用的发布版本"));
            }
            if status != 200 {
                return Err(err(format!("下载失败（HTTP {status}）")));
            }

            let mut content_length: u32 = 0;
            let mut len = std::mem::size_of::<u32>() as u32;
            let total = WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut content_length as *mut u32 as *mut core::ffi::c_void),
                &mut len,
                std::ptr::null_mut(),
            )
            .ok()
            .map(|_| u64::from(content_length));

            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let mut read: u32 = 0;
                WinHttpReadData(
                    request.0,
                    buf.as_mut_ptr() as *mut core::ffi::c_void,
                    buf.len() as u32,
                    &mut read,
                )
                .map_err(|e| err(format!("下载中断：{e}")))?;
                if read == 0 {
                    break;
                }
                on_chunk(&buf[..read as usize], total)?;
            }
        }
        Ok(())
    }

    pub fn wait_for_process_exit(pid: u32, timeout_ms: u32) {
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                let result = WaitForSingleObject(handle, timeout_ms);
                if result != WAIT_OBJECT_0 {
                    log::warn!("self update: previous instance {pid} still running after wait");
                }
                let _ = CloseHandle(handle);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use super::err;
    use crate::core::Result;

    pub fn http_get(
        _url: &str,
        _on_chunk: impl FnMut(&[u8], Option<u64>) -> Result<()>,
    ) -> Result<()> {
        Err(err("此平台不支持在线更新"))
    }

    pub fn wait_for_process_exit(_pid: u32, _timeout_ms: u32) {}
}
