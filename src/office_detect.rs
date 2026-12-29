// Author: Jaco Smit & Google Gemini
// Date: 2026-12-29
// Purpose: Best-effort detection of the original folder and filename stem of an active
//          document (Word, Excel, PowerPoint, Acrobat, Notepad, LibreOffice, browsers, Outlook)
//          without shell-outs to cmd.exe or PowerShell.

use std::path::{Path, PathBuf};

/// Best-effort source metadata detected for a dropped or printed file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DetectedSource {
    pub folder: Option<PathBuf>,
    pub original_stem: Option<String>,
}

/// Detects both the original folder and original filename stem (without extension)
/// so printed `.md` files preserve the source document's name instead of `print-job-<ts>.md`.
pub fn detect_source_info(input_hint: Option<&Path>, spool_dir: Option<&Path>) -> DetectedSource {
    // Direct drop / Send To: use the file's own parent folder and exact stem.
    if let Some(path) = input_hint {
        let is_spool = path
            .parent()
            .is_some_and(|parent| spool_dir.is_some_and(|s| parent.starts_with(s)));
        if !is_spool {
            let folder = path.parent().filter(|p| p.is_dir()).map(Path::to_path_buf);
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(ToOwned::to_owned);
            return DetectedSource {
                folder,
                original_stem: stem,
            };
        }
    }

    // Level 1 print job: inspect foreground window title before the Save prompt opens.
    let Some(title) = foreground_window_title() else {
        return DetectedSource::default();
    };
    let Some(stem) = extract_source_stem_from_title(&title) else {
        return DetectedSource::default();
    };
    let folder = find_matching_document_folder(&stem);
    DetectedSource {
        folder,
        original_stem: Some(stem),
    }
}

/// Backwards-compatible wrapper returning only the detected source folder.
#[allow(dead_code)]
pub fn detect_source_folder(
    input_hint: Option<&Path>,
    spool_dir: Option<&Path>,
) -> Option<PathBuf> {
    detect_source_info(input_hint, spool_dir).folder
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

/// Extracts the clean document stem (stripping app suffix and known document extension)
/// from window titles such as:
/// - "Quarterly Report.docx - Word" -> "Quarterly Report"
/// - "Budget.xlsx - Excel" -> "Budget"
/// - "Notes.txt - Notepad" -> "Notes"
/// - "Invoice.pdf - Microsoft Edge" -> "Invoice"
pub fn extract_source_stem_from_title(title: &str) -> Option<String> {
    const SUFFIXES: [&str; 12] = [
        " - Word",
        " - Excel",
        " - PowerPoint",
        " - Adobe Acrobat",
        " - Notepad",
        " - LibreOffice Writer",
        " - LibreOffice Calc",
        " - LibreOffice Impress",
        " - Microsoft Edge",
        " - Google Chrome",
        " - Brave",
        " - Outlook",
    ];
    let raw = SUFFIXES
        .iter()
        .find_map(|suffix| title.strip_suffix(suffix))
        .map(str::trim)?;
    if raw.is_empty() {
        return None;
    }

    // Strip a leading unsaved marker (e.g. "*Notes.txt") and known file extensions.
    let cleaned = raw.trim_start_matches('*').trim();
    let stem = strip_known_extension(cleaned);
    let final_stem = stem.trim();
    if final_stem.is_empty() {
        None
    } else {
        Some(final_stem.to_string())
    }
}

fn strip_known_extension(name: &str) -> &str {
    const EXTS: [&str; 15] = [
        ".docx", ".doc", ".xlsx", ".xlsm", ".xls", ".pptx", ".ppt", ".pdf", ".eml", ".txt", ".png",
        ".jpg", ".jpeg", ".webp", ".bmp",
    ];
    let lower = name.to_ascii_lowercase();
    for ext in EXTS {
        if lower.ends_with(ext) && name.len() > ext.len() {
            return &name[..name.len() - ext.len()];
        }
    }
    name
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

#[cfg(test)]
mod tests {
    use super::extract_source_stem_from_title;

    #[test]
    fn extracts_clean_stems_from_common_window_titles() {
        assert_eq!(
            extract_source_stem_from_title("Quarterly Report.docx - Word"),
            Some("Quarterly Report".to_string())
        );
        assert_eq!(
            extract_source_stem_from_title("Budget.xlsx - Excel"),
            Some("Budget".to_string())
        );
        assert_eq!(
            extract_source_stem_from_title("*Notes.txt - Notepad"),
            Some("Notes".to_string())
        );
        assert_eq!(
            extract_source_stem_from_title("Invoice.pdf - Microsoft Edge"),
            Some("Invoice".to_string())
        );
        assert_eq!(
            extract_source_stem_from_title("Roadmap.pptx - PowerPoint"),
            Some("Roadmap".to_string())
        );
        assert_eq!(extract_source_stem_from_title("Unknown Window"), None);
    }
}
