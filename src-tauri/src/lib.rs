mod commands;
mod keychain;

pub use keychain::Keychain;

use pr_monitor_core::{App, ConfigStore, GitHubClient, SystemClock};
use std::{error::Error, sync::Arc};
use tauri::{Emitter, Manager};

const GITHUB_API: &str = "https://api.github.com";

/// Starts the Tauri application and opens its configured main window.
pub fn run() {
    tauri::Builder::default()
        .setup(|tauri| start(tauri.handle()))
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::set_token,
            commands::clear_token,
            commands::add_repo,
            commands::remove_repo,
            commands::update_settings,
            commands::refresh,
            commands::open_pr_detail,
            commands::get_job_log,
        ])
        .run(tauri::generate_context!())
        .expect("error while running desktop application");
}

fn start(tauri: &tauri::AppHandle) -> Result<(), Box<dyn Error>> {
    let client = GitHubClient::new(&api_url(), "")?;
    let config = ConfigStore::open(tauri.path().app_data_dir()?.join("config.json"));
    let tokens = Keychain::new(&tauri.config().identifier);
    let app = tauri::async_runtime::block_on(async {
        // Desktop notifications are added in P1-07.
        let (app, _) = App::start(
            Arc::new(client),
            Arc::new(SystemClock),
            Arc::new(tokens),
            config,
        );
        app
    });
    let mut states = app.subscribe();
    tauri.manage(app);
    let tauri = tauri.clone();
    tauri::async_runtime::spawn(async move {
        while states.changed().await.is_ok() {
            let state = Arc::clone(&states.borrow_and_update());
            let _ = tauri.emit("state_changed", state);
        }
    });
    Ok(())
}

/// Development builds can talk to a local stand-in for GitHub.
fn api_url() -> String {
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("PR_MONITOR_API_URL") {
        return url;
    }
    GITHUB_API.into()
}
