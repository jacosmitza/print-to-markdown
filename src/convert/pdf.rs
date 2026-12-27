// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Pure-Rust PDF-to-Markdown extraction using `yolowpdf`, with in-memory decryption
//          for password-protected PDFs via `lopdf`. No plaintext temp files touch disk.

use lopdf::Document as LopdfDocument;
use zeroize::Zeroizing;

use crate::convert::{ConversionError, RawExtractedDocument};
use crate::security::{SecurityError, MAX_INPUT_BYTES, MAX_PAGES};

pub(crate) fn extract_pdf(
    bytes: &[u8],
    password: Option<&Zeroizing<String>>,
) -> Result<RawExtractedDocument, ConversionError> {
    if (bytes.len() as u64) > MAX_INPUT_BYTES {
        return Err(ConversionError::Security(SecurityError::InputTooLarge {
            actual: bytes.len() as u64,
            limit: MAX_INPUT_BYTES,
        }));
    }

    // Attempt direct extraction first when no password is supplied.
    // If the PDF is encrypted, inspect/decrypt strictly in memory via lopdf.
    let decrypted_bytes: Option<Vec<u8>> = if let Some(pw) = password {
        Some(decrypt_pdf_in_memory(bytes, pw.as_str())?)
    } else if is_pdf_encrypted(bytes) {
        // Try empty user password first (some PDFs set owner permissions only).
        match decrypt_pdf_in_memory(bytes, "") {
            Ok(unlocked) => Some(unlocked),
            Err(_) => return Err(ConversionError::PasswordRequired),
        }
    } else {
        None
    };

    let target = decrypted_bytes.as_deref().unwrap_or(bytes);
    let doc = match yolowpdf::extract(target) {
        Ok(d) => d,
        Err(err) => {
            let msg = err.to_string();
            let lower = msg.to_ascii_lowercase();
            if lower.contains("encrypt") || lower.contains("password") {
                return if password.is_some() {
                    Err(ConversionError::InvalidPassword)
                } else {
                    Err(ConversionError::PasswordRequired)
                };
            }
            return Err(ConversionError::Parse {
                format: "PDF",
                detail: msg,
            });
        }
    };

    if doc.pages.len() > MAX_PAGES {
        return Err(ConversionError::Security(SecurityError::TooManyPages {
            actual: doc.pages.len(),
            limit: MAX_PAGES,
        }));
    }

    let mut pages = Vec::with_capacity(doc.pages.len().max(1));
    let mut scanned_pages = 0usize;

    if doc.pages.is_empty() {
        let trimmed = doc.markdown.trim();
        if trimmed.is_empty() {
            scanned_pages = 1;
            pages.push(
                "> _Note: This PDF appears to contain scanned/image-only content or no extractable text._"
                    .to_string(),
            );
        } else {
            pages.push(trimmed.to_string());
        }
    } else {
        for (idx, page) in doc.pages.iter().enumerate() {
            let text = page.markdown.trim();
            if text.is_empty() {
                scanned_pages += 1;
                pages.push(format!(
                    "> _Note: Page {} appears to be image-only/scanned or blank (no extractable text)._",
                    idx + 1
                ));
            } else {
                pages.push(text.to_string());
            }
        }
    }

    Ok(RawExtractedDocument {
        title: None,
        pages,
        scanned_pages,
    })
}

fn is_pdf_encrypted(bytes: &[u8]) -> bool {
    LopdfDocument::load_mem(bytes)
        .map(|d| d.is_encrypted())
        .unwrap_or(false)
}

fn decrypt_pdf_in_memory(bytes: &[u8], password: &str) -> Result<Vec<u8>, ConversionError> {
    let mut doc = LopdfDocument::load_mem(bytes).map_err(|err| ConversionError::Parse {
        format: "PDF",
        detail: format!("Could not read encrypted PDF structure: {err}"),
    })?;

    if !doc.is_encrypted() {
        return Ok(bytes.to_vec());
    }

    doc.decrypt(password)
        .map_err(|_| ConversionError::InvalidPassword)?;

    // Strip the /Encrypt trailer entry so yolowpdf reads clean decrypted streams.
    doc.trailer.remove(b"Encrypt");

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|err| ConversionError::Parse {
            format: "PDF",
            detail: format!("Failed to serialise decrypted PDF in memory: {err}"),
        })?;

    Ok(out)
}
