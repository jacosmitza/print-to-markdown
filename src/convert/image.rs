// Author: Jaco Smit & Google Gemini
// Date: 2026-12-27
// Purpose: Local-first image OCR converter using Windows 10/11's built-in offline
//          Windows.Media.Ocr.OcrEngine (zero downloads, zero telemetry, zero shell-outs).

use std::path::Path;

use crate::convert::{ConversionError, RawExtractedDocument};

#[cfg(target_os = "windows")]
pub(crate) fn extract_image_ocr(path: &Path) -> Result<RawExtractedDocument, ConversionError> {
    use windows::core::HSTRING;
    use windows::Graphics::Imaging::BitmapDecoder;
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::{FileAccessMode, StorageFile};

    let abs_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    // StorageFile::GetFileFromPathAsync rejects extended-length `\\?\` prefixes on Windows.
    let path_str = abs_path.to_string_lossy();
    let clean_path = path_str.strip_prefix(r"\\?\").unwrap_or(&path_str);

    let hpath = HSTRING::from(clean_path);
    let file = StorageFile::GetFileFromPathAsync(&hpath)
        .map_err(|e| ocr_err(format!("Failed to queue image open: {e}")))?
        .get()
        .map_err(|e| ocr_err(format!("Failed to open image file: {e}")))?;

    let stream = file
        .OpenAsync(FileAccessMode::Read)
        .map_err(|e| ocr_err(format!("Failed to queue image stream read: {e}")))?
        .get()
        .map_err(|e| ocr_err(format!("Failed to open image stream: {e}")))?;

    let decoder = BitmapDecoder::CreateAsync(&stream)
        .map_err(|e| ocr_err(format!("Failed to queue image decoder: {e}")))?
        .get()
        .map_err(|e| ocr_err(format!("Unsupported or corrupt image format: {e}")))?;

    let bitmap = decoder
        .GetSoftwareBitmapAsync()
        .map_err(|e| ocr_err(format!("Failed to queue bitmap decode: {e}")))?
        .get()
        .map_err(|e| ocr_err(format!("Failed to decode image pixels: {e}")))?;

    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|e| {
        ocr_err(format!(
            "Windows OCR engine is unavailable (install a Windows language pack with OCR): {e}"
        ))
    })?;

    let result = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| ocr_err(format!("Failed to queue OCR recognition: {e}")))?
        .get()
        .map_err(|e| ocr_err(format!("OCR recognition failed: {e}")))?;

    let mut lines = Vec::new();
    if let Ok(ocr_lines) = result.Lines() {
        let count = ocr_lines.Size().unwrap_or(0);
        for i in 0..count {
            if let Ok(line) = ocr_lines.GetAt(i) {
                if let Ok(text) = line.Text() {
                    let s = text.to_string();
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        lines.push(trimmed.to_string());
                    }
                }
            }
        }
    }

    let body = if lines.is_empty() {
        "> _Note: OCR completed, but no readable text was detected in this image._".to_string()
    } else {
        lines.join("\n\n")
    };

    let scanned_pages = if lines.is_empty() { 1 } else { 0 };
    Ok(RawExtractedDocument {
        title: path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(ToOwned::to_owned),
        pages: vec![body],
        scanned_pages,
    })
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn extract_image_ocr(_path: &Path) -> Result<RawExtractedDocument, ConversionError> {
    Err(ocr_err(
        "Built-in local OCR is supported on Windows 10/11 only.".to_string(),
    ))
}

fn ocr_err(detail: String) -> ConversionError {
    ConversionError::Parse {
        format: "Image (OCR)",
        detail,
    }
}
