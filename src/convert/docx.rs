// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Pure-Rust Word (.docx) to GFM Markdown converter using `zip` and `quick-xml`.

use std::io::Cursor;

use quick_xml::events::Event;
use quick_xml::Reader;
use zip::ZipArchive;

use crate::convert::{
    read_zip_entry_bounded, render_gfm_table, ConversionError, RawExtractedDocument,
};

pub(crate) fn extract_docx(bytes: &[u8]) -> Result<RawExtractedDocument, ConversionError> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor).map_err(|err| ConversionError::Parse {
        format: "Word (.docx)",
        detail: format!("Invalid ZIP container: {err}"),
    })?;

    let mut unzipped = 0u64;
    let xml = read_zip_entry_bounded(&mut archive, "word/document.xml", &mut unzipped)?
        .ok_or_else(|| ConversionError::Parse {
            format: "Word (.docx)",
            detail: "Missing word/document.xml inside archive".to_string(),
        })?;

    let (title, markdown) = parse_document_xml(&xml)?;
    Ok(RawExtractedDocument {
        title,
        pages: vec![markdown],
        scanned_pages: 0,
    })
}

fn parse_document_xml(xml: &str) -> Result<(Option<String>, String), ConversionError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut out = String::new();
    let mut title: Option<String> = None;

    let mut in_paragraph = false;
    let mut in_text = false;
    let mut in_table = false;
    let mut in_row = false;
    let mut in_cell = false;
    let mut is_bold = false;
    let mut is_italic = false;
    let mut is_list_item = false;
    let mut heading_level: Option<u8> = None;

    let mut para_buf = String::new();
    let mut run_buf = String::new();
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut cell_buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => match e.local_name().as_ref() {
                b"tbl" => {
                    in_table = true;
                    table_rows.clear();
                }
                b"tr" if in_table => {
                    in_row = true;
                    current_row.clear();
                }
                b"tc" if in_row => {
                    in_cell = true;
                    cell_buf.clear();
                }
                b"p" => {
                    in_paragraph = true;
                    para_buf.clear();
                    is_list_item = false;
                    heading_level = None;
                }
                b"t" if in_paragraph => {
                    in_text = true;
                    run_buf.clear();
                }
                _ => {}
            },
            Ok(Event::Empty(ref e)) => match e.local_name().as_ref() {
                b"pStyle" if in_paragraph => {
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == b"val" {
                            let val = String::from_utf8_lossy(&attr.value);
                            heading_level = parse_heading_level(&val);
                        }
                    }
                }
                b"numPr" | b"ilvl" if in_paragraph => {
                    is_list_item = true;
                }
                b"b" if in_paragraph => is_bold = true,
                b"i" if in_paragraph => is_italic = true,
                b"br" if in_paragraph => para_buf.push('\n'),
                b"tab" if in_paragraph => para_buf.push('\t'),
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_text => {
                let text = e.unescape().map_err(|err| ConversionError::Parse {
                    format: "Word (.docx)",
                    detail: format!("XML text decode error: {err}"),
                })?;
                run_buf.push_str(&text);
            }
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"t" if in_text => {
                    in_text = false;
                    let chunk = run_buf.as_str();
                    if !chunk.is_empty() {
                        if is_bold && is_italic {
                            para_buf.push_str(&format!("***{}***", chunk.trim()));
                        } else if is_bold {
                            para_buf.push_str(&format!("**{}**", chunk.trim()));
                        } else if is_italic {
                            para_buf.push_str(&format!("*{}*", chunk.trim()));
                        } else {
                            para_buf.push_str(chunk);
                        }
                    }
                    is_bold = false;
                    is_italic = false;
                }
                b"r" => {
                    is_bold = false;
                    is_italic = false;
                }
                b"p" if in_paragraph => {
                    in_paragraph = false;
                    let text = para_buf.trim();
                    if in_cell {
                        if !cell_buf.is_empty() && !text.is_empty() {
                            cell_buf.push(' ');
                        }
                        cell_buf.push_str(text);
                    } else if !text.is_empty() {
                        if let Some(level) = heading_level {
                            let hashes = "#".repeat(usize::from(level));
                            if title.is_none() && level == 1 {
                                title = Some(text.to_string());
                            }
                            out.push_str(&format!("{hashes} {text}\n\n"));
                        } else if is_list_item {
                            out.push_str(&format!("- {text}\n"));
                        } else {
                            out.push_str(text);
                            out.push_str("\n\n");
                        }
                    }
                }
                b"tc" if in_cell => {
                    in_cell = false;
                    current_row.push(cell_buf.trim().to_string());
                }
                b"tr" if in_row => {
                    in_row = false;
                    if !current_row.is_empty() {
                        table_rows.push(std::mem::take(&mut current_row));
                    }
                }
                b"tbl" if in_table => {
                    in_table = false;
                    if !table_rows.is_empty() {
                        out.push_str(&render_gfm_table(&table_rows));
                        out.push('\n');
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(ConversionError::Parse {
                    format: "Word (.docx)",
                    detail: format!("XML parse error: {err}"),
                })
            }
            _ => {}
        }
    }

    Ok((title, out.trim().to_string()))
}

fn parse_heading_level(style_val: &str) -> Option<u8> {
    let lower = style_val.to_ascii_lowercase();
    if lower == "title" {
        return Some(1);
    }
    if lower == "subtitle" {
        return Some(2);
    }
    if let Some(rest) = lower.strip_prefix("heading") {
        let level: u8 = rest.trim().parse().ok()?;
        if (1..=6).contains(&level) {
            return Some(level);
        }
    }
    None
}
