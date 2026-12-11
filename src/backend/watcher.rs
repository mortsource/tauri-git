use notify_debouncer_mini::{
    new_debouncer,
    notify::{RecommendedWatcher, RecursiveMode},
    DebounceEventResult, Debouncer,
};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};

const DEBOUNCE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Watcher(Mutex<Option<(Vec<PathBuf>, Debouncer<RecommendedWatcher>)>>);

pub fn sync(app: &AppHandle, repos: Vec<PathBuf>) {
    let state = app.state::<Watcher>();
    let mut current = state.0.lock().unwrap_or_else(|e| e.into_inner());
    if current.as_ref().is_some_and(|(watched, _)| *watched == repos) {
        return;
    }
    *current = None;

    let handle = app.clone();
    let Ok(mut debouncer) = new_debouncer(DEBOUNCE, move |res: DebounceEventResult| {
        if res.is_ok_and(|events| events.iter().any(|e| affects_history(&e.path))) {
            let _ = handle.emit("refresh", ());
        }
    }) else {
        return;
    };
    for repo in &repos {
        let git = repo.join(".git");
        if git.is_dir() {
            let _ = debouncer.watcher().watch(&git, RecursiveMode::Recursive);
        }
    }
    *current = Some((repos, debouncer));
}

fn affects_history(path: &Path) -> bool {
    let names: Vec<_> = path.components().map(|c| c.as_os_str()).collect();
    let Some(git) = names.iter().rposition(|n| *n == ".git") else {
        return false;
    };
    matches!(
        names.get(git + 1).and_then(|n| n.to_str()),
        Some("refs" | "logs" | "HEAD" | "packed-refs")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ref_and_log_changes_count() {
        assert!(affects_history(Path::new("C:/code/app/.git/refs/heads/main")));
        assert!(affects_history(Path::new("C:/code/app/.git/logs/HEAD")));
        assert!(affects_history(Path::new("C:/code/app/.git/HEAD")));
        assert!(affects_history(Path::new("C:/code/app/.git/packed-refs")));
        assert!(!affects_history(Path::new("C:/code/app/.git/index")));
        assert!(!affects_history(Path::new("C:/code/app/.git/objects/ab/cdef")));
        assert!(!affects_history(Path::new("C:/code/app/.git/FETCH_HEAD")));
        assert!(!affects_history(Path::new("C:/logs/refs/app/.git/index")));
    }
}
