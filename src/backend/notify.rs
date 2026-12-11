use crate::scanner::CommitInfo;
use chrono::{Duration, Local};
use std::{collections::HashSet, fs, path::Path, sync::Mutex, time::Duration as StdDuration};

const MAX_AGE_HOURS: i64 = 24;
const MAX_PER_SCAN: usize = 10;
const MAX_SUBJECT_CHARS: usize = 1500;
const POST_TIMEOUT: StdDuration = StdDuration::from_secs(10);
const WEBHOOK_PREFIXES: &[&str] = &[
    "https://discord.com/api/webhooks/",
    "https://discordapp.com/api/webhooks/",
];

static LOCK: Mutex<()> = Mutex::new(());

pub fn validate_url(url: &str) -> Result<(), String> {
    if url.is_empty() || WEBHOOK_PREFIXES.iter().any(|p| url.starts_with(p)) {
        Ok(())
    } else {
        Err("That is not a Discord webhook URL (https://discord.com/api/webhooks/...).".into())
    }
}

fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn message(c: &CommitInfo) -> String {
    let subject: String = c.subject.chars().take(MAX_SUBJECT_CHARS).collect();
    format!(
        "**{}**\n{}\n:green_circle: +{}  :red_circle: -{}",
        c.repo,
        subject,
        group_digits(c.additions),
        group_digits(c.deletions)
    )
}

fn post(url: &str, c: &CommitInfo) -> Result<(), String> {
    post_content(url, &message(c))
}

pub fn send_test(url: &str) -> Result<(), String> {
    post_content(url, "**Git Tracker** is connected. New commits will be posted here.")
}

fn post_content(url: &str, content: &str) -> Result<(), String> {
    let body = serde_json::json!({
        "content": content,
        "allowed_mentions": { "parse": [] },
    });
    ureq::post(url)
        .timeout(POST_TIMEOUT)
        .send_json(body)
        .map(|_| ())
        .map_err(|e| match e {
            ureq::Error::Status(404, _) => "Discord says this webhook does not exist. It may have been deleted.".into(),
            ureq::Error::Status(code, _) => format!("Discord rejected the message (HTTP {code})."),
            ureq::Error::Transport(t) => format!("Could not reach Discord: {t}"),
        })
}

fn load(path: &Path) -> Option<HashSet<String>> {
    let text = fs::read_to_string(path).ok()?;
    let hashes: Vec<String> = serde_json::from_str(&text).ok()?;
    Some(hashes.into_iter().collect())
}

fn save(path: &Path, known: &HashSet<String>) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let hashes: Vec<&String> = known.iter().collect();
    if let Ok(text) = serde_json::to_string(&hashes) {
        let _ = fs::write(path, text);
    }
}

pub fn run(state_path: &Path, url: &str, commits: Vec<CommitInfo>) {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let previous = load(state_path);
    let baseline = previous.is_none();
    let mut known = previous.unwrap_or_default();

    let mut fresh: Vec<CommitInfo> = commits
        .into_iter()
        .filter(|c| !known.contains(&c.full_hash))
        .collect();
    fresh.sort_by_key(|c| c.when);

    if baseline || url.is_empty() {
        known.extend(fresh.into_iter().map(|c| c.full_hash));
        save(state_path, &known);
        return;
    }

    let cutoff = Local::now() - Duration::hours(MAX_AGE_HOURS);
    let silent = fresh.len().saturating_sub(MAX_PER_SCAN);
    for (i, c) in fresh.into_iter().enumerate() {
        if i < silent || c.when < cutoff {
            known.insert(c.full_hash);
            continue;
        }
        if post(url, &c).is_err() {
            break;
        }
        known.insert(c.full_hash);
    }
    save(state_path, &known);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(additions: u64, deletions: u64) -> CommitInfo {
        CommitInfo {
            hash: "abc1234".into(),
            full_hash: "abc1234def".into(),
            repo: "fullstack".into(),
            context: String::new(),
            path: String::new(),
            time: "12:00".into(),
            when: Local::now(),
            subject: "Refactor AI insights".into(),
            additions,
            deletions,
        }
    }

    #[test]
    fn formats_message_with_repo_and_grouped_counts() {
        assert_eq!(
            message(&commit(500, 1000)),
            "**fullstack**\nRefactor AI insights\n:green_circle: +500  :red_circle: -1,000"
        );
        assert_eq!(group_digits(1234567), "1,234,567");
        assert_eq!(group_digits(0), "0");
    }

    #[test]
    fn only_discord_webhook_urls_are_accepted() {
        assert!(validate_url("").is_ok());
        assert!(validate_url("https://discord.com/api/webhooks/1/abc").is_ok());
        assert!(validate_url("https://example.com/api/webhooks/1/abc").is_err());
        assert!(validate_url("http://discord.com/api/webhooks/1/abc").is_err());
    }

    #[test]
    fn first_run_records_without_posting_and_later_runs_skip_known() {
        let path = std::env::temp_dir().join("tauri-git-notify-test.json");
        let _ = fs::remove_file(&path);
        run(&path, "https://discord.com/api/webhooks/0/invalid", vec![commit(1, 1)]);
        assert!(load(&path).unwrap().contains("abc1234def"));
        run(&path, "", vec![commit(1, 1)]);
        assert_eq!(load(&path).unwrap().len(), 1);
        let _ = fs::remove_file(&path);
    }
}
