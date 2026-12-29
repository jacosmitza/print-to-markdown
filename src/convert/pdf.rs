// Author: Jaco Smit & Google Gemini
// Date: 2026-12-29
// Purpose: Pure-Rust PDF-to-Markdown extraction using `yolowpdf`, with in-memory decryption
//          for password-protected PDFs (RC4 & AES-256 V=5 R=5/6) via `lopdf 0.48`.
//          No plaintext temp files touch disk.

use lopdf::encryption::DecryptionError;
use lopdf::{Document as LopdfDocument, Error as LopdfError};
use zeroize::Zeroizing;

use crate::convert::{ConversionError, RawExtractedDocument};
use crate::logger::{log_event, LogLevel};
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
    let decrypted: Option<(Vec<u8>, LopdfDocument)> = if let Some(pw) = password {
        match decrypt_pdf_in_memory(bytes, pw.as_str()) {
            Ok(unlocked) => Some(unlocked),
            Err(ConversionError::InvalidPassword) => {
                let trimmed = pw.as_str().trim();
                if trimmed != pw.as_str() && !trimmed.is_empty() {
                    Some(decrypt_pdf_in_memory(bytes, trimmed)?)
                } else {
                    return Err(ConversionError::InvalidPassword);
                }
            }
            Err(other) => return Err(other),
        }
    } else if is_pdf_encrypted(bytes) {
        // Try empty user password first (some PDFs set owner permissions only).
        match decrypt_pdf_in_memory(bytes, "") {
            Ok(unlocked) => Some(unlocked),
            Err(ConversionError::InvalidPassword) => return Err(ConversionError::PasswordRequired),
            Err(other) => return Err(other),
        }
    } else {
        None
    };

    let target = decrypted
        .as_ref()
        .map(|(b, _)| b.as_slice())
        .unwrap_or(bytes);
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
            // If lopdf already decrypted the PDF in memory but yolowpdf could not re-parse
            // the re-serialised stream/xref layout (e.g. "document has no pages"), extract
            // text per page directly from the decrypted lopdf::Document.
            if let Some((ref dec_bytes, ref lopdf_doc)) = decrypted {
                log_event(
                    LogLevel::Warn,
                    "pdf-decrypt",
                    &format!(
                        "yolowpdf failed after decrypt ({msg}); falling back to lopdf text extraction (pages={})",
                        lopdf_doc.get_pages().len()
                    ),
                );
                return extract_pages_from_decrypted_lopdf(lopdf_doc, dec_bytes);
            }
            return Err(ConversionError::Parse {
                format: "PDF",
                detail: msg,
            });
        }
    };

    if doc.pages.is_empty() && doc.markdown.trim().is_empty() {
        if let Some((ref dec_bytes, ref lopdf_doc)) = decrypted {
            log_event(
                LogLevel::Warn,
                "pdf-decrypt",
                &format!(
                    "yolowpdf returned empty output after decrypt; falling back to lopdf (pages={})",
                    lopdf_doc.get_pages().len()
                ),
            );
            return extract_pages_from_decrypted_lopdf(lopdf_doc, dec_bytes);
        }
    }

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

fn decrypt_pdf_in_memory(
    bytes: &[u8],
    password: &str,
) -> Result<(Vec<u8>, LopdfDocument), ConversionError> {
    // Use load_mem_with_options so lopdf 0.48 decrypts compressed PDF 1.5+ /ObjStm
    // object streams during parsing instead of skipping them and leaving objects=0.
    let mut doc = match LopdfDocument::load_mem_with_options(
        bytes,
        lopdf::LoadOptions::with_password(password),
    ) {
        Ok(d) => d,
        Err(LopdfError::Decryption(DecryptionError::IncorrectPassword)) => {
            return Err(ConversionError::InvalidPassword);
        }
        Err(err) => {
            let msg = err.to_string();
            let lower = msg.to_ascii_lowercase();
            if lower.contains("invalid password") || lower.contains("incorrect password") {
                return Err(ConversionError::InvalidPassword);
            }
            return Err(ConversionError::Parse {
                format: "PDF",
                detail: format!("Failed to decrypt PDF: {msg}"),
            });
        }
    };

    // Strip /Encrypt so yolowpdf reads clean decrypted streams.
    doc.trailer.remove(b"Encrypt");

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|err| ConversionError::Parse {
            format: "PDF",
            detail: format!("Failed to serialise decrypted PDF in memory: {err}"),
        })?;

    Ok((out, doc))
}

fn extract_pages_from_decrypted_lopdf(
    doc: &LopdfDocument,
    decrypted_bytes: &[u8],
) -> Result<RawExtractedDocument, ConversionError> {
    let mut active_doc = None;
    let mut page_map = doc.get_pages();

    if page_map.is_empty() {
        // Re-load from the decrypted byte buffer so PDF 1.5+ /ObjStm object streams
        // containing /Catalog or /Pages are re-indexed cleanly after decryption.
        if let Ok(mut reloaded) = LopdfDocument::load_mem(decrypted_bytes) {
            reloaded.decompress();
            let reloaded_pages = reloaded.get_pages();
            if !reloaded_pages.is_empty() {
                page_map = reloaded_pages;
                active_doc = Some(reloaded);
            }
        }
    }

    let doc_ref = active_doc.as_ref().unwrap_or(doc);
    if page_map.len() > MAX_PAGES {
        return Err(ConversionError::Security(SecurityError::TooManyPages {
            actual: page_map.len(),
            limit: MAX_PAGES,
        }));
    }
    if page_map.is_empty() {
        let obj_count = doc_ref.objects.len();
        let has_root = doc_ref.trailer.has(b"Root");
        log_event(
            LogLevel::Warn,
            "pdf-decrypt",
            &format!(
                "No pages found after decrypt (version={}, objects={obj_count}, has_root={has_root})",
                doc_ref.version
            ),
        );
        return Err(ConversionError::Parse {
            format: "PDF",
            detail: format!(
                "Decrypted PDF contains no readable pages (objects={obj_count}, has_root={has_root})."
            ),
        });
    }

    let mut page_nums: Vec<u32> = page_map.keys().copied().collect();
    page_nums.sort_unstable();

    let mut pages = Vec::with_capacity(page_nums.len());
    let mut scanned_pages = 0usize;

    for (idx, page_num) in page_nums.into_iter().enumerate() {
        let raw = doc_ref.extract_text(&[page_num]).unwrap_or_default();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            scanned_pages += 1;
            pages.push(format!(
                "> _Note: Page {} appears to be image-only/scanned or blank (no extractable text)._",
                idx + 1
            ));
        } else {
            pages.push(trimmed.to_string());
        }
    }

    Ok(RawExtractedDocument {
        title: None,
        pages,
        scanned_pages,
    })
}
