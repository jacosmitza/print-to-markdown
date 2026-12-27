// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Local-first daily rotating logger with automatic 2-day retention pruning.
//          Never logs document body content, email text, or PDF passwords.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{Duration, NaiveDate, Utc};

const LOG_PREFIX: &str = "print-to-markdown-";
const LOG_SUFFIX: &str = ".log";
pub const DEFAULT_RETENTION_DAYS: i64 = 2;

static LOGGER_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

/// Initialises the daily logger in `log_dir` and immediately prunes files older than `retention_days`.
pub fn init_logger(log_dir: &Path, retention_days: i64) -> std::io::Result<usize> {
    fs::create_dir_all(log_dir)?;
    let pruned = prune_old_logs(log_dir, Utc::now().date_naive(), retention_days)?;
    if let Ok(mut guard) = LOGGER_DIR.lock() {
        *guard = Some(log_dir.to_path_buf());
    }
    Ok(pruned)
}

/// Appends a structured single-line log entry without leaking sensitive payloads.
pub fn log_event(level: LogLevel, stage: &str, message: &str) {
    let dir = match LOGGER_DIR.lock() {
        Ok(guard) => match guard.as_ref() {
            Some(p) => p.clone(),
            None => return,
        },
        Err(_) => return,
    };

    let now = Utc::now();
    let filename = format!("{LOG_PREFIX}{}{LOG_SUFFIX}", now.format("%Y-%m-%d"));
    let path = dir.join(filename);
    let sanitised_msg = message.replace(['\r', '\n'], " ");
    let line = format!(
        "{} [{}] [{}] {}\n",
        now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        level.as_str(),
        stage,
        sanitised_msg
    );

    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Removes log files matching `print-to-markdown-YYYY-MM-DD.log` strictly older than
/// `today - retention_days`. Returns the number of files deleted.
pub fn prune_old_logs(
    log_dir: &Path,
    today: NaiveDate,
    retention_days: i64,
) -> std::io::Result<usize> {
    if !log_dir.is_dir() {
        return Ok(0);
    }
    let cutoff = today - Duration::days(retention_days.max(0));
    let mut removed = 0usize;

    for entry in fs::read_dir(log_dir)? {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let name_os = entry.file_name();
        let name = match name_os.to_str() {
            Some(s) => s,
            None => continue,
        };
        if let Some(date) = parse_log_date(name) {
            if date < cutoff && fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

fn parse_log_date(filename: &str) -> Option<NaiveDate> {
    let stripped = filename
        .strip_prefix(LOG_PREFIX)?
        .strip_suffix(LOG_SUFFIX)?;
    NaiveDate::parse_from_str(stripped, "%Y-%m-%d").ok()
}
