// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Core library root for Print to Markdown (pure safe Rust, local-first).

#![forbid(unsafe_code)]

pub mod config;
pub mod convert;
pub mod instance;
pub mod logger;
pub mod security;
pub mod watcher;

pub use config::{AppConfig, OutputResolution};
pub use convert::{
    convert_file_to_markdown, convert_file_to_markdown_with_options,
    strip_repeating_headers_footers, ConversionOptions, ConversionOutput, ConversionStatus,
    SupportedFormat,
};
pub use logger::{init_logger, log_event, prune_old_logs, LogLevel};
pub use security::{
    ensure_contained_path, reject_symlink_or_reparse, sanitise_filename, validate_file_size,
    write_atomic, MAX_INPUT_BYTES, MAX_OUTPUT_BYTES, MAX_PAGES, MAX_TOTAL_UNZIP_BYTES,
    MAX_ZIP_ENTRY_BYTES,
};
