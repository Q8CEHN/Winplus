//! Winplus 不做在线更新（原版 EcoPaste 的自动更新组件已移除）。
//! 保留命令接口与数据类型，前端调用时一律返回“没有更新”，不发起任何网络请求。

use tauri::{AppHandle, Manager};

use crate::core::{AppError, Result};

pub struct UpdateState;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateStatus {
    pub current_version: String,
    pub update: Option<UpdateMetadata>,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateMetadata {
    pub current_version: String,
    pub version: String,
    pub date: Option<String>,
    pub body: Option<String>,
    pub target: String,
    pub download_url: String,
    pub downloaded: bool,
}

#[derive(Clone, Copy)]
pub enum CheckMode {
    Manual,
    Auto,
}

fn disabled() -> AppError {
    AppError::Other(anyhow::anyhow!("在线更新已禁用"))
}

fn current(app: &AppHandle) -> AppUpdateStatus {
    AppUpdateStatus {
        current_version: app.package_info().version.to_string(),
        update: None,
    }
}

pub fn init(app: &AppHandle) {
    app.manage(UpdateState);
}

pub async fn status(app: &AppHandle) -> AppUpdateStatus {
    current(app)
}

pub async fn check(app: &AppHandle, _mode: CheckMode) -> Result<AppUpdateStatus> {
    Ok(current(app))
}

pub async fn download(_app: &AppHandle, _version: String) -> Result<UpdateMetadata> {
    Err(disabled())
}

pub fn install(_app: &AppHandle, _version: String) -> Result<()> {
    Err(disabled())
}

pub fn skip(app: &AppHandle, _version: String) -> Result<AppUpdateStatus> {
    Ok(current(app))
}

#[allow(dead_code)]
pub fn schedule_auto_check(_app: &AppHandle) {}
