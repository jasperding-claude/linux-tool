//! Commands for the user interface. No command returns the token.

use crate::notice;
use pr_monitor_core::machines::{Alert, History, JobLink, MachineState, Machines};
use pr_monitor_core::{
    github_link, App, AppError, AppState, AvailableRepos, JobLog, RepoId, Settings,
};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

/// The application version inherited from the workspace.
#[tauri::command]
pub fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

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

/// Lists repositories visible to the signed-in user.
#[tauri::command]
pub async fn list_available_repos(app: State<'_, App>) -> Result<AvailableRepos, AppError> {
    app.list_available_repos().await
}

/// Starts monitoring the selection.
#[tauri::command]
pub fn add_repos(app: State<'_, App>, repos: Vec<RepoId>) -> Result<(), AppError> {
    app.add_repos(repos)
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

/// Without a target, closes the detail view.
#[tauri::command]
pub fn open_detail(
    app: State<'_, App>,
    repo: Option<RepoId>,
    target: Option<pr_monitor_core::DetailTarget>,
) {
    app.open_detail(repo.zip(target));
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

/// All configured destinations and their latest measurements.
#[tauri::command]
pub async fn get_machines(machines: State<'_, Machines>) -> Result<Vec<MachineState>, AppError> {
    Ok(machines.get_machines().await)
}

/// Starts monitoring a new SSH destination.
#[tauri::command]
pub async fn add_machine(
    machines: State<'_, Machines>,
    name: String,
    target: String,
) -> Result<String, AppError> {
    machines.add_machine(name, target).await
}

/// Edits a destination without changing its identity.
#[tauri::command]
pub async fn update_machine(
    machines: State<'_, Machines>,
    id: String,
    name: String,
    target: String,
) -> Result<(), AppError> {
    machines.update_machine(id, name, target).await
}

/// Stops and forgets one destination.
#[tauri::command]
pub async fn remove_machine(machines: State<'_, Machines>, id: String) -> Result<(), AppError> {
    machines.remove_machine(&id).await
}

/// Reconnects immediately.
#[tauri::command]
pub async fn retry_machine(machines: State<'_, Machines>, id: String) -> Result<(), AppError> {
    machines.retry_machine(&id).await
}

/// Returns cached measurements between two desktop timestamps.
#[tauri::command]
pub async fn get_machine_history(
    machines: State<'_, Machines>,
    id: String,
    from: i64,
    to: i64,
    max_points: u32,
) -> Result<History, AppError> {
    machines
        .get_machine_history(&id, from, to, max_points)
        .await
}

/// Latest job associations, independent of the PR event stream.
#[tauri::command]
pub fn get_job_links(links: State<'_, Mutex<Vec<JobLink>>>) -> Vec<JobLink> {
    links.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Unresolved machine problems.
#[tauri::command]
pub fn get_alerts(alerts: State<'_, Mutex<Vec<Alert>>>) -> Vec<Alert> {
    alerts.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
