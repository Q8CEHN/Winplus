use tauri::AppHandle;

use crate::core::Result;
use crate::update::{self, AppUpdateStatus, UpdateMetadata};
use crate::window;

#[tauri::command]
pub async fn get_update_status(app: AppHandle) -> AppUpdateStatus {
    update::status(&app).await
}

#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<AppUpdateStatus> {
    update::check(&app, update::CheckMode::Manual).await
}

#[tauri::command]
pub async fn download_update(app: AppHandle, version: String) -> Result<UpdateMetadata> {
    update::download(&app, version).await
}

#[tauri::command]
pub async fn install_update(app: AppHandle, version: String) -> Result<()> {
    update::install(&app, version)
}

#[tauri::command]
pub async fn skip_update_version(app: AppHandle, version: String) -> Result<AppUpdateStatus> {
    update::skip(&app, version)
}

#[tauri::command]
pub async fn open_update_window(app: AppHandle) -> Result<()> {
    window::show_window(&app, window::UPDATE_WINDOW_LABEL)
}

/// Winplus 设置页「检查更新」：读取公开 Release 的版本清单并与当前版本比较。
#[tauri::command]
pub async fn winplus_check_update(app: AppHandle) -> Result<crate::self_update::UpdateCheck> {
    crate::self_update::check(&app).await
}

/// 下载并安装上一次检查到的新版本，成功后程序自动重启。
#[tauri::command]
pub async fn winplus_install_update(app: AppHandle) -> Result<()> {
    crate::self_update::install(&app).await
}
