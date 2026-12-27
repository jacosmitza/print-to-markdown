// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Pure-Rust Excel (.xlsx/.xlsm) to GFM Markdown converter using `calamine`.

use std::io::Cursor;

use calamine::{Data, Reader, Xlsx};

use crate::convert::{render_gfm_table, ConversionError, RawExtractedDocument};
use crate::security::{SecurityError, MAX_PAGES};

const MAX_ROWS_PER_SHEET: usize = 5_000;
const MAX_COLS_PER_SHEET: usize = 100;

pub(crate) fn extract_xlsx(bytes: &[u8]) -> Result<RawExtractedDocument, ConversionError> {
    let cursor = Cursor::new(bytes);
    let mut workbook: Xlsx<_> = Xlsx::new(cursor).map_err(|err| ConversionError::Parse {
        format: "Excel (.xlsx)",
        detail: format!("Could not open workbook: {err}"),
    })?;

    let sheet_names = workbook.sheet_names().to_vec();
    if sheet_names.len() > MAX_PAGES {
        return Err(ConversionError::Security(SecurityError::TooManyPages {
            actual: sheet_names.len(),
            limit: MAX_PAGES,
        }));
    }

    let mut pages = Vec::with_capacity(sheet_names.len().max(1));

    for name in &sheet_names {
        let mut sheet_md = format!("## {name}\n\n");
        if let Ok(range) = workbook.worksheet_range(name) {
            let (total_rows, total_cols) = range.get_size();
            let row_limit = total_rows.min(MAX_ROWS_PER_SHEET);
            let col_limit = total_cols.min(MAX_COLS_PER_SHEET);

            let mut rows: Vec<Vec<String>> = Vec::with_capacity(row_limit);
            for r in range.rows().take(row_limit) {
                let row: Vec<String> = r
                    .iter()
                    .take(col_limit)
                    .map(format_cell)
                    .collect();
                if row.iter().any(|c| !c.is_empty()) {
                    rows.push(row);
                }
            }

            if rows.is_empty() {
                sheet_md.push_str("_Empty worksheet._\n");
            } else {
                sheet_md.push_str(&render_gfm_table(&rows));
                if total_rows > MAX_ROWS_PER_SHEET || total_cols > MAX_COLS_PER_SHEET {
                    sheet_md.push_str(&format!(
                        "\n> _Note: Sheet truncated to {MAX_ROWS_PER_SHEET} rows × {MAX_COLS_PER_SHEET} columns for safety._\n"
                    ));
                }
            }
        } else {
            sheet_md.push_str("_Could not read worksheet range._\n");
        }
        pages.push(sheet_md);
    }

    if pages.is_empty() {
        pages.push("_Workbook contains no worksheets._".to_string());
    }

    Ok(RawExtractedDocument {
        title: None,
        pages,
        scanned_pages: 0,
    })
}

fn format_cell(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.trim().to_string(),
        Data::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{f:.0}")
            } else {
                format!("{f}")
            }
        }
        Data::Int(i) => i.to_string(),
        Data::Bool(b) => b.to_string(),
        Data::DateTime(dt) => dt.to_string(),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("#{e:?}"),
    }
}
