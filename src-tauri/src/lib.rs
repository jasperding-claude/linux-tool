mod keychain;

pub use keychain::Keychain;

/// Starts the Tauri application and opens its configured main window.
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running desktop application");
}
