// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Level 1 spool directory watcher that converts incoming documents, quarantines
//          failures into `spool/failed/`, and avoids infinite retry loops.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use thiserror::Error;

use crate::convert::{convert_file_to_markdown_with_options, ConversionOptions, SupportedFormat};
use crate::logger::{log_event, LogLevel};
use crate::security::{ensure_contained_path, sanitise_filename, write_atomic};

#[derive(Debug, Error)]
pub enum WatchError {
    #[error("Filesystem watcher error: {0}")]
    Notify(#[from] notify::Error),
    #[error("I/O error in spool watcher: {0}")]
    Io(#[from] std::io::Error),
}

/// Ensures `spool_dir`, `spool_dir/failed`, and `output_dir` exist.
pub fn ensure_spool_layout(spool_dir: &Path, output_dir: &Path) -> std::io::Result<PathBuf> {
    fs::create_dir_all(spool_dir)?;
    let failed_dir = spool_dir.join("failed");
    fs::create_dir_all(&failed_dir)?;
    fs::create_dir_all(output_dir)?;
    Ok(failed_dir)
}

/// Moves a failed spool item into `spool/failed/` with a unique suffix if needed.
pub fn quarantine_failed(input: &Path, failed_dir: &Path) -> Option<PathBuf> {
    if !input.exists() {
        return None;
    }
    let _ = fs::create_dir_all(failed_dir);
    let raw_name = input
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("failed-file");
    let target_name = sanitise_filename(raw_name);
    let mut dest = failed_dir.join(&target_name);
    if dest.exists() {
        let ts = chrono::Utc::now().format("%Y%m%d%H%M%S");
        dest = failed_dir.join(format!("{ts}-{target_name}"));
    }
    if fs::rename(input, &dest).is_ok() {
        return Some(dest);
    }
    // Fallback copy + remove across volumes.
    if fs::copy(input, &dest).is_ok() {
        let _ = fs::remove_file(input);
        return Some(dest);
    }
    None
}

/// Processes a single file discovered inside `spool_dir`.
/// Returns `Ok(Some(output_path))` when converted, or `Err(reason)` after quarantining.
pub fn process_spool_file(
    spool_dir: &Path,
    output_dir: &Path,
    candidate: &Path,
    include_front_matter: bool,
) -> Result<PathBuf, String> {
    let failed_dir = spool_dir.join("failed");
    if candidate.starts_with(&failed_dir) {
        return Err("Ignored file inside failed quarantine folder".to_string());
    }
    if SupportedFormat::from_path(candidate).is_none() {
        return Err("Unsupported file extension".to_string());
    }

    // Wait briefly so spoolers/Office finish flushing bytes to disk.
    wait_for_file_stability(candidate, Duration::from_secs(3));

    let safe_input = match ensure_contained_path(spool_dir, candidate) {
        Ok(p) => p,
        Err(err) => {
            log_event(
                LogLevel::Error,
                "watch",
                &format!("Rejected spool path: {err}"),
            );
            let _ = quarantine_failed(candidate, &failed_dir);
            return Err(err.to_string());
        }
    };

    let options = ConversionOptions {
        include_front_matter,
        strip_headers_footers: true,
        pdf_password: None,
    };

    match convert_file_to_markdown_with_options(&safe_input, &options) {
        Ok(converted) => {
            let stem = safe_input
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("document");
            let out_name = format!("{}.md", sanitise_filename(stem));
            let out_path = output_dir.join(out_name);
            let safe_out = match ensure_contained_path(output_dir, &out_path) {
                Ok(p) => p,
                Err(err) => {
                    let _ = quarantine_failed(&safe_input, &failed_dir);
                    return Err(err.to_string());
                }
            };
            if let Err(err) = write_atomic(&safe_out, converted.markdown.as_bytes()) {
                log_event(
                    LogLevel::Error,
                    "watch",
                    &format!("Atomic write failed for {}: {err}", safe_out.display()),
                );
                let _ = quarantine_failed(&safe_input, &failed_dir);
                return Err(err.to_string());
            }
            let _ = fs::remove_file(&safe_input);
            log_event(
                LogLevel::Info,
                "watch",
                &format!(
                    "Converted {} -> {} (pages={}, elapsed={}ms)",
                    safe_input.display(),
                    safe_out.display(),
                    converted.pages,
                    converted.elapsed_ms
                ),
            );
            Ok(safe_out)
        }
        Err(err) => {
            let reason = err.to_string();
            log_event(
                LogLevel::Warn,
                "watch",
                &format!(
                    "Quarantining failed spool file {}: {reason}",
                    safe_input.display()
                ),
            );
            let _ = quarantine_failed(&safe_input, &failed_dir);
            Err(reason)
        }
    }
}

/// Starts a blocking CLI spool watcher loop.
pub fn run_blocking_watcher(
    spool_dir: &Path,
    output_dir: &Path,
    include_front_matter: bool,
) -> Result<(), WatchError> {
    let _failed_dir = ensure_spool_layout(spool_dir, output_dir)?;
    log_event(
        LogLevel::Info,
        "watch",
        &format!(
            "Watching spool={} -> output={}",
            spool_dir.display(),
            output_dir.display()
        ),
    );
    println!(
        "Watching spool folder: {}\nOutput folder: {}\nPress Ctrl+C to stop.",
        spool_dir.display(),
        output_dir.display()
    );

    // Process any pre-existing files already waiting in the spool folder.
    if let Ok(entries) = fs::read_dir(spool_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Ok(out) =
                    process_spool_file(spool_dir, output_dir, &path, include_front_matter)
                {
                    println!("Converted: {}", out.display());
                }
            }
        }
    }

    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
    let mut watcher: RecommendedWatcher = notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    })?;
    watcher.watch(spool_dir, RecursiveMode::NonRecursive)?;

    loop {
        match rx.recv() {
            Ok(Ok(event)) => {
                if !matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_)) {
                    continue;
                }
                for path in event.paths {
                    if !path.is_file() {
                        continue;
                    }
                    match process_spool_file(spool_dir, output_dir, &path, include_front_matter) {
                        Ok(out) => println!("Converted: {}", out.display()),
                        Err(err) => {
                            if err != "Unsupported file extension"
                                && err != "Ignored file inside failed quarantine folder"
                            {
                                eprintln!("Failed ({}): {err}", path.display());
                            }
                        }
                    }
                }
            }
            Ok(Err(err)) => {
                log_event(LogLevel::Error, "watch", &format!("Watcher error: {err}"));
                eprintln!("Watcher error: {err}");
            }
            Err(_) => break,
        }
    }
    Ok(())
}

fn wait_for_file_stability(path: &Path, max_wait: Duration) {
    let start = Instant::now();
    let mut prev_len: Option<u64> = None;
    while start.elapsed() < max_wait {
        let len = match fs::metadata(path) {
            Ok(m) => m.len(),
            Err(_) => return,
        };
        if len > 0 && prev_len == Some(len) {
            return;
        }
        prev_len = Some(len);
        std::thread::sleep(Duration::from_millis(200));
    }
}
