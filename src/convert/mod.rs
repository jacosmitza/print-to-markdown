// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Format dispatcher, YAML front matter generator, repeating header/footer
//          stripper, and shared safe XML/ZIP/GFM helpers.

pub mod docx;
pub mod eml;
pub mod image;
pub mod pdf;
pub mod pptx;
pub mod xlsx;

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

use chrono::Utc;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::security::{
    validate_file_size, validate_output_size, SecurityError, MAX_INPUT_BYTES, MAX_PAGES,
    MAX_TOTAL_UNZIP_BYTES, MAX_ZIP_ENTRY_BYTES,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupportedFormat {
    Pdf,
    Docx,
    Xlsx,
    Pptx,
    Eml,
    Image,
}

impl SupportedFormat {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "pdf" => Some(Self::Pdf),
            "docx" => Some(Self::Docx),
            "xlsx" | "xlsm" => Some(Self::Xlsx),
            "pptx" => Some(Self::Pptx),
            "eml" => Some(Self::Eml),
            "png" | "jpg" | "jpeg" | "bmp" | "tif" | "tiff" | "webp" | "gif" => Some(Self::Image),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Docx => "Word (.docx)",
            Self::Xlsx => "Excel (.xlsx)",
            Self::Pptx => "PowerPoint (.pptx)",
            Self::Eml => "Email (.eml)",
            Self::Image => "Image (OCR)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConversionOptions {
    pub include_front_matter: bool,
    pub strip_headers_footers: bool,
    /// Optional password for encrypted PDFs; zeroised on drop.
    pub pdf_password: Option<Zeroizing<String>>,
}

impl Default for ConversionOptions {
    fn default() -> Self {
        Self {
            include_front_matter: true,
            strip_headers_footers: true,
            pdf_password: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversionStatus {
    Ok,
    ScannedWarning(usize),
}

#[derive(Debug, Clone)]
pub struct ConversionOutput {
    pub title: String,
    pub markdown: String,
    pub pages: usize,
    pub elapsed_ms: u128,
    pub format: SupportedFormat,
    pub status: ConversionStatus,
}

#[derive(Debug, Error)]
pub enum ConversionError {
    #[error("Unsupported file format (supported: .pdf, .docx, .xlsx, .pptx, .eml, .png, .jpg, .jpeg, .bmp, .tif, .tiff, .webp, .gif): {0}")]
    UnsupportedFormat(String),
    #[error("This PDF is password-protected. Please enter the password to continue.")]
    PasswordRequired,
    #[error("Incorrect PDF password. Please try again.")]
    InvalidPassword,
    #[error("Security limit violated: {0}")]
    Security(#[from] SecurityError),
    #[error("Failed to read file: {0}")]
    Io(#[from] std::io::Error),
    #[error("Failed to parse {format}: {detail}")]
    Parse {
        format: &'static str,
        detail: String,
    },
}

pub(crate) struct RawExtractedDocument {
    pub title: Option<String>,
    pub pages: Vec<String>,
    pub scanned_pages: usize,
}

/// Convenience entry point using default options (front matter enabled, header/footer stripping on).
pub fn convert_file_to_markdown(path: &Path) -> Result<ConversionOutput, ConversionError> {
    convert_file_to_markdown_with_options(path, &ConversionOptions::default())
}

/// Converts a supported document into clean GitHub-Flavoured Markdown with strict bounds checks.
pub fn convert_file_to_markdown_with_options(
    path: &Path,
    options: &ConversionOptions,
) -> Result<ConversionOutput, ConversionError> {
    let start = Instant::now();
    let format = SupportedFormat::from_path(path)
        .ok_or_else(|| ConversionError::UnsupportedFormat(path.display().to_string()))?;

    validate_file_size(path, MAX_INPUT_BYTES)?;
    let bytes = fs::read(path)?;

    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Document")
        .to_string();

    let mut extracted = match format {
        SupportedFormat::Pdf => pdf::extract_pdf(&bytes, options.pdf_password.as_ref())?,
        SupportedFormat::Docx => docx::extract_docx(&bytes)?,
        SupportedFormat::Xlsx => xlsx::extract_xlsx(&bytes)?,
        SupportedFormat::Pptx => pptx::extract_pptx(&bytes)?,
        SupportedFormat::Eml => eml::extract_eml(&bytes)?,
        SupportedFormat::Image => image::extract_image_ocr(path)?,
    };

    let page_count = extracted.pages.len().max(1);
    if page_count > MAX_PAGES {
        return Err(ConversionError::Security(SecurityError::TooManyPages {
            actual: page_count,
            limit: MAX_PAGES,
        }));
    }

    if options.strip_headers_footers && extracted.pages.len() >= 3 {
        extracted.pages = strip_repeating_headers_footers(&extracted.pages);
    }

    let title = extracted
        .title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(fallback_title);

    let body = extracted
        .pages
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n---\n\n");

    let mut markdown = String::new();
    if options.include_front_matter {
        let source_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown");
        let generated_utc = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        markdown.push_str("---\n");
        markdown.push_str(&format!("title: \"{}\"\n", escape_yaml(&title)));
        markdown.push_str(&format!("source: \"{}\"\n", escape_yaml(source_name)));
        markdown.push_str(&format!("format: \"{}\"\n", format.label()));
        markdown.push_str(&format!("generated_utc: \"{generated_utc}\"\n"));
        markdown.push_str(&format!("pages: {page_count}\n"));
        markdown.push_str("---\n\n");
    }

    markdown.push_str(&body);
    if !markdown.ends_with('\n') {
        markdown.push('\n');
    }

    validate_output_size(markdown.as_bytes())?;

    let status = if extracted.scanned_pages > 0 {
        ConversionStatus::ScannedWarning(extracted.scanned_pages)
    } else {
        ConversionStatus::Ok
    };

    Ok(ConversionOutput {
        title,
        markdown,
        pages: page_count,
        elapsed_ms: start.elapsed().as_millis(),
        format,
        status,
    })
}

/// Strips lines appearing identically at the top or bottom of at least 60% of pages
/// (minimum 3 pages) to eliminate noisy repeating running headers and footers.
pub fn strip_repeating_headers_footers(pages: &[String]) -> Vec<String> {
    if pages.len() < 3 {
        return pages.to_vec();
    }

    let threshold = (pages.len() * 3).div_ceil(5); // ceil(0.6 * N)
    let mut top_counts: HashMap<String, usize> = HashMap::new();
    let mut bottom_counts: HashMap<String, usize> = HashMap::new();

    for page in pages {
        let lines: Vec<&str> = page
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if let Some(first) = lines.first() {
            if first.len() <= 140 {
                *top_counts.entry(normalise_running_line(first)).or_insert(0) += 1;
            }
        }
        if lines.len() > 1 {
            if let Some(last) = lines.last() {
                if last.len() <= 140 {
                    *bottom_counts
                        .entry(normalise_running_line(last))
                        .or_insert(0) += 1;
                }
            }
        }
    }

    pages
        .iter()
        .map(|page| {
            let mut lines: Vec<&str> = page.lines().collect();

            // Trim repeating top line (skip leading blanks).
            if let Some(idx) = lines.iter().position(|l| !l.trim().is_empty()) {
                let key = normalise_running_line(lines[idx].trim());
                if top_counts.get(&key).copied().unwrap_or(0) >= threshold {
                    lines.remove(idx);
                }
            }
            // Trim repeating bottom line (skip trailing blanks).
            if let Some(idx) = lines.iter().rposition(|l| !l.trim().is_empty()) {
                let key = normalise_running_line(lines[idx].trim());
                if bottom_counts.get(&key).copied().unwrap_or(0) >= threshold {
                    lines.remove(idx);
                }
            }

            lines.join("\n").trim().to_string()
        })
        .collect()
}

/// Normalises page numbers in running headers/footers (e.g. "Page 1 of 5" -> "page # of #").
fn normalise_running_line(line: &str) -> String {
    line.to_ascii_lowercase()
        .split_whitespace()
        .map(|tok| {
            if tok.chars().all(|c| c.is_ascii_digit()) {
                "#"
            } else {
                tok
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn escape_yaml(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], " ")
}

pub(crate) fn escape_md_cell(value: &str) -> String {
    value
        .replace('|', "\\|")
        .replace(['\r', '\n'], " ")
        .trim()
        .to_string()
}

/// Renders a 2D vector of string rows into a clean GitHub-Flavoured Markdown table.
pub(crate) fn render_gfm_table(rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let col_count = rows.iter().map(Vec::len).max().unwrap_or(0);
    if col_count == 0 {
        return String::new();
    }

    let mut out = String::new();
    for (r_idx, row) in rows.iter().enumerate() {
        out.push('|');
        for c in 0..col_count {
            let cell = row.get(c).map(|s| escape_md_cell(s)).unwrap_or_default();
            out.push(' ');
            out.push_str(&cell);
            out.push_str(" |");
        }
        out.push('\n');
        if r_idx == 0 {
            out.push('|');
            for _ in 0..col_count {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out
}

/// Reads a single entry from a ZIP archive with strict per-entry and cumulative byte limits
/// to defend against zip-bomb attacks.
pub(crate) fn read_zip_entry_bounded<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    cumulative_bytes: &mut u64,
) -> Result<Option<String>, ConversionError> {
    let entry = match archive.by_name(name) {
        Ok(f) => f,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(err) => {
            return Err(ConversionError::Parse {
                format: "Office OpenXML",
                detail: format!("Failed to open archive entry '{name}': {err}"),
            })
        }
    };

    if entry.size() > MAX_ZIP_ENTRY_BYTES {
        return Err(ConversionError::Security(SecurityError::ZipBombDetected {
            actual: entry.size(),
            limit: MAX_ZIP_ENTRY_BYTES,
        }));
    }

    let mut limited = entry.take(MAX_ZIP_ENTRY_BYTES + 1);
    let mut buf = Vec::new();
    limited.read_to_end(&mut buf)?;

    if (buf.len() as u64) > MAX_ZIP_ENTRY_BYTES {
        return Err(ConversionError::Security(SecurityError::ZipBombDetected {
            actual: buf.len() as u64,
            limit: MAX_ZIP_ENTRY_BYTES,
        }));
    }

    *cumulative_bytes = cumulative_bytes.saturating_add(buf.len() as u64);
    if *cumulative_bytes > MAX_TOTAL_UNZIP_BYTES {
        return Err(ConversionError::Security(SecurityError::ZipBombDetected {
            actual: *cumulative_bytes,
            limit: MAX_TOTAL_UNZIP_BYTES,
        }));
    }

    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}
