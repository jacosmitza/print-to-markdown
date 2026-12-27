// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Security guards — bounds checks, symlink/reparse rejection, canonical path
//          containment, Windows reserved filename sanitisation, and atomic file writes.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

/// Strict safety limits to protect memory and CPU from malformed or hostile documents.
pub const MAX_INPUT_BYTES: u64 = 50 * 1024 * 1024; // 50 MiB
pub const MAX_OUTPUT_BYTES: usize = 20 * 1024 * 1024; // 20 MiB
pub const MAX_PAGES: usize = 500;
pub const MAX_ZIP_ENTRY_BYTES: u64 = 20 * 1024 * 1024; // 20 MiB per XML entry
pub const MAX_TOTAL_UNZIP_BYTES: u64 = 100 * 1024 * 1024; // 100 MiB total across entries

#[derive(Debug, Error)]
pub enum SecurityError {
    #[error("Symbolic links and reparse points are not permitted: {0}")]
    SymlinkRejected(PathBuf),
    #[error("Path escapes its allowed directory boundary: {0}")]
    PathEscape(PathBuf),
    #[error("Input file is too large ({actual} bytes; maximum allowed is {limit} bytes)")]
    InputTooLarge { actual: u64, limit: u64 },
    #[error("Converted Markdown exceeds output limit ({actual} bytes; maximum allowed is {limit} bytes)")]
    OutputTooLarge { actual: usize, limit: usize },
    #[error("Document exceeds maximum page/slide/sheet limit ({actual}; maximum allowed is {limit})")]
    TooManyPages { actual: usize, limit: usize },
    #[error("ZIP archive entry exceeds safe decompression limit ({actual} bytes; max {limit} bytes)")]
    ZipBombDetected { actual: u64, limit: u64 },
    #[error("I/O error during security validation: {0}")]
    Io(#[from] std::io::Error),
}

/// Rejects symbolic links and (on Windows) NTFS reparse points / junctions.
pub fn reject_symlink_or_reparse(path: &Path) -> Result<(), SecurityError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(SecurityError::SymlinkRejected(path.to_path_buf()));
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(SecurityError::SymlinkRejected(path.to_path_buf()));
        }
    }
    Ok(())
}

/// Ensures `candidate` resolves canonically inside `allowed_root`.
pub fn ensure_contained_path(allowed_root: &Path, candidate: &Path) -> Result<PathBuf, SecurityError> {
    reject_symlink_or_reparse(allowed_root)?;
    let root_canon = fs::canonicalize(allowed_root)?;
    let target_canon = if candidate.exists() {
        reject_symlink_or_reparse(candidate)?;
        fs::canonicalize(candidate)?
    } else {
        let parent = candidate
            .parent()
            .ok_or_else(|| SecurityError::PathEscape(candidate.to_path_buf()))?;
        let file_name = candidate
            .file_name()
            .ok_or_else(|| SecurityError::PathEscape(candidate.to_path_buf()))?;
        reject_symlink_or_reparse(parent)?;
        fs::canonicalize(parent)?.join(file_name)
    };

    if !target_canon.starts_with(&root_canon) {
        return Err(SecurityError::PathEscape(candidate.to_path_buf()));
    }
    Ok(target_canon)
}

/// Validates that an input file is not a symlink/reparse point and fits within `MAX_INPUT_BYTES`.
pub fn validate_file_size(path: &Path, max_bytes: u64) -> Result<u64, SecurityError> {
    reject_symlink_or_reparse(path)?;
    let meta = fs::metadata(path)?;
    let len = meta.len();
    if len > max_bytes {
        return Err(SecurityError::InputTooLarge {
            actual: len,
            limit: max_bytes,
        });
    }
    Ok(len)
}

/// Validates converted Markdown byte size against `MAX_OUTPUT_BYTES`.
pub fn validate_output_size(bytes: &[u8]) -> Result<(), SecurityError> {
    if bytes.len() > MAX_OUTPUT_BYTES {
        return Err(SecurityError::OutputTooLarge {
            actual: bytes.len(),
            limit: MAX_OUTPUT_BYTES,
        });
    }
    Ok(())
}

/// Sanitises an arbitrary filename stem so it is safe on Windows filesystems.
/// Strips forbidden characters, trailing dots/spaces, control chars, and prefixes
/// Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1–9`, `LPT1–9`).
pub fn sanitise_filename(raw: &str) -> String {
    let mut cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control()
                || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                c
            }
        })
        .collect();

    cleaned = cleaned.trim().trim_end_matches(['.', ' ']).to_string();

    if cleaned.is_empty() {
        cleaned = "document".to_string();
    }

    // Limit length to keep full paths comfortably under Windows MAX_PATH.
    if cleaned.chars().count() > 120 {
        cleaned = cleaned.chars().take(120).collect();
        cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
    }

    // Prefix reserved Windows device names (case-insensitive, with or without extension).
    let base = cleaned
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    if is_windows_reserved_name(&base) {
        cleaned = format!("_{cleaned}");
    }

    cleaned
}

fn is_windows_reserved_name(upper_stem: &str) -> bool {
    matches!(
        upper_stem,
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Writes `content` atomically to `destination` via a sibling temporary file.
pub fn write_atomic(destination: &Path, content: &[u8]) -> Result<(), SecurityError> {
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    reject_symlink_or_reparse(parent)?;

    if destination.exists() {
        reject_symlink_or_reparse(destination)?;
    }

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let temp_name = format!(".ptm-tmp-{pid}-{nonce}.tmp");
    let temp_path = parent.join(temp_name);

    let mut file: File = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)?;

    let write_res = file.write_all(content).and_then(|()| file.sync_all());
    drop(file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp_path);
        return Err(SecurityError::Io(err));
    }

    // Windows requires removing existing destination before rename in some std versions,
    // or using atomic overwrite. Handle cleanly without leaving orphaned temp files.
    if let Err(err) = fs::rename(&temp_path, destination) {
        if destination.exists() {
            let _ = fs::remove_file(destination);
            if let Err(err2) = fs::rename(&temp_path, destination) {
                let _ = fs::remove_file(&temp_path);
                return Err(SecurityError::Io(err2));
            }
        } else {
            let _ = fs::remove_file(&temp_path);
            return Err(SecurityError::Io(err));
        }
    }

    Ok(())
}
