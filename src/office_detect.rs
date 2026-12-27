// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Best-effort detection of the original folder of an active Office document
//          (Word, Excel, PowerPoint) without shell-outs to cmd.exe or PowerShell.

use std::path::{Path, PathBuf};

/// Attempts to locate the parent directory of a dropped file directly, or best-effort
/// matches a foreground Office window title against common user folders (Documents,
/// Desktop, Downloads, OneDrive) when a print job arrives via Level 1 spool queue.
pub fn detect_source_folder(
    input_hint: Option<&Path>,
    spool_dir: Option<&Path>,
) -> Option<PathBuf> {
    // Direct drop: always prefer the dropped file's parent folder unless it lives in spool.
    if let Some(path) = input_hint {
        if let Some(parent) = path.parent() {
            let is_spool = spool_dir.is_some_and(|s| parent.starts_with(s));
            if !is_spool && parent.is_dir() {
                return Some(parent.to_path_buf());
            }
        }
    }

    // Level 1 print job: inspect foreground window title for an Office document name.
    let title = foreground_window_title()?;
    let doc_stem = extract_office_title_stem(&title)?;
    find_matching_document_folder(&doc_stem)
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn foreground_window_title() -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};

    // SAFETY: GetForegroundWindow takes no pointers. GetWindowTextW writes at most buf.len()
    // UTF-16 code units into our stack-allocated slice and returns the length written.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut buf = [0u16; 512];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len <= 0 {
            return None;
        }
        let text = String::from_utf16_lossy(&buf[..len as usize]);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn foreground_window_title() -> Option<String> {
    None
}

/// Extracts the document stem from titles such as:
/// - "Quarterly Report.docx - Word"
/// - "Budget.xlsx - Excel"
/// - "Roadmap.pptx - PowerPoint"
fn extract_office_title_stem(title: &str) -> Option<String> {
    for suffix in [" - Word", " - Excel", " - PowerPoint", " - Adobe Acrobat"] {
        if let Some(left) = title.strip_suffix(suffix) {
            let trimmed = left.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Searches direct children of user-owned document folders (bounded, no deep crawl)
/// for a matching filename so the Save dialog pre-fills the likely original folder.
fn find_matching_document_folder(filename_or_stem: &str) -> Option<PathBuf> {
    let target_lower = filename_or_stem.to_ascii_lowercase();
    let mut roots = Vec::new();

    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let p = PathBuf::from(profile);
        roots.push(p.join("Documents"));
        roots.push(p.join("Desktop"));
        roots.push(p.join("Downloads"));
    }
    if let Some(onedrive) = std::env::var_os("OneDrive") {
        let od = PathBuf::from(onedrive);
        roots.push(od.join("Documents"));
        roots.push(od);
    }

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten().take(250) {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_ascii_lowercase());
            let file_stem = path
                .file_stem()
                .and_then(|n| n.to_str())
                .map(|s| s.to_ascii_lowercase());
            if file_name.as_deref() == Some(target_lower.as_str())
                || file_stem.as_deref() == Some(target_lower.as_str())
            {
                return path.parent().map(Path::to_path_buf);
            }
        }
    }
    None
}
