mod commands;
mod keychain;
mod notice;
mod tray;

pub use keychain::Keychain;

use pr_monitor_core::machines::{associate, Alert, Alerts, Connection, JobLink, Machines};
use pr_monitor_core::{App, ConfigStore, GitHubClient, SystemClock};
use std::{
    error::Error,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tray::Tray;

const GITHUB_API: &str = "https://api.github.com";
/// How often machines are checked for problems.
const CHECK_INTERVAL: Duration = Duration::from_secs(2);
const MAIN_WINDOW: &str = "main";

/// Starts the Tauri application and opens its configured main window.
pub fn run() {
    tauri::Builder::default()
        // Must come first, so that a second instance ends before doing anything.
        .plugin(tauri_plugin_single_instance::init(|tauri, _, _| {
            show_main_window(tauri);
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .setup(|tauri| start(tauri.handle()))
        .on_window_event(|window, event| {
            // Monitoring goes on in the menu bar.
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.hide().is_ok() {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_version,
            commands::get_state,
            commands::get_machines,
            commands::get_job_links,
            commands::get_alerts,
            commands::add_machine,
            commands::update_machine,
            commands::remove_machine,
            commands::retry_machine,
            commands::get_machine_history,
            commands::set_token,
            commands::clear_token,
            commands::add_repo,
            commands::list_available_repos,
            commands::add_repos,
            commands::remove_repo,
            commands::update_settings,
            commands::refresh,
            commands::open_pr_detail,
            commands::get_job_log,
            commands::open_on_github,
            commands::send_test_notification,
        ])
        .build(tauri::generate_context!())
        .expect("error while building desktop application")
        .run(on_run_event);
}

fn on_run_event(tauri: &AppHandle, event: RunEvent) {
    if let RunEvent::Exit = event {
        if let Some(machines) = tauri.try_state::<Machines>() {
            tauri::async_runtime::block_on(machines.shutdown());
        }
    }
    // A click on the Dock icon while the window is hidden.
    #[cfg(target_os = "macos")]
    if let RunEvent::Reopen { .. } = event {
        show_main_window(tauri);
    }
}

fn show_main_window(tauri: &AppHandle) {
    if let Some(window) = tauri.get_webview_window(MAIN_WINDOW) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn start(tauri: &AppHandle) -> Result<(), Box<dyn Error>> {
    let client = GitHubClient::new(&api_url(), "")?;
    let config = ConfigStore::open(tauri.path().app_data_dir()?.join("config.json"));
    let tokens = Keychain::new(&tauri.config().identifier);
    let (app, mut notifications) = tauri::async_runtime::block_on(async {
        App::start(
            Arc::new(client),
            Arc::new(SystemClock),
            Arc::new(tokens),
            config,
        )
    });
    let mut states = app.subscribe();
    let tray = Arc::new(Tray::new(tauri, &app.state())?);
    tauri.manage(Mutex::new(Vec::<JobLink>::new()));
    // A single pending wakeup covers all updates while reading the latest snapshots.
    let (changed, mut changes) = tauri::async_runtime::channel(1);
    let machine_changed = changed.clone();
    tauri.manage(Mutex::new(Vec::<Alert>::new()));
    let machine_tray = tray.clone();
    let alert_tray = tray.clone();
    tauri.manage(app.clone());
    let handle = tauri.clone();
    tauri.manage(tauri::async_runtime::block_on(async {
        Machines::start(app.clone(), "/usr/bin/ssh", move |state| {
            let id = state.machine.id.clone();
            let online = (!state.removed).then_some(state.connection == Connection::Connected);
            let tray = machine_tray.clone();
            let _ = handle.run_on_main_thread(move || {
                let _ = tray.machine(id, online);
            });
            let _ = handle.emit("machine_changed", state);
            let _ = machine_changed.try_send(());
        })
    }));

    tauri::async_runtime::spawn({
        let tauri = tauri.clone();
        let api = api_url();
        async move {
            while changes.recv().await.is_some() {
                let machines = tauri.state::<Machines>().get_machines().await;
                let next = associate(&tauri.state::<App>().state().monitor, &machines, &api);
                let cache = tauri.state::<Mutex<Vec<JobLink>>>();
                let mut previous = cache.lock().unwrap_or_else(|e| e.into_inner());
                if *previous != next {
                    previous.clone_from(&next);
                    drop(previous);
                    let _ = tauri.emit("job_links_changed", next);
                }
            }
        }
    });
    tauri::async_runtime::spawn({
        let tauri = tauri.clone();
        async move {
            let mut alerts = Alerts::default();
            loop {
                tokio::time::sleep(CHECK_INTERVAL).await;
                let machines = tauri.state::<Machines>().get_machines().await;
                for raised in alerts.check(&tauri.state::<App>().state(), &machines) {
                    let _ = notice::show(&tauri, notice::alert_text(&raised));
                }
                let next = alerts.active();
                let cache = tauri.state::<Mutex<Vec<Alert>>>();
                let mut shown = cache.lock().unwrap_or_else(|e| e.into_inner());
                if *shown != next {
                    shown.clone_from(&next);
                    drop(shown);
                    let tray = alert_tray.clone();
                    let count = next.len();
                    let _ = tauri.run_on_main_thread(move || {
                        let _ = tray.alerts(count);
                    });
                    let _ = tauri.emit("alerts_changed", next);
                }
            }
        }
    });
    tauri::async_runtime::spawn({
        let tauri = tauri.clone();
        async move {
            while states.changed().await.is_ok() {
                let state = Arc::clone(&states.borrow_and_update());
                let _ = tray.update(&state);
                let _ = tauri.emit("state_changed", state);
                let _ = changed.try_send(());
            }
        }
    });
    tauri::async_runtime::spawn({
        let tauri = tauri.clone();
        async move {
            while let Some(notification) = notifications.recv().await {
                if app.wants(&notification) {
                    let _ = notice::show(&tauri, notice::text(&notification));
                }
            }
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
