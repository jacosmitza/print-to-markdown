// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Entrypoint for Print to Markdown supporting CLI (`convert`, `watch`)
//          and Level 3 desktop tray / floating dock mode (`tray`, or no arguments).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod gui;
mod office_detect;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use print_to_markdown::config::{default_logs_dir, default_spool_dir, AppConfig};
use print_to_markdown::convert::{
    convert_file_to_markdown_with_options, ConversionOptions, ConversionStatus,
};
use print_to_markdown::logger::{init_logger, log_event, LogLevel, DEFAULT_RETENTION_DAYS};
use print_to_markdown::security::{sanitise_filename, write_atomic};
use print_to_markdown::watcher::run_blocking_watcher;

fn main() -> ExitCode {
    if let Ok(logs_dir) = default_logs_dir() {
        let _ = init_logger(&logs_dir, DEFAULT_RETENTION_DAYS);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        return launch_tray();
    };

    match cmd {
        "tray" => launch_tray(),
        "convert" => run_convert_cli(&args[1..]),
        "watch" => run_watch_cli(&args[1..]),
        "-h" | "--help" | "help" => {
            print_usage();
            ExitCode::SUCCESS
        }
        "-V" | "--version" => {
            println!("print-to-markdown {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        other => {
            // Support Windows Explorer "Send to -> Print to Markdown" where file paths
            // are passed directly as command-line arguments.
            let candidate = Path::new(other);
            if candidate.is_file() {
                return run_convert_cli(&args);
            }
            eprintln!("Unknown command: {other}\n");
            print_usage();
            ExitCode::FAILURE
        }
    }
}

fn launch_tray() -> ExitCode {
    if !ensure_single_instance_ready() {
        return ExitCode::SUCCESS;
    }
    if let Err(err) = gui::run_tray_dock() {
        log_event(LogLevel::Error, "tray", &format!("Tray UI failed: {err}"));
        eprintln!("Failed to start tray dock: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Checks if another Print to Markdown instance is running.
/// Prompts the user before terminating the existing instance (noting newer/busy state).
fn ensure_single_instance_ready() -> bool {
    use print_to_markdown::instance::{
        compare_versions, instance_lock_path, is_process_running, read_instance_record,
        terminate_process, write_instance_record, VersionRelation,
    };

    let Some(lock_path) = instance_lock_path() else {
        return true;
    };

    if let Some(existing) = read_instance_record(&lock_path) {
        if is_process_running(existing.pid) {
            let current_ver = env!("CARGO_PKG_VERSION");
            let relation = compare_versions(current_ver, &existing.version);
            let prompt = match (relation, existing.busy) {
                (VersionRelation::Newer, false) => format!(
                    "An older version (v{}) of Print to Markdown is running and idle.\n\nClose it and launch v{current_ver} instead?",
                    existing.version
                ),
                (VersionRelation::Newer, true) => format!(
                    "An older version (v{}) of Print to Markdown is currently busy converting a file.\n\nForce-close it and launch v{current_ver} anyway?",
                    existing.version
                ),
                (_, true) => format!(
                    "Print to Markdown (v{}) is already running and currently busy converting a file.\n\nForce-close the other instance and start this one?",
                    existing.version
                ),
                (_, false) => format!(
                    "Print to Markdown (v{}) is already running.\n\nClose the other instance and start this one?",
                    existing.version
                ),
            };

            let choice = rfd::MessageDialog::new()
                .set_title("Print to Markdown — Already Running")
                .set_description(&prompt)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();

            if choice != rfd::MessageDialogResult::Yes {
                log_event(
                    LogLevel::Info,
                    "instance",
                    &format!("User declined closing existing PID {}", existing.pid),
                );
                return false;
            }

            if let Err(err) = terminate_process(existing.pid) {
                log_event(
                    LogLevel::Error,
                    "instance",
                    &format!("Failed terminating PID {}: {err}", existing.pid),
                );
                let _ = rfd::MessageDialog::new()
                    .set_title("Print to Markdown")
                    .set_description(format!(
                        "Could not close the running instance (PID {}): {err}",
                        existing.pid
                    ))
                    .set_buttons(rfd::MessageButtons::Ok)
                    .show();
                return false;
            }

            log_event(
                LogLevel::Info,
                "instance",
                &format!(
                    "Closed previous instance PID {} (v{})",
                    existing.pid, existing.version
                ),
            );
        }
    }

    write_instance_record(&lock_path, false);
    true
}

fn run_convert_cli(args: &[String]) -> ExitCode {
    let mut positional: Vec<&String> = Vec::new();
    let mut include_front_matter = true;

    for arg in args {
        match arg.as_str() {
            "--no-front-matter" => include_front_matter = false,
            "-h" | "--help" => {
                print_usage();
                return ExitCode::SUCCESS;
            }
            _ => positional.push(arg),
        }
    }

    let Some(input_str) = positional.first() else {
        eprintln!("Missing <input> path.\n");
        print_usage();
        return ExitCode::FAILURE;
    };

    let input_path = Path::new(input_str.as_str());
    let output_path: PathBuf = match positional.get(1) {
        Some(out) => PathBuf::from(out.as_str()),
        None => {
            let parent = input_path.parent().unwrap_or_else(|| Path::new("."));
            let stem = input_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("document");
            parent.join(format!("{}.md", sanitise_filename(stem)))
        }
    };

    let options = ConversionOptions {
        include_front_matter,
        strip_headers_footers: true,
        pdf_password: None,
    };

    match convert_file_to_markdown_with_options(input_path, &options) {
        Ok(converted) => {
            if let Err(err) = write_atomic(&output_path, converted.markdown.as_bytes()) {
                log_event(
                    LogLevel::Error,
                    "cli",
                    &format!("Failed to write {}: {err}", output_path.display()),
                );
                eprintln!("Error writing output: {err}");
                return ExitCode::FAILURE;
            }
            log_event(
                LogLevel::Info,
                "cli",
                &format!(
                    "Converted {} -> {} (pages={}, elapsed={}ms)",
                    input_path.display(),
                    output_path.display(),
                    converted.pages,
                    converted.elapsed_ms
                ),
            );
            println!(
                "Converted {} -> {} ({} page(s), {} ms)",
                input_path.display(),
                output_path.display(),
                converted.pages,
                converted.elapsed_ms
            );
            if let ConversionStatus::ScannedWarning(count) = converted.status {
                println!("Warning: {count} page(s) appear image-only/scanned or blank.");
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            log_event(
                LogLevel::Error,
                "cli",
                &format!("Conversion failed for {}: {err}", input_path.display()),
            );
            eprintln!("Conversion error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_watch_cli(args: &[String]) -> ExitCode {
    let mut positional: Vec<&String> = Vec::new();
    let mut include_front_matter = true;

    for arg in args {
        match arg.as_str() {
            "--no-front-matter" => include_front_matter = false,
            _ => positional.push(arg),
        }
    }

    let cfg = AppConfig::load().unwrap_or_default();
    let spool_dir = positional
        .first()
        .map(|s| PathBuf::from(s.as_str()))
        .or(cfg.spool_dir.clone())
        .or_else(|| default_spool_dir().ok())
        .unwrap_or_else(|| PathBuf::from("spool"));

    let output_dir = positional
        .get(1)
        .map(|s| PathBuf::from(s.as_str()))
        .unwrap_or_else(|| cfg.resolve_output_dir(None).suggested_dir);

    match run_blocking_watcher(&spool_dir, &output_dir, include_front_matter) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            log_event(LogLevel::Error, "watch", &format!("Watcher exited: {err}"));
            eprintln!("Watcher error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!(
        "Print to Markdown {}\n\
         \n\
         Usage:\n\
         \tprint-to-markdown                                       Start system tray & floating dock\n\
         \tprint-to-markdown tray                                  Start system tray & floating dock\n\
         \tprint-to-markdown convert <input> [output.md] [--no-front-matter]\n\
         \tprint-to-markdown watch [spool_dir] [output_dir] [--no-front-matter]\n\
         \n\
         Supported formats: .pdf, .docx, .xlsx, .xlsm, .pptx, .eml, .png, .jpg, .jpeg, .bmp, .tif, .tiff, .webp, .gif",
        env!("CARGO_PKG_VERSION")
    );
}
