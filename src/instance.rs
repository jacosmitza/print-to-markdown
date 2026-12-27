// Author: Jaco Smit & Google Gemini
// Date: 2026-12-27
// Purpose: Local single-instance lock file management with version comparison, busy-state
//          tracking, and safe user-confirmed replacement of an existing instance.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::config::app_data_dir;
use crate::security::{reject_symlink_or_reparse, write_atomic};

const LOCK_FILE_NAME: &str = "instance.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceRecord {
    pub pid: u32,
    pub version: String,
    pub busy: bool,
    pub started_utc: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionRelation {
    Newer,
    Same,
    Older,
}

/// Returns `%LOCALAPPDATA%\PrintToMarkdown\instance.json`.
pub fn instance_lock_path() -> Option<PathBuf> {
    app_data_dir().ok().map(|d| d.join(LOCK_FILE_NAME))
}

/// Writes or updates this process's lock record atomically.
pub fn write_instance_record(path: &Path, busy: bool) {
    let record = InstanceRecord {
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        busy,
        started_utc: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    };
    if let Ok(json) = serde_json::to_vec_pretty(&record) {
        let _ = write_atomic(path, &json);
    }
}

/// Removes the lock file only if it belongs to the current PID.
pub fn clear_own_instance_record(path: &Path) {
    if let Some(existing) = read_instance_record(path) {
        if existing.pid == std::process::id() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Reads an existing instance lock record, ignoring symlinks or corrupt files.
pub fn read_instance_record(path: &Path) -> Option<InstanceRecord> {
    if !path.is_file() {
        return None;
    }
    if reject_symlink_or_reparse(path).is_err() {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Compares `current` against `existing` using `MAJOR.MINOR.PATCH` semver tuples.
pub fn compare_versions(current: &str, existing: &str) -> VersionRelation {
    let cur = parse_semver(current);
    let old = parse_semver(existing);
    if cur > old {
        VersionRelation::Newer
    } else if cur < old {
        VersionRelation::Older
    } else {
        VersionRelation::Same
    }
}

fn parse_semver(v: &str) -> (u64, u64, u64) {
    let trimmed = v.trim().trim_start_matches('v').trim_start_matches('V');
    let mut parts = trimmed.split('.').map(|p| {
        p.chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse::<u64>()
            .unwrap_or(0)
    });
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

/// Checks whether a given PID appears to be running on this host.
pub fn is_process_running(pid: u32) -> bool {
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        let filter = format!("PID eq {pid}");
        let Ok(out) = std::process::Command::new("tasklist")
            .args(["/FI", &filter, "/FO", "CSV", "/NH"])
            .output()
        else {
            return false;
        };
        let stdout = String::from_utf8_lossy(&out.stdout);
        let pid_str = format!("\"{pid}\"");
        stdout.lines().any(|line| line.contains(&pid_str))
    }
    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from(format!("/proc/{pid}")).exists()
    }
}

/// Terminates the specified PID and waits briefly for it to exit.
pub fn terminate_process(pid: u32) -> Result<(), String> {
    if pid == 0 || pid == std::process::id() {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        let status = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .status()
            .map_err(|e| format!("Failed to invoke taskkill for PID {pid}: {e}"))?;
        if !status.success() {
            return Err(format!(
                "Could not stop process {pid} (exit status {status})."
            ));
        }
        for _ in 0..10 {
            if !is_process_running(pid) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let status = std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status()
            .map_err(|e| format!("Failed to terminate PID {pid}: {e}"))?;
        if !status.success() {
            return Err(format!("Could not stop process {pid}."));
        }
        Ok(())
    }
}
