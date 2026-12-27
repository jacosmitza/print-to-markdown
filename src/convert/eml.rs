// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Pure-Rust Email (.eml) to GFM Markdown converter using `mail-parser`.
//          Lists attachment names safely without writing untrusted attachments to disk.

use mail_parser::{Address, MessageParser, MimeHeaders};

use crate::convert::{ConversionError, RawExtractedDocument};

pub(crate) fn extract_eml(bytes: &[u8]) -> Result<RawExtractedDocument, ConversionError> {
    let message = MessageParser::default()
        .parse(bytes)
        .ok_or_else(|| ConversionError::Parse {
            format: "Email (.eml)",
            detail: "Could not parse RFC 5322 email message".to_string(),
        })?;

    let subject = message.subject().unwrap_or("Untitled Email").to_string();
    let from = format_addresses(message.from());
    let to = format_addresses(message.to());
    let cc = format_addresses(message.cc());
    let date = message
        .date()
        .map(|d| d.to_rfc3339())
        .unwrap_or_else(|| "Unknown".to_string());

    let mut md = format!("# {subject}\n\n");
    md.push_str(&format!("- **From:** {from}\n"));
    md.push_str(&format!("- **To:** {to}\n"));
    if !cc.is_empty() && cc != "Unknown" {
        md.push_str(&format!("- **Cc:** {cc}\n"));
    }
    md.push_str(&format!("- **Date:** {date}\n\n"));

    if let Some(text) = message.body_text(0) {
        md.push_str(text.trim());
    } else if let Some(html) = message.body_html(0) {
        md.push_str(&strip_html_basic(&html));
    } else {
        md.push_str("_No readable message body found._");
    }

    let attachments: Vec<String> = message
        .attachments()
        .filter_map(|part| part.attachment_name().map(ToOwned::to_owned))
        .collect();
    if !attachments.is_empty() {
        md.push_str("\n\n## Attachments (not extracted)\n\n");
        for name in attachments {
            md.push_str(&format!("- `{name}`\n"));
        }
    }

    Ok(RawExtractedDocument {
        title: Some(subject),
        pages: vec![md.trim().to_string()],
        scanned_pages: 0,
    })
}

fn format_addresses(addr: Option<&Address<'_>>) -> String {
    let Some(addr) = addr else {
        return "Unknown".to_string();
    };
    let list: Vec<String> = addr
        .iter()
        .map(|item| match (item.name(), item.address()) {
            (Some(name), Some(email)) => format!("{name} <{email}>"),
            (None, Some(email)) => email.to_string(),
            (Some(name), None) => name.to_string(),
            (None, None) => "Unknown".to_string(),
        })
        .collect();
    if list.is_empty() {
        "Unknown".to_string()
    } else {
        list.join(", ")
    }
}

/// Safe, zero-dependency HTML-to-text/Markdown fallback that ignores `<script>` and `<style>`.
fn strip_html_basic(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut skip_block = false;
    let mut tag_buf = String::new();

    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag_buf.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let tag = tag_buf.trim().to_ascii_lowercase();
                if tag.starts_with("script") || tag.starts_with("style") {
                    skip_block = true;
                } else if tag.starts_with("/script") || tag.starts_with("/style") {
                    skip_block = false;
                } else if matches!(
                    tag.split_whitespace().next(),
                    Some(
                        "br" | "br/" | "p" | "/p" | "/div" | "/tr" | "/li" | "/h1" | "/h2" | "/h3"
                    )
                ) {
                    out.push('\n');
                }
            }
            _ if in_tag => tag_buf.push(ch),
            _ if skip_block => {}
            _ => out.push(ch),
        }
    }

    // Decode the most common HTML entities and collapse excessive blank lines.
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");

    decoded
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}
