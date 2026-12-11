use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Config {
    pub roots: Vec<PathBuf>,
    pub days: i64,
    pub webhook_url: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            roots: Vec::new(),
            days: 371,
            webhook_url: String::new(),
        }
    }
}

/// Rejects folders so broad that scanning them would crawl most of the disk: a drive root
/// (`C:\`) or the user's whole profile folder.
pub fn validate_root(path: &Path) -> Result<(), String> {
    let too_broad = || {
        Err(format!(
            "{} is too broad to scan. Choose a folder that holds your projects instead.",
            path.display()
        ))
    };
    if path.parent().is_none() {
        return too_broad();
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let normalize = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
        if normalize(path) == normalize(Path::new(&home)) {
            return too_broad();
        }
    }
    Ok(())
}

fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("config.json"))
        .map_err(|e| e.to_string())
}

pub fn notified_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("notified.json"))
        .map_err(|e| e.to_string())
}

pub fn load(app: &AppHandle) -> Config {
    config_path(app)
        .ok()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save(app: &AppHandle, cfg: &Config) -> Result<(), String> {
    let path = config_path(app)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(path, text).map_err(|e| e.to_string())
}
