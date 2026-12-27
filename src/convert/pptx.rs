// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Pure-Rust PowerPoint (.pptx) to GFM Markdown converter using `zip` and `quick-xml`.
//          Extracts slides in numeric order along with tables and speaker notes.

use std::io::Cursor;

use quick_xml::events::Event;
use quick_xml::Reader;
use zip::ZipArchive;

use crate::convert::{
    read_zip_entry_bounded, render_gfm_table, ConversionError, RawExtractedDocument,
};
use crate::security::{SecurityError, MAX_PAGES};

pub(crate) fn extract_pptx(bytes: &[u8]) -> Result<RawExtractedDocument, ConversionError> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor).map_err(|err| ConversionError::Parse {
        format: "PowerPoint (.pptx)",
        detail: format!("Invalid ZIP container: {err}"),
    })?;

    let mut slide_entries: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            if let Some(num) = parse_slide_number(&name, "ppt/slides/slide", ".xml") {
                slide_entries.push((num, name));
            }
        }
    }
    slide_entries.sort_by_key(|(num, _)| *num);

    if slide_entries.len() > MAX_PAGES {
        return Err(ConversionError::Security(SecurityError::TooManyPages {
            actual: slide_entries.len(),
            limit: MAX_PAGES,
        }));
    }

    let mut unzipped = 0u64;
    let mut pages = Vec::with_capacity(slide_entries.len().max(1));
    let mut deck_title: Option<String> = None;

    for (num, slide_path) in slide_entries {
        let Some(xml) = read_zip_entry_bounded(&mut archive, &slide_path, &mut unzipped)? else {
            continue;
        };
        let (heading, body) = parse_slide_xml(&xml)?;
        if deck_title.is_none() {
            deck_title = heading.clone();
        }

        let mut slide_md = match heading {
            Some(ref h) => format!("## Slide {num}: {h}\n\n"),
            None => format!("## Slide {num}\n\n"),
        };
        slide_md.push_str(&body);

        // Append speaker notes when present.
        let notes_path = format!("ppt/notesSlides/notesSlide{num}.xml");
        if let Some(notes_xml) = read_zip_entry_bounded(&mut archive, &notes_path, &mut unzipped)? {
            let (_, notes_body) = parse_slide_xml(&notes_xml)?;
            let trimmed = notes_body.trim();
            if !trimmed.is_empty() {
                slide_md.push_str("\n\n**Speaker notes:**\n\n");
                for line in trimmed.lines() {
                    slide_md.push_str(&format!("> {line}\n"));
                }
            }
        }

        pages.push(slide_md.trim().to_string());
    }

    if pages.is_empty() {
        pages.push("_Presentation contains no readable slides._".to_string());
    }

    Ok(RawExtractedDocument {
        title: deck_title,
        pages,
        scanned_pages: 0,
    })
}

fn parse_slide_number(name: &str, prefix: &str, suffix: &str) -> Option<usize> {
    let rest = name.strip_prefix(prefix)?.strip_suffix(suffix)?;
    rest.parse().ok()
}

fn parse_slide_xml(xml: &str) -> Result<(Option<String>, String), ConversionError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut lines: Vec<String> = Vec::new();
    let mut heading: Option<String> = None;

    let mut in_text = false;
    let mut in_para = false;
    let mut in_table = false;
    let mut in_row = false;
    let mut in_cell = false;

    let mut para_buf = String::new();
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
                    in_para = true;
                    para_buf.clear();
                }
                b"t" if in_para => in_text = true,
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_text => {
                let text = e.unescape().map_err(|err| ConversionError::Parse {
                    format: "PowerPoint (.pptx)",
                    detail: format!("XML text decode error: {err}"),
                })?;
                para_buf.push_str(&text);
            }
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"t" => in_text = false,
                b"p" if in_para => {
                    in_para = false;
                    let text = para_buf.trim();
                    if in_cell {
                        if !cell_buf.is_empty() && !text.is_empty() {
                            cell_buf.push(' ');
                        }
                        cell_buf.push_str(text);
                    } else if !text.is_empty() {
                        if heading.is_none() {
                            heading = Some(text.to_string());
                        } else {
                            lines.push(format!("- {text}"));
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
                        lines.push(String::new());
                        lines.push(render_gfm_table(&table_rows));
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(ConversionError::Parse {
                    format: "PowerPoint (.pptx)",
                    detail: format!("XML parse error: {err}"),
                })
            }
            _ => {}
        }
    }

    Ok((heading, lines.join("\n").trim().to_string()))
}
