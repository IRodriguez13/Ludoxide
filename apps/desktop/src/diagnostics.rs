//! In-app diagnostics and zero-backend GitHub bug reporting.
//!
//! Keeps the last [`MAX_LINES`] log lines in memory, scrubs secrets/paths
//! before anything leaves the machine, saves a marker on panic so the next
//! launch can offer to report it, and opens a pre-filled GitHub issue URL.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{LazyLock, Mutex};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

const MAX_LINES: usize = 200;
const REPO_ISSUES_URL: &str = "https://github.com/madonchik123/SteamInRust/issues/new";
const MAX_URL_BYTES: usize = 6_500;
const CRASH_FILE: &str = "last_crash.txt";
const STEAMCLIENT_LOG_FILE: &str = "steamclient.log";
const MAX_STEAMCLIENT_LINES: usize = 120;

static RING: LazyLock<Mutex<VecDeque<String>>> = LazyLock::new(|| Mutex::new(VecDeque::with_capacity(MAX_LINES)));

/// Tracing layer that records the most recent log lines in memory.
pub struct RingLayer;

struct MsgVisitor {
    msg: String,
}

impl Visit for MsgVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.msg = format!("{value:?}");
        } else if !self.msg.is_empty() {
            self.msg.push_str(&format!(" {}={value:?}", field.name()));
        } else {
            self.msg = format!("{}={value:?}", field.name());
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.msg = value.to_string();
        } else if !self.msg.is_empty() {
            self.msg.push_str(&format!(" {}={value}", field.name()));
        } else {
            self.msg = format!("{}={value}", field.name());
        }
    }
}

impl<S: Subscriber> Layer<S> for RingLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut visitor = MsgVisitor { msg: String::new() };
        event.record(&mut visitor);
        let meta = event.metadata();
        let line = format!("[{} {}] {}", meta.level(), meta.target(), visitor.msg);
        if let Ok(mut ring) = RING.lock() {
            if ring.len() >= MAX_LINES {
                ring.pop_front();
            }
            ring.push_back(line);
        }
    }
}

/// Recent scrubbed log lines joined by newlines.
pub fn recent_logs() -> String {
    let raw = RING
        .lock()
        .map(|r| r.iter().cloned().collect::<Vec<_>>().join("\n"))
        .unwrap_or_default();
    scrub(&raw)
}

fn steamclient_log_path() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("STEAMINRUST_STEAMCLIENT_LOG") {
        return Some(std::path::PathBuf::from(p));
    }
    let dirs = directories::ProjectDirs::from("", "", "SteamInRust")?;
    Some(dirs.data_local_dir().join(STEAMCLIENT_LOG_FILE))
}

/// Tail the most recent scrubbed lines from the steamclient DLL log, if present.
pub fn steamclient_log_tail() -> String {
    let Some(path) = steamclient_log_path() else { return String::new() };
    let Ok(bytes) = std::fs::read(&path) else { return String::new() };
    // Avoid loading gigantic files into memory; keep at most the last 64 KiB.
    let start = bytes.len().saturating_sub(64 * 1024);
    let text = String::from_utf8_lossy(&bytes[start..]);
    let lines: Vec<&str> = text.lines().collect();
    let from = lines.len().saturating_sub(MAX_STEAMCLIENT_LINES);
    scrub(&lines[from..].join("\n"))
}

fn crash_path() -> Option<std::path::PathBuf> {
    Some(logs_dir()?.join(CRASH_FILE))
}

/// Directory containing local diagnostics (`steamclient.log`, `last_crash.txt`).
pub fn logs_dir() -> Option<std::path::PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "SteamInRust")?;
    Some(dirs.data_local_dir().to_path_buf())
}

/// Persist a scrubbed crash summary so the next launch can offer to report it.
pub fn record_panic(message: &str) {
    let Some(path) = crash_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = format!("{}\n\n--- recent logs ---\n{}", scrub(message), recent_logs());
    let _ = std::fs::write(path, body);
}

/// Load and delete the previous session's crash summary, if one exists.
pub fn take_last_crash() -> Option<String> {
    let path = crash_path()?;
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Scrub home paths, SteamID64s, and obvious secret/token fields.
pub fn scrub(input: &str) -> String {
    let mut out = input.to_string();
    for env_key in ["USERPROFILE", "HOME"] {
        if let Ok(home) = std::env::var(env_key) {
            if home.len() >= 4 {
                out = out.replace(&home, "~");
                let slashed = home.replace('\\', "/");
                if slashed != home {
                    out = out.replace(&slashed, "~");
                }
            }
        }
    }
    out = redact_steam_ids(&out);
    out = redact_secret_values(&out);
    out
}

fn redact_steam_ids(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let digits = &input[start..i];
            if digits.len() == 17 && digits.starts_with("7656119") {
                out.push_str("[steamid]");
            } else {
                out.push_str(digits);
            }
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn redact_secret_values(input: &str) -> String {
    const KEYS: &[&str] = &[
        "access_token",
        "refresh_token",
        "sessionid",
        "steamloginsecure",
        "password",
        "secret",
        "cookie",
        "authorization",
        "token",
    ];
    let mut lines = Vec::new();
    for line in input.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(key) = KEYS.iter().find(|k| lower.contains(*k)) {
            if let Some(pos) = lower.find(key) {
                let after = pos + key.len();
                let rest = &line[after..];
                if let Some(sep_offset) = rest.find(['=', ':']) {
                    let prefix_end = after + sep_offset + 1;
                    let prefix = &line[..prefix_end];
                    let tail = &line[prefix_end..];
                    let trimmed = tail.trim_start();
                    let ws_len = tail.len() - trimmed.len();
                    let val_end = trimmed
                        .find(|c: char| matches!(c, ' ' | '\t' | ',' | ';' | '&' | ')' | '}' | ']'))
                        .unwrap_or(trimmed.len());
                    let kept_tail = &trimmed[val_end..];
                    lines.push(format!("{prefix}{}[redacted]{kept_tail}", &tail[..ws_len]));
                    continue;
                }
            }
        }
        lines.push(line.to_string());
    }
    lines.join("\n")
}

/// Short environment header safe to include in public issues.
pub fn system_info() -> String {
    format!(
        "SteamInRust: v{}\nOS: {} ({})\nDebug build: {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        cfg!(debug_assertions),
    )
}

/// Build the full markdown body shown in the preview modal and saved to disk.
pub fn report_markdown(error: &str, note: &str, logs: &str) -> String {
    let mut out = String::new();
    out.push_str("### Summary\n");
    out.push_str(&scrub(error));
    if !note.trim().is_empty() {
        out.push_str("\n\n### Notes\n");
        out.push_str(&scrub(note.trim()));
    }
    out.push_str("\n\n### Environment\n```\n");
    out.push_str(&system_info());
    out.push_str("\n```\n");
    if !logs.trim().is_empty() {
        out.push_str("\n### Recent logs\n```\n");
        out.push_str(&scrub(logs.trim()));
        out.push_str("\n```\n");
    }
    let dll_logs = steamclient_log_tail();
    if !dll_logs.trim().is_empty() {
        out.push_str("\n### steamclient DLL logs\n```\n");
        out.push_str(dll_logs.trim());
        out.push_str("\n```\n");
    }
    out
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Build a GitHub "new issue" URL with title and body pre-filled, truncating
/// the body if needed so the URL stays within safe browser limits.
pub fn github_issue_url(title: &str, body: &str) -> String {
    let base = format!("{REPO_ISSUES_URL}?labels=bug&title={}&body=", url_encode(title));
    let encoded_body = url_encode(body);
    if base.len() + encoded_body.len() <= MAX_URL_BYTES {
        return format!("{base}{encoded_body}");
    }
    let notice = "\n\n...(truncated; full scrubbed report was copied to clipboard)";
    let budget = MAX_URL_BYTES.saturating_sub(base.len() + url_encode(notice).len());
    let mut short = String::new();
    let mut used = 0usize;
    for ch in body.chars() {
        let mut buf = [0u8; 4];
        let enc = url_encode(ch.encode_utf8(&mut buf));
        if used + enc.len() > budget {
            break;
        }
        short.push_str(&enc);
        used += enc.len();
    }
    format!("{base}{short}{}", url_encode(notice))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_steam_ids_and_tokens() {
        let raw = "user 76561198012345678 access_token=abcdef123456 cookie: foo=bar";
        let clean = scrub(raw);
        assert!(!clean.contains("76561198012345678"));
        assert!(clean.contains("[steamid]"));
        assert!(!clean.contains("abcdef123456"));
        assert!(clean.contains("[redacted]"));
    }

    #[test]
    fn truncates_long_issue_urls_safely() {
        let long_body = "x".repeat(10_000);
        let url = github_issue_url("Crash report", &long_body);
        assert!(url.len() <= MAX_URL_BYTES + 16);
        assert!(url.starts_with(REPO_ISSUES_URL));
        assert!(url.contains("truncated"));
    }
}
