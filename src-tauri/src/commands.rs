//! Commands for the user interface. No command returns the token.

use crate::notice;
use pr_monitor_core::{github_link, App, AppError, AppState, JobLog, RepoId, Settings};
use std::sync::Arc;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
pub fn get_state(app: State<'_, App>) -> Arc<AppState> {
    app.state()
}

#[tauri::command]
pub async fn set_token(app: State<'_, App>, token: String) -> Result<(), AppError> {
    app.set_token(token).await
}

#[tauri::command]
pub async fn clear_token(app: State<'_, App>) -> Result<(), AppError> {
    app.clear_token().await
}

#[tauri::command]
pub fn add_repo(app: State<'_, App>, input: String) -> Result<(), AppError> {
    app.add_repo(&input)
}

#[tauri::command]
pub fn remove_repo(app: State<'_, App>, repo: RepoId) -> Result<(), AppError> {
    app.remove_repo(repo)
}

#[tauri::command]
pub fn update_settings(app: State<'_, App>, settings: Settings) {
    app.update_settings(settings);
}

#[tauri::command]
pub fn refresh(app: State<'_, App>) {
    app.refresh();
}

/// Without a pull request, closes the open one.
#[tauri::command]
pub fn open_pr_detail(app: State<'_, App>, repo: Option<RepoId>, number: Option<u64>) {
    app.open_detail(repo.zip(number));
}

#[tauri::command]
pub async fn get_job_log(
    app: State<'_, App>,
    repo: RepoId,
    job_id: u64,
) -> Result<JobLog, AppError> {
    app.job_log(repo, job_id).await
}

/// Opens a page on github.com in the default browser, and nothing else.
#[tauri::command]
pub fn open_on_github(tauri: AppHandle, url: String) -> Result<(), AppError> {
    let url = github_link(&url).ok_or(AppError::LinkNotAllowed)?;
    tauri
        .opener()
        .open_url(url, None::<&str>)
        .map_err(|_| AppError::System)
}

#[tauri::command]
pub fn send_test_notification(tauri: AppHandle) -> Result<(), AppError> {
    notice::show(&tauri, notice::test_text()).map_err(|_| AppError::System)
}
