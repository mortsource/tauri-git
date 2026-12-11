mod config;
mod notify;
mod scanner;
mod watcher;

use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, WindowEvent,
};
use tauri_plugin_window_state::{AppHandleExt, StateFlags};

const WINDOW_STATE: StateFlags = StateFlags::POSITION.union(StateFlags::SIZE);

// #region Data and webhook commands
#[tauri::command]
async fn get_data(app: AppHandle) -> Result<scanner::Summary, String> {
    let cfg = config::load(&app);
    let state_path = config::notified_path(&app)?;
    let url = cfg.webhook_url.clone();
    let mut summary = tauri::async_runtime::spawn_blocking(move || scanner::scan(&cfg))
        .await
        .map_err(|e| e.to_string())?;
    watcher::sync(&app, std::mem::take(&mut summary.repo_paths));
    let commits: Vec<scanner::CommitInfo> = summary.days.values().flatten().cloned().collect();
    tauri::async_runtime::spawn_blocking(move || notify::run(&state_path, &url, commits));
    Ok(summary)
}

#[tauri::command]
fn get_webhook(app: AppHandle) -> String {
    config::load(&app).webhook_url
}

#[tauri::command]
async fn test_webhook(url: String) -> Result<(), String> {
    let url = url.trim().to_string();
    notify::validate_url(&url)?;
    if url.is_empty() {
        return Err("Enter a webhook URL first.".into());
    }
    tauri::async_runtime::spawn_blocking(move || notify::send_test(&url))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn set_webhook(app: AppHandle, url: String) -> Result<(), String> {
    let url = url.trim().to_string();
    notify::validate_url(&url)?;
    let mut cfg = config::load(&app);
    cfg.webhook_url = url;
    config::save(&app, &cfg)
}
// #endregion

// #region Folder and repo commands
#[derive(Serialize)]
struct RootInfo {
    path: String,
    exists: bool,
}

fn root_infos(roots: &[PathBuf]) -> Vec<RootInfo> {
    roots
        .iter()
        .map(|root| RootInfo {
            path: root.to_string_lossy().into_owned(),
            exists: root.is_dir(),
        })
        .collect()
}

#[tauri::command]
fn get_roots(app: AppHandle) -> Vec<RootInfo> {
    root_infos(&config::load(&app).roots)
}

#[tauri::command]
fn set_roots(app: AppHandle, roots: Vec<String>) -> Result<Vec<RootInfo>, String> {
    let mut cleaned: Vec<PathBuf> = Vec::new();
    for root in roots {
        let root = PathBuf::from(root.trim());
        if root.as_os_str().is_empty() || cleaned.contains(&root) {
            continue;
        }
        config::validate_root(&root)?;
        cleaned.push(root);
    }
    let mut cfg = config::load(&app);
    cfg.roots = cleaned;
    config::save(&app, &cfg)?;
    Ok(root_infos(&cfg.roots))
}

/// Opens a repo folder in VS Code. Only accepts git repos inside a configured scan folder,
/// so the page cannot use this to open arbitrary locations.
#[tauri::command]
fn open_repo(app: AppHandle, path: String) -> Result<(), String> {
    let path = Path::new(&path);
    let real = path.canonicalize().map_err(|e| e.to_string())?;
    let allowed = config::load(&app)
        .roots
        .iter()
        .filter_map(|root| root.canonicalize().ok())
        .any(|root| real.starts_with(root));
    if !path.is_absolute() || !allowed {
        return Err("folder is outside the configured scan folders".into());
    }
    if !real.join(".git").exists() {
        return Err("not a git repository".into());
    }
    // `code.cmd` is a batch file; std escapes its arguments safely.
    let mut cmd = Command::new("code.cmd");
    cmd.arg(path);
    scanner::hide_console(&mut cmd);
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}
// #endregion

// #region Window helpers
fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
    }
}

fn save_window_state_soon(app: AppHandle) {
    static PENDING: AtomicU64 = AtomicU64::new(0);
    let ticket = PENDING.fetch_add(1, Ordering::Relaxed) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        if PENDING.load(Ordering::Relaxed) == ticket {
            let _ = app.save_window_state(WINDOW_STATE);
        }
    });
}

fn toggle_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if window.is_visible().unwrap_or(false) {
            let _ = window.hide();
        } else {
            let _ = window.show();
        }
    }
}

// #endregion

// #region App setup
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_window(app)))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(WINDOW_STATE)
                .build(),
        )
        .manage(watcher::Watcher::default())
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::Moved(_) | WindowEvent::Resized(_)) {
                save_window_state_soon(window.app_handle().clone());
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_data,
            get_roots,
            set_roots,
            get_webhook,
            set_webhook,
            test_webhook,
            open_repo
        ])
        .setup(|app| {
            let show = MenuItem::with_id(app, "show", "Show", true, None::<&str>)?;
            let refresh = MenuItem::with_id(app, "refresh", "Refresh", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &refresh, &quit])?;

            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("Git Tracker")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_window(tray.app_handle());
                    }
                })
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => show_window(app),
                    "refresh" => {
                        let _ = app.emit("refresh", ());
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Git Tracker");
}
// #endregion
