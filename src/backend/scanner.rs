use crate::config::{self, Config};
use chrono::{DateTime, Duration, Local};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration as StdDuration, Instant},
};

// #region Limits and types
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "venv",
    "bin",
    "obj",
    "dist",
    "build",
    "vendor",
    "__pycache__",
];
const MAX_DEPTH: usize = 6;
/// Bounds on one scan, so a badly chosen folder cannot make the widget crawl a whole disk.
const MAX_REPOS: usize = 300;
const MAX_DIRS: usize = 20_000;
const WORKERS: usize = 8;
/// A `git log` that takes longer than this (network share, broken repo) is killed.
const GIT_TIMEOUT: StdDuration = StdDuration::from_secs(20);
const FIELD_SEP: char = '\u{1f}';
const RECORD_SEP: char = '\u{1e}';

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CommitInfo {
    pub hash: String,
    #[serde(skip)]
    pub full_hash: String,
    #[serde(skip)]
    pub when: DateTime<Local>,
    pub repo: String,
    pub context: String,
    pub path: String,
    pub time: String,
    pub subject: String,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub repos: usize,
    pub capped: bool,
    pub root_count: usize,
    pub git_missing: bool,
    pub today: String,
    pub days: BTreeMap<String, Vec<CommitInfo>>,
    #[serde(skip)]
    pub repo_paths: Vec<PathBuf>,
}

struct RawCommit {
    hash: String,
    when: DateTime<Local>,
    subject: String,
    additions: u64,
    deletions: u64,
}
// #endregion

// #region Scanning
fn git_available() -> bool {
    let mut cmd = Command::new("git");
    cmd.arg("--version");
    hide_console(&mut cmd);
    run_with_timeout(&mut cmd, StdDuration::from_secs(5)).is_some()
}

pub fn scan(cfg: &Config) -> Summary {
    let git_missing = !cfg.roots.is_empty() && !git_available();
    let (repos, capped) = find_repos(&cfg.roots);
    let since = (Local::now() - Duration::days(cfg.days)).to_rfc3339();

    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, Vec<RawCommit>)>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(repos.len()) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(repo) = repos.get(i) else { break };
                let commits = repo_commits(repo, &since);
                results.lock().unwrap().push((i, commits));
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(i, _)| *i);

    let contexts = contexts(&repos);
    let mut by_day: BTreeMap<String, Vec<(DateTime<Local>, CommitInfo)>> = BTreeMap::new();
    let mut seen: HashSet<String> = HashSet::new();

    for (i, commits) in results {
        let path = &repos[i];
        let repo = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        for c in commits {
            if !seen.insert(c.hash.clone()) {
                continue;
            }
            by_day
                .entry(c.when.format("%Y-%m-%d").to_string())
                .or_default()
                .push((
                    c.when,
                    CommitInfo {
                        hash: c.hash.chars().take(7).collect(),
                        full_hash: c.hash,
                        when: c.when,
                        repo: repo.clone(),
                        context: contexts[i].clone(),
                        path: path.to_string_lossy().into_owned(),
                        time: c.when.format("%H:%M").to_string(),
                        subject: c.subject,
                        additions: c.additions,
                        deletions: c.deletions,
                    },
                ));
        }
    }

    let days = by_day
        .into_iter()
        .map(|(day, mut commits)| {
            commits.sort_by(|a, b| b.0.cmp(&a.0));
            (day, commits.into_iter().map(|(_, c)| c).collect())
        })
        .collect();

    Summary {
        repos: repos.len(),
        capped,
        root_count: cfg.roots.len(),
        git_missing,
        today: Local::now().format("%Y-%m-%d").to_string(),
        days,
        repo_paths: repos,
    }
}
// #endregion

// #region Repo discovery
fn contexts(repos: &[PathBuf]) -> Vec<String> {
    let parts: Vec<Vec<String>> = repos
        .iter()
        .map(|p| {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect()
        })
        .collect();

    parts
        .iter()
        .enumerate()
        .map(|(i, mine)| {
            let n = mine.len();
            for k in 1..=n {
                let clash = parts.iter().enumerate().any(|(j, other)| {
                    j != i && other.len() >= k && other[other.len() - k..] == mine[n - k..]
                });
                if !clash {
                    return mine[n - k..n - 1].join(" \u{203a} ");
                }
            }
            String::new()
        })
        .collect()
}

/// Finds every directory under any of `roots` that contains `.git`, without descending
/// into repos. Roots that no longer exist, or are too broad to scan, are skipped. The bool
/// is true when the walk hit `MAX_REPOS` or `MAX_DIRS` and stopped early.
fn find_repos(roots: &[PathBuf]) -> (Vec<PathBuf>, bool) {
    let mut repos = Vec::new();
    let mut visited = 0usize;
    let mut capped = false;
    let mut stack: Vec<(PathBuf, usize)> = roots
        .iter()
        .filter(|root| root.is_dir() && config::validate_root(root).is_ok())
        .map(|root| (root.clone(), 0))
        .collect();
    while let Some((dir, depth)) = stack.pop() {
        visited += 1;
        if visited > MAX_DIRS || repos.len() >= MAX_REPOS {
            capped = true;
            break;
        }
        if dir.join(".git").exists() {
            repos.push(dir);
            continue;
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            // `file_type` does not follow symlinks, which avoids junction loops.
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            stack.push((entry.path(), depth + 1));
        }
    }
    repos.sort();
    repos.dedup();
    (repos, capped)
}
// #endregion

// #region Git log
fn repo_commits(repo: &Path, since: &str) -> Vec<RawCommit> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        // Repos can carry their own config, and this may be a clone from anywhere: don't
        // let it start a filesystem monitor, run a signature check, or change the output.
        .args(["-c", "core.fsmonitor=false", "-c", "log.showSignature=false"])
        .args(["log", "--branches", "--remotes", "HEAD"])
        .arg(format!("--since={since}"))
        .arg("--format=%x1e%H%x1f%aI%x1f%s")
        // Never run a repo's textconv or external diff commands.
        .args(["--shortstat", "--no-textconv", "--no-ext-diff"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    hide_console(&mut cmd);

    let Some(stdout) = run_with_timeout(&mut cmd, GIT_TIMEOUT) else { return Vec::new() };
    parse_log(&String::from_utf8_lossy(&stdout))
}

fn parse_log(out: &str) -> Vec<RawCommit> {
    out.split(RECORD_SEP)
        .filter_map(|record| {
            let mut lines = record.lines();
            let mut parts = lines.next()?.splitn(3, FIELD_SEP);
            let hash = parts.next()?.to_string();
            let when = DateTime::parse_from_rfc3339(parts.next()?)
                .ok()?
                .with_timezone(&Local);
            let subject = parts.next().unwrap_or_default().to_string();
            let (additions, deletions) = lines
                .find(|l| !l.trim().is_empty())
                .map(parse_shortstat)
                .unwrap_or_default();
            Some(RawCommit { hash, when, subject, additions, deletions })
        })
        .collect()
}

fn parse_shortstat(line: &str) -> (u64, u64) {
    let (mut additions, mut deletions) = (0, 0);
    for part in line.split(',') {
        let Some(n) = part.split_whitespace().next().and_then(|n| n.parse().ok()) else {
            continue;
        };
        if part.contains("(+)") {
            additions = n;
        } else if part.contains("(-)") {
            deletions = n;
        }
    }
    (additions, deletions)
}
// #endregion

// #region Process helpers
fn run_with_timeout(cmd: &mut Command, timeout: StdDuration) -> Option<Vec<u8>> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    // Drain stdout on its own thread so a large log cannot fill the pipe and stall git.
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(StdDuration::from_millis(25)),
            _ => {
                kill_tree(&mut child);
                // The reader is left to finish on its own; joining could block on a
                // grandchild that still holds the pipe.
                return None;
            }
        }
    };
    let out = reader.join().ok()?;
    status.success().then_some(out)
}

/// Git for Windows' `git.exe` can be a launcher for the real binary, so killing only the
/// process we started may leave the work running. `taskkill /T` takes the whole tree.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        let mut kill = Command::new("taskkill");
        kill.args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_console(&mut kill);
        let _ = kill.status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(windows)]
pub fn hide_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn hide_console(_cmd: &mut Command) {}
// #endregion

// #region Tests
#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn returns_stdout_of_a_fast_command() {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "echo hello"]);
        let out = run_with_timeout(&mut cmd, StdDuration::from_secs(5)).expect("should succeed");
        assert!(String::from_utf8_lossy(&out).contains("hello"));
    }

    #[test]
    fn kills_a_command_that_overruns() {
        let mut cmd = Command::new("ping");
        cmd.args(["-n", "30", "127.0.0.1"]);
        let start = Instant::now();
        assert!(run_with_timeout(&mut cmd, StdDuration::from_millis(400)).is_none());
        assert!(start.elapsed() < StdDuration::from_secs(5));
    }

    #[test]
    fn reports_failure_as_none() {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "exit 3"]);
        assert!(run_with_timeout(&mut cmd, StdDuration::from_secs(5)).is_none());
    }

    #[test]
    fn parses_line_counts_from_shortstat() {
        let out = "\u{1e}aaa\u{1f}2026-10-14T06:24:00-04:00\u{1f}Fix, README\n\n 2 files changed, 10 insertions(+), 3 deletions(-)\n\
                   \u{1e}bbb\u{1f}2026-10-14T06:23:00-04:00\u{1f}Delete only\n\n 1 file changed, 4 deletions(-)\n\
                   \u{1e}ccc\u{1f}2026-10-14T06:19:00-04:00\u{1f}Merge branch\n";
        let commits = parse_log(out);
        let counts: Vec<_> = commits.iter().map(|c| (c.subject.as_str(), c.additions, c.deletions)).collect();
        assert_eq!(counts, [("Fix, README", 10, 3), ("Delete only", 0, 4), ("Merge branch", 0, 0)]);
    }

    #[test]
    fn rejects_drive_roots_and_home_but_allows_project_folders() {
        assert!(config::validate_root(Path::new("C:\\")).is_err());
        let home = std::env::var("USERPROFILE").unwrap();
        assert!(config::validate_root(Path::new(&home)).is_err());
        assert!(config::validate_root(Path::new(&format!("{home}\\"))).is_err());
        assert!(config::validate_root(&Path::new(&home).join("Desktop").join("Code")).is_ok());
    }
}
// #endregion
